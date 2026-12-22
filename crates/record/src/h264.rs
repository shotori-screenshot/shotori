//! H.264 Annex-B parsing, AVCC sample conversion, and `avcC` configuration records.

use anyhow::{Context, bail, ensure};

pub const NAL_SLICE: u8 = 1;
pub const NAL_IDR: u8 = 5;
pub const NAL_SEI: u8 = 6;
pub const NAL_SPS: u8 = 7;
pub const NAL_PPS: u8 = 8;
pub const NAL_AUD: u8 = 9;

/// Parsed H.264 access unit ready to be written into an MP4 `mdat` box.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedAccessUnit {
    /// Length-prefixed (4-byte big-endian) NAL units with SPS, PPS, and AUD stripped.
    pub avcc: Vec<u8>,
    /// `true` when the access unit contains at least one IDR slice (NAL type 5).
    pub is_idr: bool,
    /// Inline SPS payload (without start code) if present in this access unit.
    pub sps: Option<Vec<u8>>,
    /// Inline PPS payload (without start code) if present in this access unit.
    pub pps: Option<Vec<u8>>,
}

/// Return the 5-bit H.264 `nal_unit_type` for a NAL slice without its start code.
pub fn nal_type(nal: &[u8]) -> Option<u8> {
    nal.first().map(|b| b & 0x1F)
}

/// Split an H.264 Annex-B byte stream into individual NAL units (without start codes).
/// Handles both 3-byte (`00 00 01`) and 4-byte (`00 00 00 01`) start codes and skips
/// empty slices.
pub fn split_annex_b(data: &[u8]) -> Vec<&[u8]> {
    let mut nals = Vec::new();
    let mut i = 0;
    let mut nal_start: Option<usize> = None;

    while i + 2 < data.len() {
        let start_code_len = if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            Some(3)
        } else if i + 3 < data.len()
            && data[i] == 0
            && data[i + 1] == 0
            && data[i + 2] == 0
            && data[i + 3] == 1
        {
            Some(4)
        } else {
            None
        };

        if let Some(sc_len) = start_code_len {
            if let Some(start) = nal_start {
                let mut end = i;
                while end > start && data[end - 1] == 0 {
                    end -= 1;
                }
                if end > start {
                    nals.push(&data[start..end]);
                }
            }
            i += sc_len;
            nal_start = Some(i);
        } else {
            i += 1;
        }
    }

    if let Some(start) = nal_start {
        let mut end = data.len();
        while end > start && data[end - 1] == 0 {
            end -= 1;
        }
        if end > start {
            nals.push(&data[start..end]);
        }
    }

    nals
}

/// Convert one Annex-B access unit into length-prefixed AVCC sample bytes.
/// Inline SPS/PPS units are extracted and stripped along with AUD units so the
/// sample payload matches ISO/IEC 14496-15 requirements.
pub fn parse_access_unit(annex_b: &[u8]) -> anyhow::Result<ParsedAccessUnit> {
    let nals = split_annex_b(annex_b);
    ensure!(!nals.is_empty(), "H.264 access unit has no NAL units");

    let mut avcc = Vec::with_capacity(annex_b.len());
    let mut is_idr = false;
    let mut has_vcl = false;
    let mut sps = None;
    let mut pps = None;

    for nal in nals {
        let Some(kind) = nal_type(nal) else {
            continue;
        };
        match kind {
            NAL_SPS => {
                sps = Some(nal.to_vec());
            }
            NAL_PPS => {
                pps = Some(nal.to_vec());
            }
            NAL_AUD => {}
            NAL_IDR => {
                is_idr = true;
                has_vcl = true;
                push_length_prefixed(&mut avcc, nal)?;
            }
            NAL_SLICE => {
                has_vcl = true;
                push_length_prefixed(&mut avcc, nal)?;
            }
            NAL_SEI | 2..=4 => {
                push_length_prefixed(&mut avcc, nal)?;
            }
            _ => {
                push_length_prefixed(&mut avcc, nal)?;
            }
        }
    }

    if !has_vcl {
        bail!("H.264 access unit contains no VCL slice NAL (type 1 or 5)");
    }

    Ok(ParsedAccessUnit {
        avcc,
        is_idr,
        sps,
        pps,
    })
}

fn push_length_prefixed(out: &mut Vec<u8>, nal: &[u8]) -> anyhow::Result<()> {
    let len = u32::try_from(nal.len()).context("H.264 NAL exceeds 4 GiB limit")?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(nal);
    Ok(())
}

/// Build an ISO/IEC 14496-15 `AVCDecoderConfigurationRecord` (`avcC` box payload)
/// from raw SPS and PPS NAL units (without start codes).
pub fn build_avcc(sps: &[u8], pps: &[u8]) -> anyhow::Result<Vec<u8>> {
    ensure!(sps.len() >= 4, "H.264 SPS must be at least 4 bytes");
    ensure!(
        nal_type(sps) == Some(NAL_SPS),
        "expected H.264 SPS NAL (type 7), got {:?}",
        nal_type(sps)
    );
    ensure!(!pps.is_empty(), "H.264 PPS must not be empty");
    ensure!(
        nal_type(pps) == Some(NAL_PPS),
        "expected H.264 PPS NAL (type 8), got {:?}",
        nal_type(pps)
    );
    let sps_len = u16::try_from(sps.len()).context("H.264 SPS exceeds 64 KiB limit")?;
    let pps_len = u16::try_from(pps.len()).context("H.264 PPS exceeds 64 KiB limit")?;

    let profile_idc = sps[1];
    let has_high_ext = matches!(profile_idc, 100 | 110 | 122 | 144);

    let mut out = Vec::with_capacity(11 + sps.len() + pps.len() + usize::from(has_high_ext) * 4);
    out.push(1); // configurationVersion
    out.push(profile_idc); // AVCProfileIndication
    out.push(sps[2]); // profile_compatibility
    out.push(sps[3]); // AVCLevelIndication
    out.push(0xFF); // 6 reserved bits + lengthSizeMinusOne = 3 (4-byte lengths)
    out.push(0xE1); // 3 reserved bits + numOfSequenceParameterSets = 1
    out.extend_from_slice(&sps_len.to_be_bytes());
    out.extend_from_slice(sps);
    out.push(1); // numOfPictureParameterSets = 1
    out.extend_from_slice(&pps_len.to_be_bytes());
    out.extend_from_slice(pps);

    if has_high_ext {
        // 4:2:0 chroma, 8-bit luma/chroma, zero SPS extensions.
        out.extend_from_slice(&[0xFD, 0xF8, 0xF8, 0x00]);
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_handles_three_and_four_byte_start_codes() {
        let stream = [
            0, 0, 0, 1, 0x09, 0xF0, // AUD (4-byte start code)
            0, 0, 1, 0x67, 0x42, 0x00, 0x1E, // SPS (3-byte start code)
            0, 0, 0, 1, 0x68, 0xCE, 0x3C, 0x80, // PPS (4-byte start code)
            0, 0, 1, 0x65, 0x88, 0x84, 0x00, // IDR with trailing zero byte
        ];
        let nals = split_annex_b(&stream);
        assert_eq!(nals.len(), 4);
        assert_eq!(nal_type(nals[0]), Some(NAL_AUD));
        assert_eq!(nal_type(nals[1]), Some(NAL_SPS));
        assert_eq!(nal_type(nals[2]), Some(NAL_PPS));
        assert_eq!(nal_type(nals[3]), Some(NAL_IDR));
        assert_eq!(nals[3], &[0x65, 0x88, 0x84]);
    }

    #[test]
    fn parse_extracts_sps_pps_strips_aud_and_marks_idr() {
        let stream = [
            0, 0, 0, 1, 0x09, 0xF0, // AUD
            0, 0, 0, 1, 0x67, 0x64, 0x00, 0x28, // SPS (High)
            0, 0, 0, 1, 0x68, 0xEE, 0x3C, 0xB0, // PPS
            0, 0, 1, 0x06, 0x05, 0x01, // SEI
            0, 0, 0, 1, 0x65, 0x88, 0x84, 0x21, // IDR
        ];
        let parsed = parse_access_unit(&stream).unwrap();
        assert!(parsed.is_idr);
        assert_eq!(parsed.sps.as_deref(), Some(&[0x67, 0x64, 0x00, 0x28][..]));
        assert_eq!(parsed.pps.as_deref(), Some(&[0x68, 0xEE, 0x3C, 0xB0][..]));
        assert_eq!(
            parsed.avcc,
            vec![
                0, 0, 0, 3, 0x06, 0x05, 0x01, // SEI
                0, 0, 0, 4, 0x65, 0x88, 0x84, 0x21, // IDR
            ]
        );
    }

    #[test]
    fn parse_rejects_empty_and_non_vcl_units() {
        assert!(parse_access_unit(&[]).is_err());
        let sps_only = [0, 0, 0, 1, 0x67, 0x42, 0x00, 0x1E];
        assert!(parse_access_unit(&sps_only).is_err());
        let aud_only = [0, 0, 1, 0x09, 0xF0];
        assert!(parse_access_unit(&aud_only).is_err());
    }

    #[test]
    fn build_avcc_handles_baseline_and_high_profiles() {
        let baseline_sps = [0x67, 66, 0xC0, 0x1E, 0xD9];
        let pps = [0x68, 0xCE, 0x3C, 0x80];
        let baseline = build_avcc(&baseline_sps, &pps).unwrap();
        assert_eq!(baseline.len(), 11 + baseline_sps.len() + pps.len());
        assert_eq!(&baseline[0..6], &[1, 66, 0xC0, 0x1E, 0xFF, 0xE1]);

        let high_sps = [0x67, 100, 0x00, 0x28, 0xAC];
        let high = build_avcc(&high_sps, &pps).unwrap();
        assert_eq!(high.len(), 11 + high_sps.len() + pps.len() + 4);
        assert_eq!(&high[high.len() - 4..], &[0xFD, 0xF8, 0xF8, 0x00]);
    }

    #[test]
    fn build_avcc_rejects_truncated_sps_or_empty_pps() {
        assert!(build_avcc(&[0x67, 66, 0], &[0x68]).is_err());
        assert!(build_avcc(&[0x67, 66, 0, 30], &[]).is_err());
        assert!(build_avcc(&[0x68, 66, 0, 30], &[0x68]).is_err());
        assert!(build_avcc(&[0x67, 66, 0, 30], &[0x67]).is_err());
    }
}

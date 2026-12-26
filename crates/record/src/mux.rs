//! Pure-Rust ISO BMFF Fragmented MP4 (fMP4) writer for H.264 video streams.
//!
//! Writes `ftyp` + `moov` once and flushes crash-safe `moof` + `mdat` fragments
//! per GOP so memory usage stays O(1) regardless of recording length. Track ID 2
//! is reserved in `mvhd.next_track_ID` for future audio muxing.

use std::io::Write;

use anyhow::{Context, bail, ensure};

use crate::clock::TIMESCALE;
use crate::h264::{build_avcc, parse_access_unit};

const DEFAULT_MAX_FRAGMENT_TICKS: u64 = 2 * TIMESCALE as u64;
const SAMPLE_FLAGS_SYNC: u32 = 0x0200_0000;
const SAMPLE_FLAGS_NON_SYNC: u32 = 0x0101_0000;

/// Video track and fragment flushing configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MuxConfig {
    pub width: u32,
    pub height: u32,
    pub max_fps: u32,
    pub max_fragment_ticks: u64,
}

impl MuxConfig {
    pub fn new(width: u32, height: u32, max_fps: u32) -> Self {
        Self {
            width,
            height,
            max_fps,
            max_fragment_ticks: DEFAULT_MAX_FRAGMENT_TICKS,
        }
    }
}

/// Final counters returned by [`Fmp4Muxer::finish`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MuxSummary {
    pub frames_written: u64,
    pub fragments_written: u32,
    pub bytes_written: u64,
    pub duration_ticks: u64,
}

struct PendingSample {
    pts_ticks: u64,
    is_idr: bool,
    data: Vec<u8>,
}

/// Streaming fragmented MP4 writer targeting H.264 (AVC) Annex-B input packets.
pub struct Fmp4Muxer<W: Write> {
    writer: W,
    config: MuxConfig,
    default_duration_ticks: u32,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    moov_written: bool,
    poisoned: bool,
    pending: Vec<PendingSample>,
    last_delta_ticks: Option<u32>,
    last_flushed_end_ticks: Option<u64>,
    next_sequence_number: u32,
    frames_written: u64,
    fragments_written: u32,
    bytes_written: u64,
    flushed_bytes: u64,
    duration_ticks: u64,
}

impl<W: Write> Fmp4Muxer<W> {
    /// Create a muxer and immediately write the `ftyp` header box.
    pub fn new(mut writer: W, config: MuxConfig) -> anyhow::Result<Self> {
        ensure!(
            config.width >= 2
                && config.width.is_multiple_of(2)
                && config.width <= u32::from(u16::MAX),
            "video width must be an even integer in 2..={} (got {})",
            u16::MAX,
            config.width
        );
        ensure!(
            config.height >= 2
                && config.height.is_multiple_of(2)
                && config.height <= u32::from(u16::MAX),
            "video height must be an even integer in 2..={} (got {})",
            u16::MAX,
            config.height
        );
        ensure!(config.max_fps >= 1, "max_fps must be >= 1");

        let ftyp = build_ftyp();
        writer.write_all(&ftyp).context("writing MP4 ftyp box")?;
        let bytes_written = ftyp.len() as u64;
        let default_duration_ticks = (TIMESCALE / config.max_fps).max(1);

        Ok(Self {
            writer,
            config,
            default_duration_ticks,
            sps: None,
            pps: None,
            moov_written: false,
            poisoned: false,
            pending: Vec::new(),
            last_delta_ticks: None,
            last_flushed_end_ticks: None,
            next_sequence_number: 1,
            frames_written: 0,
            fragments_written: 0,
            bytes_written,
            flushed_bytes: 0,
            duration_ticks: 0,
        })
    }

    /// Supply out-of-band SPS/PPS NAL units (without start codes) before the first
    /// fragment is flushed. If omitted, inline SPS/PPS from the first IDR are used.
    pub fn set_parameter_sets(&mut self, sps: Vec<u8>, pps: Vec<u8>) -> anyhow::Result<()> {
        ensure!(
            !self.moov_written,
            "cannot update SPS/PPS after moov header has been written"
        );
        drop(build_avcc(&sps, &pps)?);
        self.sps = Some(sps);
        self.pps = Some(pps);
        Ok(())
    }

    /// Number of frames accepted into the muxer so far (including buffered pending samples).
    pub fn frames_written(&self) -> u64 {
        self.frames_written
    }

    /// Total bytes written to the underlying writer so far.
    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// End of the last complete fragment flushed through the writer. The
    /// header alone is unusable, and a failed write may leave a torn box.
    pub(crate) fn flushed_bytes(&self) -> u64 {
        self.flushed_bytes
    }

    pub(crate) fn is_poisoned(&self) -> bool {
        self.poisoned
    }

    /// Append one H.264 Annex-B access unit stamped at `pts_ticks` (90 kHz timescale).
    ///
    /// Samples are buffered for the current GOP so the incoming frame's timestamp
    /// determines the exact duration of the previous sample.
    pub fn write_sample(&mut self, annex_b: &[u8], pts_ticks: u64) -> anyhow::Result<()> {
        ensure!(!self.poisoned, "fMP4 muxer is poisoned after a write error");
        let parsed = parse_access_unit(annex_b)?;
        if !self.moov_written {
            if let Some(sps) = parsed.sps {
                self.sps = Some(sps);
            }
            if let Some(pps) = parsed.pps {
                self.pps = Some(pps);
            }
            if !parsed.is_idr {
                bail!("first H.264 sample written to fMP4 muxer must be an IDR keyframe");
            }
            let sps = self
                .sps
                .as_deref()
                .context("missing H.264 SPS before first IDR sample")?;
            let pps = self
                .pps
                .as_deref()
                .context("missing H.264 PPS before first IDR sample")?;
            let moov = build_moov(
                self.config.width,
                self.config.height,
                self.default_duration_ticks,
                sps,
                pps,
            )?;
            self.write_bytes(&moov).context("writing MP4 moov box")?;
            self.moov_written = true;
        }

        if let Some(last) = self.pending.last() {
            ensure!(
                pts_ticks > last.pts_ticks,
                "fMP4 sample timestamps must be strictly increasing ({pts_ticks} <= {})",
                last.pts_ticks
            );
            let pending_span = pts_ticks - self.pending[0].pts_ticks;
            let should_flush = parsed.is_idr
                || (self.config.max_fragment_ticks > 0
                    && pending_span >= self.config.max_fragment_ticks);
            if should_flush {
                self.flush_pending(Some(pts_ticks))?;
            }
        } else if let Some(prev_end) = self.last_flushed_end_ticks {
            ensure!(
                pts_ticks >= prev_end,
                "fMP4 sample timestamp precedes previous fragment end ({pts_ticks} < {prev_end})"
            );
        }

        self.pending.push(PendingSample {
            pts_ticks,
            is_idr: parsed.is_idr,
            data: parsed.avcc,
        });
        self.frames_written += 1;
        Ok(())
    }

    /// Flush any buffered samples and the underlying writer, returning final stats.
    /// Fails if zero frames were written.
    pub fn finish(&mut self) -> anyhow::Result<MuxSummary> {
        self.finish_at(None)
    }

    /// Damage-driven streams may go quiet for minutes. Hold the final image
    /// until stop instead of assuming the previous frame interval repeats.
    pub(crate) fn finish_at(&mut self, end: Option<u64>) -> anyhow::Result<MuxSummary> {
        ensure!(!self.poisoned, "fMP4 muxer is poisoned after a write error");
        ensure!(
            self.frames_written > 0,
            "cannot finish fMP4 recording with zero frames"
        );
        if let Some(last) = self.pending.last() {
            self.flush_pending(end.filter(|&tick| tick > last.pts_ticks))?;
        }
        Ok(MuxSummary {
            frames_written: self.frames_written,
            fragments_written: self.fragments_written,
            bytes_written: self.bytes_written,
            duration_ticks: self.duration_ticks,
        })
    }

    /// Flush buffered samples into a crash-safe `moof` + `mdat` fragment when any
    /// frames are buffered (used on graceful shutdown or mid-stream error recovery).
    pub fn flush_partial(&mut self) -> anyhow::Result<()> {
        ensure!(!self.poisoned, "fMP4 muxer is poisoned after a write error");
        self.flush_pending(None)
    }

    /// Consume the muxer and return the inner writer.
    pub fn into_inner(self) -> W {
        self.writer
    }

    fn flush_pending(&mut self, next_pts_ticks: Option<u64>) -> anyhow::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }

        let base_decode_time = self.pending[0].pts_ticks;
        let sample_count = self.pending.len();
        let mut durations = Vec::with_capacity(sample_count);

        for i in 0..sample_count {
            let cur_pts = self.pending[i].pts_ticks;
            let dur = if let Some(next) = self.pending.get(i + 1) {
                next.pts_ticks.saturating_sub(cur_pts)
            } else if let Some(ext_next) = next_pts_ticks {
                ext_next.saturating_sub(cur_pts)
            } else {
                u64::from(self.last_delta_ticks.unwrap_or(self.default_duration_ticks))
            };
            let dur_u32 = u32::try_from(dur.max(1)).unwrap_or(u32::MAX);
            durations.push(dur_u32);
            self.last_delta_ticks = Some(dur_u32);
        }

        let mut mdat_payload_len = 0u64;
        for sample in &self.pending {
            mdat_payload_len = mdat_payload_len
                .checked_add(sample.data.len() as u64)
                .context("fMP4 mdat payload overflow")?;
        }
        let mdat_total_len = mdat_payload_len
            .checked_add(8)
            .context("fMP4 mdat box overflow")?;
        let mdat_len_u32 = u32::try_from(mdat_total_len).context("fMP4 fragment exceeds 4 GiB")?;

        let moof = build_moof(
            self.next_sequence_number,
            base_decode_time,
            &self.pending,
            &durations,
        )?;
        self.write_bytes(&moof).context("writing MP4 moof box")?;
        self.write_bytes(&mdat_len_u32.to_be_bytes())
            .context("writing MP4 mdat size")?;
        self.write_bytes(b"mdat")
            .context("writing MP4 mdat fourcc")?;
        let pending = std::mem::take(&mut self.pending);
        for sample in pending {
            self.write_bytes(&sample.data)
                .context("writing MP4 mdat payload")?;
        }

        // A BufWriter can accept even an entire small GOP without a single
        // file write. Advance recovery only after all these bytes reach the
        // file. The session pays the sync_all cost just once at the end.
        self.writer
            .flush()
            .inspect_err(|_| self.poisoned = true)
            .context("flushing fMP4 fragment")?;
        self.flushed_bytes = self.bytes_written;

        let last_dur = u64::from(*durations.last().unwrap_or(&self.default_duration_ticks));
        let frag_end = base_decode_time
            .saturating_add(durations.iter().map(|&d| u64::from(d)).sum::<u64>())
            .max(base_decode_time.saturating_add(last_dur));
        self.duration_ticks = self.duration_ticks.max(frag_end);
        self.last_flushed_end_ticks = Some(
            self.last_flushed_end_ticks
                .map_or(frag_end, |prev| prev.max(frag_end)),
        );
        self.next_sequence_number = self.next_sequence_number.wrapping_add(1);
        self.fragments_written += 1;
        Ok(())
    }

    fn write_bytes(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if let Err(err) = self.writer.write_all(bytes) {
            self.poisoned = true;
            return Err(err);
        }
        self.bytes_written += bytes.len() as u64;
        Ok(())
    }
}

fn write_box(out: &mut Vec<u8>, fourcc: &[u8; 4], payload: &[u8]) {
    let size = (8 + payload.len()) as u32;
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.extend_from_slice(payload);
}

fn write_full_box(out: &mut Vec<u8>, fourcc: &[u8; 4], version: u8, flags: u32, payload: &[u8]) {
    let size = (12 + payload.len()) as u32;
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(fourcc);
    out.push(version);
    out.extend_from_slice(&flags.to_be_bytes()[1..4]);
    out.extend_from_slice(payload);
}

const IDENTITY_MATRIX: [u8; 36] = [
    0x00, 0x01, 0x00, 0x00, 0, 0, 0, 0, 0, 0, 0, 0, // a=1, b=0, u=0
    0, 0, 0, 0, 0x00, 0x01, 0x00, 0x00, 0, 0, 0, 0, // c=0, d=1, v=0
    0, 0, 0, 0, 0, 0, 0, 0, 0x40, 0x00, 0x00, 0x00, // x=0, y=0, w=1
];

fn build_ftyp() -> Vec<u8> {
    let mut payload = Vec::with_capacity(24);
    payload.extend_from_slice(b"isom");
    payload.extend_from_slice(&512u32.to_be_bytes());
    payload.extend_from_slice(b"isom");
    payload.extend_from_slice(b"iso6");
    payload.extend_from_slice(b"avc1");
    payload.extend_from_slice(b"mp41");

    let mut out = Vec::with_capacity(8 + payload.len());
    write_box(&mut out, b"ftyp", &payload);
    out
}

fn build_moov(
    width: u32,
    height: u32,
    default_duration_ticks: u32,
    sps: &[u8],
    pps: &[u8],
) -> anyhow::Result<Vec<u8>> {
    let mut payload = Vec::new();
    payload.extend_from_slice(&build_mvhd());
    payload.extend_from_slice(&build_trak(width, height, sps, pps)?);
    payload.extend_from_slice(&build_mvex(default_duration_ticks));

    let mut out = Vec::with_capacity(8 + payload.len());
    write_box(&mut out, b"moov", &payload);
    Ok(out)
}

fn build_mvhd() -> Vec<u8> {
    let mut p = Vec::with_capacity(108);
    p.extend_from_slice(&0u64.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u64.to_be_bytes()); // modification_time
    p.extend_from_slice(&TIMESCALE.to_be_bytes());
    p.extend_from_slice(&0u64.to_be_bytes()); // duration (fragmented)
    p.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate = 1.0
    p.extend_from_slice(&0x0100u16.to_be_bytes()); // volume = 1.0
    p.extend_from_slice(&[0u8; 10]); // reserved
    p.extend_from_slice(&IDENTITY_MATRIX);
    p.extend_from_slice(&[0u8; 24]); // pre_defined
    p.extend_from_slice(&2u32.to_be_bytes()); // next_track_ID (2 reserved for future audio)

    let mut out = Vec::with_capacity(12 + p.len());
    write_full_box(&mut out, b"mvhd", 1, 0, &p);
    out
}

fn build_trak(width: u32, height: u32, sps: &[u8], pps: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut p = Vec::new();
    p.extend_from_slice(&build_tkhd(width, height));
    p.extend_from_slice(&build_mdia(width, height, sps, pps)?);

    let mut out = Vec::with_capacity(8 + p.len());
    write_box(&mut out, b"trak", &p);
    Ok(out)
}

fn build_tkhd(width: u32, height: u32) -> Vec<u8> {
    let mut p = Vec::with_capacity(92);
    p.extend_from_slice(&0u64.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u64.to_be_bytes()); // modification_time
    p.extend_from_slice(&1u32.to_be_bytes()); // track_ID
    p.extend_from_slice(&0u32.to_be_bytes()); // reserved
    p.extend_from_slice(&0u64.to_be_bytes()); // duration
    p.extend_from_slice(&[0u8; 8]); // reserved
    p.extend_from_slice(&0i16.to_be_bytes()); // layer
    p.extend_from_slice(&0i16.to_be_bytes()); // alternate_group
    p.extend_from_slice(&0u16.to_be_bytes()); // volume (video)
    p.extend_from_slice(&0u16.to_be_bytes()); // reserved
    p.extend_from_slice(&IDENTITY_MATRIX);
    p.extend_from_slice(&(width << 16).to_be_bytes());
    p.extend_from_slice(&(height << 16).to_be_bytes());

    let mut out = Vec::with_capacity(12 + p.len());
    write_full_box(&mut out, b"tkhd", 1, 0x000003, &p);
    out
}

fn build_mdia(width: u32, height: u32, sps: &[u8], pps: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut p = Vec::new();
    p.extend_from_slice(&build_mdhd());
    p.extend_from_slice(&build_hdlr());
    p.extend_from_slice(&build_minf(width, height, sps, pps)?);

    let mut out = Vec::with_capacity(8 + p.len());
    write_box(&mut out, b"mdia", &p);
    Ok(out)
}

fn build_mdhd() -> Vec<u8> {
    let mut p = Vec::with_capacity(32);
    p.extend_from_slice(&0u64.to_be_bytes()); // creation_time
    p.extend_from_slice(&0u64.to_be_bytes()); // modification_time
    p.extend_from_slice(&TIMESCALE.to_be_bytes());
    p.extend_from_slice(&0u64.to_be_bytes()); // duration
    p.extend_from_slice(&0x55C4u16.to_be_bytes()); // ISO-639-2 "und"
    p.extend_from_slice(&0u16.to_be_bytes()); // pre_defined

    let mut out = Vec::with_capacity(12 + p.len());
    write_full_box(&mut out, b"mdhd", 1, 0, &p);
    out
}

fn build_hdlr() -> Vec<u8> {
    let mut p = Vec::with_capacity(33);
    p.extend_from_slice(&0u32.to_be_bytes()); // pre_defined
    p.extend_from_slice(b"vide");
    p.extend_from_slice(&[0u8; 12]); // reserved
    p.extend_from_slice(b"VideoHandler\0");

    let mut out = Vec::with_capacity(12 + p.len());
    write_full_box(&mut out, b"hdlr", 0, 0, &p);
    out
}

fn build_minf(width: u32, height: u32, sps: &[u8], pps: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut p = Vec::new();
    p.extend_from_slice(&build_vmhd());
    p.extend_from_slice(&build_dinf());
    p.extend_from_slice(&build_stbl(width, height, sps, pps)?);

    let mut out = Vec::with_capacity(8 + p.len());
    write_box(&mut out, b"minf", &p);
    Ok(out)
}

fn build_vmhd() -> Vec<u8> {
    let mut out = Vec::with_capacity(20);
    write_full_box(&mut out, b"vmhd", 0, 1, &[0u8; 8]);
    out
}

fn build_dinf() -> Vec<u8> {
    let mut url = Vec::with_capacity(12);
    write_full_box(&mut url, b"url ", 0, 1, &[]);

    let mut dref_payload = Vec::with_capacity(4 + url.len());
    dref_payload.extend_from_slice(&1u32.to_be_bytes());
    dref_payload.extend_from_slice(&url);

    let mut dref = Vec::with_capacity(12 + dref_payload.len());
    write_full_box(&mut dref, b"dref", 0, 0, &dref_payload);

    let mut out = Vec::with_capacity(8 + dref.len());
    write_box(&mut out, b"dinf", &dref);
    out
}

fn build_stbl(width: u32, height: u32, sps: &[u8], pps: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut p = Vec::new();
    p.extend_from_slice(&build_stsd(width, height, sps, pps)?);
    write_full_box(&mut p, b"stts", 0, 0, &0u32.to_be_bytes());
    write_full_box(&mut p, b"stsc", 0, 0, &0u32.to_be_bytes());
    write_full_box(&mut p, b"stsz", 0, 0, &[0u8; 8]);
    write_full_box(&mut p, b"stco", 0, 0, &0u32.to_be_bytes());

    let mut out = Vec::with_capacity(8 + p.len());
    write_box(&mut out, b"stbl", &p);
    Ok(out)
}

fn build_stsd(width: u32, height: u32, sps: &[u8], pps: &[u8]) -> anyhow::Result<Vec<u8>> {
    let avcc_payload = build_avcc(sps, pps)?;
    let mut avcc_box = Vec::with_capacity(8 + avcc_payload.len());
    write_box(&mut avcc_box, b"avcC", &avcc_payload);

    let mut colr_payload = Vec::with_capacity(11);
    colr_payload.extend_from_slice(b"nclx");
    colr_payload.extend_from_slice(&1u16.to_be_bytes()); // BT.709 primaries
    colr_payload.extend_from_slice(&1u16.to_be_bytes()); // BT.709 transfer
    colr_payload.extend_from_slice(&1u16.to_be_bytes()); // BT.709 matrix
    colr_payload.push(0); // limited range
    let mut colr_box = Vec::with_capacity(8 + colr_payload.len());
    write_box(&mut colr_box, b"colr", &colr_payload);

    let w_u16 = u16::try_from(width).context("video width exceeds u16")?;
    let h_u16 = u16::try_from(height).context("video height exceeds u16")?;

    let mut avc1_p = Vec::with_capacity(78 + avcc_box.len() + colr_box.len());
    avc1_p.extend_from_slice(&[0u8; 6]); // reserved
    avc1_p.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
    avc1_p.extend_from_slice(&[0u8; 16]); // pre_defined + reserved
    avc1_p.extend_from_slice(&w_u16.to_be_bytes());
    avc1_p.extend_from_slice(&h_u16.to_be_bytes());
    avc1_p.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // horizresolution 72 dpi
    avc1_p.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // vertresolution 72 dpi
    avc1_p.extend_from_slice(&0u32.to_be_bytes()); // reserved
    avc1_p.extend_from_slice(&1u16.to_be_bytes()); // frame_count
    avc1_p.extend_from_slice(&[0u8; 32]); // compressorname
    avc1_p.extend_from_slice(&0x0018u16.to_be_bytes()); // depth
    avc1_p.extend_from_slice(&(-1i16).to_be_bytes()); // pre_defined
    avc1_p.extend_from_slice(&avcc_box);
    avc1_p.extend_from_slice(&colr_box);

    let mut avc1_box = Vec::with_capacity(8 + avc1_p.len());
    write_box(&mut avc1_box, b"avc1", &avc1_p);

    let mut stsd_p = Vec::with_capacity(4 + avc1_box.len());
    stsd_p.extend_from_slice(&1u32.to_be_bytes()); // entry_count
    stsd_p.extend_from_slice(&avc1_box);

    let mut out = Vec::with_capacity(12 + stsd_p.len());
    write_full_box(&mut out, b"stsd", 0, 0, &stsd_p);
    Ok(out)
}

fn build_mvex(default_duration_ticks: u32) -> Vec<u8> {
    let mut trex_p = Vec::with_capacity(20);
    trex_p.extend_from_slice(&1u32.to_be_bytes()); // track_ID
    trex_p.extend_from_slice(&1u32.to_be_bytes()); // default_sample_description_index
    trex_p.extend_from_slice(&default_duration_ticks.to_be_bytes());
    trex_p.extend_from_slice(&0u32.to_be_bytes()); // default_sample_size
    trex_p.extend_from_slice(&SAMPLE_FLAGS_NON_SYNC.to_be_bytes());

    let mut trex = Vec::with_capacity(12 + trex_p.len());
    write_full_box(&mut trex, b"trex", 0, 0, &trex_p);

    let mut out = Vec::with_capacity(8 + trex.len());
    write_box(&mut out, b"mvex", &trex);
    out
}

fn build_moof(
    sequence_number: u32,
    base_decode_time: u64,
    samples: &[PendingSample],
    durations: &[u32],
) -> anyhow::Result<Vec<u8>> {
    let mut mfhd = Vec::with_capacity(16);
    write_full_box(&mut mfhd, b"mfhd", 0, 0, &sequence_number.to_be_bytes());

    let mut tfhd = Vec::with_capacity(16);
    // flags: 0x020000 = default-base-is-moof
    write_full_box(&mut tfhd, b"tfhd", 0, 0x020000, &1u32.to_be_bytes());

    let mut tfdt = Vec::with_capacity(20);
    write_full_box(&mut tfdt, b"tfdt", 1, 0, &base_decode_time.to_be_bytes());

    let sample_count = u32::try_from(samples.len()).context("fragment sample count overflow")?;
    let mut trun_p = Vec::with_capacity(8 + samples.len() * 12);
    trun_p.extend_from_slice(&sample_count.to_be_bytes());
    let data_offset_rel = trun_p.len();
    trun_p.extend_from_slice(&0i32.to_be_bytes()); // patched once moof length is known

    for (sample, &dur) in samples.iter().zip(durations.iter()) {
        let size = u32::try_from(sample.data.len()).context("sample exceeds 4 GiB")?;
        let flags = if sample.is_idr {
            SAMPLE_FLAGS_SYNC
        } else {
            SAMPLE_FLAGS_NON_SYNC
        };
        trun_p.extend_from_slice(&dur.to_be_bytes());
        trun_p.extend_from_slice(&size.to_be_bytes());
        trun_p.extend_from_slice(&flags.to_be_bytes());
    }

    let mut trun = Vec::with_capacity(12 + trun_p.len());
    // flags: 0x000001 data-offset | 0x000100 duration | 0x000200 size | 0x000400 flags
    write_full_box(&mut trun, b"trun", 0, 0x000701, &trun_p);

    let mut traf_p = Vec::with_capacity(tfhd.len() + tfdt.len() + trun.len());
    traf_p.extend_from_slice(&tfhd);
    traf_p.extend_from_slice(&tfdt);
    let trun_in_traf = traf_p.len();
    traf_p.extend_from_slice(&trun);

    let mut traf = Vec::with_capacity(8 + traf_p.len());
    write_box(&mut traf, b"traf", &traf_p);

    let mut moof_p = Vec::with_capacity(mfhd.len() + traf.len());
    moof_p.extend_from_slice(&mfhd);
    let traf_in_moof = moof_p.len();
    moof_p.extend_from_slice(&traf);

    let mut moof = Vec::with_capacity(8 + moof_p.len());
    write_box(&mut moof, b"moof", &moof_p);

    // Patch data_offset = moof total length + mdat 8-byte header.
    let data_offset =
        i32::try_from(moof.len() + 8).context("moof box too large for signed trun data_offset")?;
    let patch_pos = 8 + traf_in_moof + 8 + trun_in_traf + 12 + data_offset_rel;
    moof[patch_pos..patch_pos + 4].copy_from_slice(&data_offset.to_be_bytes());

    Ok(moof)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_SPS: &[u8] = &[0x67, 0x42, 0xC0, 0x1E, 0xD9];
    const TEST_PPS: &[u8] = &[0x68, 0xCE, 0x3C, 0x80];

    fn make_idr(payload: &[u8]) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&[0, 0, 0, 1]);
        v.extend_from_slice(TEST_SPS);
        v.extend_from_slice(&[0, 0, 0, 1]);
        v.extend_from_slice(TEST_PPS);
        v.extend_from_slice(&[0, 0, 0, 1, 0x65]);
        v.extend_from_slice(payload);
        v
    }

    fn make_p(payload: &[u8]) -> Vec<u8> {
        let mut v = vec![0, 0, 0, 1, 0x41];
        v.extend_from_slice(payload);
        v
    }

    fn parse_top_level_boxes(bytes: &[u8]) -> Vec<(&[u8; 4], &[u8])> {
        let mut out = Vec::new();
        let mut pos = 0;
        while pos + 8 <= bytes.len() {
            let size =
                u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
                    as usize;
            assert!(size >= 8 && pos + size <= bytes.len());
            let fourcc: &[u8; 4] = bytes[pos + 4..pos + 8].try_into().unwrap();
            out.push((fourcc, &bytes[pos..pos + size]));
            pos += size;
        }
        assert_eq!(pos, bytes.len());
        out
    }

    fn find_box<'a>(container: &'a [u8], header: usize, target: &[u8; 4]) -> Option<&'a [u8]> {
        let mut pos = header;
        while pos + 8 <= container.len() {
            let size = u32::from_be_bytes([
                container[pos],
                container[pos + 1],
                container[pos + 2],
                container[pos + 3],
            ]) as usize;
            let fourcc = &container[pos + 4..pos + 8];
            if fourcc == target {
                return Some(&container[pos..pos + size]);
            }
            pos += size;
        }
        None
    }

    #[test]
    fn rejects_odd_dimensions_and_zero_frame_finish() {
        assert!(Fmp4Muxer::new(Vec::new(), MuxConfig::new(1921, 1080, 60)).is_err());
        assert!(Fmp4Muxer::new(Vec::new(), MuxConfig::new(1920, 1079, 60)).is_err());
        assert!(Fmp4Muxer::new(Vec::new(), MuxConfig::new(0, 1080, 60)).is_err());
        assert!(Fmp4Muxer::new(Vec::new(), MuxConfig::new(1920, 1080, 0)).is_err());
        assert!(Fmp4Muxer::new(Vec::new(), MuxConfig::new(65536, 1080, 30)).is_err());
        assert!(Fmp4Muxer::new(Vec::new(), MuxConfig::new(1920, 65536, 30)).is_err());

        let mut muxer = Fmp4Muxer::new(Vec::new(), MuxConfig::new(320, 240, 30)).unwrap();
        assert!(muxer.finish().is_err());
    }

    #[test]
    fn poisoned_muxer_rejects_subsequent_flush_and_finish() {
        struct FailAfter(usize, usize);
        impl Write for FailAfter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                if self.1 >= self.0 {
                    return Err(std::io::Error::other("disk full"));
                }
                self.1 += 1;
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut muxer = Fmp4Muxer::new(FailAfter(1, 0), MuxConfig::new(320, 240, 30)).unwrap();
        assert!(muxer.write_sample(&make_idr(&[0xAA]), 0).is_err());
        assert!(muxer.flush_partial().is_err());
        assert!(muxer.finish().is_err());
    }

    #[test]
    fn rejects_sample_before_previous_fragment_end() {
        let mut muxer = Fmp4Muxer::new(Vec::new(), MuxConfig::new(320, 240, 30)).unwrap();
        muxer.write_sample(&make_idr(&[0xAA]), 0).unwrap();
        muxer.write_sample(&make_p(&[0x11]), 3000).unwrap();
        muxer.flush_partial().unwrap();
        assert!(muxer.write_sample(&make_idr(&[0xCC]), 3000).is_err());
        muxer.write_sample(&make_idr(&[0xCC]), 6000).unwrap();
        muxer.finish().unwrap();
    }

    #[test]
    fn rejects_non_idr_before_moov() {
        let mut muxer = Fmp4Muxer::new(Vec::new(), MuxConfig::new(320, 240, 30)).unwrap();
        assert!(muxer.write_sample(&make_p(&[1, 2, 3]), 0).is_err());
    }

    #[test]
    fn writes_valid_multi_gop_fragment_layout_and_offsets() {
        let mut muxer = Fmp4Muxer::new(Vec::new(), MuxConfig::new(320, 240, 30)).unwrap();
        muxer.write_sample(&make_idr(&[0xAA, 0xBB]), 0).unwrap();
        muxer
            .write_sample(&make_p(&[0x11, 0x22, 0x33]), 3000)
            .unwrap();
        muxer.write_sample(&make_idr(&[0xCC]), 9000).unwrap();
        muxer.write_sample(&make_p(&[0x44, 0x55]), 12000).unwrap();
        let summary = muxer.finish().unwrap();

        assert_eq!(summary.frames_written, 4);
        assert_eq!(summary.fragments_written, 2);
        assert_eq!(summary.duration_ticks, 15000);

        let data = muxer.into_inner();
        assert_eq!(summary.bytes_written, data.len() as u64);

        let boxes = parse_top_level_boxes(&data);
        let tags: Vec<&[u8; 4]> = boxes.iter().map(|(t, _)| *t).collect();
        assert_eq!(
            tags,
            vec![b"ftyp", b"moov", b"moof", b"mdat", b"moof", b"mdat"]
        );

        // Fragment 1 checks: tfdt=0, 2 samples, durations=[3000, 6000], data_offset=moof.len()+8.
        let moof1 = boxes[2].1;
        let traf1 = find_box(moof1, 8, b"traf").unwrap();
        let tfdt1 = find_box(traf1, 8, b"tfdt").unwrap();
        let trun1 = find_box(traf1, 8, b"trun").unwrap();
        assert_eq!(u64::from_be_bytes(tfdt1[12..20].try_into().unwrap()), 0);
        assert_eq!(u32::from_be_bytes(trun1[12..16].try_into().unwrap()), 2);
        assert_eq!(
            i32::from_be_bytes(trun1[16..20].try_into().unwrap()) as usize,
            moof1.len() + 8
        );
        assert_eq!(u32::from_be_bytes(trun1[20..24].try_into().unwrap()), 3000);
        assert_eq!(
            u32::from_be_bytes(trun1[28..32].try_into().unwrap()),
            SAMPLE_FLAGS_SYNC
        );
        assert_eq!(u32::from_be_bytes(trun1[32..36].try_into().unwrap()), 6000);
        assert_eq!(
            u32::from_be_bytes(trun1[40..44].try_into().unwrap()),
            SAMPLE_FLAGS_NON_SYNC
        );

        // Fragment 2 checks: tfdt=9000, durations=[3000, 3000].
        let moof2 = boxes[4].1;
        let traf2 = find_box(moof2, 8, b"traf").unwrap();
        let tfdt2 = find_box(traf2, 8, b"tfdt").unwrap();
        let trun2 = find_box(traf2, 8, b"trun").unwrap();
        assert_eq!(u64::from_be_bytes(tfdt2[12..20].try_into().unwrap()), 9000);
        assert_eq!(u32::from_be_bytes(trun2[12..16].try_into().unwrap()), 2);
        assert_eq!(
            i32::from_be_bytes(trun2[16..20].try_into().unwrap()) as usize,
            moof2.len() + 8
        );
        assert_eq!(u32::from_be_bytes(trun2[20..24].try_into().unwrap()), 3000);
        assert_eq!(u32::from_be_bytes(trun2[32..36].try_into().unwrap()), 3000);
    }

    #[test]
    fn inline_parameter_sets_and_out_of_band_sps_pps_both_work() {
        let mut muxer = Fmp4Muxer::new(Vec::new(), MuxConfig::new(64, 64, 60)).unwrap();
        muxer
            .set_parameter_sets(TEST_SPS.to_vec(), TEST_PPS.to_vec())
            .unwrap();
        let idr_no_ps = [0, 0, 0, 1, 0x65, 0x88, 0x84];
        muxer.write_sample(&idr_no_ps, 0).unwrap();
        let summary = muxer.finish().unwrap();
        assert_eq!(summary.frames_written, 1);
        assert_eq!(summary.duration_ticks, (TIMESCALE / 60) as u64);
    }

    #[test]
    #[ignore = "requires ffmpeg and ffprobe installed on PATH"]
    fn ffprobe_decodes_real_h264_fmp4() {
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let h264_path = dir.path().join("sample.h264");
        let mp4_path = dir.path().join("sample.mp4");

        // Generate 30 frames (1s @ 30fps) of real H.264 Annex-B with GOP=15 (2 fragments).
        let encoded = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc=size=320x240:rate=30:duration=1",
                "-pix_fmt",
                "yuv420p",
                "-c:v",
                "libx264",
                "-profile:v",
                "high",
                "-bf",
                "0",
                "-g",
                "15",
                "-keyint_min",
                "15",
                "-sc_threshold",
                "0",
                "-f",
                "h264",
            ])
            .arg(&h264_path)
            .status()
            .expect("spawn ffmpeg");
        assert!(encoded.success(), "ffmpeg failed to generate H.264 fixture");

        let raw = std::fs::read(&h264_path).unwrap();
        let nals = crate::h264::split_annex_b(&raw);
        let mut sps = Vec::new();
        let mut pps = Vec::new();
        let mut access_units: Vec<Vec<u8>> = Vec::new();
        let mut current = Vec::new();

        for nal in nals {
            match crate::h264::nal_type(nal) {
                Some(crate::h264::NAL_SPS) => {
                    if !current.is_empty() {
                        access_units.push(std::mem::take(&mut current));
                    }
                    sps = nal.to_vec();
                    current.extend_from_slice(&[0, 0, 0, 1]);
                    current.extend_from_slice(nal);
                }
                Some(crate::h264::NAL_PPS) => {
                    pps = nal.to_vec();
                    current.extend_from_slice(&[0, 0, 0, 1]);
                    current.extend_from_slice(nal);
                }
                Some(crate::h264::NAL_IDR) | Some(crate::h264::NAL_SLICE) => {
                    if current.windows(4).any(|w| w == [0, 0, 0, 1])
                        && crate::h264::split_annex_b(&current).iter().any(|n| {
                            matches!(
                                crate::h264::nal_type(n),
                                Some(crate::h264::NAL_IDR) | Some(crate::h264::NAL_SLICE)
                            )
                        })
                    {
                        access_units.push(std::mem::take(&mut current));
                    }
                    current.extend_from_slice(&[0, 0, 0, 1]);
                    current.extend_from_slice(nal);
                }
                Some(crate::h264::NAL_AUD) => {
                    if !current.is_empty() {
                        access_units.push(std::mem::take(&mut current));
                    }
                }
                _ => {
                    current.extend_from_slice(&[0, 0, 0, 1]);
                    current.extend_from_slice(nal);
                }
            }
        }
        if !current.is_empty() {
            access_units.push(current);
        }
        // Keep only access units that contain a VCL slice.
        access_units.retain(|au| crate::h264::parse_access_unit(au).is_ok());
        assert_eq!(access_units.len(), 30, "expected 30 H.264 access units");

        let file = std::fs::File::create(&mp4_path).unwrap();
        let mut muxer = Fmp4Muxer::new(file, MuxConfig::new(320, 240, 30)).unwrap();
        muxer.set_parameter_sets(sps, pps).unwrap();
        for (i, au) in access_units.iter().enumerate() {
            // Exercise the native length-prefixed adapter with actual H.264
            // including parameter sets, emulation prevention and SEI.
            let mut native = Vec::new();
            for nal in crate::h264::split_annex_b(au) {
                native.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                native.extend_from_slice(nal);
            }
            let packet = crate::h264::packet_from_avcc(&native, 4, 0).unwrap();
            assert_eq!(packet.keyframe, i % 15 == 0);
            muxer.write_sample(&packet.data, (i as u64) * 3000).unwrap();
        }
        let summary = muxer.finish().unwrap();
        assert_eq!(summary.frames_written, 30);
        assert_eq!(summary.fragments_written, 2);

        let probe = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "stream=codec_name,width,height,nb_read_frames,duration",
                "-count_frames",
                "-of",
                "default=noprint_wrappers=1",
            ])
            .arg(&mp4_path)
            .output()
            .expect("spawn ffprobe");
        assert!(
            probe.status.success(),
            "ffprobe failed: {}",
            String::from_utf8_lossy(&probe.stderr)
        );
        let stdout = String::from_utf8_lossy(&probe.stdout);
        let stderr = String::from_utf8_lossy(&probe.stderr);
        assert!(
            stderr.is_empty(),
            "ffprobe emitted warnings/errors: {stderr}"
        );
        assert!(stdout.contains("codec_name=h264"), "stdout:\n{stdout}");
        assert!(stdout.contains("width=320"), "stdout:\n{stdout}");
        assert!(stdout.contains("height=240"), "stdout:\n{stdout}");
        assert!(stdout.contains("nb_read_frames=30"), "stdout:\n{stdout}");

        let decode = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(&mp4_path)
            .args(["-f", "null", "-"])
            .output()
            .expect("spawn ffmpeg decode");
        assert!(
            decode.status.success() && decode.stderr.is_empty(),
            "ffmpeg decode error: {}",
            String::from_utf8_lossy(&decode.stderr)
        );
    }
}

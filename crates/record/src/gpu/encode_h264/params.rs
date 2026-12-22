//! Pure H.264 parameter-set, level, bitrate, and Vulkan Video header helpers.

use std::ffi::c_char;

use anyhow::{bail, ensure};
use ash::vk;

const STD_VIDEO_H264_ENCODE_NAME: &[u8] = b"VK_STD_vulkan_video_codec_h264_encode\0";

/// Choose the lowest H.264 Level covering `coded_w × coded_h @ max_fps`, capped
/// against the encoder's reported `max_level_idc`.
pub(super) fn pick_level_idc(
    coded_w: u32,
    coded_h: u32,
    max_fps: u32,
    max_level_idc: vk::native::StdVideoH264LevelIdc,
) -> anyhow::Result<vk::native::StdVideoH264LevelIdc> {
    let mb_w = u64::from(coded_w.div_ceil(16));
    let mb_h = u64::from(coded_h.div_ceil(16));
    let mbs = mb_w.saturating_mul(mb_h);
    let mb_rate = mbs.saturating_mul(u64::from(max_fps));

    let needed = if mbs <= 8_192 && mb_rate <= 245_760 {
        vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_4_0
    } else if mbs <= 8_192 && mb_rate <= 522_240 {
        vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_4_2
    } else if mbs <= 36_864 && mb_rate <= 983_040 {
        vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_5_1
    } else if mbs <= 36_864 && mb_rate <= 2_073_600 {
        vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_5_2
    } else {
        vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_6_0
    };

    ensure!(
        needed <= max_level_idc,
        "H.264 encoder max level ({max_level_idc}) is below required level ({needed}) for {coded_w}x{coded_h}@{max_fps}fps"
    );
    Ok(needed)
}

/// Target average bitrate in bps (~0.18 bpp for sharp desktop text), clamped to
/// `[4, 40]` Mbps and never exceeding the encoder's `max_bitrate` when non-zero.
pub(super) fn target_bitrate_bps(
    visible_w: u32,
    visible_h: u32,
    max_fps: u32,
    max_bitrate: u64,
) -> u64 {
    let pixels_per_sec = u64::from(visible_w)
        .saturating_mul(u64::from(visible_h))
        .saturating_mul(u64::from(max_fps));
    let desired = (pixels_per_sec.saturating_mul(18) / 100).clamp(4_000_000, 40_000_000);
    if max_bitrate > 0 {
        desired.min(max_bitrate)
    } else {
        desired
    }
}

/// Validate that the driver's H.264 encode std header shares major version 1
/// and construct the `VkExtensionProperties` payload using platform `c_char`.
pub(super) fn std_header_version(spec_version: u32) -> anyhow::Result<vk::ExtensionProperties> {
    let major = spec_version >> 22;
    if major != 1 {
        bail!(
            "unsupported VK_STD_vulkan_video_codec_h264_encode major version {major} (raw {spec_version:#x})"
        );
    }
    let mut name = [0 as c_char; 256];
    for (i, &b) in STD_VIDEO_H264_ENCODE_NAME.iter().enumerate() {
        name[i] = b as c_char;
    }
    Ok(vk::ExtensionProperties {
        extension_name: name,
        spec_version,
    })
}

pub(super) fn build_sps_vui() -> vk::native::StdVideoH264SequenceParameterSetVui {
    let mut vui_flags: vk::native::StdVideoH264SpsVuiFlags = unsafe { std::mem::zeroed() };
    vui_flags.set_video_signal_type_present_flag(1);
    vui_flags.set_video_full_range_flag(0);
    vui_flags.set_color_description_present_flag(1);
    // Leave VUI timing_info unset so players honor exact 90 kHz VFR container timestamps.
    vui_flags.set_timing_info_present_flag(0);
    // Advertise zero-reorder low-latency decoding explicitly in SPS VUI.
    vui_flags.set_bitstream_restriction_flag(1);
    vk::native::StdVideoH264SequenceParameterSetVui {
        flags: vui_flags,
        aspect_ratio_idc:
            vk::native::StdVideoH264AspectRatioIdc_STD_VIDEO_H264_ASPECT_RATIO_IDC_UNSPECIFIED,
        sar_width: 0,
        sar_height: 0,
        video_format: 5,             // unspecified
        colour_primaries: 1,         // BT.709
        transfer_characteristics: 1, // BT.709
        matrix_coefficients: 1,      // BT.709
        num_units_in_tick: 0,
        time_scale: 0,
        max_num_reorder_frames: 0,
        max_dec_frame_buffering: 1,
        chroma_sample_loc_type_top_field: 0,
        chroma_sample_loc_type_bottom_field: 0,
        reserved1: 0,
        pHrdParameters: std::ptr::null(),
    }
}

pub(super) fn build_sps(
    visible: (u32, u32),
    coded: (u32, u32),
    level_idc: vk::native::StdVideoH264LevelIdc,
    vui: &vk::native::StdVideoH264SequenceParameterSetVui,
) -> vk::native::StdVideoH264SequenceParameterSet {
    let crop_right = (coded.0.saturating_sub(visible.0)) / 2;
    let crop_bottom = (coded.1.saturating_sub(visible.1)) / 2;
    let mut sps_flags: vk::native::StdVideoH264SpsFlags = unsafe { std::mem::zeroed() };
    sps_flags.set_frame_mbs_only_flag(1);
    sps_flags.set_direct_8x8_inference_flag(1);
    sps_flags.set_vui_parameters_present_flag(1);
    if crop_right > 0 || crop_bottom > 0 {
        sps_flags.set_frame_cropping_flag(1);
    }
    vk::native::StdVideoH264SequenceParameterSet {
        flags: sps_flags,
        profile_idc: vk::native::StdVideoH264ProfileIdc_STD_VIDEO_H264_PROFILE_IDC_MAIN,
        level_idc,
        chroma_format_idc:
            vk::native::StdVideoH264ChromaFormatIdc_STD_VIDEO_H264_CHROMA_FORMAT_IDC_420,
        seq_parameter_set_id: 0,
        bit_depth_luma_minus8: 0,
        bit_depth_chroma_minus8: 0,
        log2_max_frame_num_minus4: 4,
        pic_order_cnt_type: vk::native::StdVideoH264PocType_STD_VIDEO_H264_POC_TYPE_0,
        offset_for_non_ref_pic: 0,
        offset_for_top_to_bottom_field: 0,
        log2_max_pic_order_cnt_lsb_minus4: 4,
        num_ref_frames_in_pic_order_cnt_cycle: 0,
        max_num_ref_frames: 1,
        reserved1: 0,
        pic_width_in_mbs_minus1: coded.0 / 16 - 1,
        pic_height_in_map_units_minus1: coded.1 / 16 - 1,
        frame_crop_left_offset: 0,
        frame_crop_right_offset: crop_right,
        frame_crop_top_offset: 0,
        frame_crop_bottom_offset: crop_bottom,
        reserved2: 0,
        pOffsetForRefFrame: std::ptr::null(),
        pScalingLists: std::ptr::null(),
        pSequenceParameterSetVui: vui,
    }
}

pub(super) fn build_pps() -> vk::native::StdVideoH264PictureParameterSet {
    let mut pps_flags: vk::native::StdVideoH264PpsFlags = unsafe { std::mem::zeroed() };
    pps_flags.set_deblocking_filter_control_present_flag(1);
    pps_flags.set_entropy_coding_mode_flag(1); // CABAC
    vk::native::StdVideoH264PictureParameterSet {
        flags: pps_flags,
        seq_parameter_set_id: 0,
        pic_parameter_set_id: 0,
        num_ref_idx_l0_default_active_minus1: 0,
        num_ref_idx_l1_default_active_minus1: 0,
        weighted_bipred_idc: 0,
        pic_init_qp_minus26: 0,
        pic_init_qs_minus26: 0,
        chroma_qp_index_offset: 0,
        second_chroma_qp_index_offset: 0,
        pScalingLists: std::ptr::null(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform::capture::Transform;

    #[test]
    fn pick_level_idc_covers_tiers_and_enforces_cap() {
        let max6 = vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_6_0;
        assert_eq!(
            pick_level_idc(1920, 1088, 30, max6).unwrap(),
            vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_4_0
        );
        assert_eq!(
            pick_level_idc(1920, 1088, 60, max6).unwrap(),
            vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_4_2
        );
        assert_eq!(
            pick_level_idc(3840, 2160, 30, max6).unwrap(),
            vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_5_1
        );
        assert_eq!(
            pick_level_idc(3840, 2160, 60, max6).unwrap(),
            vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_5_2
        );
        assert_eq!(
            pick_level_idc(7680, 4320, 30, max6).unwrap(),
            vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_6_0
        );
        assert!(
            pick_level_idc(
                3840,
                2160,
                60,
                vk::native::StdVideoH264LevelIdc_STD_VIDEO_H264_LEVEL_IDC_4_2
            )
            .is_err()
        );
    }

    #[test]
    fn target_bitrate_clamps_to_encoder_max() {
        assert_eq!(target_bitrate_bps(640, 480, 30, 0), 4_000_000);
        assert_eq!(target_bitrate_bps(3840, 2160, 60, 0), 40_000_000);
        assert_eq!(target_bitrate_bps(3840, 2160, 60, 12_000_000), 12_000_000);
    }

    #[test]
    fn std_header_version_checks_major_version_one() {
        assert!(std_header_version(1 << 22).is_ok());
        assert!(std_header_version(2 << 22).is_err());
        assert!(std_header_version(0).is_err());
    }

    #[test]
    fn sps_vui_enables_bitstream_restriction() {
        let vui = build_sps_vui();
        assert_eq!(vui.flags.bitstream_restriction_flag(), 1);
        assert_eq!(vui.max_num_reorder_frames, 0);
        assert_eq!(vui.max_dec_frame_buffering, 1);
    }

    /// CPU mirror of `rgb_to_nv12.comp::sample_coord` verified against `pixels::rotate_rgba`
    /// on a non-square source buffer with a non-zero crop origin.
    fn sample_coord_mirror(
        src_size: (u32, u32),
        crop_origin: (u32, u32),
        visible_size: (u32, u32),
        p: (u32, u32),
        transform: Transform,
    ) -> (usize, usize) {
        let ox = p.0.min(visible_size.0 - 1) as i32 + crop_origin.0 as i32;
        let oy = p.1.min(visible_size.1 - 1) as i32 + crop_origin.1 as i32;
        let sw = src_size.0 as i32 - 1;
        let sh = src_size.1 as i32 - 1;
        let (x, y) = match transform {
            Transform::Normal => (ox, oy),
            Transform::Rot90 => (oy, sh - ox),
            Transform::Rot180 => (sw - ox, sh - oy),
            Transform::Rot270 => (sw - oy, ox),
            Transform::Flipped => (sw - ox, oy),
            Transform::Flipped90 => (oy, ox),
            Transform::Flipped180 => (ox, sh - oy),
            Transform::Flipped270 => (sw - oy, sh - ox),
        };
        (x.clamp(0, sw) as usize, y.clamp(0, sh) as usize)
    }

    #[test]
    fn shader_sample_coord_matches_rotate_rgba_for_all_transforms() {
        let (src_w, src_h) = (5u32, 3u32);
        let mut src = Vec::new();
        for y in 0..src_h {
            for x in 0..src_w {
                src.extend_from_slice(&[x as u8 * 10 + y as u8, 0, 0, 255]);
            }
        }
        for t in [
            Transform::Normal,
            Transform::Rot90,
            Transform::Rot180,
            Transform::Rot270,
            Transform::Flipped,
            Transform::Flipped90,
            Transform::Flipped180,
            Transform::Flipped270,
        ] {
            let (out_w, out_h) = pixels::rotated_size(src_w, src_h, t);
            let expected = pixels::rotate_rgba(src.clone(), src_w, src_h, t);
            let crop_origin = (1u32, 1u32);
            let visible = (out_w - 1, out_h - 1);
            for py in 0..visible.1 {
                for px in 0..visible.0 {
                    let (sx, sy) =
                        sample_coord_mirror((src_w, src_h), crop_origin, visible, (px, py), t);
                    let got_px = src[(sy * src_w as usize + sx) * 4];
                    let ox = (px + crop_origin.0) as usize;
                    let oy = (py + crop_origin.1) as usize;
                    let exp_px = expected[(oy * out_w as usize + ox) * 4];
                    assert_eq!(got_px, exp_px, "mismatch for {t:?} at ({px}, {py})");
                }
            }
        }
    }
}

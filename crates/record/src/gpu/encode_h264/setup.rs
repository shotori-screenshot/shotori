//! Vulkan Video H.264 capability validation, resource creation, and rate-control setup.

use std::sync::Arc;

use anyhow::{Context, ensure};
use ash::vk;

use super::params::{
    build_pps, build_sps, build_sps_vui, pick_level_idc, std_header_version, target_bitrate_bps,
};
use super::{BITSTREAM_BUFFER_BYTES, CqpMode, H264Encoder, NV12_FORMAT, OwnedImage};
use crate::gpu::context::VulkanContext;
use crate::h264::{NAL_PPS, NAL_SPS, nal_type, split_annex_b};

pub(super) fn create_encoder(
    ctx: Arc<VulkanContext>,
    visible: (u32, u32),
    max_fps: u32,
) -> anyhow::Result<H264Encoder> {
    let coded = coded_extent(visible)?;
    let mut h264_profile = vk::VideoEncodeH264ProfileInfoKHR::default()
        .std_profile_idc(vk::native::StdVideoH264ProfileIdc_STD_VIDEO_H264_PROFILE_IDC_MAIN);
    let mut usage_info = vk::VideoEncodeUsageInfoKHR::default()
        .video_usage_hints(vk::VideoEncodeUsageFlagsKHR::RECORDING)
        .video_content_hints(vk::VideoEncodeContentFlagsKHR::DESKTOP)
        .tuning_mode(vk::VideoEncodeTuningModeKHR::LOW_LATENCY);
    let mut profile = vk::VideoProfileInfoKHR::default()
        .video_codec_operation(vk::VideoCodecOperationFlagsKHR::ENCODE_H264)
        .chroma_subsampling(vk::VideoChromaSubsamplingFlagsKHR::TYPE_420)
        .luma_bit_depth(vk::VideoComponentBitDepthFlagsKHR::TYPE_8)
        .chroma_bit_depth(vk::VideoComponentBitDepthFlagsKHR::TYPE_8)
        .push_next(&mut h264_profile)
        .push_next(&mut usage_info);

    let Setup {
        mut enc,
        header,
        level_idc,
    } = configure(ctx, visible, coded, max_fps.max(1), &profile)?;
    create_images(&mut enc, &profile)?;
    create_session(&mut enc, &profile, &header)?;
    bind_session_memory(&mut enc)?;
    create_parameters(&mut enc, level_idc)?;
    read_parameter_sets(&mut enc)?;
    create_bitstream_buffer(&mut enc, &profile)?;
    // The query pool is the final consumer of the profile chain. Link it
    // directly so the feedback and session always describe the same codec.
    create_submission_resources(&mut enc, &mut profile)?;
    init_session(&mut enc)?;
    Ok(enc)
}

fn coded_extent(visible: (u32, u32)) -> anyhow::Result<(u32, u32)> {
    ensure!(
        visible.0 >= 2
            && visible.1 >= 2
            && visible.0.is_multiple_of(2)
            && visible.1.is_multiple_of(2),
        "visible encode dimensions must be even and >= 2 (got {}x{})",
        visible.0,
        visible.1
    );
    let align = |value: u32| {
        value
            .checked_next_multiple_of(16)
            .context("H.264 coded extent overflow")
    };
    Ok((align(visible.0)?, align(visible.1)?))
}

fn aligned_buffer_size(alignment: u64) -> anyhow::Result<usize> {
    let alignment =
        usize::try_from(alignment.max(1)).context("bitstream alignment out of range")?;
    BITSTREAM_BUFFER_BYTES
        .checked_next_multiple_of(alignment)
        .filter(|&size| size <= isize::MAX as usize)
        .context("bitstream buffer too large to map")
}

fn default_quantizer(min: i32, max: i32) -> anyhow::Result<i32> {
    ensure!(min <= max, "invalid H.264 quantizer range {min}..={max}");
    Ok(22.clamp(min, max))
}

struct Setup {
    enc: H264Encoder,
    header: vk::ExtensionProperties,
    level_idc: vk::native::StdVideoH264LevelIdc,
}

fn configure(
    ctx: Arc<VulkanContext>,
    visible: (u32, u32),
    coded: (u32, u32),
    max_fps: u32,
    profile: &vk::VideoProfileInfoKHR<'_>,
) -> anyhow::Result<Setup> {
    let idr_period = max_fps.saturating_mul(2);
    let mut h264_caps = vk::VideoEncodeH264CapabilitiesKHR::default();
    let mut enc_caps = vk::VideoEncodeCapabilitiesKHR::default();
    let mut caps = vk::VideoCapabilitiesKHR::default()
        .push_next(&mut enc_caps)
        .push_next(&mut h264_caps);
    unsafe {
        (ctx.video_queue_inst
            .fp()
            .get_physical_device_video_capabilities_khr)(
            ctx.physical_device, profile, &mut caps
        )
    }
    .result()
    .context("querying Vulkan Video H.264 encode capabilities")?;

    let max_dpb_slots = caps.max_dpb_slots;
    let min_coded_extent = caps.min_coded_extent;
    let max_coded_extent = caps.max_coded_extent;
    let min_bitstream_align = caps.min_bitstream_buffer_size_alignment;
    let std_spec_version = caps.std_header_version.spec_version;
    let separate_refs = caps
        .flags
        .contains(vk::VideoCapabilityFlagsKHR::SEPARATE_REFERENCE_IMAGES);

    ensure!(
        max_dpb_slots >= 2,
        "H.264 encoder requires at least 2 DPB slots (device reports {max_dpb_slots})"
    );
    ensure!(
        coded.0 >= min_coded_extent.width
            && coded.1 >= min_coded_extent.height
            && coded.0 <= max_coded_extent.width
            && coded.1 <= max_coded_extent.height,
        "coded size {}x{} is outside encoder limits {}x{}..={}x{}",
        coded.0,
        coded.1,
        min_coded_extent.width,
        min_coded_extent.height,
        max_coded_extent.width,
        max_coded_extent.height
    );

    let bitstream_bytes = aligned_buffer_size(min_bitstream_align)?;

    let std_header_ver = std_header_version(std_spec_version)?;
    let level_idc = pick_level_idc(coded.0, coded.1, max_fps, h264_caps.max_level_idc)?;
    let target_bitrate = target_bitrate_bps(visible.0, visible.1, max_fps, enc_caps.max_bitrate);
    let peak_bitrate = target_bitrate.saturating_mul(3) / 2;
    let max_bitrate = if enc_caps.max_bitrate > 0 {
        peak_bitrate.min(enc_caps.max_bitrate)
    } else {
        peak_bitrate
    };

    let use_vbr = enc_caps
        .rate_control_modes
        .contains(vk::VideoEncodeRateControlModeFlagsKHR::VBR);
    let supports_disabled_rc = enc_caps
        .rate_control_modes
        .contains(vk::VideoEncodeRateControlModeFlagsKHR::DISABLED);
    let requires_gop_remaining_frames = h264_caps.requires_gop_remaining_frames == vk::TRUE;
    let default_qp = default_quantizer(h264_caps.min_qp, h264_caps.max_qp)?;
    let query_status_support = ctx.encode_query_status_support;

    // Initialize an empty encoder shell first so `Drop` reclaims every handle
    // allocated before any subsequent error.
    let enc = H264Encoder {
        ctx,
        visible,
        coded,
        max_fps,
        idr_period,
        input: OwnedImage::empty(),
        dpb_images: Vec::new(),
        separate_refs,
        session: vk::VideoSessionKHR::null(),
        session_mem: Vec::new(),
        session_params: vk::VideoSessionParametersKHR::null(),
        bitstream_buf: vk::Buffer::null(),
        bitstream_mem: vk::DeviceMemory::null(),
        bitstream_ptr: std::ptr::null_mut(),
        bitstream_bytes,
        query_pool: vk::QueryPool::null(),
        query_status_support,
        cmd_buf: vk::CommandBuffer::null(),
        fence: vk::Fence::null(),
        use_vbr,
        cqp_mode: if supports_disabled_rc {
            CqpMode::Disabled
        } else {
            CqpMode::Default
        },
        requires_gop_remaining_frames,
        target_bitrate,
        max_bitrate,
        default_qp,
        sps: Vec::new(),
        pps: Vec::new(),
        frame_idx: 0,
        gop_pos: 0,
        frame_num: 0,
        idr_pic_id: 0,
        cur_slot: 0,
        prev_slot: None,
        slot_activated: [false; 2],
        last_ref_frame_num: 0,
        last_ref_poc: 0,
        last_ref_is_idr: true,
    };

    Ok(Setup {
        enc,
        header: std_header_ver,
        level_idc,
    })
}

fn create_images(
    enc: &mut H264Encoder,
    profile: &vk::VideoProfileInfoKHR<'_>,
) -> anyhow::Result<()> {
    let coded = enc.coded;
    let queue_families = if enc.ctx.compute_family == enc.ctx.encode_family {
        vec![enc.ctx.encode_family]
    } else {
        vec![enc.ctx.compute_family, enc.ctx.encode_family]
    };

    enc.input = create_video_image(
        &enc.ctx,
        profile,
        coded.0,
        coded.1,
        1,
        vk::ImageUsageFlags::VIDEO_ENCODE_SRC_KHR | vk::ImageUsageFlags::TRANSFER_DST,
        &queue_families,
    )
    .context("creating NV12 video encode input image")?;

    let (count, layers) = if enc.separate_refs { (2, 1) } else { (1, 2) };
    for _ in 0..count {
        enc.dpb_images.push(
            create_video_image(
                &enc.ctx,
                profile,
                coded.0,
                coded.1,
                layers,
                vk::ImageUsageFlags::VIDEO_ENCODE_DPB_KHR,
                &[enc.ctx.encode_family],
            )
            .context("creating H.264 reference image")?,
        );
    }
    Ok(())
}

fn create_session(
    enc: &mut H264Encoder,
    profile: &vk::VideoProfileInfoKHR<'_>,
    header: &vk::ExtensionProperties,
) -> anyhow::Result<()> {
    let coded = enc.coded;
    let session_info = vk::VideoSessionCreateInfoKHR::default()
        .queue_family_index(enc.ctx.encode_family)
        .video_profile(profile)
        .picture_format(NV12_FORMAT)
        .reference_picture_format(NV12_FORMAT)
        .max_coded_extent(vk::Extent2D {
            width: coded.0,
            height: coded.1,
        })
        .max_dpb_slots(2)
        .max_active_reference_pictures(1)
        .std_header_version(header);

    let mut session = vk::VideoSessionKHR::null();
    unsafe {
        (enc.ctx.video_queue.fp().create_video_session_khr)(
            enc.ctx.device.handle(),
            &session_info,
            std::ptr::null(),
            &mut session,
        )
    }
    .result()
    .context("creating VkVideoSessionKHR")?;

    enc.session = session;
    Ok(())
}

fn bind_session_memory(enc: &mut H264Encoder) -> anyhow::Result<()> {
    let mut req_count = 0u32;
    unsafe {
        (enc.ctx
            .video_queue
            .fp()
            .get_video_session_memory_requirements_khr)(
            enc.ctx.device.handle(),
            enc.session,
            &mut req_count,
            std::ptr::null_mut(),
        )
    }
    .result()
    .context("querying video session memory count")?;

    let mut mem_reqs = vec![vk::VideoSessionMemoryRequirementsKHR::default(); req_count as usize];
    unsafe {
        (enc.ctx
            .video_queue
            .fp()
            .get_video_session_memory_requirements_khr)(
            enc.ctx.device.handle(),
            enc.session,
            &mut req_count,
            mem_reqs.as_mut_ptr(),
        )
    }
    .result()
    .context("querying video session memory requirements")?;

    mem_reqs.truncate(req_count as usize);
    let mut bind_infos = Vec::with_capacity(mem_reqs.len());
    for req in &mem_reqs {
        let mem_type = enc
            .ctx
            .find_memory_type(
                req.memory_requirements.memory_type_bits,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )
            .or_else(|| {
                enc.ctx.find_memory_type(
                    req.memory_requirements.memory_type_bits,
                    vk::MemoryPropertyFlags::empty(),
                )
            })
            .context("no compatible memory type for video session")?;
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(req.memory_requirements.size)
            .memory_type_index(mem_type);
        let mem = unsafe { enc.ctx.device.allocate_memory(&alloc, None) }
            .context("allocating video session memory")?;
        enc.session_mem.push(mem);
        bind_infos.push(
            vk::BindVideoSessionMemoryInfoKHR::default()
                .memory_bind_index(req.memory_bind_index)
                .memory(mem)
                .memory_offset(0)
                .memory_size(req.memory_requirements.size),
        );
    }
    unsafe {
        (enc.ctx.video_queue.fp().bind_video_session_memory_khr)(
            enc.ctx.device.handle(),
            enc.session,
            bind_infos.len() as u32,
            bind_infos.as_ptr(),
        )
    }
    .result()
    .context("binding video session memory")?;

    Ok(())
}

fn create_parameters(
    enc: &mut H264Encoder,
    level_idc: vk::native::StdVideoH264LevelIdc,
) -> anyhow::Result<()> {
    let vui = build_sps_vui();
    let sps_std = build_sps(enc.visible, enc.coded, level_idc, &vui);
    let pps_std = build_pps();
    let add_info = vk::VideoEncodeH264SessionParametersAddInfoKHR::default()
        .std_sp_ss(std::slice::from_ref(&sps_std))
        .std_pp_ss(std::slice::from_ref(&pps_std));
    let mut h264_params_info = vk::VideoEncodeH264SessionParametersCreateInfoKHR::default()
        .max_std_sps_count(1)
        .max_std_pps_count(1)
        .parameters_add_info(&add_info);
    let params_info = vk::VideoSessionParametersCreateInfoKHR::default()
        .video_session(enc.session)
        .push_next(&mut h264_params_info);
    let mut parameters = vk::VideoSessionParametersKHR::null();
    unsafe {
        (enc.ctx.video_queue.fp().create_video_session_parameters_khr)(
            enc.ctx.device.handle(),
            &params_info,
            std::ptr::null(),
            &mut parameters,
        )
    }
    .result()
    .context("creating H.264 video session parameters")?;

    enc.session_params = parameters;
    Ok(())
}

fn read_parameter_sets(enc: &mut H264Encoder) -> anyhow::Result<()> {
    // Extract driver-encoded SPS and PPS bytes for MP4 `avcC`.
    let mut h264_get = vk::VideoEncodeH264SessionParametersGetInfoKHR::default()
        .write_std_sps(true)
        .write_std_pps(true)
        .std_sps_id(0)
        .std_pps_id(0);
    let get_info = vk::VideoEncodeSessionParametersGetInfoKHR::default()
        .video_session_parameters(enc.session_params)
        .push_next(&mut h264_get);
    let mut feedback = vk::VideoEncodeH264SessionParametersFeedbackInfoKHR::default();
    let mut enc_feedback =
        vk::VideoEncodeSessionParametersFeedbackInfoKHR::default().push_next(&mut feedback);
    let mut ps_len = 0usize;
    unsafe {
        (enc.ctx
            .video_encode
            .fp()
            .get_encoded_video_session_parameters_khr)(
            enc.ctx.device.handle(),
            &get_info,
            &mut enc_feedback,
            &mut ps_len,
            std::ptr::null_mut(),
        )
    }
    .result()
    .context("querying encoded H.264 SPS/PPS length")?;
    let mut ps_bytes = vec![0u8; ps_len];
    unsafe {
        (enc.ctx
            .video_encode
            .fp()
            .get_encoded_video_session_parameters_khr)(
            enc.ctx.device.handle(),
            &get_info,
            &mut enc_feedback,
            &mut ps_len,
            ps_bytes.as_mut_ptr().cast(),
        )
    }
    .result()
    .context("reading encoded H.264 SPS/PPS bytes")?;
    ps_bytes.truncate(ps_len);

    for nal in split_annex_b(&ps_bytes) {
        match nal_type(nal) {
            Some(NAL_SPS) => enc.sps = nal.to_vec(),
            Some(NAL_PPS) => enc.pps = nal.to_vec(),
            _ => {}
        }
    }
    ensure!(
        !enc.sps.is_empty() && !enc.pps.is_empty(),
        "driver did not return valid H.264 SPS/PPS parameter sets"
    );

    Ok(())
}

fn create_bitstream_buffer(
    enc: &mut H264Encoder,
    profile: &vk::VideoProfileInfoKHR<'_>,
) -> anyhow::Result<()> {
    let bitstream_bytes = enc.bitstream_bytes as u64;
    let mut prof_list =
        vk::VideoProfileListInfoKHR::default().profiles(std::slice::from_ref(profile));
    let buf_info = vk::BufferCreateInfo::default()
        .size(bitstream_bytes)
        .usage(vk::BufferUsageFlags::VIDEO_ENCODE_DST_KHR)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .push_next(&mut prof_list);
    enc.bitstream_buf = unsafe { enc.ctx.device.create_buffer(&buf_info, None) }
        .context("creating H.264 bitstream buffer")?;
    let buf_req = unsafe {
        enc.ctx
            .device
            .get_buffer_memory_requirements(enc.bitstream_buf)
    };
    let mem_type = enc
        .ctx
        .find_memory_type(
            buf_req.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        )
        .context("no host-visible coherent memory for bitstream buffer")?;
    let alloc = vk::MemoryAllocateInfo::default()
        .allocation_size(buf_req.size)
        .memory_type_index(mem_type);
    enc.bitstream_mem = unsafe { enc.ctx.device.allocate_memory(&alloc, None) }
        .context("allocating bitstream buffer memory")?;
    unsafe {
        enc.ctx
            .device
            .bind_buffer_memory(enc.bitstream_buf, enc.bitstream_mem, 0)
    }?;
    enc.bitstream_ptr = unsafe {
        enc.ctx.device.map_memory(
            enc.bitstream_mem,
            0,
            bitstream_bytes,
            vk::MemoryMapFlags::empty(),
        )
    }
    .context("mapping bitstream buffer")?
    .cast::<u8>();

    Ok(())
}

fn create_submission_resources(
    enc: &mut H264Encoder,
    profile: &mut vk::VideoProfileInfoKHR<'_>,
) -> anyhow::Result<()> {
    let mut feedback_create = vk::QueryPoolVideoEncodeFeedbackCreateInfoKHR::default()
        .encode_feedback_flags(
            vk::VideoEncodeFeedbackFlagsKHR::BITSTREAM_BUFFER_OFFSET
                | vk::VideoEncodeFeedbackFlagsKHR::BITSTREAM_BYTES_WRITTEN,
        );
    let qp_info = vk::QueryPoolCreateInfo::default()
        .query_type(vk::QueryType::VIDEO_ENCODE_FEEDBACK_KHR)
        .query_count(1)
        .push_next(profile)
        .push_next(&mut feedback_create);
    enc.query_pool = unsafe { enc.ctx.device.create_query_pool(&qp_info, None) }
        .context("creating video encode feedback query pool")?;

    let cmd_alloc = vk::CommandBufferAllocateInfo::default()
        .command_pool(enc.ctx.encode_pool)
        .level(vk::CommandBufferLevel::PRIMARY)
        .command_buffer_count(1);
    enc.cmd_buf = unsafe { enc.ctx.device.allocate_command_buffers(&cmd_alloc) }
        .context("allocating encode command buffer")?
        .pop()
        .context("driver returned no encode command buffer")?;
    enc.fence = unsafe {
        enc.ctx
            .device
            .create_fence(&vk::FenceCreateInfo::default(), None)
    }
    .context("creating encode fence")?;

    Ok(())
}

fn init_session(enc: &mut H264Encoder) -> anyhow::Result<()> {
    let dev = &enc.ctx.device;
    let begin =
        vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);

    // Pass 1: Transition DPB image(s) with synchronization2 and issue RESET.
    unsafe { dev.reset_command_buffer(enc.cmd_buf, vk::CommandBufferResetFlags::empty()) }?;
    unsafe { dev.begin_command_buffer(enc.cmd_buf, &begin) }?;

    let barriers: Vec<vk::ImageMemoryBarrier2<'_>> = enc
        .dpb_images
        .iter()
        .map(|d| {
            vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::VIDEO_ENCODE_KHR)
                .dst_access_mask(
                    vk::AccessFlags2::VIDEO_ENCODE_READ_KHR
                        | vk::AccessFlags2::VIDEO_ENCODE_WRITE_KHR,
                )
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::VIDEO_ENCODE_DPB_KHR)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(d.image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: if enc.separate_refs { 1 } else { 2 },
                })
        })
        .collect();
    let dep = vk::DependencyInfo::default().image_memory_barriers(&barriers);
    unsafe {
        dev.cmd_pipeline_barrier2(enc.cmd_buf, &dep);
        // RADV reads the H.264 parameters during RESET, before the first frame.
        let begin_coding = vk::VideoBeginCodingInfoKHR::default()
            .video_session(enc.session)
            .video_session_parameters(enc.session_params);
        (enc.ctx.video_queue.fp().cmd_begin_video_coding_khr)(enc.cmd_buf, &begin_coding);
        let reset_ctrl =
            vk::VideoCodingControlInfoKHR::default().flags(vk::VideoCodingControlFlagsKHR::RESET);
        (enc.ctx.video_queue.fp().cmd_control_video_coding_khr)(enc.cmd_buf, &reset_ctrl);
        let end_coding = vk::VideoEndCodingInfoKHR::default();
        (enc.ctx.video_queue.fp().cmd_end_video_coding_khr)(enc.cmd_buf, &end_coding);
        dev.end_command_buffer(enc.cmd_buf)
            .context("ending video reset command buffer")?;
    }

    submit_and_wait(enc, "video reset")?;

    if enc.use_vbr {
        if try_configure_vbr(enc)? {
            return Ok(());
        }
        eprintln!(
            "[shotori] Vulkan VBR rate control rejected (ERROR_INVALID_VIDEO_STD_PARAMETERS_KHR); falling back to CQP ({:?}, qp={})",
            enc.cqp_mode, enc.default_qp
        );
        enc.use_vbr = false;
    }

    // Explicitly switch to DISABLED rate control mode when supported so drivers
    // honor per-slice `constant_qp` without violating VUID-08269.
    if enc.cqp_mode == CqpMode::Disabled {
        configure_disabled_rate_control(enc)?;
    }
    Ok(())
}

fn try_configure_vbr(enc: &H264Encoder) -> anyhow::Result<bool> {
    let dev = &enc.ctx.device;
    let begin =
        vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
    unsafe { dev.reset_command_buffer(enc.cmd_buf, vk::CommandBufferResetFlags::empty()) }?;
    unsafe { dev.begin_command_buffer(enc.cmd_buf, &begin) }?;

    let (mut h264_rc, mut rc_layer) = enc.rate_control_structs();
    let h264_layer_rc = vk::VideoEncodeH264RateControlLayerInfoKHR::default();
    rc_layer.p_next = std::ptr::from_ref(&h264_layer_rc).cast();
    let mut rc_info = vk::VideoEncodeRateControlInfoKHR::default()
        .rate_control_mode(vk::VideoEncodeRateControlModeFlagsKHR::VBR)
        .layers(std::slice::from_ref(&rc_layer))
        .virtual_buffer_size_in_ms(1000)
        .initial_virtual_buffer_size_in_ms(500);
    let mut quality = vk::VideoEncodeQualityLevelInfoKHR::default().quality_level(0);
    let ctrl_info = vk::VideoCodingControlInfoKHR::default()
        .flags(
            vk::VideoCodingControlFlagsKHR::ENCODE_RATE_CONTROL
                | vk::VideoCodingControlFlagsKHR::ENCODE_QUALITY_LEVEL,
        )
        .push_next(&mut quality)
        .push_next(&mut h264_rc)
        .push_next(&mut rc_info);
    let begin_coding = vk::VideoBeginCodingInfoKHR::default()
        .video_session(enc.session)
        .video_session_parameters(enc.session_params);
    let end_result = unsafe {
        (enc.ctx.video_queue.fp().cmd_begin_video_coding_khr)(enc.cmd_buf, &begin_coding);
        (enc.ctx.video_queue.fp().cmd_control_video_coding_khr)(enc.cmd_buf, &ctrl_info);
        let end_coding = vk::VideoEndCodingInfoKHR::default();
        (enc.ctx.video_queue.fp().cmd_end_video_coding_khr)(enc.cmd_buf, &end_coding);
        dev.end_command_buffer(enc.cmd_buf)
    };
    if let Err(vk::Result::ERROR_INVALID_VIDEO_STD_PARAMETERS_KHR) = end_result {
        unsafe {
            dev.reset_command_buffer(enc.cmd_buf, vk::CommandBufferResetFlags::empty())
                .context("resetting command buffer after VBR fallback")?;
        }
        return Ok(false);
    }
    end_result.context("ending video rate-control command buffer")?;
    submit_and_wait(enc, "video VBR rate control")?;
    Ok(true)
}

fn configure_disabled_rate_control(enc: &H264Encoder) -> anyhow::Result<()> {
    let dev = &enc.ctx.device;
    let begin =
        vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
    unsafe { dev.reset_command_buffer(enc.cmd_buf, vk::CommandBufferResetFlags::empty()) }?;
    unsafe { dev.begin_command_buffer(enc.cmd_buf, &begin) }?;

    let mut rc_info = vk::VideoEncodeRateControlInfoKHR::default()
        .rate_control_mode(vk::VideoEncodeRateControlModeFlagsKHR::DISABLED);
    let ctrl_info = vk::VideoCodingControlInfoKHR::default()
        .flags(vk::VideoCodingControlFlagsKHR::ENCODE_RATE_CONTROL)
        .push_next(&mut rc_info);
    let begin_coding = vk::VideoBeginCodingInfoKHR::default()
        .video_session(enc.session)
        .video_session_parameters(enc.session_params);
    unsafe {
        (enc.ctx.video_queue.fp().cmd_begin_video_coding_khr)(enc.cmd_buf, &begin_coding);
        (enc.ctx.video_queue.fp().cmd_control_video_coding_khr)(enc.cmd_buf, &ctrl_info);
        let end_coding = vk::VideoEndCodingInfoKHR::default();
        (enc.ctx.video_queue.fp().cmd_end_video_coding_khr)(enc.cmd_buf, &end_coding);
        dev.end_command_buffer(enc.cmd_buf)
            .context("ending CQP DISABLED rate-control command buffer")?;
    }
    submit_and_wait(enc, "video CQP DISABLED rate control")
}

fn submit_and_wait(enc: &H264Encoder, label: &str) -> anyhow::Result<()> {
    let dev = &enc.ctx.device;
    let submit = vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&enc.cmd_buf));
    unsafe {
        dev.reset_fences(&[enc.fence])
            .with_context(|| format!("resetting fence for {label}"))?;
        dev.queue_submit(enc.ctx.encode_queue, &[submit], enc.fence)
            .with_context(|| format!("submitting {label}"))?;
        dev.wait_for_fences(&[enc.fence], true, 5_000_000_000)
            .with_context(|| format!("waiting for {label} fence"))?;
    }
    Ok(())
}

fn create_video_image(
    ctx: &VulkanContext,
    profile: &vk::VideoProfileInfoKHR<'_>,
    width: u32,
    height: u32,
    array_layers: u32,
    usage: vk::ImageUsageFlags,
    queue_families: &[u32],
) -> anyhow::Result<OwnedImage> {
    let mut prof_list =
        vk::VideoProfileListInfoKHR::default().profiles(std::slice::from_ref(profile));
    let sharing = if queue_families.len() > 1 {
        vk::SharingMode::CONCURRENT
    } else {
        vk::SharingMode::EXCLUSIVE
    };
    let img_info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(NV12_FORMAT)
        .extent(vk::Extent3D {
            width,
            height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(array_layers)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(usage)
        .sharing_mode(sharing)
        .queue_family_indices(queue_families)
        .initial_layout(vk::ImageLayout::UNDEFINED)
        .push_next(&mut prof_list);
    let image = unsafe { ctx.device.create_image(&img_info, None) }
        .context("creating NV12 video VkImage")?;
    let mut memory = vk::DeviceMemory::null();
    let res = (|| -> anyhow::Result<vk::ImageView> {
        let mem_req = unsafe { ctx.device.get_image_memory_requirements(image) };
        let mem_type = ctx
            .find_memory_type(
                mem_req.memory_type_bits,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )
            .context("no device-local memory for NV12 video image")?;
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(mem_req.size)
            .memory_type_index(mem_type);
        memory = unsafe { ctx.device.allocate_memory(&alloc, None) }
            .context("allocating NV12 video image memory")?;
        unsafe { ctx.device.bind_image_memory(image, memory, 0) }?;
        let view_type = if array_layers > 1 {
            vk::ImageViewType::TYPE_2D_ARRAY
        } else {
            vk::ImageViewType::TYPE_2D
        };
        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(view_type)
            .format(NV12_FORMAT)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: array_layers,
            });
        unsafe { ctx.device.create_image_view(&view_info, None) }
            .context("creating NV12 video VkImageView")
    })();
    match res {
        Ok(view) => Ok(OwnedImage {
            image,
            view,
            memory,
        }),
        Err(err) => {
            unsafe {
                ctx.device.destroy_image(image, None);
                if memory != vk::DeviceMemory::null() {
                    ctx.device.free_memory(memory, None);
                }
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coded_extent_rounds_out_to_macroblocks_without_wrapping() {
        assert_eq!(coded_extent((640, 480)).unwrap(), (640, 480));
        assert_eq!(coded_extent((642, 2)).unwrap(), (656, 16));
        for dims in [(0, 2), (2, 1), (3, 4), (u32::MAX - 1, 2), (4, u32::MAX - 1)] {
            assert!(coded_extent(dims).is_err());
        }
    }

    #[test]
    fn invalid_device_ranges_fail_before_allocating_resources() {
        assert_eq!(aligned_buffer_size(0).unwrap(), BITSTREAM_BUFFER_BYTES);
        assert_eq!(aligned_buffer_size(4096).unwrap(), BITSTREAM_BUFFER_BYTES);
        assert!(aligned_buffer_size(u64::MAX).is_err());
        assert_eq!(default_quantizer(0, 51).unwrap(), 22);
        assert_eq!(default_quantizer(25, 40).unwrap(), 25);
        assert_eq!(default_quantizer(7, 9).unwrap(), 9);
        assert!(default_quantizer(35, 4).is_err());
    }
}

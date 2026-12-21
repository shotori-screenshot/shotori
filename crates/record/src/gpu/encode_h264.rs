//! Vulkan Video H.264 hardware encoder (`VK_KHR_video_encode_h264`).

mod params;
mod setup;

use std::sync::Arc;

use anyhow::{Context, bail, ensure};
use ash::vk;

use crate::gpu::context::VulkanContext;

pub(super) const BITSTREAM_BUFFER_BYTES: usize = 4 * 1024 * 1024;
pub(super) const NV12_FORMAT: vk::Format = vk::Format::G8_B8R8_2PLANE_420_UNORM;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CqpMode {
    Disabled,
    Default,
}

pub(super) struct OwnedImage {
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub memory: vk::DeviceMemory,
}

impl OwnedImage {
    pub(super) fn empty() -> Self {
        Self {
            image: vk::Image::null(),
            view: vk::ImageView::null(),
            memory: vk::DeviceMemory::null(),
        }
    }
}

pub(crate) struct H264Encoder {
    ctx: Arc<VulkanContext>,
    visible: (u32, u32),
    coded: (u32, u32),
    max_fps: u32,
    idr_period: u32,
    input: OwnedImage,
    dpb_images: Vec<OwnedImage>,
    separate_refs: bool,
    session: vk::VideoSessionKHR,
    session_mem: Vec<vk::DeviceMemory>,
    session_params: vk::VideoSessionParametersKHR,
    bitstream_buf: vk::Buffer,
    bitstream_mem: vk::DeviceMemory,
    bitstream_ptr: *mut u8,
    bitstream_bytes: usize,
    query_pool: vk::QueryPool,
    query_status_support: bool,
    cmd_buf: vk::CommandBuffer,
    fence: vk::Fence,
    use_vbr: bool,
    cqp_mode: CqpMode,
    requires_gop_remaining_frames: bool,
    target_bitrate: u64,
    max_bitrate: u64,
    default_qp: i32,
    sps: Vec<u8>,
    pps: Vec<u8>,
    frame_idx: u64,
    gop_pos: u32,
    frame_num: u32,
    idr_pic_id: u16,
    cur_slot: usize,
    prev_slot: Option<usize>,
    slot_activated: [bool; 2],
    last_ref_frame_num: u32,
    last_ref_poc: i32,
    last_ref_is_idr: bool,
}

// `H264Encoder` is exclusively owned by the single `shotori-record` worker thread.
unsafe impl Send for H264Encoder {}

impl H264Encoder {
    pub fn new(ctx: Arc<VulkanContext>, visible: (u32, u32), max_fps: u32) -> anyhow::Result<Self> {
        setup::create_encoder(ctx, visible, max_fps)
    }

    pub fn sps(&self) -> &[u8] {
        &self.sps
    }

    pub fn pps(&self) -> &[u8] {
        &self.pps
    }

    pub fn coded_size(&self) -> (u32, u32) {
        self.coded
    }

    pub fn input_image(&self) -> vk::Image {
        self.input.image
    }

    pub fn wait_idle(&self) {
        if let Err(err) = unsafe { self.ctx.device.queue_wait_idle(self.ctx.encode_queue) } {
            eprintln!("[shotori] Vulkan encode queue wait_idle failed: {err}");
        }
    }

    pub(super) fn rate_control_structs(
        &self,
    ) -> (
        vk::VideoEncodeH264RateControlInfoKHR<'static>,
        vk::VideoEncodeRateControlLayerInfoKHR<'static>,
    ) {
        let h264_rc = vk::VideoEncodeH264RateControlInfoKHR::default()
            .flags(vk::VideoEncodeH264RateControlFlagsKHR::empty())
            .gop_frame_count(self.idr_period)
            .idr_period(self.idr_period)
            .consecutive_b_frame_count(0)
            .temporal_layer_count(1);
        let rc_layer = vk::VideoEncodeRateControlLayerInfoKHR::default()
            .average_bitrate(self.target_bitrate)
            .max_bitrate(self.max_bitrate)
            .frame_rate_numerator(self.max_fps)
            .frame_rate_denominator(1);
        (h264_rc, rc_layer)
    }

    fn dpb_resource(&self, slot: usize) -> vk::VideoPictureResourceInfoKHR<'_> {
        let (view, layer) = if self.separate_refs {
            (self.dpb_images[slot].view, 0)
        } else {
            (self.dpb_images[0].view, slot as u32)
        };
        vk::VideoPictureResourceInfoKHR::default()
            .coded_offset(vk::Offset2D { x: 0, y: 0 })
            .coded_extent(vk::Extent2D {
                width: self.coded.0,
                height: self.coded.1,
            })
            .base_array_layer(layer)
            .image_view_binding(view)
    }

    /// Encode the current contents of `self.input` after `wait_sem` signals.
    /// Returns `(annex_b_bytes, is_idr)`.
    pub fn encode_frame(
        &mut self,
        wait_sem: vk::Semaphore,
        force_idr: bool,
    ) -> anyhow::Result<(Vec<u8>, bool)> {
        let is_idr = self.frame_idx == 0
            || self.prev_slot.is_none()
            || force_idr
            || self.gop_pos >= self.idr_period;
        // Compute candidate counters without mutating `self` until the GPU
        // submit and feedback query succeed.
        let next_gop_pos = if is_idr { 0 } else { self.gop_pos };
        let next_frame_num = if is_idr { 0 } else { self.frame_num };
        let next_idr_pic_id = if is_idr && self.frame_idx > 0 {
            self.idr_pic_id.wrapping_add(1)
        } else {
            self.idr_pic_id
        };
        let poc = (next_gop_pos.saturating_mul(2)) as i32;
        let setup_slot = self.cur_slot;
        let ref_slot_opt = if is_idr { None } else { self.prev_slot };

        let dev = &self.ctx.device;
        unsafe {
            dev.reset_fences(&[self.fence])?;
            dev.reset_command_buffer(self.cmd_buf, vk::CommandBufferResetFlags::empty())?;
            let begin = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            dev.begin_command_buffer(self.cmd_buf, &begin)?;

            // Transition input NV12 on the encode queue where VIDEO_ENCODE_SRC_KHR is valid.
            // The binary semaphore wait at ALL_COMMANDS already guarantees visibility from
            // the compute queue's transfer writes, avoiding TRANSFER_WRITE on encode-only queues.
            let src_barrier = [vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::NONE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::VIDEO_ENCODE_KHR)
                .dst_access_mask(vk::AccessFlags2::VIDEO_ENCODE_READ_KHR)
                .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .new_layout(vk::ImageLayout::VIDEO_ENCODE_SRC_KHR)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(self.input.image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                })];
            let dep = vk::DependencyInfo::default().image_memory_barriers(&src_barrier);
            dev.cmd_pipeline_barrier2(self.cmd_buf, &dep);
            dev.cmd_reset_query_pool(self.cmd_buf, self.query_pool, 0, 1);
        }

        // Setup slot & optional reference slot descriptors.
        let setup_ref_info = vk::native::StdVideoEncodeH264ReferenceInfo {
            flags: vk::native::StdVideoEncodeH264ReferenceInfoFlags {
                _bitfield_align_1: [],
                _bitfield_1: Default::default(),
            },
            primary_pic_type: if is_idr {
                vk::native::StdVideoH264PictureType_STD_VIDEO_H264_PICTURE_TYPE_IDR
            } else {
                vk::native::StdVideoH264PictureType_STD_VIDEO_H264_PICTURE_TYPE_P
            },
            FrameNum: next_frame_num,
            PicOrderCnt: poc,
            long_term_pic_num: 0,
            long_term_frame_idx: 0,
            temporal_id: 0,
        };
        let mut setup_dpb_ext =
            vk::VideoEncodeH264DpbSlotInfoKHR::default().std_reference_info(&setup_ref_info);
        let setup_pic_res = self.dpb_resource(setup_slot);

        let prev_ref_info = vk::native::StdVideoEncodeH264ReferenceInfo {
            flags: vk::native::StdVideoEncodeH264ReferenceInfoFlags {
                _bitfield_align_1: [],
                _bitfield_1: Default::default(),
            },
            primary_pic_type: if self.last_ref_is_idr {
                vk::native::StdVideoH264PictureType_STD_VIDEO_H264_PICTURE_TYPE_IDR
            } else {
                vk::native::StdVideoH264PictureType_STD_VIDEO_H264_PICTURE_TYPE_P
            },
            FrameNum: self.last_ref_frame_num,
            PicOrderCnt: self.last_ref_poc,
            long_term_pic_num: 0,
            long_term_frame_idx: 0,
            temporal_id: 0,
        };
        let mut prev_dpb_ext =
            vk::VideoEncodeH264DpbSlotInfoKHR::default().std_reference_info(&prev_ref_info);
        let prev_pic_res = ref_slot_opt.map(|s| self.dpb_resource(s));

        // BeginCoding reference list: setup slot (index -1 if not yet activated) + active ref.
        let mut begin_slots = Vec::with_capacity(2);
        begin_slots.push(
            vk::VideoReferenceSlotInfoKHR::default()
                .slot_index(if self.slot_activated[setup_slot] {
                    setup_slot as i32
                } else {
                    -1
                })
                .picture_resource(&setup_pic_res),
        );
        if let (Some(rs), Some(pr)) = (ref_slot_opt, prev_pic_res.as_ref()) {
            begin_slots.push(
                vk::VideoReferenceSlotInfoKHR::default()
                    .slot_index(rs as i32)
                    .picture_resource(pr),
            );
        }

        let (mut h264_rc, mut rc_layer) = self.rate_control_structs();
        let h264_layer_rc = vk::VideoEncodeH264RateControlLayerInfoKHR::default();
        rc_layer.p_next = std::ptr::from_ref(&h264_layer_rc).cast();
        let mut rc_info = vk::VideoEncodeRateControlInfoKHR::default()
            .rate_control_mode(vk::VideoEncodeRateControlModeFlagsKHR::VBR)
            .layers(std::slice::from_ref(&rc_layer))
            .virtual_buffer_size_in_ms(1000)
            .initial_virtual_buffer_size_in_ms(500);
        let mut disabled_rc = vk::VideoEncodeRateControlInfoKHR::default()
            .rate_control_mode(vk::VideoEncodeRateControlModeFlagsKHR::DISABLED);
        let mut gop_remaining = vk::VideoEncodeH264GopRemainingFrameInfoKHR::default()
            .use_gop_remaining_frames(true)
            .gop_remaining_i(u32::from(is_idr))
            .gop_remaining_p(
                self.idr_period
                    .saturating_sub(next_gop_pos + u32::from(is_idr)),
            )
            .gop_remaining_b(0);
        let mut begin_coding = vk::VideoBeginCodingInfoKHR::default()
            .video_session(self.session)
            .video_session_parameters(self.session_params)
            .reference_slots(&begin_slots);
        if self.use_vbr {
            begin_coding = begin_coding.push_next(&mut h264_rc).push_next(&mut rc_info);
        } else if self.cqp_mode == CqpMode::Disabled {
            begin_coding = begin_coding.push_next(&mut disabled_rc);
        }
        if self.requires_gop_remaining_frames {
            begin_coding = begin_coding.push_next(&mut gop_remaining);
        }
        unsafe {
            (self.ctx.video_queue.fp().cmd_begin_video_coding_khr)(self.cmd_buf, &begin_coding);
            dev.cmd_begin_query(
                self.cmd_buf,
                self.query_pool,
                0,
                vk::QueryControlFlags::empty(),
            );
        }

        let mut slice_flags = vk::native::StdVideoEncodeH264SliceHeaderFlags {
            _bitfield_align_1: [],
            _bitfield_1: Default::default(),
        };
        slice_flags.set_direct_spatial_mv_pred_flag(1);
        let slice_header = vk::native::StdVideoEncodeH264SliceHeader {
            flags: slice_flags,
            first_mb_in_slice: 0,
            slice_type: if is_idr {
                vk::native::StdVideoH264SliceType_STD_VIDEO_H264_SLICE_TYPE_I
            } else {
                vk::native::StdVideoH264SliceType_STD_VIDEO_H264_SLICE_TYPE_P
            },
            slice_alpha_c0_offset_div2: 0,
            slice_beta_offset_div2: 0,
            slice_qp_delta: 0,
            reserved1: 0,
            cabac_init_idc: vk::native::StdVideoH264CabacInitIdc_STD_VIDEO_H264_CABAC_INIT_IDC_0,
            disable_deblocking_filter_idc:
                vk::native::StdVideoH264DisableDeblockingFilterIdc_STD_VIDEO_H264_DISABLE_DEBLOCKING_FILTER_IDC_DISABLED,
            pWeightTable: std::ptr::null(),
        };
        let constant_qp = if !self.use_vbr && self.cqp_mode == CqpMode::Disabled {
            self.default_qp
        } else {
            0
        };
        let nalu_slice = vk::VideoEncodeH264NaluSliceInfoKHR::default()
            .constant_qp(constant_qp)
            .std_slice_header(&slice_header);

        let mut ref_lists = vk::native::StdVideoEncodeH264ReferenceListsInfo {
            flags: vk::native::StdVideoEncodeH264ReferenceListsInfoFlags {
                _bitfield_align_1: [],
                _bitfield_1: Default::default(),
            },
            num_ref_idx_l0_active_minus1: 0,
            num_ref_idx_l1_active_minus1: 0,
            RefPicList0: [0xFF; 32],
            RefPicList1: [0xFF; 32],
            refList0ModOpCount: 0,
            refList1ModOpCount: 0,
            refPicMarkingOpCount: 0,
            reserved1: [0; 7],
            pRefList0ModOperations: std::ptr::null(),
            pRefList1ModOperations: std::ptr::null(),
            pRefPicMarkingOperations: std::ptr::null(),
        };
        if let Some(rs) = ref_slot_opt {
            ref_lists.RefPicList0[0] = rs as u8;
        }

        let mut pic_flags = vk::native::StdVideoEncodeH264PictureInfoFlags {
            _bitfield_align_1: [],
            _bitfield_1: Default::default(),
        };
        pic_flags.set_IdrPicFlag(u32::from(is_idr));
        pic_flags.set_is_reference(1);
        let std_pic = vk::native::StdVideoEncodeH264PictureInfo {
            flags: pic_flags,
            seq_parameter_set_id: 0,
            pic_parameter_set_id: 0,
            idr_pic_id: next_idr_pic_id,
            primary_pic_type: if is_idr {
                vk::native::StdVideoH264PictureType_STD_VIDEO_H264_PICTURE_TYPE_IDR
            } else {
                vk::native::StdVideoH264PictureType_STD_VIDEO_H264_PICTURE_TYPE_P
            },
            frame_num: next_frame_num,
            PicOrderCnt: poc,
            temporal_id: 0,
            reserved1: [0; 3],
            pRefLists: &ref_lists,
        };

        let mut h264_pic = vk::VideoEncodeH264PictureInfoKHR::default()
            .nalu_slice_entries(std::slice::from_ref(&nalu_slice))
            .std_picture_info(&std_pic)
            .generate_prefix_nalu(false);

        let setup_slot_info = vk::VideoReferenceSlotInfoKHR::default()
            .slot_index(setup_slot as i32)
            .picture_resource(&setup_pic_res)
            .push_next(&mut setup_dpb_ext);
        let active_refs: Vec<vk::VideoReferenceSlotInfoKHR<'_>> =
            if let (Some(rs), Some(pr)) = (ref_slot_opt, prev_pic_res.as_ref()) {
                vec![
                    vk::VideoReferenceSlotInfoKHR::default()
                        .slot_index(rs as i32)
                        .picture_resource(pr)
                        .push_next(&mut prev_dpb_ext),
                ]
            } else {
                Vec::new()
            };

        let src_pic = vk::VideoPictureResourceInfoKHR::default()
            .coded_offset(vk::Offset2D { x: 0, y: 0 })
            .coded_extent(vk::Extent2D {
                width: self.visible.0,
                height: self.visible.1,
            })
            .base_array_layer(0)
            .image_view_binding(self.input.view);

        let encode_info = vk::VideoEncodeInfoKHR::default()
            .dst_buffer(self.bitstream_buf)
            .dst_buffer_offset(0)
            .dst_buffer_range(self.bitstream_bytes as u64)
            .src_picture_resource(src_pic)
            .setup_reference_slot(&setup_slot_info)
            .reference_slots(&active_refs)
            .push_next(&mut h264_pic);

        unsafe {
            (self.ctx.video_encode.fp().cmd_encode_video_khr)(self.cmd_buf, &encode_info);
            dev.cmd_end_query(self.cmd_buf, self.query_pool, 0);
            let end_coding = vk::VideoEndCodingInfoKHR::default();
            (self.ctx.video_queue.fp().cmd_end_video_coding_khr)(self.cmd_buf, &end_coding);
            dev.end_command_buffer(self.cmd_buf)
                .context("ending encode_frame command buffer")?;
        }

        let wait_stages = [vk::PipelineStageFlags::ALL_COMMANDS];
        let submit = vk::SubmitInfo::default()
            .wait_semaphores(std::slice::from_ref(&wait_sem))
            .wait_dst_stage_mask(&wait_stages)
            .command_buffers(std::slice::from_ref(&self.cmd_buf));
        unsafe {
            dev.queue_submit(self.ctx.encode_queue, &[submit], self.fence)
                .context("submitting H.264 encode command buffer")?;
            dev.wait_for_fences(&[self.fence], true, 5_000_000_000)
                .context("waiting for H.264 encode fence")?;
        }

        let (offset, bytes_written) = self.read_encode_feedback()?;
        ensure!(
            offset
                .checked_add(bytes_written)
                .is_some_and(|end| end <= self.bitstream_bytes),
            "driver reported out-of-bounds bitstream range {offset}+{bytes_written}"
        );

        let bitstream = unsafe {
            std::slice::from_raw_parts(self.bitstream_ptr.add(offset), bytes_written).to_vec()
        };

        // Commit DPB and frame counters only after the encode succeeded.
        self.slot_activated[setup_slot] = true;
        self.prev_slot = Some(setup_slot);
        self.cur_slot = 1 - setup_slot;
        self.last_ref_frame_num = next_frame_num;
        self.last_ref_poc = poc;
        self.last_ref_is_idr = is_idr;
        self.idr_pic_id = next_idr_pic_id;
        self.frame_num = (next_frame_num + 1) & 0xFF;
        self.gop_pos = next_gop_pos + 1;
        self.frame_idx += 1;

        Ok((bitstream, is_idr))
    }

    fn read_encode_feedback(&self) -> anyhow::Result<(usize, usize)> {
        if self.query_status_support {
            #[repr(C)]
            #[derive(Clone, Copy, Default)]
            struct EncodeQueryResultWithStatus {
                offset: u32,
                bytes_written: u32,
                status: i32,
            }
            let mut query_result = [EncodeQueryResultWithStatus::default(); 1];
            unsafe {
                self.ctx.device.get_query_pool_results(
                    self.query_pool,
                    0,
                    &mut query_result,
                    vk::QueryResultFlags::WAIT | vk::QueryResultFlags::WITH_STATUS_KHR,
                )
            }
            .context("reading H.264 encode feedback query")?;
            let status = i64::from(query_result[0].status);
            if status <= 0 {
                bail!("Vulkan H.264 encode failed with query status {status}");
            }
            Ok((
                query_result[0].offset as usize,
                query_result[0].bytes_written as usize,
            ))
        } else {
            #[repr(C)]
            #[derive(Clone, Copy, Default)]
            struct EncodeQueryResult {
                offset: u32,
                bytes_written: u32,
            }
            let mut query_result = [EncodeQueryResult::default(); 1];
            unsafe {
                self.ctx.device.get_query_pool_results(
                    self.query_pool,
                    0,
                    &mut query_result,
                    vk::QueryResultFlags::WAIT,
                )
            }
            .context("reading H.264 encode feedback query")?;
            Ok((
                query_result[0].offset as usize,
                query_result[0].bytes_written as usize,
            ))
        }
    }
}

impl Drop for H264Encoder {
    fn drop(&mut self) {
        unsafe {
            if let Err(err) = self.ctx.device.device_wait_idle() {
                eprintln!("[shotori] Vulkan wait_idle on encoder drop failed: {err}");
            }
            if self.fence != vk::Fence::null() {
                self.ctx.device.destroy_fence(self.fence, None);
            }
            if self.cmd_buf != vk::CommandBuffer::null() {
                self.ctx
                    .device
                    .free_command_buffers(self.ctx.encode_pool, &[self.cmd_buf]);
            }
            if self.query_pool != vk::QueryPool::null() {
                self.ctx.device.destroy_query_pool(self.query_pool, None);
            }
            if !self.bitstream_ptr.is_null() && self.bitstream_mem != vk::DeviceMemory::null() {
                self.ctx.device.unmap_memory(self.bitstream_mem);
            }
            if self.bitstream_buf != vk::Buffer::null() {
                self.ctx.device.destroy_buffer(self.bitstream_buf, None);
            }
            if self.bitstream_mem != vk::DeviceMemory::null() {
                self.ctx.device.free_memory(self.bitstream_mem, None);
            }
            if self.session_params != vk::VideoSessionParametersKHR::null() {
                (self
                    .ctx
                    .video_queue
                    .fp()
                    .destroy_video_session_parameters_khr)(
                    self.ctx.device.handle(),
                    self.session_params,
                    std::ptr::null(),
                );
            }
            if self.session != vk::VideoSessionKHR::null() {
                (self.ctx.video_queue.fp().destroy_video_session_khr)(
                    self.ctx.device.handle(),
                    self.session,
                    std::ptr::null(),
                );
            }
            for mem in self.session_mem.drain(..) {
                self.ctx.device.free_memory(mem, None);
            }
            for img in self.dpb_images.drain(..) {
                if img.view != vk::ImageView::null() {
                    self.ctx.device.destroy_image_view(img.view, None);
                }
                if img.image != vk::Image::null() {
                    self.ctx.device.destroy_image(img.image, None);
                }
                if img.memory != vk::DeviceMemory::null() {
                    self.ctx.device.free_memory(img.memory, None);
                }
            }
            if self.input.view != vk::ImageView::null() {
                self.ctx.device.destroy_image_view(self.input.view, None);
            }
            if self.input.image != vk::Image::null() {
                self.ctx.device.destroy_image(self.input.image, None);
            }
            if self.input.memory != vk::DeviceMemory::null() {
                self.ctx.device.free_memory(self.input.memory, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a Vulkan Video H.264 encode device"]
    fn initializes_h264_session_on_device() -> anyhow::Result<()> {
        let encoder = H264Encoder::new(VulkanContext::new(None)?, (640, 480), 30)?;
        assert!(!encoder.sps().is_empty());
        assert!(!encoder.pps().is_empty());
        Ok(())
    }
}

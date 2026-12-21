//! Vulkan Compute preprocessor converting captured DMA-BUF RGBA/BGRA images
//! into padded BT.709 limited-range NV12 planes in VRAM.

use std::sync::Arc;

use anyhow::{Context, ensure};
use ash::vk;
use platform::capture::Transform;
use platform::record::PhysicalRect;

use crate::gpu::context::VulkanContext;

const SHADER_SPV: &[u8] = include_bytes!("../../shaders/rgb_to_nv12.spv");

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct PushParams {
    src_size: [u32; 2],
    crop_origin: [u32; 2],
    visible_size: [u32; 2],
    coded_size: [u32; 2],
    transform: u32,
}

fn transform_id(t: Transform) -> u32 {
    match t {
        Transform::Normal => 0,
        Transform::Rot90 => 1,
        Transform::Rot180 => 2,
        Transform::Rot270 => 3,
        Transform::Flipped => 4,
        Transform::Flipped90 => 5,
        Transform::Flipped180 => 6,
        Transform::Flipped270 => 7,
    }
}

struct ScratchImage {
    image: vk::Image,
    view: vk::ImageView,
    memory: vk::DeviceMemory,
}

pub(crate) struct Nv12Converter {
    ctx: Arc<VulkanContext>,
    src_size: [u32; 2],
    crop: PhysicalRect,
    coded_size: [u32; 2],
    sampler: vk::Sampler,
    shader: vk::ShaderModule,
    desc_layout: vk::DescriptorSetLayout,
    pipe_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    desc_pool: vk::DescriptorPool,
    desc_set: vk::DescriptorSet,
    y_plane: ScratchImage,
    uv_plane: ScratchImage,
    cmd_buf: vk::CommandBuffer,
    done_sem: vk::Semaphore,
}

impl Nv12Converter {
    pub(super) fn set_origin(&mut self, x: u32, y: u32) {
        self.crop.x = x;
        self.crop.y = y;
    }

    pub fn new(
        ctx: Arc<VulkanContext>,
        src_size: (u32, u32),
        crop: PhysicalRect,
        coded_size: (u32, u32),
    ) -> anyhow::Result<Self> {
        ensure!(
            src_size.0 >= 1 && src_size.1 >= 1,
            "source image dimensions must be >= 1 (got {}x{})",
            src_size.0,
            src_size.1
        );
        ensure!(
            crop.width >= 2 && crop.height >= 2,
            "crop dimensions must be >= 2 (got {}x{})",
            crop.width,
            crop.height
        );
        ensure!(
            coded_size.0 >= 2
                && coded_size.1 >= 2
                && coded_size.0.is_multiple_of(2)
                && coded_size.1.is_multiple_of(2),
            "coded NV12 dimensions must be even and >= 2 (got {}x{})",
            coded_size.0,
            coded_size.1
        );
        ensure!(
            SHADER_SPV.len().is_multiple_of(4),
            "embedded SPIR-V shader is not 4-byte aligned"
        );
        let words: Vec<u32> = SHADER_SPV
            .as_chunks::<4>()
            .0
            .iter()
            .map(|&c| u32::from_le_bytes(c))
            .collect();

        let mut conv = Self {
            ctx,
            src_size: [src_size.0, src_size.1],
            crop,
            coded_size: [coded_size.0, coded_size.1],
            sampler: vk::Sampler::null(),
            shader: vk::ShaderModule::null(),
            desc_layout: vk::DescriptorSetLayout::null(),
            pipe_layout: vk::PipelineLayout::null(),
            pipeline: vk::Pipeline::null(),
            desc_pool: vk::DescriptorPool::null(),
            desc_set: vk::DescriptorSet::null(),
            y_plane: ScratchImage::empty(),
            uv_plane: ScratchImage::empty(),
            cmd_buf: vk::CommandBuffer::null(),
            done_sem: vk::Semaphore::null(),
        };

        let shader_info = vk::ShaderModuleCreateInfo::default().code(&words);
        conv.shader = unsafe { conv.ctx.device.create_shader_module(&shader_info, None) }
            .context("creating RGB->NV12 shader module")?;

        let sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::NEAREST)
            .min_filter(vk::Filter::NEAREST)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE);
        conv.sampler = unsafe { conv.ctx.device.create_sampler(&sampler_info, None) }
            .context("creating compute sampler")?;

        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
            vk::DescriptorSetLayoutBinding::default()
                .binding(2)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE),
        ];
        let dsl_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        conv.desc_layout = unsafe {
            conv.ctx
                .device
                .create_descriptor_set_layout(&dsl_info, None)
        }
        .context("creating compute descriptor layout")?;

        let pc_range = vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .offset(0)
            .size(std::mem::size_of::<PushParams>() as u32);
        let pl_info = vk::PipelineLayoutCreateInfo::default()
            .set_layouts(std::slice::from_ref(&conv.desc_layout))
            .push_constant_ranges(std::slice::from_ref(&pc_range));
        conv.pipe_layout = unsafe { conv.ctx.device.create_pipeline_layout(&pl_info, None) }
            .context("creating compute pipeline layout")?;

        let entry_name = c"main";
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(conv.shader)
            .name(entry_name);
        let cp_info = vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(conv.pipe_layout);
        conv.pipeline = unsafe {
            conv.ctx
                .device
                .create_compute_pipelines(vk::PipelineCache::null(), &[cp_info], None)
        }
        .map_err(|(_, e)| e)
        .context("creating RGB->NV12 compute pipeline")?[0];

        let pool_sizes = [
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
                .descriptor_count(1),
            vk::DescriptorPoolSize::default()
                .ty(vk::DescriptorType::STORAGE_IMAGE)
                .descriptor_count(2),
        ];
        let dp_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(1)
            .pool_sizes(&pool_sizes);
        conv.desc_pool = unsafe { conv.ctx.device.create_descriptor_pool(&dp_info, None) }
            .context("creating compute descriptor pool")?;
        let ds_alloc = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(conv.desc_pool)
            .set_layouts(std::slice::from_ref(&conv.desc_layout));
        conv.desc_set = unsafe { conv.ctx.device.allocate_descriptor_sets(&ds_alloc) }
            .context("allocating compute descriptor set")?[0];

        conv.y_plane =
            create_scratch_image(&conv.ctx, vk::Format::R8_UNORM, coded_size.0, coded_size.1)?;
        conv.uv_plane = create_scratch_image(
            &conv.ctx,
            vk::Format::R8G8_UNORM,
            coded_size.0 / 2,
            coded_size.1 / 2,
        )?;

        // Bind static Y and UV output images once.
        let y_info = vk::DescriptorImageInfo::default()
            .image_view(conv.y_plane.view)
            .image_layout(vk::ImageLayout::GENERAL);
        let uv_info = vk::DescriptorImageInfo::default()
            .image_view(conv.uv_plane.view)
            .image_layout(vk::ImageLayout::GENERAL);
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(conv.desc_set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(std::slice::from_ref(&y_info)),
            vk::WriteDescriptorSet::default()
                .dst_set(conv.desc_set)
                .dst_binding(2)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE)
                .image_info(std::slice::from_ref(&uv_info)),
        ];
        unsafe { conv.ctx.device.update_descriptor_sets(&writes, &[]) };

        let cmd_alloc = vk::CommandBufferAllocateInfo::default()
            .command_pool(conv.ctx.compute_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        conv.cmd_buf = unsafe { conv.ctx.device.allocate_command_buffers(&cmd_alloc) }
            .context("allocating compute command buffer")?[0];
        conv.done_sem = unsafe {
            conv.ctx
                .device
                .create_semaphore(&vk::SemaphoreCreateInfo::default(), None)
        }
        .context("creating compute->encode semaphore")?;

        Ok(conv)
    }

    pub fn wait_idle(&self) {
        if let Err(err) = unsafe { self.ctx.device.queue_wait_idle(self.ctx.compute_queue) } {
            eprintln!("[shotori] Vulkan compute queue wait_idle failed: {err}");
        }
    }

    /// Dispatch RGB->NV12 conversion on the compute queue and copy both planes into
    /// `dst_nv12` (left in `TRANSFER_DST_OPTIMAL` for the encode queue to transition),
    /// signaling the returned semaphore for GPU-only encode handoff.
    pub fn convert(
        &self,
        buffer_id: u32,
        dst_nv12: vk::Image,
        transform: Transform,
    ) -> anyhow::Result<vk::Semaphore> {
        let slot = self.ctx.slot(buffer_id)?;
        let src_info = vk::DescriptorImageInfo::default()
            .sampler(self.sampler)
            .image_view(slot.view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let write = vk::WriteDescriptorSet::default()
            .dst_set(self.desc_set)
            .dst_binding(0)
            .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER)
            .image_info(std::slice::from_ref(&src_info));
        unsafe { self.ctx.device.update_descriptor_sets(&[write], &[]) };

        let dev = &self.ctx.device;
        unsafe { dev.reset_command_buffer(self.cmd_buf, vk::CommandBufferResetFlags::empty()) }?;
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        unsafe { dev.begin_command_buffer(self.cmd_buf, &begin) }?;

        // Acquire the DMA-BUF slot from the external compositor queue family and
        // transition scratch Y/UV + destination NV12 in parallel.
        let acquire_dmabuf = [vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
            .src_access_mask(vk::AccessFlags2::NONE)
            .dst_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ)
            .old_layout(vk::ImageLayout::GENERAL)
            .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .src_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
            .dst_queue_family_index(self.ctx.compute_family)
            .image(slot.image)
            .subresource_range(color_range())];
        let pre_barriers = [
            barrier2(
                self.y_plane.image,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::COMPUTE_SHADER,
                vk::AccessFlags2::SHADER_WRITE,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
            ),
            barrier2(
                self.uv_plane.image,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::COMPUTE_SHADER,
                vk::AccessFlags2::SHADER_WRITE,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::GENERAL,
            ),
            barrier2(
                dst_nv12,
                vk::PipelineStageFlags2::TOP_OF_PIPE,
                vk::AccessFlags2::NONE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_WRITE,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            ),
        ];
        let mut all_pre = Vec::with_capacity(1 + pre_barriers.len());
        all_pre.extend_from_slice(&acquire_dmabuf);
        all_pre.extend_from_slice(&pre_barriers);
        let pre_dep = vk::DependencyInfo::default().image_memory_barriers(&all_pre);
        unsafe {
            dev.cmd_pipeline_barrier2(self.cmd_buf, &pre_dep);
            dev.cmd_bind_pipeline(self.cmd_buf, vk::PipelineBindPoint::COMPUTE, self.pipeline);
            dev.cmd_bind_descriptor_sets(
                self.cmd_buf,
                vk::PipelineBindPoint::COMPUTE,
                self.pipe_layout,
                0,
                &[self.desc_set],
                &[],
            );
        }

        let params = PushParams {
            src_size: self.src_size,
            crop_origin: [self.crop.x, self.crop.y],
            visible_size: [self.crop.width, self.crop.height],
            coded_size: self.coded_size,
            transform: transform_id(transform),
        };
        let pc_bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(
                (&params as *const PushParams).cast::<u8>(),
                std::mem::size_of::<PushParams>(),
            )
        };
        let gx = self.coded_size[0].div_ceil(32);
        let gy = self.coded_size[1].div_ceil(32);
        unsafe {
            dev.cmd_push_constants(
                self.cmd_buf,
                self.pipe_layout,
                vk::ShaderStageFlags::COMPUTE,
                0,
                pc_bytes,
            );
            dev.cmd_dispatch(self.cmd_buf, gx, gy, 1);
        }

        // Release the DMA-BUF slot back to VK_QUEUE_FAMILY_EXTERNAL in GENERAL
        // layout, and prepare scratch Y/UV for transfer into dst_nv12.
        let mid_barriers = [
            vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::COMPUTE_SHADER)
                .src_access_mask(vk::AccessFlags2::SHADER_READ)
                .dst_stage_mask(vk::PipelineStageFlags2::BOTTOM_OF_PIPE)
                .dst_access_mask(vk::AccessFlags2::NONE)
                .old_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                .new_layout(vk::ImageLayout::GENERAL)
                .src_queue_family_index(self.ctx.compute_family)
                .dst_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
                .image(slot.image)
                .subresource_range(color_range()),
            barrier2(
                self.y_plane.image,
                vk::PipelineStageFlags2::COMPUTE_SHADER,
                vk::AccessFlags2::SHADER_WRITE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_READ,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            ),
            barrier2(
                self.uv_plane.image,
                vk::PipelineStageFlags2::COMPUTE_SHADER,
                vk::AccessFlags2::SHADER_WRITE,
                vk::PipelineStageFlags2::TRANSFER,
                vk::AccessFlags2::TRANSFER_READ,
                vk::ImageLayout::GENERAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            ),
        ];
        let mid_dep = vk::DependencyInfo::default().image_memory_barriers(&mid_barriers);
        unsafe {
            dev.cmd_pipeline_barrier2(self.cmd_buf, &mid_dep);
        }

        let copy_y = vk::ImageCopy::default()
            .src_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            })
            .dst_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::PLANE_0,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            })
            .extent(vk::Extent3D {
                width: self.coded_size[0],
                height: self.coded_size[1],
                depth: 1,
            });
        let copy_uv = vk::ImageCopy::default()
            .src_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            })
            .dst_subresource(vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::PLANE_1,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            })
            .extent(vk::Extent3D {
                width: self.coded_size[0] / 2,
                height: self.coded_size[1] / 2,
                depth: 1,
            });
        // Leave `dst_nv12` in TRANSFER_DST_OPTIMAL: transitioning to
        // VIDEO_ENCODE_SRC_KHR must execute on the video encode queue.
        unsafe {
            dev.cmd_copy_image(
                self.cmd_buf,
                self.y_plane.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                dst_nv12,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[copy_y],
            );
            dev.cmd_copy_image(
                self.cmd_buf,
                self.uv_plane.image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                dst_nv12,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[copy_uv],
            );
            dev.end_command_buffer(self.cmd_buf)?;
        }

        let submit = vk::SubmitInfo::default()
            .command_buffers(std::slice::from_ref(&self.cmd_buf))
            .signal_semaphores(std::slice::from_ref(&self.done_sem));
        unsafe { dev.queue_submit(self.ctx.compute_queue, &[submit], vk::Fence::null()) }
            .context("submitting RGB->NV12 compute pass")?;
        Ok(self.done_sem)
    }
}

impl ScratchImage {
    fn empty() -> Self {
        Self {
            image: vk::Image::null(),
            view: vk::ImageView::null(),
            memory: vk::DeviceMemory::null(),
        }
    }
}

impl Drop for Nv12Converter {
    fn drop(&mut self) {
        unsafe {
            if let Err(err) = self.ctx.device.device_wait_idle() {
                eprintln!("[shotori] Vulkan wait_idle on converter drop failed: {err}");
            }
            if self.done_sem != vk::Semaphore::null() {
                self.ctx.device.destroy_semaphore(self.done_sem, None);
            }
            if self.cmd_buf != vk::CommandBuffer::null() {
                self.ctx
                    .device
                    .free_command_buffers(self.ctx.compute_pool, &[self.cmd_buf]);
            }
            for img in [&self.y_plane, &self.uv_plane] {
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
            if self.desc_pool != vk::DescriptorPool::null() {
                self.ctx
                    .device
                    .destroy_descriptor_pool(self.desc_pool, None);
            }
            if self.pipeline != vk::Pipeline::null() {
                self.ctx.device.destroy_pipeline(self.pipeline, None);
            }
            if self.pipe_layout != vk::PipelineLayout::null() {
                self.ctx
                    .device
                    .destroy_pipeline_layout(self.pipe_layout, None);
            }
            if self.desc_layout != vk::DescriptorSetLayout::null() {
                self.ctx
                    .device
                    .destroy_descriptor_set_layout(self.desc_layout, None);
            }
            if self.sampler != vk::Sampler::null() {
                self.ctx.device.destroy_sampler(self.sampler, None);
            }
            if self.shader != vk::ShaderModule::null() {
                self.ctx.device.destroy_shader_module(self.shader, None);
            }
        }
    }
}

fn create_scratch_image(
    ctx: &VulkanContext,
    format: vk::Format,
    width: u32,
    height: u32,
) -> anyhow::Result<ScratchImage> {
    let img_info = vk::ImageCreateInfo::default()
        .image_type(vk::ImageType::TYPE_2D)
        .format(format)
        .extent(vk::Extent3D {
            width,
            height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .tiling(vk::ImageTiling::OPTIMAL)
        .usage(vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED);
    let image = unsafe { ctx.device.create_image(&img_info, None) }
        .context("creating scratch Y/UV image")?;
    let mut memory = vk::DeviceMemory::null();
    let res = (|| -> anyhow::Result<vk::ImageView> {
        let mem_req = unsafe { ctx.device.get_image_memory_requirements(image) };
        let mem_type = ctx
            .find_memory_type(
                mem_req.memory_type_bits,
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )
            .context("no device-local memory for scratch Y/UV image")?;
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(mem_req.size)
            .memory_type_index(mem_type);
        memory = unsafe { ctx.device.allocate_memory(&alloc, None) }
            .context("allocating scratch Y/UV memory")?;
        unsafe { ctx.device.bind_image_memory(image, memory, 0) }?;
        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(format)
            .subresource_range(color_range());
        unsafe { ctx.device.create_image_view(&view_info, None) }
            .context("creating scratch Y/UV image view")
    })();
    match res {
        Ok(view) => Ok(ScratchImage {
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

fn color_range() -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: 1,
    }
}

fn barrier2(
    image: vk::Image,
    src_stage: vk::PipelineStageFlags2,
    src_access: vk::AccessFlags2,
    dst_stage: vk::PipelineStageFlags2,
    dst_access: vk::AccessFlags2,
    old_layout: vk::ImageLayout,
    new_layout: vk::ImageLayout,
) -> vk::ImageMemoryBarrier2<'static> {
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(src_stage)
        .src_access_mask(src_access)
        .dst_stage_mask(dst_stage)
        .dst_access_mask(dst_access)
        .old_layout(old_layout)
        .new_layout(new_layout)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(color_range())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_params_matches_glsl_layout_size() {
        assert_eq!(std::mem::size_of::<PushParams>(), 36);
    }
}

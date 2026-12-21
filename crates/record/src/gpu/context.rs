//! Dynamic Vulkan 1.3 device, queue, and DMA-BUF ring allocation for zero-copy capture.

use std::ffi::{CStr, CString, c_char};
use std::os::fd::OwnedFd;
use std::sync::Arc;

use anyhow::{Context, bail, ensure};
use ash::vk;
use platform::record::{DmabufConstraints, DmabufFormat, DmabufPlaneMeta, ExportedDmabuf};

const DRM_FORMAT_XRGB8888: u32 = u32::from_le_bytes(*b"XR24");
const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");
const DRM_FORMAT_XBGR8888: u32 = u32::from_le_bytes(*b"XB24");
const DRM_FORMAT_ABGR8888: u32 = u32::from_le_bytes(*b"AB24");
const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;
const DRM_FORMAT_MOD_LINEAR: u64 = 0;

const REQUIRED_DEVICE_EXTS: &[&CStr] = &[
    vk::KHR_VIDEO_QUEUE_NAME,
    vk::KHR_VIDEO_ENCODE_QUEUE_NAME,
    vk::KHR_VIDEO_ENCODE_H264_NAME,
    vk::KHR_EXTERNAL_MEMORY_FD_NAME,
    vk::EXT_EXTERNAL_MEMORY_DMA_BUF_NAME,
    vk::EXT_IMAGE_DRM_FORMAT_MODIFIER_NAME,
    vk::KHR_SAMPLER_YCBCR_CONVERSION_NAME,
];

/// Captured DMA-BUF image owned by Vulkan and exposed to the Wayland compositor.
pub(crate) struct DmabufSlot {
    pub id: u32,
    pub image: vk::Image,
    pub view: vk::ImageView,
    pub memory: vk::DeviceMemory,
}

/// Shared Vulkan instance/device handles and dynamically loaded video extensions.
pub(crate) struct VulkanContext {
    _entry: ash::Entry,
    pub instance: ash::Instance,
    pub physical_device: vk::PhysicalDevice,
    pub device: ash::Device,
    pub memory_props: vk::PhysicalDeviceMemoryProperties,
    pub compute_family: u32,
    pub compute_queue: vk::Queue,
    pub compute_pool: vk::CommandPool,
    pub encode_family: u32,
    pub encode_queue: vk::Queue,
    pub encode_pool: vk::CommandPool,
    pub encode_query_status_support: bool,
    pub ext_mem_fd: ash::khr::external_memory_fd::Device,
    pub drm_mod: ash::ext::image_drm_format_modifier::Device,
    pub video_queue_inst: ash::khr::video_queue::Instance,
    pub video_queue: ash::khr::video_queue::Device,
    pub video_encode: ash::khr::video_encode_queue::Device,
    pub slots: Vec<DmabufSlot>,
}

impl VulkanContext {
    pub fn new(preferred_dev_t: Option<u64>) -> anyhow::Result<Arc<Self>> {
        // SAFETY: `Entry::load` dynamically opens libvulkan.so.1 without static linking.
        let entry = unsafe { ash::Entry::load() }.context("loading libvulkan.so.1")?;
        let app_name = CString::new("shotori-record")?;
        let app_info = vk::ApplicationInfo::default()
            .application_name(&app_name)
            .application_version(1)
            .engine_name(&app_name)
            .engine_version(1)
            .api_version(vk::make_api_version(0, 1, 3, 0));
        let create_info = vk::InstanceCreateInfo::default().application_info(&app_info);
        // SAFETY: valid Vulkan instance creation info with static lifetimes.
        let instance = unsafe { entry.create_instance(&create_info, None) }
            .context("creating Vulkan 1.3 instance")?;

        let physical_devices = unsafe { instance.enumerate_physical_devices() }
            .context("enumerating Vulkan physical devices")?;
        ensure!(
            !physical_devices.is_empty(),
            "no Vulkan physical devices found"
        );

        let mut selected = None;
        let mut fallback = None;
        for pd in physical_devices {
            let dev_props = unsafe { instance.get_physical_device_properties(pd) };
            if dev_props.api_version < vk::API_VERSION_1_3 {
                continue;
            }
            let Ok(exts) = (unsafe { instance.enumerate_device_extension_properties(pd) }) else {
                continue;
            };
            let has_all_exts = REQUIRED_DEVICE_EXTS.iter().all(|req| {
                exts.iter().any(|e| {
                    let name = unsafe { CStr::from_ptr(e.extension_name.as_ptr()) };
                    name == *req
                })
            });
            if !has_all_exts {
                continue;
            }
            let Some((compute_family, encode_family, query_status_support)) =
                find_queue_families(&instance, pd)
            else {
                continue;
            };
            let matches_drm = preferred_dev_t.is_some_and(|dev_t| {
                has_extension(&exts, vk::EXT_PHYSICAL_DEVICE_DRM_NAME)
                    && matches_drm_device(&instance, pd, dev_t)
            });
            if matches_drm {
                selected = Some((pd, compute_family, encode_family, query_status_support));
                break;
            }
            if fallback.is_none() {
                fallback = Some((pd, compute_family, encode_family, query_status_support));
            }
        }

        let Some((physical_device, compute_family, encode_family, encode_query_status_support)) =
            selected.or(fallback)
        else {
            unsafe { instance.destroy_instance(None) };
            bail!(
                "no Vulkan 1.3 device supports DMA-BUF + VK_KHR_video_encode_h264 on this system"
            );
        };

        let queue_priority = [1.0f32];
        let mut queue_infos = vec![
            vk::DeviceQueueCreateInfo::default()
                .queue_family_index(compute_family)
                .queue_priorities(&queue_priority),
        ];
        if encode_family != compute_family {
            queue_infos.push(
                vk::DeviceQueueCreateInfo::default()
                    .queue_family_index(encode_family)
                    .queue_priorities(&queue_priority),
            );
        }

        let ext_ptrs: Vec<*const c_char> =
            REQUIRED_DEVICE_EXTS.iter().map(|s| s.as_ptr()).collect();
        let mut sync2 =
            vk::PhysicalDeviceSynchronization2Features::default().synchronization2(true);
        let dev_info = vk::DeviceCreateInfo::default()
            .queue_create_infos(&queue_infos)
            .enabled_extension_names(&ext_ptrs)
            .push_next(&mut sync2);
        let device = match unsafe { instance.create_device(physical_device, &dev_info, None) } {
            Ok(d) => d,
            Err(err) => {
                unsafe { instance.destroy_instance(None) };
                return Err(err).context("creating Vulkan device for video recording");
            }
        };

        let memory_props =
            unsafe { instance.get_physical_device_memory_properties(physical_device) };
        let compute_queue = unsafe { device.get_device_queue(compute_family, 0) };
        let encode_queue = unsafe { device.get_device_queue(encode_family, 0) };

        let compute_pool = match create_cmd_pool(&device, compute_family) {
            Ok(p) => p,
            Err(err) => {
                unsafe {
                    device.destroy_device(None);
                    instance.destroy_instance(None);
                }
                return Err(err);
            }
        };
        let encode_pool = match create_cmd_pool(&device, encode_family) {
            Ok(p) => p,
            Err(err) => {
                unsafe {
                    device.destroy_command_pool(compute_pool, None);
                    device.destroy_device(None);
                    instance.destroy_instance(None);
                }
                return Err(err);
            }
        };

        let ext_mem_fd = ash::khr::external_memory_fd::Device::new(&instance, &device);
        let drm_mod = ash::ext::image_drm_format_modifier::Device::new(&instance, &device);
        let video_queue_inst = ash::khr::video_queue::Instance::new(&entry, &instance);
        let video_queue = ash::khr::video_queue::Device::new(&instance, &device);
        let video_encode = ash::khr::video_encode_queue::Device::new(&instance, &device);

        Ok(Arc::new(Self {
            _entry: entry,
            instance,
            physical_device,
            device,
            memory_props,
            compute_family,
            compute_queue,
            compute_pool,
            encode_family,
            encode_queue,
            encode_pool,
            encode_query_status_support,
            ext_mem_fd,
            drm_mod,
            video_queue_inst,
            video_queue,
            video_encode,
            slots: Vec::new(),
        }))
    }

    pub fn find_memory_type(
        &self,
        type_bits: u32,
        required: vk::MemoryPropertyFlags,
    ) -> Option<u32> {
        for i in 0..self.memory_props.memory_type_count {
            let mask = 1u32 << i;
            let flags = self.memory_props.memory_types[i as usize].property_flags;
            if (type_bits & mask) != 0 && flags.contains(required) {
                return Some(i);
            }
        }
        None
    }

    /// Allocate `count` DMA-BUF-backed sampled `VkImage`s compatible with `constraints`
    /// and export them as owned file descriptors for the Wayland compositor.
    pub fn allocate_dmabuf_ring(
        &mut self,
        constraints: &DmabufConstraints,
        count: u32,
    ) -> anyhow::Result<Vec<ExportedDmabuf>> {
        let (fourcc, vk_format, modifiers) =
            self.pick_dmabuf_format(&constraints.formats, constraints.width, constraints.height)?;
        let mut exported = Vec::with_capacity(count as usize);

        for id in 0..count {
            let (slot, item) =
                self.allocate_one_dmabuf(id, constraints, fourcc, vk_format, &modifiers)?;
            self.slots.push(slot);
            exported.push(item);
        }

        Ok(exported)
    }

    fn allocate_one_dmabuf(
        &self,
        id: u32,
        constraints: &DmabufConstraints,
        fourcc: u32,
        vk_format: vk::Format,
        modifiers: &[u64],
    ) -> anyhow::Result<(DmabufSlot, ExportedDmabuf)> {
        let mut mod_list =
            vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(modifiers);
        let mut ext_info = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let img_info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk_format)
            .extent(vk::Extent3D {
                width: constraints.width,
                height: constraints.height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut mod_list)
            .push_next(&mut ext_info);

        let image = unsafe { self.device.create_image(&img_info, None) }
            .context("creating DMA-BUF VkImage")?;
        let mut memory = vk::DeviceMemory::null();
        let mut view = vk::ImageView::null();

        let result: anyhow::Result<(u64, OwnedFd, DmabufPlaneMeta)> = (|| {
            let mem_req = unsafe { self.device.get_image_memory_requirements(image) };
            let mem_type = self
                .find_memory_type(
                    mem_req.memory_type_bits,
                    vk::MemoryPropertyFlags::DEVICE_LOCAL,
                )
                .or_else(|| {
                    self.find_memory_type(
                        mem_req.memory_type_bits,
                        vk::MemoryPropertyFlags::empty(),
                    )
                })
                .context("no compatible Vulkan memory type for DMA-BUF image")?;

            let mut export_info = vk::ExportMemoryAllocateInfo::default()
                .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
            let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
            let alloc_info = vk::MemoryAllocateInfo::default()
                .allocation_size(mem_req.size)
                .memory_type_index(mem_type)
                .push_next(&mut export_info)
                .push_next(&mut dedicated);

            memory = unsafe { self.device.allocate_memory(&alloc_info, None) }
                .context("allocating DMA-BUF VkDeviceMemory")?;
            unsafe { self.device.bind_image_memory(image, memory, 0) }
                .context("binding DMA-BUF image memory")?;

            let mut mod_props = vk::ImageDrmFormatModifierPropertiesEXT::default();
            unsafe {
                self.drm_mod
                    .get_image_drm_format_modifier_properties(image, &mut mod_props)
            }
            .context("querying chosen DRM format modifier")?;

            let layout = unsafe {
                self.device.get_image_subresource_layout(
                    image,
                    vk::ImageSubresource {
                        aspect_mask: vk::ImageAspectFlags::MEMORY_PLANE_0_EXT,
                        mip_level: 0,
                        array_layer: 0,
                    },
                )
            };
            let offset =
                u32::try_from(layout.offset).context("DMA-BUF plane offset exceeds u32")?;
            let stride =
                u32::try_from(layout.row_pitch).context("DMA-BUF plane stride exceeds u32")?;

            // Transition once from UNDEFINED to GENERAL and release ownership to
            // VK_QUEUE_FAMILY_EXTERNAL before exporting to the compositor.
            self.release_dmabuf_to_external(image)?;

            let fd_info = vk::MemoryGetFdInfoKHR::default()
                .memory(memory)
                .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
            let raw_fd = unsafe { self.ext_mem_fd.get_memory_fd(&fd_info) }
                .context("exporting DMA-BUF file descriptor")?;
            let owned_fd: OwnedFd = unsafe { std::os::fd::FromRawFd::from_raw_fd(raw_fd) };

            let view_info = vk::ImageViewCreateInfo::default()
                .image(image)
                .view_type(vk::ImageViewType::TYPE_2D)
                .format(vk_format)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                });
            view = unsafe { self.device.create_image_view(&view_info, None) }
                .context("creating DMA-BUF VkImageView")?;

            Ok((
                mod_props.drm_format_modifier,
                owned_fd,
                DmabufPlaneMeta { offset, stride },
            ))
        })();

        let (modifier, owned_fd, plane_meta) = match result {
            Ok(v) => v,
            Err(err) => {
                unsafe {
                    if view != vk::ImageView::null() {
                        self.device.destroy_image_view(view, None);
                    }
                    self.device.destroy_image(image, None);
                    if memory != vk::DeviceMemory::null() {
                        self.device.free_memory(memory, None);
                    }
                }
                return Err(err);
            }
        };

        Ok((
            DmabufSlot {
                id,
                image,
                view,
                memory,
            },
            ExportedDmabuf {
                id,
                width: constraints.width,
                height: constraints.height,
                fourcc,
                modifier,
                planes: vec![(owned_fd, plane_meta)],
            },
        ))
    }

    fn release_dmabuf_to_external(&self, image: vk::Image) -> anyhow::Result<()> {
        let alloc = vk::CommandBufferAllocateInfo::default()
            .command_pool(self.compute_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let cmd = unsafe { self.device.allocate_command_buffers(&alloc) }
            .context("allocating DMA-BUF release command buffer")?[0];
        let fence = unsafe {
            self.device
                .create_fence(&vk::FenceCreateInfo::default(), None)
        }
        .context("creating DMA-BUF release fence");
        let fence = match fence {
            Ok(f) => f,
            Err(err) => {
                unsafe { self.device.free_command_buffers(self.compute_pool, &[cmd]) };
                return Err(err);
            }
        };

        let run_res = (|| -> anyhow::Result<()> {
            let begin = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            unsafe { self.device.begin_command_buffer(cmd, &begin) }?;
            let barrier = [vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::TOP_OF_PIPE)
                .src_access_mask(vk::AccessFlags2::NONE)
                .dst_stage_mask(vk::PipelineStageFlags2::BOTTOM_OF_PIPE)
                .dst_access_mask(vk::AccessFlags2::NONE)
                .old_layout(vk::ImageLayout::UNDEFINED)
                .new_layout(vk::ImageLayout::GENERAL)
                .src_queue_family_index(self.compute_family)
                .dst_queue_family_index(vk::QUEUE_FAMILY_EXTERNAL)
                .image(image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                })];
            let dep = vk::DependencyInfo::default().image_memory_barriers(&barrier);
            unsafe {
                self.device.cmd_pipeline_barrier2(cmd, &dep);
                self.device.end_command_buffer(cmd)?;
            }
            let submit = vk::SubmitInfo::default().command_buffers(std::slice::from_ref(&cmd));
            unsafe {
                self.device
                    .queue_submit(self.compute_queue, &[submit], fence)
                    .context("submitting initial DMA-BUF external release")?;
                self.device
                    .wait_for_fences(&[fence], true, 5_000_000_000)
                    .context("waiting for initial DMA-BUF external release")?;
            }
            Ok(())
        })();

        unsafe {
            self.device.destroy_fence(fence, None);
            self.device.free_command_buffers(self.compute_pool, &[cmd]);
        }
        run_res
    }

    pub fn slot(&self, buffer_id: u32) -> anyhow::Result<&DmabufSlot> {
        self.slots
            .iter()
            .find(|s| s.id == buffer_id)
            .with_context(|| format!("unknown Vulkan DMA-BUF slot {buffer_id}"))
    }

    fn pick_dmabuf_format(
        &self,
        offered: &[DmabufFormat],
        width: u32,
        height: u32,
    ) -> anyhow::Result<(u32, vk::Format, Vec<u64>)> {
        const PREFERRED: &[(u32, vk::Format)] = &[
            (DRM_FORMAT_XRGB8888, vk::Format::B8G8R8A8_UNORM),
            (DRM_FORMAT_ARGB8888, vk::Format::B8G8R8A8_UNORM),
            (DRM_FORMAT_XBGR8888, vk::Format::R8G8B8A8_UNORM),
            (DRM_FORMAT_ABGR8888, vk::Format::R8G8B8A8_UNORM),
        ];

        for &(fourcc, vk_format) in PREFERRED {
            let Some(entry) = offered.iter().find(|f| f.fourcc == fourcc) else {
                continue;
            };
            let vk_mods: Vec<u64> = self
                .query_supported_modifiers(vk_format)
                .into_iter()
                .filter(|&m| self.is_modifier_exportable(vk_format, m, width, height))
                .collect();
            if vk_mods.is_empty() {
                continue;
            }
            let explicit_offered: Vec<u64> = entry
                .modifiers
                .iter()
                .copied()
                .filter(|&m| m != DRM_FORMAT_MOD_INVALID)
                .collect();
            let intersects: Vec<u64> = if !explicit_offered.is_empty() {
                let matched: Vec<u64> = vk_mods
                    .into_iter()
                    .filter(|m| explicit_offered.contains(m))
                    .collect();
                let tiled: Vec<u64> = matched
                    .iter()
                    .copied()
                    .filter(|&m| m != DRM_FORMAT_MOD_LINEAR)
                    .collect();
                if !tiled.is_empty() { tiled } else { matched }
            } else if vk_mods.contains(&DRM_FORMAT_MOD_LINEAR) {
                // zwlr-screencopy advertises only DRM_FORMAT_MOD_INVALID; prefer
                // linear for maximum cross-compositor compatibility.
                vec![DRM_FORMAT_MOD_LINEAR]
            } else {
                vk_mods
            };
            if !intersects.is_empty() {
                return Ok((fourcc, vk_format, intersects));
            }
        }
        bail!(
            "no mutually supported single-plane DMA-BUF format/modifier found between compositor and Vulkan"
        )
    }

    fn is_modifier_exportable(
        &self,
        format: vk::Format,
        modifier: u64,
        width: u32,
        height: u32,
    ) -> bool {
        let mut mod_info = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
            .drm_format_modifier(modifier)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let mut ext_info = vk::PhysicalDeviceExternalImageFormatInfo::default()
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let info = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(format)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .push_next(&mut mod_info)
            .push_next(&mut ext_info);
        let mut ext_props = vk::ExternalImageFormatProperties::default();
        let mut props = vk::ImageFormatProperties2::default().push_next(&mut ext_props);
        let ok = unsafe {
            self.instance.get_physical_device_image_format_properties2(
                self.physical_device,
                &info,
                &mut props,
            )
        }
        .is_ok();
        let max_extent = props.image_format_properties.max_extent;
        let exportable = ext_props
            .external_memory_properties
            .external_memory_features
            .contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE);
        ok && exportable && max_extent.width >= width && max_extent.height >= height
    }

    fn query_supported_modifiers(&self, format: vk::Format) -> Vec<u64> {
        let mut count_list = vk::DrmFormatModifierPropertiesListEXT::default();
        let mut props2 = vk::FormatProperties2::default().push_next(&mut count_list);
        unsafe {
            self.instance.get_physical_device_format_properties2(
                self.physical_device,
                format,
                &mut props2,
            );
        }
        let count = count_list.drm_format_modifier_count as usize;
        if count == 0 {
            return Vec::new();
        }
        let mut raw = vec![vk::DrmFormatModifierPropertiesEXT::default(); count];
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default()
            .drm_format_modifier_properties(&mut raw);
        let mut props2 = vk::FormatProperties2::default().push_next(&mut list);
        unsafe {
            self.instance.get_physical_device_format_properties2(
                self.physical_device,
                format,
                &mut props2,
            );
        }
        raw.into_iter()
            .filter(|p| {
                p.drm_format_modifier_plane_count == 1
                    && p.drm_format_modifier_tiling_features
                        .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE)
                    && p.drm_format_modifier_tiling_features
                        .contains(vk::FormatFeatureFlags::COLOR_ATTACHMENT)
            })
            .map(|p| p.drm_format_modifier)
            .collect()
    }
}

impl Drop for VulkanContext {
    fn drop(&mut self) {
        unsafe {
            if let Err(err) = self.device.device_wait_idle() {
                eprintln!("[shotori] Vulkan wait_idle on context drop failed: {err}");
            }
            for slot in self.slots.drain(..) {
                self.device.destroy_image_view(slot.view, None);
                self.device.destroy_image(slot.image, None);
                self.device.free_memory(slot.memory, None);
            }
            self.device.destroy_command_pool(self.compute_pool, None);
            self.device.destroy_command_pool(self.encode_pool, None);
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

fn create_cmd_pool(device: &ash::Device, queue_family: u32) -> anyhow::Result<vk::CommandPool> {
    let info = vk::CommandPoolCreateInfo::default()
        .queue_family_index(queue_family)
        .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER);
    unsafe { device.create_command_pool(&info, None) }.context("creating Vulkan command pool")
}

fn has_extension(exts: &[vk::ExtensionProperties], target: &CStr) -> bool {
    exts.iter().any(|e| {
        let name = unsafe { CStr::from_ptr(e.extension_name.as_ptr()) };
        name == target
    })
}

fn matches_drm_device(instance: &ash::Instance, pd: vk::PhysicalDevice, dev_t: u64) -> bool {
    let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
    let mut props2 = vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
    unsafe { instance.get_physical_device_properties2(pd, &mut props2) };
    let major = ((dev_t >> 8) & 0x0fff) | ((dev_t >> 32) & !0x0fff);
    let minor = (dev_t & 0xff) | ((dev_t >> 12) & !0xff);
    let primary_match = drm.has_primary == vk::TRUE
        && drm.primary_major as u64 == major
        && drm.primary_minor as u64 == minor;
    let render_match = drm.has_render == vk::TRUE
        && drm.render_major as u64 == major
        && drm.render_minor as u64 == minor;
    primary_match || render_match
}

fn find_queue_families(
    instance: &ash::Instance,
    pd: vk::PhysicalDevice,
) -> Option<(u32, u32, bool)> {
    let count = unsafe { instance.get_physical_device_queue_family_properties2_len(pd) };
    let mut video_props = vec![vk::QueueFamilyVideoPropertiesKHR::default(); count];
    let mut query_status_props =
        vec![vk::QueueFamilyQueryResultStatusPropertiesKHR::default(); count];
    let mut props: Vec<vk::QueueFamilyProperties2<'_>> = video_props
        .iter_mut()
        .zip(query_status_props.iter_mut())
        .map(|(vp, qs)| {
            vk::QueueFamilyProperties2::default()
                .push_next(vp)
                .push_next(qs)
        })
        .collect();
    unsafe { instance.get_physical_device_queue_family_properties2(pd, &mut props) };
    let queue_flags: Vec<vk::QueueFlags> = props
        .iter()
        .map(|p| p.queue_family_properties.queue_flags)
        .collect();
    drop(props);

    let mut compute = None;
    let mut encode = None;
    let mut query_status_support = false;
    for (idx, flags) in queue_flags.into_iter().enumerate() {
        if compute.is_none()
            && flags.contains(vk::QueueFlags::COMPUTE)
            && flags.contains(vk::QueueFlags::TRANSFER)
        {
            compute = Some(idx as u32);
        }
        if encode.is_none()
            && flags.contains(vk::QueueFlags::VIDEO_ENCODE_KHR)
            && video_props[idx]
                .video_codec_operations
                .contains(vk::VideoCodecOperationFlagsKHR::ENCODE_H264)
        {
            encode = Some(idx as u32);
            query_status_support = query_status_props[idx].query_result_status_support == vk::TRUE;
        }
    }
    Some((compute?, encode?, query_status_support))
}

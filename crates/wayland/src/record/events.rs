//! Protocol events update the current constraint batch and pending capture.
//! Buffer ownership and retries remain with the source in `record.rs`.

use super::{
    DmabufFormat, ExtFailure, OutputEntry, Transform, WaylandState, ext_image_capture_source_v1,
    ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1,
    ext_image_copy_capture_session_v1, ext_output_image_capture_source_manager_v1, presentation_ns,
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1, zwp_linux_buffer_params_v1,
    zwp_linux_dmabuf_v1, zxdg_output_manager_v1,
};
use crate::capture::transform_from_wayland;
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::xdg_output::zv1::client::zxdg_output_v1;

fn parse_dev_t(bytes: &[u8]) -> Option<u64> {
    match bytes.len() {
        8 => Some(u64::from_ne_bytes(bytes.try_into().ok()?)),
        4 => Some(u64::from(u32::from_ne_bytes(bytes.try_into().ok()?))),
        _ => None,
    }
}

impl WaylandState {
    fn begin_constraint_update(&mut self) {
        if self.ext_done {
            self.ext_formats.clear();
            self.ext_done = false;
        }
    }

    fn add_format(&mut self, fourcc: u32, modifiers: &[u8]) {
        self.begin_constraint_update();
        let (words, trailing) = modifiers.as_chunks::<8>();
        if !trailing.is_empty() {
            // A partial word cannot describe a usable modifier. In particular
            // it must not become an empty list that accepts any modifier.
            eprintln!("[shotori] recording: incomplete DMA-BUF modifiers for format {fourcc:#x}");
            return;
        }
        let mods = words.iter().copied().map(u64::from_ne_bytes);
        if let Some(existing) = self.ext_formats.iter_mut().find(|f| f.fourcc == fourcc) {
            existing.modifiers.extend(mods);
        } else {
            self.ext_formats.push(DmabufFormat {
                fourcc,
                modifiers: mods.collect(),
            });
        }
    }
}

macro_rules! noop_dispatch {
    ($($t:ty),* $(,)?) => { $(
        impl Dispatch<$t, ()> for WaylandState {
            fn event(
                _: &mut Self,
                _: &$t,
                _: <$t as Proxy>::Event,
                _: &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {}
        }
    )* };
}

noop_dispatch!(
    wl_buffer::WlBuffer,
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
    zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1,
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
    ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
);

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "zxdg_output_manager_v1" => {
                state.xdg_manager = Some(registry.bind(name, version.min(3), qh, ()));
            }
            "zwp_linux_dmabuf_v1" => {
                let v = version.min(5);
                if v >= 2 {
                    state.dmabuf_version = v;
                    state.dmabuf = Some(registry.bind(name, v, qh, ()));
                }
            }
            "ext_output_image_capture_source_manager_v1" => {
                state.ext_source_mgr = Some(registry.bind(name, version.min(1), qh, ()));
            }
            "ext_image_copy_capture_manager_v1" => {
                state.ext_capture_mgr = Some(registry.bind(name, version.min(1), qh, ()));
            }
            "zwlr_screencopy_manager_v1" => {
                let v = version.min(3);
                state.wlr_version = v;
                state.wlr_screencopy = Some(registry.bind(name, v, qh, ()));
            }
            "wl_output" => {
                let output = registry.bind(name, version.min(4), qh, state.outputs.len());
                state.outputs.push(OutputEntry {
                    output,
                    name: String::new(),
                    logical_size: None,
                    transform: Transform::Normal,
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for WaylandState {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.get_mut(*idx) else {
            return;
        };
        match event {
            wl_output::Event::Name { name } => {
                crate::capture::record_name(&mut o.name, name, true);
            }
            wl_output::Event::Geometry { transform, .. } => {
                o.transform = transform
                    .into_result()
                    .map(transform_from_wayland)
                    .unwrap_or(Transform::Normal);
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for WaylandState {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.get_mut(*idx) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::Name { name } => {
                crate::capture::record_name(&mut o.name, name, false);
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                o.logical_size = Some((width, height));
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1, ()>
    for WaylandState
{
    fn event(
        state: &mut Self,
        _: &ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
        event: ext_image_copy_capture_session_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                state.begin_constraint_update();
                state.ext_buf_size = Some((width, height));
            }
            ext_image_copy_capture_session_v1::Event::DmabufDevice { device } => {
                state.begin_constraint_update();
                state.ext_device = parse_dev_t(&device);
            }
            ext_image_copy_capture_session_v1::Event::DmabufFormat { format, modifiers } => {
                state.add_format(format, &modifiers);
            }
            ext_image_copy_capture_session_v1::Event::Done => {
                state.ext_done = true;
            }
            ext_image_copy_capture_session_v1::Event::Stopped => {
                state.ext_stopped = true;
            }
            _ => {}
        }
    }
}

impl Dispatch<ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
        event: ext_image_copy_capture_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(f) = state.ext_frame.as_mut() else {
            return;
        };
        match event {
            ext_image_copy_capture_frame_v1::Event::Transform { transform } => {
                f.transform = transform
                    .into_result()
                    .map(transform_from_wayland)
                    .unwrap_or(Transform::Normal);
            }
            ext_image_copy_capture_frame_v1::Event::PresentationTime {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                f.pts_ns = presentation_ns(tv_sec_hi, tv_sec_lo, tv_nsec);
            }
            ext_image_copy_capture_frame_v1::Event::Ready => {
                f.ready = true;
            }
            ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                f.failed = Some(match reason.into_result() {
                    Ok(ext_image_copy_capture_frame_v1::FailureReason::Stopped) => {
                        ExtFailure::Stopped
                    }
                    Ok(ext_image_copy_capture_frame_v1::FailureReason::BufferConstraints) => {
                        ExtFailure::ConstraintsChanged
                    }
                    _ => ExtFailure::Retryable,
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        _: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(f) = state.wlr_frame.as_mut() else {
            return;
        };
        match event {
            zwlr_screencopy_frame_v1::Event::LinuxDmabuf {
                format,
                width,
                height,
            } => {
                f.dmabuf = Some((format, width, height));
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                f.buffer_done = true;
            }
            zwlr_screencopy_frame_v1::Event::Flags { flags } => {
                f.y_invert = flags
                    .into_result()
                    .is_ok_and(|fl| fl.contains(zwlr_screencopy_frame_v1::Flags::YInvert));
            }
            zwlr_screencopy_frame_v1::Event::Ready {
                tv_sec_hi,
                tv_sec_lo,
                tv_nsec,
            } => {
                f.pts_ns = presentation_ns(tv_sec_hi, tv_sec_lo, tv_nsec);
                f.ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                f.failed = true;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constraint_updates_skip_partial_modifiers_without_losing_valid_offers() {
        let mut state = WaylandState::default();
        state.add_format(7, &2u64.to_ne_bytes());
        state.add_format(8, &[0; 3]);
        state.add_format(7, &[1; 9]);
        state.add_format(7, &4u64.to_ne_bytes());
        assert_eq!(state.ext_formats.len(), 1);
        assert_eq!(state.ext_formats[0].modifiers, [2, 4]);

        state.ext_done = true;
        state.add_format(1, &[0; 7]);
        assert!(!state.ext_done);
        assert!(state.ext_formats.is_empty());
        state.add_format(2, &3u64.to_ne_bytes());
        assert_eq!(state.ext_formats.len(), 1);
        assert_eq!(state.ext_formats[0].fourcc, 2);
    }

    #[test]
    fn native_device_ids_accept_only_complete_words() {
        assert_eq!(parse_dev_t(&42u32.to_ne_bytes()), Some(42));
        assert_eq!(parse_dev_t(&u64::MAX.to_ne_bytes()), Some(u64::MAX));
        for invalid in [&[][..], &[0; 3], &[0; 7], &[0; 9]] {
            assert_eq!(parse_dev_t(invalid), None);
        }
    }
}

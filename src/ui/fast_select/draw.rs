//! Immutable SHM pixels and synchronized subsurfaces. Pointer motion only
//! changes logical destinations, never repaints or remaps the screenshot.
use super::State;
use crate::model::placement::round_px;
use crate::platform::capture::Capture;
use crate::ui::theme;
use anyhow::{Context, ensure};
use gpui_kit::{Bounds, Pixels, point, px, size};
use std::os::fd::AsFd;
use wayland_client::{
    QueueHandle,
    protocol::{
        wl_buffer::WlBuffer,
        wl_compositor::WlCompositor,
        wl_shm::{Format, WlShm},
        wl_subcompositor::WlSubcompositor,
        wl_subsurface::WlSubsurface,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};

struct Strip {
    surface: WlSurface,
    role: WlSubsurface,
    viewport: WpViewport,
    pixel: WlBuffer,
}

pub(super) struct Scene {
    background: WlSurface,
    strips: Vec<Strip>,
    badge: super::badge::Badge,
    scale: (f64, f64),
}

// wl_shm ARGB8888 is premultiplied, theme colors are straight RGBA.
pub(super) fn pixel(color: u32) -> [u8; 4] {
    let [r, g, b, a] = color.to_be_bytes();
    let mul = |v: u8| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
    u32::from_be_bytes([a, mul(r), mul(g), mul(b)]).to_ne_bytes()
}

// wlroots Vulkan blends subsurfaces in linear light. A translucent
// black strip over #345678 measured #243c54 instead of gpui's #172736.
// Blend the background once in the same byte space as gpui, then expose
// a viewport of the immutable undimmed buffer as the selection moves.
fn dimmed([r, g, b, _]: [u8; 4], [dr, dg, db, a]: [u8; 4]) -> [u8; 4] {
    let blend = |channel: u8, tint: u8| {
        let alpha = u16::from(a);
        ((u16::from(channel) * (255 - alpha) + u16::from(tint) * alpha + 127) / 255) as u8
    };
    u32::from_be_bytes([255, blend(r, dr), blend(g, dg), blend(b, db)]).to_ne_bytes()
}

impl Scene {
    pub(super) fn new(
        c: &Capture,
        background: WlSurface,
        globals: &wayland_client::globals::GlobalList,
        q: &QueueHandle<State>,
        width: i32,
        height: i32,
    ) -> anyhow::Result<Self> {
        let shm: WlShm = globals.bind(q, 1..=1, ())?;
        let comp: WlCompositor = globals.bind(q, 1..=1, ())?;
        let subs: WlSubcompositor = globals.bind(q, 1..=1, ())?;
        let vp: WpViewporter = globals.bind(q, 1..=1, ())?;
        let stride = i32::try_from(c.width)?
            .checked_mul(4)
            .context("invalid stride")?;
        let bytes = stride
            .checked_mul(i32::try_from(c.height)?)
            .context("frame too large")?;
        ensure!(
            bytes > 0 && c.rgba.len() == bytes as usize,
            "invalid capture"
        );
        let colors = bytes.checked_mul(2).context("frames too large")?;
        let len = colors.checked_add(8).context("SHM pool too large")?;
        let file = super::shm_file()?;
        file.set_len(len as u64)?;
        // SAFETY: private memfd. No other writer or reader exists
        // until after this mapping is dropped and the pool is exported.
        let mut data = unsafe { memmap2::MmapMut::map_mut(&file)? };
        let theme = theme::c();
        let dim = theme.dim().to_be_bytes();
        let (dark, rest) = data.split_at_mut(bytes as usize);
        let (clear, ink) = rest.split_at_mut(bytes as usize);
        for ((dst, original), src) in dark
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(clear.as_chunks_mut::<4>().0)
            .zip(c.rgba.as_chunks::<4>().0)
        {
            *dst = dimmed(*src, dim);
            *original = u32::from_be_bytes([255, src[0], src[1], src[2]]).to_ne_bytes();
        }
        ink[..4].copy_from_slice(&pixel(0x00000040));
        ink[4..].copy_from_slice(&pixel(theme.accent));
        drop(data);
        let pool = shm.create_pool(file.as_fd(), len, q, ());
        let image = pool.create_buffer(
            0,
            stride / 4,
            c.height as i32,
            stride,
            Format::Xrgb8888,
            q,
            (),
        );
        vp.get_viewport(&background, q, ())
            .set_destination(width, height);
        background.attach(Some(&image), 0, 0);
        background.damage(0, 0, width, height);
        let empty = comp.create_region(q, ());
        let mut strips = Vec::new();
        for i in 0..9 {
            let surface = comp.create_surface(q, ());
            surface.set_input_region(Some(&empty));
            let role = subs.get_subsurface(&surface, &background, q, ());
            let viewport = vp.get_viewport(&surface, q, ());
            let pixel = if i == 0 {
                pool.create_buffer(
                    bytes,
                    stride / 4,
                    c.height as i32,
                    stride,
                    Format::Xrgb8888,
                    q,
                    (),
                )
            } else {
                pool.create_buffer(
                    colors + if i <= 4 { 0 } else { 4 },
                    1,
                    1,
                    4,
                    Format::Argb8888,
                    q,
                    (),
                )
            };
            strips.push(Strip {
                surface,
                role,
                viewport,
                pixel,
            });
        }
        let surface = comp.create_surface(q, ());
        surface.set_input_region(Some(&empty));
        let role = subs.get_subsurface(&surface, &background, q, ());
        let viewport = vp.get_viewport(&surface, q, ());
        let badge = super::badge::Badge::new(c, surface, role, viewport, shm)?;
        empty.destroy();
        pool.destroy();
        Ok(Self {
            background,
            strips,
            badge,
            scale: (
                f64::from(c.width) / f64::from(width),
                f64::from(c.height) / f64::from(height),
            ),
        })
    }

    pub(super) fn paint(
        &self,
        selection: Option<Bounds<Pixels>>,
        hover: Option<Bounds<Pixels>>,
        q: &QueueHandle<State>,
    ) {
        let clear = selection.map(round_px).unwrap_or_default();
        let rect = hover.map(round_px).unwrap_or(clear);
        let mut edges = [Bounds::default(); 8];
        if rect.size.width >= px(1.) && rect.size.height >= px(1.) {
            for (chunk, pad) in edges
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip([px(1.), px(0.)])
            {
                let (l, t, w, h) = (
                    rect.left() - pad,
                    rect.top() - pad,
                    rect.size.width + pad * 2.,
                    rect.size.height + pad * 2.,
                );
                let one = px(1.);
                *chunk = [
                    Bounds::new(point(l, t), size(w, one)),
                    Bounds::new(point(l, t + h - one), size(w, one)),
                    Bounds::new(point(l, t), size(one, h)),
                    Bounds::new(point(l + w - one, t), size(one, h)),
                ];
            }
        }
        let source = |v: Pixels, scale: f64| (f64::from(f32::from(v)) * scale).round();
        if clear.size.width >= px(1.) && clear.size.height >= px(1.) {
            let (sx, sy) = self.scale;
            let (x, y) = (source(clear.left(), sx), source(clear.top(), sy));
            self.strips[0].viewport.set_source(
                x,
                y,
                source(clear.right(), sx) - x,
                source(clear.bottom(), sy) - y,
            );
        }
        for (strip, b) in self.strips.iter().zip(std::iter::once(clear).chain(edges)) {
            let (w, h) = (
                f32::from(b.size.width) as i32,
                f32::from(b.size.height) as i32,
            );
            if w > 0 && h > 0 {
                strip
                    .role
                    .set_position(f32::from(b.left()) as i32, f32::from(b.top()) as i32);
                strip.viewport.set_destination(w, h);
                strip.surface.attach(Some(&strip.pixel), 0, 0);
                strip.surface.damage(0, 0, w, h);
            } else {
                strip.surface.attach(None, 0, 0);
            }
            strip.surface.commit();
        }
        if let Err(err) = self.badge.paint(clear, q) {
            eprintln!("[shotori] preview size label: {err:#}");
        }
        self.background.commit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_dim_matches_editor_bytes() {
        let input = [52, 86, 120, 255];
        assert_eq!(
            u32::from_ne_bytes(dimmed(input, [0, 0, 0, 140])),
            0xff172736
        );
        assert_eq!(
            u32::from_ne_bytes(dimmed(input, [12, 34, 56, 255])),
            0xff0c2238
        );
    }
    #[test]
    fn shm_pixels_are_premultiplied() {
        assert_eq!(u32::from_ne_bytes(pixel(0xff800080)), 0x80804000);
        assert_eq!(pixel(0xffffff00), [0; 4]);
    }
}

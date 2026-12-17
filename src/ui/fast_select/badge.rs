//! Only the small dimensions chip needs new pixels while dragging.
//! The same size formatter and label anchor drive the editor HUD.
use super::{State, draw::pixel};
use crate::{
    model::{
        placement::{LABEL_H, label_anchor},
        settings::{SizeLabelMode, current},
    },
    platform::capture::Capture,
    ui::{hud::format_size_label, theme},
};
use ab_glyph::{Font, FontRef, ScaleFont};
use gpui_kit::{Bounds, Pixels, Point, Size, point, px, size};
use std::{io::Write, os::fd::AsFd};
use wayland_client::{
    QueueHandle,
    protocol::{
        wl_shm::{Format, WlShm},
        wl_subsurface::WlSubsurface,
        wl_surface::WlSurface,
    },
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;

pub(super) struct Badge {
    surface: WlSurface,
    role: WlSubsurface,
    viewport: WpViewport,
    shm: WlShm,
    screen: Size<Pixels>,
    origin: Point<Pixels>,
    mode: SizeLabelMode,
    scale: f32,
    font: FontRef<'static>,
}

impl Badge {
    pub(super) fn new(
        c: &Capture,
        surface: WlSurface,
        role: WlSubsurface,
        viewport: WpViewport,
        shm: WlShm,
    ) -> anyhow::Result<Self> {
        let (w, h) = c.logical_size_f32();
        Ok(Self {
            surface,
            role,
            viewport,
            shm,
            screen: size(px(w), px(h)),
            origin: point(px(c.logical_pos.0 as f32), px(c.logical_pos.1 as f32)),
            mode: current().capture().size_label,
            scale: c.display_scale(w),
            font: FontRef::try_from_slice(include_bytes!("../../../assets/Rubik-SemiBold.ttf"))?,
        })
    }

    pub(super) fn paint(&self, rect: Bounds<Pixels>, q: &QueueHandle<State>) -> anyhow::Result<()> {
        if rect.size.width < px(1.) || rect.size.height < px(1.) {
            self.surface.attach(None, 0, 0);
            self.surface.commit();
            return Ok(());
        }
        let Some(text) =
            format_size_label(self.mode, rect.size, rect.origin + self.origin, self.scale)
        else {
            return Ok(());
        };
        let (width, data) = raster(&self.font, &text);
        let height = LABEL_H as i32 * 2;
        let mut file = super::shm_file()?;
        file.write_all(data.as_flattened())?;
        let pool = self
            .shm
            .create_pool(file.as_fd(), width * height * 4, q, ());
        let buffer = pool.create_buffer(0, width, height, width * 4, Format::Argb8888, q, ());
        pool.destroy();
        let (_, y) = label_anchor(&rect, self.screen);
        let w = width / 2;
        let x = f32::from(rect.center().x).round() as i32 - w / 2;
        self.role.set_position(
            x.clamp(0, (f32::from(self.screen.width) as i32 - w).max(0)),
            y as i32,
        );
        self.viewport.set_destination(w, height / 2);
        self.surface.attach(Some(&buffer), 0, 0);
        self.surface.damage(0, 0, w, height / 2);
        self.surface.commit();
        buffer.destroy();
        Ok(())
    }
}

fn raster(font: &FontRef<'_>, text: &str) -> (i32, Vec<[u8; 4]>) {
    let font = font.as_scaled(26.);
    let mut x = 20.;
    let mut glyphs = Vec::new();
    let h = LABEL_H as i32 * 2;
    for ch in text.chars() {
        let id = font.glyph_id(ch);
        let pos = ab_glyph::point(x, (h as f32 - font.height()) * 0.5 + font.ascent());
        if let Some(glyph) = font.outline_glyph(id.with_scale_and_position(font.scale(), pos)) {
            glyphs.push(glyph);
        }
        x += font.h_advance(id);
    }
    let w = ((x + 20.) as i32 + 1) & !1;
    let t = theme::c();
    let bg = pixel(t.capsule_surface());
    let border = pixel(t.capsule_border());
    let fg = pixel(t.toolbar_text);
    let mut data = vec![[0; 4]; (w * h) as usize];
    for y in 0..h {
        for x in 0..w {
            let r = h / 2;
            let d = (x - x.clamp(r, w - r)).pow(2) + (y - r).pow(2);
            if d <= r * r {
                data[(y * w + x) as usize] = if d <= (r - 2).pow(2) { bg } else { border };
            }
        }
    }
    for glyph in glyphs {
        let min = glyph.px_bounds().min;
        glyph.draw(|x, y, a| {
            let (x, y) = (min.x as i32 + x as i32, min.y as i32 + y as i32);
            if (0..w).contains(&x) && (0..h).contains(&y) {
                let target = &mut data[(y * w + x) as usize];
                for (v, ink) in target.iter_mut().zip(fg) {
                    *v = (f32::from(*v) * (1. - a) + f32::from(ink) * a).round() as u8;
                }
            }
        });
    }
    (w, data)
}

//! Precision corner loupe rendered as a 1:1 device-pixel nearest-neighbor patch.
//!
//! GTK4's `ScaledTextureNode` (`ImageRendering::Pixelated`) renders at 1x logical
//! resolution and linearly upscales when `scale > 1.0`, blurring the magnified
//! checkerboard at both integer HiDPI (`2.0x`) and fractional (`1.5x`) scales.
//! Sampling the tiny loupe window directly into `(patch_w, patch_h)` physical
//! pixels lets every platform draw it via the plain 1:1 texture path with razor
//! sharp pixel blocks and zero GPU texture-size pressure even at `8x` zoom.

use std::sync::Arc;

use crate::capsule;
use geometry::{Pixels, Point};
use nsh_core::{element::ImageSrc, geometry::DevicePixels, geometry::Size, prelude::*};
use platform::capture::Capture;

/// Geometry linking logical overlay coordinates to the loupe's 1:1 physical
/// patch buffer and its magnified-pixel-wide crosshair arms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub(super) box_w: f32,
    pub(super) box_h: f32,
    pub(super) patch_w: u32,
    pub(super) patch_h: u32,
    pub(super) zoom_px: u32,
    scale_x: f32,
    scale_y: f32,
    cell_x: u32,
    cell_y: u32,
    pixel_w: f32,
    pixel_h: f32,
    center_x: f32,
    center_y: f32,
}

impl Layout {
    pub(super) fn new(
        logical_w: f32,
        logical_h: f32,
        physical_w: u32,
        physical_h: u32,
        side: f32,
        zoom: u8,
    ) -> Self {
        let cap_w = physical_w.max(1) as f32;
        let cap_h = physical_h.max(1) as f32;
        let logical_w = logical_w.max(1.);
        let logical_h = logical_h.max(1.);
        let scale_x = cap_w / logical_w;
        let scale_y = cap_h / logical_h;
        let zoom_px = u32::from(zoom.max(1));
        let patch_w = (side * scale_x).round().max(1.) as u32;
        let patch_h = (side * scale_y).round().max(1.) as u32;
        let box_w = patch_w as f32 / scale_x;
        let box_h = patch_h as f32 / scale_y;
        let cell_x = patch_w.saturating_sub(zoom_px) / 2;
        let cell_y = patch_h.saturating_sub(zoom_px) / 2;
        let pixel_w = zoom_px as f32 / scale_x;
        let pixel_h = zoom_px as f32 / scale_y;
        let center_x = cell_x as f32 / scale_x;
        let center_y = cell_y as f32 / scale_y;
        Self {
            box_w,
            box_h,
            patch_w,
            patch_h,
            zoom_px,
            scale_x,
            scale_y,
            cell_x,
            cell_y,
            pixel_w,
            pixel_h,
            center_x,
            center_y,
        }
    }

    /// Top-left offset in the infinitely zoomed capture (measured in loupe
    /// device pixels) that places `focus` on `[cell_x, cell_x + zoom_px)`.
    pub(super) fn shift(&self, focus: Point<Pixels>) -> (i32, i32) {
        let fx = f32::from(focus.x) * self.scale_x;
        let fy = f32::from(focus.y) * self.scale_y;
        let z = self.zoom_px as f32;
        (
            (fx * z).round() as i32 - self.cell_x as i32,
            (fy * z).round() as i32 - self.cell_y as i32,
        )
    }

    /// Nearest-neighbor sample `src_rgba` into a tightly packed
    /// `patch_w × patch_h` RGBA8 buffer at the given zoomed pixel `shift`.
    pub(super) fn sample_patch(
        &self,
        src_rgba: &[u8],
        src_w: u32,
        src_h: u32,
        shift: (i32, i32),
        fill_rgba: u32,
    ) -> Vec<u8> {
        let w = self.patch_w as usize;
        let h = self.patch_h as usize;
        let stride = w * 4;
        let mut out = vec![0u8; h * stride];
        let bg = fill_rgba.to_be_bytes();
        let z = self.zoom_px as i32;
        let src_w_i = src_w as i32;
        let src_h_i = src_h as i32;
        let src_row_stride = src_w as usize * 4;
        let mut prev_sy: Option<i32> = None;

        for dy in 0..h {
            let row_start = dy * stride;
            let sy = (dy as i32 + shift.1).div_euclid(z);
            if prev_sy == Some(sy) && dy > 0 {
                out.copy_within((dy - 1) * stride..row_start, row_start);
                continue;
            }
            prev_sy = Some(sy);

            if sy < 0 || sy >= src_h_i || src_w == 0 || src_h == 0 {
                for px_out in out[row_start..row_start + stride].as_chunks_mut::<4>().0 {
                    *px_out = bg;
                }
                continue;
            }

            let src_row = sy as usize * src_row_stride;
            let mut dx = 0;
            while dx < w {
                let zx = dx as i32 + shift.0;
                let sx = zx.div_euclid(z);
                let rem = zx.rem_euclid(z);
                let run = ((z - rem) as usize).min(w - dx);
                let color = if sx >= 0 && sx < src_w_i {
                    let off = src_row + sx as usize * 4;
                    match src_rgba.get(off..off + 4) {
                        Some(slice) => [slice[0], slice[1], slice[2], slice[3]],
                        None => bg,
                    }
                } else {
                    bg
                };
                let dst_start = row_start + dx * 4;
                let dst_end = dst_start + run * 4;
                for px_out in out[dst_start..dst_end].as_chunks_mut::<4>().0 {
                    *px_out = color;
                }
                dx += run;
            }
        }
        out
    }
}

struct Buffer(Arc<Vec<u8>>);
impl AsRef<[u8]> for Buffer {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}

type Key = (i32, i32, u32);

#[derive(Clone)]
struct Patch {
    key: Key,
    source: ImageSrc,
}

impl PartialEq for Patch {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Request {
    None,
    ClearBack(usize),
    Load(usize, Key),
}

/// Double-buffered slot tracker mirroring `canvas::preview::Backdrops` so fast
/// pointer drags coalesce into one in-flight texture load instead of canceling
/// every load until motion stops (issue #110).
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct State {
    keys: [Option<Key>; 2],
    front: usize,
    queued: Option<Key>,
}

impl State {
    fn request(&mut self, key: Key) -> Request {
        if self.keys[self.front] == Some(key) {
            let back = 1 - self.front;
            self.queued = None;
            return if self.keys[back].take().is_some() {
                Request::ClearBack(back)
            } else {
                Request::None
            };
        }
        if self.keys[self.front].is_none() {
            self.keys[self.front] = Some(key);
            self.queued = None;
            return Request::Load(self.front, key);
        }
        let back = 1 - self.front;
        if self.keys[back].is_none() {
            self.keys[back] = Some(key);
            self.queued = None;
            Request::Load(back, key)
        } else if self.keys[back] != Some(key) {
            self.queued = Some(key);
            Request::None
        } else {
            Request::None
        }
    }

    fn loaded(&mut self, index: usize, key: Key, success: bool) -> Option<(usize, Option<Key>)> {
        if index == self.front || self.keys[index] != Some(key) {
            return None;
        }
        if success {
            self.front = index;
        }
        let back = 1 - self.front;
        match self.queued.take() {
            Some(next) if self.keys[self.front] != Some(next) => {
                self.keys[back] = Some(next);
                Some((back, Some(next)))
            }
            _ => {
                self.keys[back] = None;
                Some((back, None))
            }
        }
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone)]
pub(super) struct Mounted {
    frame: Arc<Capture>,
    logical_w: f32,
    logical_h: f32,
    layout: Signal<Layout>,
    side: f32,
    fill_rgba: u32,
    visible: Signal<bool>,
    pos: Signal<[f32; 2]>,
    state: Signal<State>,
    slots: [Signal<Option<Patch>>; 2],
}

impl Mounted {
    pub(super) fn new(
        frame: Arc<Capture>,
        logical_w: f32,
        logical_h: f32,
        side: f32,
        zoom: u8,
        fill_rgba: u32,
    ) -> Self {
        let layout = Layout::new(logical_w, logical_h, frame.width, frame.height, side, zoom);
        Self {
            frame,
            logical_w,
            logical_h,
            layout: signal(layout),
            side,
            fill_rgba,
            visible: signal(false),
            pos: signal([0_f32; 2]),
            state: signal(State::default()),
            slots: std::array::from_fn(|_| signal(None)),
        }
    }

    fn layout_for(&self, zoom_px: u32) -> Layout {
        let current = self.layout.get_untracked();
        if current.zoom_px == zoom_px {
            current
        } else {
            Layout::new(
                self.logical_w,
                self.logical_h,
                self.frame.width,
                self.frame.height,
                self.side,
                zoom_px.min(u32::from(u8::MAX)) as u8,
            )
        }
    }

    fn make_patch(&self, key: Key) -> Patch {
        let layout = self.layout_for(key.2);
        let rgba = layout.sample_patch(
            &self.frame.rgba,
            self.frame.width,
            self.frame.height,
            (key.0, key.1),
            self.fill_rgba,
        );
        let source = ImageSrc::rgba(layout.patch_w, layout.patch_h, Buffer(Arc::new(rgba)));
        Patch { key, source }
    }

    pub(super) fn update(
        &self,
        loupe: Option<model::session::Loupe>,
        zoom: u8,
        logical_size: (f32, f32),
    ) {
        let mut layout = self.layout.get_untracked();
        let resolved_zoom = if zoom == 0 {
            layout.zoom_px as u8
        } else {
            zoom.clamp(
                model::settings::LOUPE_ZOOM_MIN,
                model::settings::LOUPE_ZOOM_MAX,
            )
        };
        if u32::from(resolved_zoom) != layout.zoom_px {
            layout = Layout::new(
                self.logical_w,
                self.logical_h,
                self.frame.width,
                self.frame.height,
                self.side,
                resolved_zoom,
            );
            self.layout.set(layout);
        }
        let Some(lens) = loupe else {
            if self.visible.get_untracked() {
                let mut state = self.state.get_untracked();
                state.clear();
                self.slots[0].set(None);
                self.slots[1].set(None);
                self.state.set(state);
                self.visible.set(false);
            }
            return;
        };
        let bounds = ui::hud::loupe_frame_sized(
            lens.focus,
            lens.outward,
            geometry::size(geometry::px(logical_size.0), geometry::px(logical_size.1)),
            self.side,
        );
        self.pos.set([bounds.left().into(), bounds.top().into()]);
        let shift = layout.shift(lens.focus);
        let key = (shift.0, shift.1, layout.zoom_px);
        let mut state = self.state.get_untracked();
        match state.request(key) {
            Request::None => {}
            Request::ClearBack(back) => {
                self.slots[back].set(None);
                self.state.set(state);
            }
            Request::Load(index, target) => {
                self.slots[index].set(Some(self.make_patch(target)));
                self.state.set(state);
            }
        }
        self.visible.set(true);
    }

    fn finish_load(&self, index: usize, key: Key, success: bool) {
        let mut state = self.state.get_untracked();
        let Some((back, next)) = state.loaded(index, key, success) else {
            return;
        };
        match next {
            Some(target) => self.slots[back].set(Some(self.make_patch(target))),
            None => self.slots[back].set(None),
        }
        self.state.set(state);
    }

    pub(super) fn render(&self) -> impl IntoElement {
        let c = ui::theme::c();
        let reticle = rgba(ui::theme::alpha(c.accent, 0x80));
        let mounted = self.clone();
        dynamic(move || {
            let m = mounted.clone();
            let base = m.layout.get_untracked();
            m.visible.get().then(|| {
                let mut root = view()
                    .absolute()
                    .left(move || px(m.pos.get()[0]))
                    .top(move || px(m.pos.get()[1]))
                    .w(px(base.box_w))
                    .h(px(base.box_h))
                    .rounded(px(capsule::CONTROL_RADIUS))
                    .overflow_hidden()
                    .bg(rgba(c.chip_bg));

                for index in 0..2 {
                    let slot_mounted = m.clone();
                    let slot = m.slots[index];
                    let state = m.state;
                    root = root.child(dynamic(move || {
                        let loaded_ok = slot_mounted.clone();
                        let loaded_err = slot_mounted.clone();
                        slot.get().map(|patch| {
                            let ok_key = patch.key;
                            let err_key = patch.key;
                            image(patch.source)
                                .absolute()
                                .left_0()
                                .top_0()
                                .w(px(base.box_w))
                                .h(px(base.box_h))
                                .object_fit(ResizeMode::Stretch)
                                .opacity(move || {
                                    if state.get().front == index {
                                        1_f32
                                    } else {
                                        0.
                                    }
                                })
                                .on_load(move |_: &Size<DevicePixels>| {
                                    loaded_ok.finish_load(index, ok_key, true);
                                })
                                .on_error(move |message: &str| {
                                    eprintln!("[shotori] loupe load failed: {message}");
                                    loaded_err.finish_load(index, err_key, false);
                                })
                        })
                    }));
                }

                // Four arms stop at the target pixel cell so the center pixel stays
                // unobstructed and the translucent arms never double-blend.
                let layout = m.layout;
                root.child(
                    view()
                        .absolute()
                        .left(move || px(layout.get().center_x))
                        .top_0()
                        .w(move || px(layout.get().pixel_w))
                        .h(move || px(layout.get().center_y))
                        .bg(reticle),
                )
                .child(
                    view()
                        .absolute()
                        .left(move || px(layout.get().center_x))
                        .top(move || {
                            let l = layout.get();
                            px(l.center_y + l.pixel_h)
                        })
                        .bottom_0()
                        .w(move || px(layout.get().pixel_w))
                        .bg(reticle),
                )
                .child(
                    view()
                        .absolute()
                        .left_0()
                        .top(move || px(layout.get().center_y))
                        .w(move || px(layout.get().center_x))
                        .h(move || px(layout.get().pixel_h))
                        .bg(reticle),
                )
                .child(
                    view()
                        .absolute()
                        .left(move || {
                            let l = layout.get();
                            px(l.center_x + l.pixel_w)
                        })
                        .right_0()
                        .top(move || px(layout.get().center_y))
                        .h(move || px(layout.get().pixel_h))
                        .bg(reticle),
                )
                // Compact zoom readout tucked in the bottom-right corner, clear of
                // the crosshair arms and center target pixel cell.
                .child(
                    view()
                        .absolute()
                        .right(px(5.))
                        .bottom(px(5.))
                        .px(px(5.))
                        .py(px(1.))
                        .rounded(px(4.))
                        .bg(rgba(c.capsule_sheet_surface()))
                        .child(
                            text(move || format!("{}×", layout.get().zoom_px))
                                .text_size(px(capsule::HINT))
                                .text_color(rgba(c.toolbar_text)),
                        ),
                )
                // Paint the border as an overlay so no 1px inset shifts child origins
                // relative to the device pixel grid on fractional scales.
                .child(
                    view()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w_full()
                        .h_full()
                        .rounded(px(capsule::CONTROL_RADIUS))
                        .border_1()
                        .border_color(rgba(c.accent)),
                )
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::px;

    fn pixel_at(buf: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
        let off = (y as usize * w as usize + x as usize) * 4;
        [buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]
    }

    #[test]
    fn layout_aligns_patch_and_magnified_cell_to_device_grid() {
        let eps = 1e-3;
        let logical_w = 1600.;
        let logical_h = 1000.;
        for scale in [1.0_f32, 1.25, 1.5, 1.6, 2.0] {
            let cap_w = (logical_w * scale).round() as u32;
            let cap_h = (logical_h * scale).round() as u32;
            let scale_x = cap_w as f32 / logical_w;
            let scale_y = cap_h as f32 / logical_h;
            for zoom in model::settings::LOUPE_ZOOM_MIN..=model::settings::LOUPE_ZOOM_MAX {
                for loupe_size in model::settings::LoupeSize::ALL {
                    let side = loupe_size.side_px();
                    let layout = Layout::new(logical_w, logical_h, cap_w, cap_h, side, zoom);

                    // Patch box matches exact integer physical dimensions.
                    assert!((layout.box_w * scale_x - layout.patch_w as f32).abs() < eps);
                    assert!((layout.box_h * scale_y - layout.patch_h as f32).abs() < eps);

                    // Arm thickness matches one magnified capture pixel (= zoom device px).
                    assert!((layout.pixel_w * scale_x - f32::from(zoom)).abs() < eps);
                    assert!((layout.pixel_h * scale_y - f32::from(zoom)).abs() < eps);

                    // Cell edges fall on exact integer device pixels within the patch.
                    assert!(layout.cell_x + layout.zoom_px <= layout.patch_w);
                    assert!(layout.cell_y + layout.zoom_px <= layout.patch_h);
                    assert!((layout.center_x * scale_x - layout.cell_x as f32).abs() < eps);
                    assert!((layout.center_y * scale_y - layout.cell_y as f32).abs() < eps);
                    assert!(
                        ((layout.center_x + layout.pixel_w) * scale_x
                            - (layout.cell_x + layout.zoom_px) as f32)
                            .abs()
                            < eps
                    );
                    assert!(
                        ((layout.center_y + layout.pixel_h) * scale_y
                            - (layout.cell_y + layout.zoom_px) as f32)
                            .abs()
                            < eps
                    );

                    // Integer physical focus pixels map cleanly to cell_x / cell_y.
                    for (px_x, px_y) in [(0_u32, 0_u32), (17, 29), (321, 513)] {
                        let focus =
                            geometry::point(px(px_x as f32 / scale_x), px(px_y as f32 / scale_y));
                        let (sx, sy) = layout.shift(focus);
                        assert_eq!(sx + layout.cell_x as i32, px_x as i32 * i32::from(zoom));
                        assert_eq!(sy + layout.cell_y as i32, px_y as i32 * i32::from(zoom));
                    }
                }
            }
        }
    }

    #[test]
    fn layout_handles_degenerate_dimensions_safely() {
        for (lw, lh, pw, ph, side, zoom) in [
            (0., 0., 0, 0, 160., 3),
            (100., 100., 0, 0, 160., 3),
            (0., 0., 100, 100, 160., 3),
            (10., 10., 10, 10, 4., 8),
            (100., 100., 100, 100, 160., 0),
        ] {
            let layout = Layout::new(lw, lh, pw, ph, side, zoom);
            assert!(layout.box_w.is_finite() && layout.box_w > 0.);
            assert!(layout.box_h.is_finite() && layout.box_h > 0.);
            assert!(layout.patch_w >= 1 && layout.patch_h >= 1);
            assert!(layout.zoom_px >= 1);
            assert!(layout.center_x.is_finite() && layout.center_x >= 0.);
            assert!(layout.center_y.is_finite() && layout.center_y >= 0.);
            let _ = layout.shift(geometry::point(px(1.), px(2.)));
        }
    }

    #[test]
    fn sample_patch_produces_exact_blocks_and_fills_edges() {
        // 8x8 source with distinct colors per coordinate.
        let src_w = 8_u32;
        let src_h = 8_u32;
        let mut src = Vec::with_capacity((src_w * src_h * 4) as usize);
        for y in 0..src_h {
            for x in 0..src_w {
                src.extend_from_slice(&[
                    x as u8 * 30,
                    y as u8 * 30,
                    ((x + y) % 2) as u8 * 255,
                    255,
                ]);
            }
        }
        let fill = 0x11223344_u32;
        let fill_bytes = fill.to_be_bytes();

        for (scale, zoom) in [(1.0_f32, 3_u8), (1.5, 3), (2.0, 8)] {
            let lw = src_w as f32 / scale;
            let lh = src_h as f32 / scale;
            let layout = Layout::new(lw, lh, src_w, src_h, 24., zoom);

            // Center on source pixel (3, 4).
            let focus = geometry::point(px(3. / scale), px(4. / scale));
            let shift = layout.shift(focus);
            let patch = layout.sample_patch(&src, src_w, src_h, shift, fill);
            let expected_center = pixel_at(&src, src_w, 3, 4);
            for dy in layout.cell_y..layout.cell_y + layout.zoom_px {
                for dx in layout.cell_x..layout.cell_x + layout.zoom_px {
                    if dx < layout.patch_w && dy < layout.patch_h {
                        assert_eq!(pixel_at(&patch, layout.patch_w, dx, dy), expected_center);
                    }
                }
            }

            // Corner (0, 0): top-left of patch falls out of bounds and uses fill.
            let corner_shift = layout.shift(geometry::point(px(0.), px(0.)));
            let corner_patch = layout.sample_patch(&src, src_w, src_h, corner_shift, fill);
            if layout.cell_x > 0 && layout.cell_y > 0 {
                assert_eq!(pixel_at(&corner_patch, layout.patch_w, 0, 0), fill_bytes);
            }
            assert_eq!(
                pixel_at(&corner_patch, layout.patch_w, layout.cell_x, layout.cell_y),
                pixel_at(&src, src_w, 0, 0)
            );

            // Past bottom-right edge (src_w, src_h): target cell falls out of bounds.
            let oob_shift = layout.shift(geometry::point(
                px(src_w as f32 / scale),
                px(src_h as f32 / scale),
            ));
            let oob_patch = layout.sample_patch(&src, src_w, src_h, oob_shift, fill);
            assert_eq!(
                pixel_at(&oob_patch, layout.patch_w, layout.cell_x, layout.cell_y),
                fill_bytes
            );
        }
    }

    #[test]
    fn sample_patch_shifts_smoothly_by_single_device_pixel() {
        let src_w = 4_u32;
        let src_h = 1_u32;
        let src = [
            255, 0, 0, 255, // x=0 red
            0, 255, 0, 255, // x=1 green
            0, 0, 255, 255, // x=2 blue
            255, 255, 0, 255, // x=3 yellow
        ];
        let layout = Layout::new(4., 1., src_w, src_h, 12., 4);
        let row = layout.cell_y;
        // cell_x = (12 - 4) / 2 = 4; focus at x=1 -> shift_x = 0 -> green at [4..8)
        let s0 = layout.shift(geometry::point(px(1.), px(0.)));
        let p0 = layout.sample_patch(&src, src_w, src_h, s0, 0);
        assert_eq!(pixel_at(&p0, layout.patch_w, 4, row), [0, 255, 0, 255]);
        assert_eq!(pixel_at(&p0, layout.patch_w, 7, row), [0, 255, 0, 255]);
        assert_eq!(pixel_at(&p0, layout.patch_w, 8, row), [0, 0, 255, 255]);

        // Move 1/4 source pixel right -> shift_x = 1 -> green spans [3..7), blue starts at 7
        let s1 = layout.shift(geometry::point(px(1.25), px(0.)));
        assert_eq!(s1.0, s0.0 + 1);
        let p1 = layout.sample_patch(&src, src_w, src_h, s1, 0);
        assert_eq!(pixel_at(&p1, layout.patch_w, 3, row), [0, 255, 0, 255]);
        assert_eq!(pixel_at(&p1, layout.patch_w, 6, row), [0, 255, 0, 255]);
        assert_eq!(pixel_at(&p1, layout.patch_w, 7, row), [0, 0, 255, 255]);
    }

    #[test]
    fn state_coalesces_back_loads_and_preserves_front_on_failure() {
        let mut st = State::default();
        assert_eq!(st.request((10, 20, 3)), Request::Load(0, (10, 20, 3)));
        assert_eq!(st.front, 0);
        assert_eq!(st.request((10, 20, 3)), Request::None);

        // Changing zoom at the same shift triggers a fresh load.
        assert_eq!(st.request((10, 20, 4)), Request::Load(1, (10, 20, 4)));
        assert_eq!(st.loaded(1, (10, 20, 4), true), Some((0, None)));
        assert_eq!(st.front, 1);

        // Next shift goes into back slot 0; subsequent shifts coalesce into queued.
        assert_eq!(st.request((11, 20, 4)), Request::Load(0, (11, 20, 4)));
        assert_eq!(st.request((12, 20, 4)), Request::None);
        assert_eq!(st.request((13, 20, 4)), Request::None);
        assert_eq!(st.queued, Some((13, 20, 4)));

        // Completing back slot 0 swaps front to 0 and schedules queued (13, 20, 4) in slot 1.
        assert_eq!(
            st.loaded(0, (11, 20, 4), true),
            Some((1, Some((13, 20, 4))))
        );
        assert_eq!(st.front, 0);

        // Stale completion is ignored.
        assert_eq!(st.loaded(0, (11, 20, 4), true), None);

        // Failed back load keeps front 0 visible and clears back slot 1.
        assert_eq!(st.loaded(1, (13, 20, 4), false), Some((1, None)));
        assert_eq!(st.front, 0);
        assert_eq!(st.keys[1], None);

        // Returning to front shift after queueing clears the back slot.
        assert_eq!(st.request((14, 20, 4)), Request::Load(1, (14, 20, 4)));
        assert_eq!(st.request((11, 20, 4)), Request::ClearBack(1));
        assert_eq!(st.keys[1], None);

        st.clear();
        assert_eq!(st, State::default());
    }
}

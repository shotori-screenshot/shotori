//! Combine finished crops from independent capture rounds. A collection
//! holds only the rendered RGBA8 pixels, so later edits cannot expose
//! redacted content or keep the rest of the desktop alive.

use anyhow::{Context as _, Result, ensure};
use std::{
    collections::{HashSet, VecDeque},
    sync::Arc,
};

pub const MAX_ITEMS: usize = 32;
pub const MAX_GAP: u32 = 128;
const MAX_UNDO: usize = 64;
const MAX_BYTES: usize = 256 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Vertical,
    Horizontal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub direction: Direction,
    pub align: Align,
    /// Physical output pixels between neighbors. No outer margin.
    pub gap: u32,
}

impl Default for Layout {
    fn default() -> Self {
        Self {
            direction: Direction::Vertical,
            align: Align::Start,
            gap: 8,
        }
    }
}

#[derive(Clone)]
pub struct Item {
    /// Follows this slot through reordering and recapture. A replacement
    /// has the same ID but a different allocation.
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
}

/// Preview and export share the same integer edges. A preview can scale
/// these placements without allocating the full destination.
#[derive(Debug, PartialEq, Eq)]
pub struct Plan {
    pub width: u32,
    pub height: u32,
    pub origins: Vec<(u32, u32)>,
}

#[derive(Clone, Default)]
struct State {
    items: Vec<Item>,
    layout: Layout,
}

#[derive(Clone, Default)]
pub struct Collection {
    current: State,
    // Outside undo history so a new branch never reuses an abandoned ID.
    last_id: u64,
    undo: VecDeque<State>,
    redo: Vec<State>,
}

fn byte_len(width: u32, height: u32) -> Result<usize> {
    let pixels = u64::from(width) * u64::from(height);
    ensure!(pixels > 0, "empty collage image");
    ensure!(
        pixels <= (MAX_BYTES / 4) as u64,
        "collage image exceeds 256 MiB"
    );
    Ok(pixels as usize * 4)
}

impl Collection {
    pub fn items(&self) -> &[Item] {
        &self.current.items
    }

    pub fn layout(&self) -> Layout {
        self.current.layout
    }

    pub fn append(&mut self, width: u32, height: u32, rgba: Vec<u8>) -> Result<()> {
        self.store(None, width, height, rgba, MAX_BYTES)
    }

    pub fn replace(&mut self, index: usize, width: u32, height: u32, rgba: Vec<u8>) -> Result<()> {
        self.store(Some(index), width, height, rgba, MAX_BYTES)
    }

    fn store(
        &mut self,
        index: Option<usize>,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        budget: usize,
    ) -> Result<()> {
        let mut next = self.current.clone();
        let id = match index {
            Some(i) => next.items.get(i).context("unknown collage item")?.id,
            None => {
                ensure!(next.items.len() < MAX_ITEMS, "collage item limit reached");
                self.last_id.checked_add(1).context("collage ID overflow")?
            }
        };
        let item = Item {
            id,
            width,
            height,
            rgba: Arc::new(rgba),
        };
        item.validate()?;
        match index {
            Some(i) => next.items[i] = item,
            None => next.items.push(item),
        }

        // Count shared allocations once, newest states first. Replacements
        // retain older buffers in history even though their IDs match.
        let mut seen = HashSet::new();
        let mut bytes = 0usize;
        let mut fits = |state: &State| {
            for item in &state.items {
                if seen.insert(Arc::as_ptr(&item.rgba)) {
                    bytes = bytes.saturating_add(item.rgba.capacity());
                    if bytes > budget {
                        return false;
                    }
                }
            }
            true
        };
        ensure!(fits(&next), "collage storage limit reached");
        self.last_id = self.last_id.max(id);
        self.commit(next);
        let keep = self
            .undo
            .iter()
            .rev()
            .take_while(|state| fits(state))
            .count();
        self.undo.drain(..self.undo.len() - keep);
        Ok(())
    }

    fn commit(&mut self, next: State) {
        self.redo.clear();
        self.undo
            .push_back(std::mem::replace(&mut self.current, next));
        if self.undo.len() > MAX_UNDO {
            self.undo.pop_front();
        }
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.items().len() {
            let mut next = self.current.clone();
            next.items.remove(index);
            self.commit(next);
        }
    }

    /// `to` is the final zero-based position after the move.
    pub fn move_item(&mut self, from: usize, to: usize) {
        if from != to && from < self.items().len() && to < self.items().len() {
            let mut next = self.current.clone();
            let item = next.items.remove(from);
            next.items.insert(to, item);
            self.commit(next);
        }
    }

    pub fn set_layout(&mut self, mut layout: Layout) {
        layout.gap = layout.gap.min(MAX_GAP);
        if layout != self.layout() {
            let mut next = self.current.clone();
            next.layout = layout;
            self.commit(next);
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(previous) = self.undo.pop_back() {
            self.redo
                .push(std::mem::replace(&mut self.current, previous));
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            self.undo
                .push_back(std::mem::replace(&mut self.current, next));
        }
    }

    pub fn plan(&self) -> Result<Plan> {
        let layout = self.layout();
        // Swapping axes is its own inverse: use the same mapping for
        // dimensions going in and coordinates coming out.
        let axes = |a, b| match layout.direction {
            Direction::Vertical => (b, a),
            Direction::Horizontal => (a, b),
        };
        let cross = self
            .items()
            .iter()
            .map(|item| axes(item.width, item.height).1)
            .max()
            .context("empty collage")?;
        let mut length = 0u32;
        let mut origins = Vec::with_capacity(self.items().len());
        for item in self.items() {
            let (along, across) = axes(item.width, item.height);
            let space = cross - across;
            let offset = match layout.align {
                Align::Start => 0,
                Align::Center => space / 2,
                Align::End => space,
            };
            if !origins.is_empty() {
                length = length
                    .checked_add(layout.gap)
                    .context("collage gap overflow")?;
            }
            origins.push(axes(length, offset));
            length = length
                .checked_add(along)
                .context("collage length overflow")?;
        }
        let (width, height) = axes(length, cross);
        ensure!(
            width.max(height) <= image_codec::MAX_IMAGE_SIDE,
            "collage exceeds the history decoder's side limit"
        );
        byte_len(width, height)?;
        Ok(Plan {
            width,
            height,
            origins,
        })
    }

    pub fn compose(&self) -> Result<(u32, u32, Vec<u8>)> {
        self.preview(u32::MAX, u32::MAX)
    }

    /// Scale only at display time. The target raster never exceeds the
    /// given box or the native resolution of the composition.
    pub fn preview(&self, max_width: u32, max_height: u32) -> Result<(u32, u32, Vec<u8>)> {
        let plan = self.plan()?;
        render(
            (plan.width, plan.height),
            (max_width, max_height),
            self.items().iter().zip(plan.origins),
        )
    }
}

impl Item {
    fn validate(&self) -> Result<()> {
        ensure!(
            byte_len(self.width, self.height)? == self.rgba.len(),
            "invalid collage crop buffer"
        );
        Ok(())
    }

    pub fn thumbnail(&self, max_width: u32, max_height: u32) -> Result<(u32, u32, Vec<u8>)> {
        self.validate()?;
        render(
            (self.width, self.height),
            (max_width, max_height),
            std::iter::once((self, (0, 0))),
        )
    }
}

// Round each edge independently so adjacent items agree on their shared
// edge. Projecting widths separately would leave a white line at some scales.
fn project(edge: u32, source: u32, target: u32) -> u32 {
    let source = u64::from(source);
    ((u64::from(edge) * u64::from(target) + source / 2) / source) as u32
}

// Sampling pixel centers within each item keeps a gap or a neighbor
// from bleeding into the edge of a thumbnail.
fn sample(index: u32, source: u32, target: u32) -> usize {
    (((2 * u64::from(index) + 1) * u64::from(source)) / (2 * u64::from(target))) as usize
}

fn render<'a>(
    (width, height): (u32, u32),
    (max_width, max_height): (u32, u32),
    placements: impl Iterator<Item = (&'a Item, (u32, u32))>,
) -> Result<(u32, u32, Vec<u8>)> {
    ensure!(max_width > 0 && max_height > 0, "empty preview bounds");
    let (mut w, mut h) = (width.min(max_width), height.min(max_height));
    if u64::from(w) * u64::from(height) < u64::from(h) * u64::from(width) {
        h = project(height, width, w).max(1);
    } else {
        w = project(width, height, h).max(1);
    }

    let bytes = byte_len(w, h)?;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(bytes)
        .context("allocating collage")?;
    rgba.resize(bytes, 255);
    let stride = w as usize * 4;

    for (item, (x, y)) in placements {
        let left = project(x, width, w);
        let top = project(y, height, h);
        let scaled_w = project(x + item.width, width, w) - left;
        let scaled_h = project(y + item.height, height, h) - top;
        let source_row = item.width as usize * 4;
        for row in 0..scaled_h {
            let src = sample(row, item.height, scaled_h) * source_row;
            let start = (top + row) as usize * stride + left as usize * 4;
            let dst = &mut rgba[start..start + scaled_w as usize * 4];
            if scaled_w == item.width {
                // Native-size exports take this path for every row,
                // preserving transparent holes between displays.
                dst.copy_from_slice(&item.rgba[src..src + source_row]);
            } else {
                for (col, pixel) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let at = src + sample(col as u32, item.width, scaled_w) * 4;
                    pixel.copy_from_slice(&item.rgba[at..at + 4]);
                }
            }
        }
    }
    Ok((w, h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODE: [u8; 4] = [10, 20, 30, 255];
    const ERROR: [u8; 4] = [200, 30, 40, 0];
    const WHITE: [u8; 4] = [255; 4];

    fn pixel(rgba: &[u8], stride: usize, x: usize, y: usize) -> &[u8] {
        let at = (y * stride + x) * 4;
        &rgba[at..at + 4]
    }

    #[test]
    fn independent_crops_keep_native_pixels_and_padding_follows_order() {
        let mut c = Collection::default();
        c.append(900, 360, CODE.repeat(900 * 360)).unwrap();
        c.append(640, 160, ERROR.repeat(640 * 160)).unwrap();
        let (w, h, image) = c.compose().unwrap();
        assert_eq!((w, h), (900, 528));
        assert_eq!(pixel(&image, 900, 899, 359), CODE);
        assert_eq!(pixel(&image, 900, 0, 360), WHITE);
        assert_eq!(pixel(&image, 900, 0, 367), WHITE);
        assert_eq!(pixel(&image, 900, 0, 368), ERROR);
        assert_eq!(pixel(&image, 900, 639, 527), ERROR);
        assert_eq!(pixel(&image, 900, 640, 527), WHITE);

        let original = c.items()[1].clone();
        c.move_item(1, 0);
        c.set_layout(Layout {
            align: Align::Center,
            ..c.layout()
        });
        assert_eq!(c.plan().unwrap().origins, [(130, 0), (0, 168)]);
        c.set_layout(Layout {
            direction: Direction::Horizontal,
            ..c.layout()
        });
        assert_eq!(
            c.plan().unwrap(),
            Plan {
                width: 1548,
                height: 360,
                origins: vec![(0, 100), (648, 0)],
            }
        );
        c.set_layout(Layout {
            gap: 0,
            ..c.layout()
        });
        let (w, h, image) = c.compose().unwrap();
        assert_eq!((w, h), (1540, 360));
        assert_eq!(pixel(&image, 1540, 639, 100), ERROR);
        assert_eq!(pixel(&image, 1540, 640, 100), CODE);
        assert!(Arc::ptr_eq(&original.rgba, &c.items()[0].rgba));
        c.remove(0);
        assert_eq!(c.compose().unwrap(), (900, 360, CODE.repeat(900 * 360)));
    }

    #[test]
    fn odd_spare_pixel_falls_after_the_centered_item() {
        let mut c = Collection::default();
        c.append(5, 1, CODE.repeat(5)).unwrap();
        c.append(2, 1, ERROR.repeat(2)).unwrap();
        c.set_layout(Layout {
            align: Align::Center,
            gap: 0,
            ..c.layout()
        });
        assert_eq!(c.plan().unwrap().origins, [(0, 0), (1, 1)]);
        c.set_layout(Layout {
            align: Align::End,
            gap: u32::MAX,
            ..c.layout()
        });
        assert_eq!(c.plan().unwrap().origins, [(0, 0), (3, MAX_GAP + 1)]);
    }

    #[test]
    fn preview_fits_shared_edges_without_white_seams_or_resampling_native_exports() {
        let mut c = Collection::default();
        c.append(4, 2, CODE.repeat(8)).unwrap();
        c.append(4, 2, ERROR.repeat(8)).unwrap();
        c.set_layout(Layout {
            gap: 0,
            ..c.layout()
        });
        assert_eq!(
            c.preview(3, 10).unwrap(),
            (3, 3, [CODE.repeat(6), ERROR.repeat(3)].concat())
        );
        assert_eq!(c.preview(10, 3).unwrap(), c.preview(3, 3).unwrap());
        assert_eq!(c.preview(5, 5).unwrap(), c.compose().unwrap());
        assert!(c.preview(0, 3).is_err());
        let item = &c.items()[0];
        assert_eq!(item.thumbnail(2, 2).unwrap(), (2, 1, CODE.repeat(2)));
        assert_eq!(item.thumbnail(1, 1).unwrap(), (1, 1, CODE.to_vec()));
        assert!(item.thumbnail(1, 0).is_err());
    }

    #[test]
    fn nearest_samples_are_local_to_each_crop() {
        let mut c = Collection::default();
        let pixels = (0..16).flat_map(|i| [i; 4]).collect::<Vec<u8>>();
        c.append(4, 4, pixels.clone()).unwrap();
        c.append(4, 4, pixels).unwrap();
        let expected = [[5; 4], [7; 4], [13; 4], [15; 4]].concat();
        assert_eq!(c.items()[0].thumbnail(2, 2).unwrap().2, expected);
        assert_eq!(
            c.preview(2, 8).unwrap(),
            (2, 8, [expected.clone(), WHITE.repeat(8), expected].concat())
        );
    }

    #[test]
    fn adjacent_fractional_crops_rejoin_without_a_seam() {
        use geometry::{Bounds, point, px, size};

        for (scale, width) in [(1.25, 5), (1.5, 6)] {
            let pixels = (0..width as u8).flat_map(|i| [i; 4]).collect::<Vec<_>>();
            let mut c = Collection::default();
            for x in [0., 2.] {
                let bounds = Bounds::new(point(px(x), px(0.)), size(px(2.), px(1.)));
                let (w, h, rgba) = crate::export::crop(&pixels, width, 1, bounds, scale).unwrap();
                c.append(w, h, rgba).unwrap();
            }
            c.set_layout(Layout {
                direction: Direction::Horizontal,
                gap: 0,
                ..c.layout()
            });
            assert_eq!(c.compose().unwrap(), (width, 1, pixels));
        }
    }

    #[test]
    fn separate_rounds_use_their_own_display_scales() {
        use crate::session::ScreenshotSession;
        use geometry::{point, px};
        use platform::capture::Capture;

        fn screen(name: &str, x: i32, scale: u32, color: [u8; 4]) -> Arc<Capture> {
            let mut cap = Capture::for_test((x, 0), scale as f32);
            cap.output_name = name.into();
            cap.width = 100 * scale;
            cap.height = 100 * scale;
            cap.rgba = color.repeat((cap.width * cap.height) as usize);
            Arc::new(cap)
        }

        let mut c = Collection::default();
        let mut first = ScreenshotSession::new(
            vec![
                screen("left", -100, 1, CODE),
                screen("right", 0, 2, [50; 4]),
            ],
            vec![],
        );
        first.begin("left", point(px(80.), px(20.)));
        first.end("right", point(px(20.), px(40.)));
        let (w, h, rgba) = first.crop("left").unwrap();
        assert_eq!((w, h), (80, 40));
        c.append(w, h, rgba).unwrap();
        drop(first);

        let mut next = ScreenshotSession::new(vec![screen("left", -100, 1, ERROR)], vec![]);
        next.begin("left", point(px(100.), px(40.)));
        next.end("left", point(px(80.), px(20.)));
        let (w, h, rgba) = next.crop("left").unwrap();
        assert_eq!((w, h), (20, 20));
        c.append(w, h, rgba).unwrap();
        let (w, h, rgba) = c.compose().unwrap();
        assert_eq!((w, h), (80, 68));
        assert_eq!(pixel(&rgba, 80, 39, 39), CODE);
        assert_eq!(pixel(&rgba, 80, 40, 39), [50; 4]);
        assert_eq!(pixel(&rgba, 80, 19, 67), ERROR);
        assert_eq!(pixel(&rgba, 80, 20, 67), WHITE);
    }

    #[test]
    fn replacement_and_undo_keep_ids_and_do_not_reuse_abandoned_ones() {
        let mut c = Collection::default();
        c.append(1, 1, CODE.to_vec()).unwrap();
        let id = c.items()[0].id;
        c.replace(0, 1, 1, ERROR.to_vec()).unwrap();
        assert_eq!(c.items()[0].id, id);
        c.undo();
        assert_eq!(c.compose().unwrap().2, CODE);
        c.move_item(0, 0);
        c.move_item(0, 1);
        c.remove(1);
        c.set_layout(Layout::default());
        assert!(c.can_redo());
        c.redo();
        assert_eq!(c.compose().unwrap().2, ERROR);
        c.remove(0);
        assert!(c.compose().is_err());
        c.undo();
        assert_eq!(c.items()[0].id, id);
        c.undo();
        c.undo();
        assert!(c.items().is_empty());
        c.append(1, 1, ERROR.to_vec()).unwrap();
        assert_ne!(c.items()[0].id, id);
        assert!(!c.can_redo());
    }

    #[test]
    fn invalid_inputs_and_item_limit_leave_live_and_history_intact() {
        let mut c = Collection::default();
        assert!(c.plan().is_err());
        for _ in 0..MAX_ITEMS {
            c.append(1, 1, CODE.to_vec()).unwrap();
        }
        assert!(c.append(1, 1, CODE.to_vec()).is_err());
        c.replace(0, 1, 1, ERROR.to_vec()).unwrap();
        c.undo();
        assert!(c.replace(MAX_ITEMS, 1, 1, ERROR.to_vec()).is_err());
        for (w, h, len) in [
            (0, 1, 0),
            (1, 0, 0),
            (1, 1, 3),
            (1, 1, 5),
            (u32::MAX, u32::MAX, 0),
        ] {
            assert!(c.replace(0, w, h, vec![0; len]).is_err());
        }
        assert_eq!(c.items().len(), MAX_ITEMS);
        assert_eq!(c.items()[0].rgba.as_slice(), CODE);
        c.redo();
        assert_eq!(c.items()[0].rgba.as_slice(), ERROR);
    }

    #[test]
    fn changing_direction_can_rescue_a_strip_too_long_for_history() {
        let mut c = Collection::default();
        for _ in 0..MAX_ITEMS {
            c.append(1, 2_560, CODE.repeat(2_560)).unwrap();
        }
        assert!(c.plan().is_err());
        c.set_layout(Layout {
            direction: Direction::Horizontal,
            ..c.layout()
        });
        let plan = c.plan().unwrap();
        assert_eq!((plan.width, plan.height), (280, 2_560));
    }

    #[test]
    fn oversized_output_does_not_discard_crops_and_changing_the_gap_can_recover() {
        assert_eq!(byte_len(8192, 8192).unwrap(), MAX_BYTES);
        assert!(byte_len(8192, 8193).is_err());
        let mut c = Collection::default();
        c.append(8192, 1, CODE.repeat(8192)).unwrap();
        c.append(1, 8191, ERROR.repeat(8191)).unwrap();
        assert!(c.compose().is_err());
        c.set_layout(Layout {
            gap: 0,
            ..c.layout()
        });
        assert_eq!(c.plan().unwrap().height, 8192);
        assert_eq!(c.preview(1, 1).unwrap().0, 1);
    }

    #[test]
    fn history_counts_shared_buffers_once_and_evicts_the_oldest_first() {
        let mut c = Collection::default();
        c.store(None, 1, 1, CODE.to_vec(), 8).unwrap();
        for n in 0..MAX_UNDO + 1 {
            c.set_layout(Layout {
                gap: n as u32,
                ..c.layout()
            });
        }
        assert_eq!(c.undo.len(), MAX_UNDO);
        c.store(Some(0), 1, 1, ERROR.to_vec(), 8).unwrap();
        assert_eq!(c.undo.len(), MAX_UNDO);
        c.store(Some(0), 1, 1, WHITE.to_vec(), 8).unwrap();
        c.undo();
        assert_eq!(c.items()[0].rgba.as_slice(), ERROR);
        assert!(!c.can_undo());
        assert!(c.store(None, 1, 1, WHITE.to_vec(), 7).is_err());
        assert!(c.can_redo());
        c.redo();
        assert_eq!(c.items()[0].rgba.as_slice(), WHITE);
    }
}

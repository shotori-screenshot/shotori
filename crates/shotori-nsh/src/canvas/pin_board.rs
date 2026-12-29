//! One keyed NSH tree per output. Keep each pin's row mounted for its whole
//! lifetime so focus, lock and z-order changes never drop its GDK texture;
//! stage replacement rasters in a hidden slot until their load completes.
use super::*;
use crate::{
    capsule,
    pins::{Command, popup},
};
use geometry::{Bounds, Pixels};
use nsh_core::geometry::{DevicePixels, Size};
use std::{cell::Cell, rc::Rc};

#[derive(Clone)]
pub(crate) struct Tile {
    pub id: u64,
    pub frame: Arc<Capture>,
    pub rect: Bounds<Pixels>,
    pub opacity: u8,
    pub focus: bool,
    pub unlock: Option<(i32, i32)>,
    pub actions: async_channel::Sender<Command>,
}
impl Tile {
    fn key(&self) -> u64 {
        self.id
    }
}
impl PartialEq for Tile {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && Arc::ptr_eq(&self.frame, &other.frame)
            && self.rect == other.rect
            && self.opacity == other.opacity
            && self.focus == other.focus
            && self.unlock == other.unlock
            && self.actions.same_channel(&other.actions)
    }
}

#[derive(Clone, PartialEq)]
struct Slot {
    ptr: usize,
    size: geometry::Size<Pixels>,
    source: ImageSrc,
}

impl Slot {
    fn new(frame: Arc<Capture>, size: geometry::Size<Pixels>) -> Self {
        Self {
            ptr: Arc::as_ptr(&frame) as usize,
            size,
            source: ImageSrc::rgba(frame.width, frame.height, Buffer(frame)),
        }
    }
}

// Each ImageSrc::rgba allocates a fresh transient texture key that NSH decodes
// off the main thread. Keep the current slot visible at its matching bounds
// while a transformed or collapsed replacement finishes loading in the back.
#[derive(Clone, PartialEq)]
struct Frames {
    slots: [Option<Slot>; 2],
    front: usize,
    ready_ptr: usize,
    ready_rect: Bounds<Pixels>,
    back_rect: Option<Bounds<Pixels>>,
    queued: Option<(Slot, Bounds<Pixels>)>,
}

impl Frames {
    fn new(first: &Tile) -> Self {
        let slot = Slot::new(first.frame.clone(), first.rect.size);
        let ready_ptr = slot.ptr;
        Self {
            slots: [Some(slot), None],
            front: 0,
            ready_ptr,
            ready_rect: first.rect,
            back_rect: None,
            queued: None,
        }
    }

    fn sync(&mut self, tile: &Tile) -> bool {
        let ptr = Arc::as_ptr(&tile.frame) as usize;
        let back = 1 - self.front;
        if let Some((queued, rect)) = &mut self.queued
            && queued.ptr == ptr
        {
            if *rect == tile.rect {
                return false;
            }
            queued.size = tile.rect.size;
            *rect = tile.rect;
            return true;
        }
        if self.queued.is_none()
            && let Some(loading) = &mut self.slots[back]
            && loading.ptr == ptr
        {
            if self.back_rect == Some(tile.rect) {
                return false;
            }
            loading.size = tile.rect.size;
            self.back_rect = Some(tile.rect);
            return true;
        }
        if self.queued.is_none() && self.slots[back].is_none() && self.ready_ptr == ptr {
            self.ready_rect = tile.rect;
            return false;
        }
        self.queued = None;
        if self.slots[self.front]
            .as_ref()
            .is_some_and(|s| s.ptr == ptr)
        {
            self.slots[back] = None;
            self.back_rect = None;
            self.ready_ptr = ptr;
            self.ready_rect = tile.rect;
            return true;
        }
        let next = Slot::new(tile.frame.clone(), tile.rect.size);
        if self.slots[back].is_none() {
            self.back_rect = Some(tile.rect);
            self.slots[back] = Some(next);
        } else {
            self.queued = Some((next, tile.rect));
        }
        true
    }

    fn loaded(&mut self, index: usize, ptr: usize, success: bool) -> bool {
        if index == self.front || !self.slots[index].as_ref().is_some_and(|s| s.ptr == ptr) {
            return false;
        }
        if success {
            self.front = index;
            self.ready_ptr = ptr;
            if let Some(rect) = self.back_rect.take() {
                self.ready_rect = rect;
            }
            if let Some((queued, rect)) = self.queued.take() {
                self.back_rect = Some(rect);
                self.slots[1 - self.front] = Some(queued);
            } else {
                self.slots[1 - self.front] = None;
            }
        } else if let Some((queued, rect)) = self.queued.take() {
            self.back_rect = Some(rect);
            self.slots[index] = Some(queued);
        } else {
            self.back_rect = None;
            self.slots[index] = None;
        }
        true
    }
}

#[derive(Clone, Copy)]
struct Mounted {
    front: Signal<usize>,
    ready_ptr: Signal<usize>,
    slots: [Signal<Option<Slot>>; 2],
    state: Signal<Frames>,
}

impl Mounted {
    fn new(first: &Tile) -> (Self, Rc<Cell<Bounds<Pixels>>>) {
        let initial = Frames::new(first);
        let held = Rc::new(Cell::new(initial.ready_rect));
        let mounted = Self {
            front: signal(initial.front),
            ready_ptr: signal(initial.ready_ptr),
            slots: [signal(initial.slots[0].clone()), signal(None)],
            state: signal(initial),
        };
        (mounted, held)
    }

    // Separate slot signals keep a loaded image widget mounted when only its
    // opacity flips to 1 on swap; rebuilding the view would start another load.
    fn publish(self, next: Frames, held: &Cell<Bounds<Pixels>>) {
        held.set(next.ready_rect);
        for (sig, slot) in self.slots.iter().zip(&next.slots) {
            let same = sig.with_untracked(|old| match (old, slot) {
                (Some(a), Some(b)) => a.source == b.source && a.size == b.size,
                (None, None) => true,
                _ => false,
            });
            if !same {
                sig.set(slot.clone());
            }
        }
        if self.ready_ptr.get_untracked() != next.ready_ptr {
            self.ready_ptr.set(next.ready_ptr);
        }
        if self.front.get_untracked() != next.front {
            self.front.set(next.front);
        }
        self.state.set(next);
    }

    fn loaded(self, index: usize, ptr: usize, success: bool, held: &Cell<Bounds<Pixels>>) {
        let mut next = self.state.get_untracked();
        if next.loaded(index, ptr, success) {
            self.publish(next, held);
        }
    }
}

#[derive(Default, Clone)]
struct Feed(Option<async_channel::Receiver<Vec<Tile>>>);
impl PartialEq for Feed {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.same_channel(b),
            (None, None) => true,
            _ => false,
        }
    }
}
pub(crate) fn root(rx: async_channel::Receiver<Vec<Tile>>) -> Root {
    Root::new::<Board>(move || Native(Feed(Some(rx.clone()))))
}

struct Board;
impl Component for Board {
    type Props = Native<Feed>;
    type Event = NoEvent;
    fn view(Native(Feed(rx)): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let tiles = signal(Vec::<Tile>::new());
        if let Some(rx) = rx {
            spawn(async move {
                while let Ok(frame) = rx.recv().await {
                    tiles.set(frame);
                }
            });
        }
        view()
            .flex_1()
            .overflow_hidden()
            .cursor(Cursor::Grab)
            .child(each(tiles, Tile::key, |tile, index| {
                let first = tile.get_untracked();
                let (mounted, held) = Mounted::new(&first);
                let sync_held = held.clone();
                effect(move || {
                    let current = tile.get();
                    let mut next = mounted.state.get_untracked();
                    if next.sync(&current) {
                        mounted.publish(next, &sync_held);
                    }
                });
                let rect_held = held.clone();
                let live_rect = move || {
                    let current = tile.get();
                    if Arc::as_ptr(&current.frame) as usize == mounted.ready_ptr.get() {
                        rect_held.set(current.rect);
                        current.rect
                    } else {
                        rect_held.get()
                    }
                };
                let c = crate::appearance::current();
                let cfg = model::settings::current();
                let left_rect = live_rect.clone();
                let top_rect = live_rect.clone();
                let width_rect = live_rect.clone();
                let height_rect = live_rect.clone();
                let mut layer = view()
                    .absolute()
                    .left(move || px(left_rect().left().into()))
                    .top(move || px(top_rect().top().into()))
                    .w(move || px(width_rect().size.width.into()))
                    .h(move || px(height_rect().size.height.into()))
                    // A click-through image may cover another tile's unlock chip.
                    .pointer_events(move || {
                        if tile.get().unlock.is_some() {
                            PointerEvents::None
                        } else {
                            PointerEvents::BoxOnly
                        }
                    })
                    .opacity(move || f32::from(tile.get().opacity) / 100.);
                if cfg.pin().shadow {
                    use capsule::shadow;
                    layer = layer.when(capsule::enabled(), |v| {
                        v.transition_shadow().duration(capsule::HOVER_MS).ease_out()
                    });
                    // Changing a glow must not remount the pin or lose a
                    // pending texture load. BoxShadow has no adaptive color.
                    let (day, night) = ui::theme::installed_pair().unwrap_or((c, c));
                    for (is_dark, accent) in [(false, day.accent), (true, night.accent)] {
                        let glow = [
                            shadow(5., 18., -2., 0x00000059),
                            shadow(0., 12., 1., (accent & 0xffffff00) | 0x88),
                        ];
                        layer = layer.style_when(
                            move || {
                                let current = tile.get();
                                current.focus && current.unlock.is_none() && dark() == is_dark
                            },
                            move |s| s.shadow(glow),
                        );
                    }
                }
                for (slot_idx, slot_sig) in mounted.slots.into_iter().enumerate() {
                    let slot_rect = live_rect.clone();
                    let load_held = held.clone();
                    layer = layer.child(dynamic(move || {
                        let slot_rect = slot_rect.clone();
                        let on_ok = load_held.clone();
                        let on_err = load_held.clone();
                        slot_sig.get().map(move |slot| {
                            let ptr = slot.ptr;
                            let target_w: f32 = slot.size.width.into();
                            let target_h: f32 = slot.size.height.into();
                            let width_rect = slot_rect.clone();
                            let height_rect = slot_rect;
                            image(slot.source)
                                .absolute()
                                .left_0()
                                .top_0()
                                .w(move || {
                                    if mounted.front.get() == slot_idx {
                                        px(width_rect().size.width.into())
                                    } else {
                                        px(target_w)
                                    }
                                })
                                .h(move || {
                                    if mounted.front.get() == slot_idx {
                                        px(height_rect().size.height.into())
                                    } else {
                                        px(target_h)
                                    }
                                })
                                .object_fit(ResizeMode::Stretch)
                                .pointer_events(PointerEvents::None)
                                .opacity(move || {
                                    if mounted.front.get() == slot_idx {
                                        1_f32
                                    } else {
                                        0.
                                    }
                                })
                                .on_load(move |_: &Size<DevicePixels>| {
                                    mounted.loaded(slot_idx, ptr, true, &on_ok);
                                })
                                .on_error(move |message: &str| {
                                    eprintln!("[shotori] pin texture load failed: {message}");
                                    mounted.loaded(slot_idx, ptr, false, &on_err);
                                })
                        })
                    }));
                }
                if cfg.pin().show_border {
                    layer = layer.child(
                        view()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w_full()
                            .h_full()
                            .pointer_events(PointerEvents::None)
                            .border_1()
                            .border_color(crate::appearance::ink(|t| t.pin_border)),
                    );
                }
                view()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w_full()
                    .h_full()
                    .pointer_events(PointerEvents::BoxNone)
                    .z_index(move || index.get() as i32)
                    .child(layer)
                    .child(when(
                        move || tile.get().unlock.is_some(),
                        move || {
                            popup::unlock_button()
                                .absolute()
                                .left(move || px(tile.get().unlock.unwrap_or_default().0 as f32))
                                .top(move || px(tile.get().unlock.unwrap_or_default().1 as f32))
                                .on_press(move || {
                                    if let Err(e) =
                                        tile.get_untracked().actions.try_send(Command::UnlockOne)
                                    {
                                        eprintln!("[shotori] unlock pin: {e}");
                                    }
                                })
                        },
                    ))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::{point, px as gpx, size};
    use platform::capture::OutputIdentity;

    fn sample_capture(w: u32, h: u32, byte: u8) -> Arc<Capture> {
        Arc::new(Capture {
            output_name: "HEADLESS-1".into(),
            logical_pos: (0, 0),
            scale: 1.,
            identity: OutputIdentity::Native,
            logical_size: None,
            transform: pixels::Transform::Normal,
            width: w,
            height: h,
            rgba: vec![byte; (w * h * 4) as usize],
        })
    }

    fn sample_tile(id: u64, frame: Arc<Capture>, rect: Bounds<Pixels>) -> Tile {
        Tile {
            id,
            frame,
            rect,
            opacity: 100,
            focus: false,
            unlock: None,
            actions: async_channel::unbounded().0,
        }
    }

    #[test]
    fn tile_key_stays_stable_across_focus_lock_geometry_and_raster_changes() {
        let f1 = sample_capture(120, 80, 0xaa);
        let f2 = sample_capture(80, 120, 0x55);
        let r1 = Bounds::new(point(gpx(10.), gpx(20.)), size(gpx(120.), gpx(80.)));
        let r2 = Bounds::new(point(gpx(40.), gpx(50.)), size(gpx(80.), gpx(120.)));
        let base = sample_tile(7, f1.clone(), r1);

        let mut focused = base.clone();
        focused.focus = true;
        assert_eq!(base.key(), focused.key());
        assert!(base != focused);

        let mut locked = focused.clone();
        locked.unlock = Some((112, 20));
        assert_eq!(base.key(), locked.key());
        assert!(focused != locked);

        let mut transformed = sample_tile(7, f2, r2);
        transformed.opacity = 70;
        assert_eq!(base.key(), transformed.key());
        assert!(base != transformed);

        let sibling = sample_tile(8, f1, r1);
        assert_ne!(base.key(), sibling.key());
    }

    #[test]
    fn focus_lock_and_drag_keep_the_mounted_texture_slot_intact() {
        let f1 = sample_capture(200, 120, 0x40);
        let r1 = Bounds::new(point(gpx(10.), gpx(20.)), size(gpx(200.), gpx(120.)));
        let r2 = Bounds::new(point(gpx(60.), gpx(90.)), size(gpx(260.), gpx(156.)));
        let mut tile = sample_tile(1, f1, r1);
        let mut frames = Frames::new(&tile);
        let initial_source = frames.slots[0].as_ref().unwrap().source.clone();

        tile.focus = true;
        assert!(!frames.sync(&tile));
        tile.unlock = Some((192, 20));
        assert!(!frames.sync(&tile));
        tile.unlock = None;
        tile.rect = r2;
        tile.opacity = 80;
        assert!(!frames.sync(&tile));

        assert_eq!(frames.front, 0);
        assert_eq!(frames.ready_rect, r2);
        assert!(frames.slots[1].is_none());
        assert_eq!(frames.slots[0].as_ref().unwrap().source, initial_source);
    }

    #[test]
    fn replacement_rasters_hold_previous_bounds_until_back_slot_finishes_loading() {
        let expanded = sample_capture(240, 160, 0x11);
        let collapsed = sample_capture(56, 56, 0x22);
        let rotated = sample_capture(160, 240, 0x33);
        let r_exp = Bounds::new(point(gpx(100.), gpx(120.)), size(gpx(240.), gpx(160.)));
        let r_col = Bounds::new(point(gpx(100.), gpx(120.)), size(gpx(56.), gpx(56.)));
        let r_rot = Bounds::new(point(gpx(100.), gpx(120.)), size(gpx(160.), gpx(240.)));

        let base = sample_tile(3, expanded.clone(), r_exp);
        let mut frames = Frames::new(&base);
        let p_exp = Arc::as_ptr(&expanded) as usize;
        let p_col = Arc::as_ptr(&collapsed) as usize;
        let p_rot = Arc::as_ptr(&rotated) as usize;

        // Collapse stages in slot 1 while slot 0 keeps showing the expanded image.
        let thumb = sample_tile(3, collapsed, r_col);
        assert!(frames.sync(&thumb));
        assert_eq!(frames.front, 0);
        assert_eq!(frames.ready_ptr, p_exp);
        assert_eq!(frames.ready_rect, r_exp);
        assert_eq!(frames.slots[1].as_ref().unwrap().ptr, p_col);

        // A failed load preserves the visible slot instead of blanking the pin.
        assert!(frames.loaded(1, p_col, false));
        assert_eq!(frames.front, 0);
        assert_eq!(frames.ready_ptr, p_exp);
        assert!(frames.slots[1].is_none());

        // Queueing a third raster while slot 1 is busy coalesces cleanly.
        assert!(frames.sync(&thumb));
        let turn = sample_tile(3, rotated, r_rot);
        assert!(frames.sync(&turn));
        assert!(frames.queued.is_some());

        assert!(frames.loaded(1, p_col, true));
        assert_eq!(frames.front, 1);
        assert_eq!(frames.ready_ptr, p_col);
        assert_eq!(frames.ready_rect, r_col);
        assert_eq!(frames.slots[0].as_ref().unwrap().ptr, p_rot);

        assert!(frames.loaded(0, p_rot, true));
        assert_eq!(frames.front, 0);
        assert_eq!(frames.ready_ptr, p_rot);
        assert_eq!(frames.ready_rect, r_rot);
        assert!(frames.slots[1].is_none());
    }
}

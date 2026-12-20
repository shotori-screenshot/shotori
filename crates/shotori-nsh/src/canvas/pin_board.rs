//! One keyed NSH tree per output. Moving a pin changes only its geometry;
//! keep its image source and the other rows mounted across pointer events.
use super::*;
use crate::pins::CHIP;
use geometry::{Bounds, Pixels};

#[derive(Clone)]
pub(crate) struct Tile {
    pub id: u64,
    pub frame: Arc<Capture>,
    pub rect: Bounds<Pixels>,
    pub opacity: u8,
    pub focus: bool,
    pub unlock: Option<(i32, i32)>,
}
impl Tile {
    fn key(&self) -> (u64, usize, bool, bool) {
        (
            self.id,
            Arc::as_ptr(&self.frame) as usize,
            self.focus,
            self.unlock.is_some(),
        )
    }
}
impl PartialEq for Tile {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
            && self.rect == other.rect
            && self.opacity == other.opacity
            && self.unlock == other.unlock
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
                let f = first.frame;
                let source = ImageSrc::rgba(f.width, f.height, Buffer(f));
                let c = ui::theme::c();
                let cfg = model::settings::current();
                let mut layer = view()
                    .absolute()
                    .left(move || px(tile.get().rect.left().into()))
                    .top(move || px(tile.get().rect.top().into()))
                    .w(move || px(tile.get().rect.size.width.into()))
                    .h(move || px(tile.get().rect.size.height.into()))
                    .opacity(move || f32::from(tile.get().opacity) / 100.)
                    .child(
                        image(source)
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Stretch),
                    );
                if cfg.pin().shadow && first.focus && first.unlock.is_none() {
                    use crate::bar::render::shadow;
                    layer = layer.shadow([
                        shadow(5., 18., -2., 0x00000059),
                        shadow(0., 12., 1., (c.accent & 0xffffff00) | 0x88),
                    ]);
                }
                if cfg.pin().show_border {
                    layer = layer.child(
                        view()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w_full()
                            .h_full()
                            .border_1()
                            .border_color(rgba(c.pin_border)),
                    );
                }
                let mut row = view()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w_full()
                    .h_full()
                    .z_index(move || index.get() as i32)
                    .child(layer);
                if first.unlock.is_some() {
                    row = row.child(
                        view()
                            .absolute()
                            .left(move || px(tile.get().unlock.unwrap_or_default().0 as f32))
                            .top(move || px(tile.get().unlock.unwrap_or_default().1 as f32))
                            .size(px(CHIP as f32))
                            .rounded(px(5.))
                            .bg(rgba(c.toolbar_bg))
                            .cursor(Cursor::Pointer)
                            .items_center()
                            .justify_center()
                            .child(
                                image(ImageSrc::svg_markup(&ui::toolbar::glyph("lock").replace(
                                    "currentColor",
                                    &format!("#{:06x}", c.toolbar_text >> 8),
                                )))
                                .size(px(13.)),
                            ),
                    );
                }
                row
            }))
    }
}

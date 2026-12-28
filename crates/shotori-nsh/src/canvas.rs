//! Native Shell paints one immutable RGBA image and four reactive dimming strips.
pub(super) mod hud;
pub(super) mod lens;
mod live;
mod loupe;
mod record;
mod scroll;
pub(super) use record::{RecordHudCmd, RecordHudUpdate, record_bar, record_progress_bar};
pub(super) use scroll::{
    Overview, PreviewCommand, Update, preview_has_status, preview_size, progress,
};
#[cfg(target_os = "linux")]
pub(super) mod pin_board;
pub(super) mod preview;
use nsh_core::{
    element::{AnyValue, ImageSrc, NoEvent, PropError, PropSpec, Root, TsTypes},
    prelude::*,
};
use platform::capture::Capture;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Snap {
    #[default]
    Direct,
    Hover,
    Range,
}

impl Snap {
    fn animates_from(self, previous: Self) -> bool {
        self != Self::Direct && self == previous
    }
}

#[derive(Clone, Default)]
pub struct Scene {
    #[cfg(any(not(target_os = "linux"), test))]
    pub pin: Option<Arc<Capture>>,
    #[cfg(any(not(target_os = "linux"), test))]
    pub ghost: bool,
    pub(super) field: Option<super::editing::Field>,
    pub(super) chrome: hud::Chrome,
    pub label: Option<String>,
    pub crosshair: Option<[f32; 2]>,
    pub loupe: Option<model::session::Loupe>,
    pub loupe_zoom: u8,
    pub eraser: Option<model::session::EraserChrome>,
    pub(super) snap: Snap,
    pub rect: [f32; 4],
    pub bar: Option<super::bar::Bar>,
    pub(super) lens: Option<lens::Draft>,
    pub(super) preview: preview::Layers,
}

struct Buffer(Arc<Capture>);
impl AsRef<[u8]> for Buffer {
    fn as_ref(&self) -> &[u8] {
        &self.0.rgba
    }
}

pub fn root(frame: Arc<Capture>, rx: async_channel::Receiver<Scene>) -> Root {
    Root::new::<Canvas>(move || Native(Frame(Some((frame.clone(), rx.clone())), None)))
}

#[derive(Clone)]
pub(super) enum PinControls {
    #[cfg(any(not(target_os = "linux"), test))]
    Image(async_channel::Sender<super::pins::Command>),
    Editor,
}

// Rust-only root props carry the original buffer across the engine boundary.
// No image encoding, script bindings or global frame registry are needed.
#[derive(Clone, Default)]
struct Frame(
    Option<(Arc<Capture>, async_channel::Receiver<Scene>)>,
    Option<PinControls>,
);
impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        if self.1.as_ref().map(std::mem::discriminant)
            != other.1.as_ref().map(std::mem::discriminant)
        {
            return false;
        }
        match (&self.0, &other.0) {
            (Some((a, x)), Some((b, y))) => Arc::ptr_eq(a, b) && x.same_channel(y),
            (None, None) => true,
            _ => false,
        }
    }
}
impl<T: Default + PartialEq + Clone + 'static> Props for Native<T> {
    fn spec(_: &mut TsTypes) -> Vec<PropSpec> {
        vec![]
    }
    fn initial() -> Self {
        Self::default()
    }
    fn set(&mut self, name: &str, v: Option<AnyValue>) -> Result<bool, PropError> {
        ().set(name, v)
    }
    fn set_slot(&mut self, _: &str, _: Option<Slot>) -> bool {
        false
    }
    fn set_children(&mut self, _: Children) -> bool {
        false
    }
}

#[derive(Default, Clone, PartialEq)]
pub(super) struct Native<T>(pub T);
// Only the displayed hole moves. The session always owns the exact snap
// target, even when the user presses before the next frame.
use crate::capsule::SNAP_MS as HOVER_MS;

fn hover_step(from: [f32; 4], to: [f32; 4], elapsed_ms: f32) -> [f32; 4] {
    if elapsed_ms >= HOVER_MS {
        return to;
    }
    let eased = 1. - (1. - elapsed_ms / HOVER_MS).powi(3);
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * eased)
}

fn animate_hover(rect: Signal<[f32; 4]>, target: [f32; 4]) -> Spawned<()> {
    let from = rect.get_untracked();
    let start = nsh_core::time::now();
    spawn(async move {
        loop {
            let elapsed = next_frame().await.saturating_duration_since(start);
            let ms = elapsed.as_secs_f32() * 1000.;
            rect.set(hover_step(from, target, ms));
            if ms >= HOVER_MS {
                break;
            }
        }
    })
}

struct Canvas;
impl Component for Canvas {
    type Props = Native<Frame>;
    type Event = NoEvent;
    fn view(Native(props): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let container = view().flex_1().overflow_hidden();
        let Some((frame, rx)) = props.0 else {
            return container;
        };
        let (w, h) = frame.logical_size_f32();
        let loupe_frame = frame.clone();
        let src = ImageSrc::rgba(frame.width, frame.height, Buffer(frame));
        match props.1 {
            #[cfg(any(not(target_os = "linux"), test))]
            Some(PinControls::Image(actions)) => {
                return container.child(pin_view(src, rx, actions));
            }
            Some(PinControls::Editor) => return container.child(pin_editor(src, rx)),
            None => {}
        }
        platform::boot_mark("overlay first render");
        let chrome = signal(hud::Chrome::default());
        let crop = signal(hud::CropChrome::default());
        let label = signal(None::<String>);
        let crosshair = signal(None::<[f32; 2]>);
        let cfg = model::settings::current();
        let side = cfg.capture().loupe_size.side_px();
        let c = ui::theme::c();
        let loupe =
            loupe::Mounted::new(loupe_frame, w, h, side, cfg.capture().loupe_zoom, c.chip_bg);
        let loupe_rx = loupe.clone();
        let eraser = signal(None::<model::session::EraserChrome>);
        let lens_image = src.clone();
        let draft = signal(None::<lens::Draft>);
        let snap = signal(Snap::Direct);
        let rect = signal([0f32; 4]);
        let field = signal(None::<super::editing::Field>);
        let bar = super::bar::render::Mounted::new();
        let layers = preview::Mounted::new();
        spawn(async move {
            let mut target = [0.; 4];
            let mut motion: Option<Spawned<()>> = None;
            while let Ok(next) = rx.recv().await {
                field.set(next.field);
                crop.set(next.chrome.crop);
                chrome.set(next.chrome);
                label.set(next.label);
                crosshair.set(next.crosshair);
                loupe_rx.update(next.loupe, next.loupe_zoom, (w, h));
                eraser.set(next.eraser);
                // A release must cancel in-flight easing even when the
                // last cell and the committed crop have identical bounds.
                let previous = snap.get_untracked();
                if next.rect != target || next.snap != previous {
                    if let Some(task) = motion.take() {
                        task.cancel();
                    }
                    target = next.rect;
                    snap.set(next.snap);
                    if next.snap.animates_from(previous) && crate::capsule::enabled() {
                        motion = Some(animate_hover(rect, target));
                    } else {
                        rect.set(target);
                    }
                }
                bar.update(next.bar);
                draft.set(next.lens);
                layers.update(next.preview);
            }
        });
        let shade = || view().absolute().bg(rgba(ui::theme::c().dim()));
        container
            .cursor(move || chrome.get().cursor)
            .child(image(src).w_full().h_full().object_fit(ResizeMode::Stretch))
            .child(layers.render())
            .child(dynamic(move || {
                draft.get().map(|d| d.render(lens_image.clone(), w, h))
            }))
            .child(
                shade()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(move || px(rect.get()[1])),
            )
            .child(
                shade()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .top(move || px(rect.get()[3])),
            )
            .child(
                shade()
                    .left_0()
                    .top(move || px(rect.get()[1]))
                    .h(move || px(rect.get()[3] - rect.get()[1]))
                    .w(move || px(rect.get()[0])),
            )
            .child(
                shade()
                    .right_0()
                    .top(move || px(rect.get()[1]))
                    .h(move || px(rect.get()[3] - rect.get()[1]))
                    .left(move || px(rect.get()[2])),
            )
            .child(dynamic(move || {
                (snap.get() == Snap::Hover).then(|| hud::hover_frame(rect))
            }))
            .child(dynamic(move || chrome.get().render().into_element()))
            .child(dynamic(move || {
                let mut border = crop.get();
                if snap.get() == Snap::Range {
                    border.set_edges(rect.get());
                }
                border.render().into_element()
            }))
            .child(dynamic(move || {
                crosshair.get().map(|[x, y]| {
                    view()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w_full()
                        .h_full()
                        .child(
                            view()
                                .absolute()
                                .left(px(x))
                                .w(px(1.))
                                .h_full()
                                .bg(rgba(c.accent)),
                        )
                        .child(
                            view()
                                .absolute()
                                .top(px(y))
                                .h(px(1.))
                                .w_full()
                                .bg(rgba(c.accent)),
                        )
                })
            }))
            .child(dynamic(move || eraser.get().map(eraser_ring)))
            .child(dynamic(move || {
                label
                    .get()
                    .map(|value| hud::selection_label(value, rect.get(), w, h))
            }))
            .child(loupe.render())
            .child(dynamic(move || {
                field.get().map(|f| f.render().into_element())
            }))
            .child(bar.view())
    }
}

pub fn pin(frame: Arc<Capture>, rx: async_channel::Receiver<Scene>, controls: PinControls) -> Root {
    Root::new::<Canvas>(move || {
        Native(Frame(
            Some((frame.clone(), rx.clone())),
            Some(controls.clone()),
        ))
    })
}
fn eraser_ring(ring: model::session::EraserChrome) -> impl IntoElement {
    view()
        .absolute()
        .left(px(f32::from(ring.center.x) - ring.radius))
        .top(px(f32::from(ring.center.y) - ring.radius))
        .w(px(2. * ring.radius))
        .h(px(2. * ring.radius))
        .rounded(px(ring.radius))
        .border_1()
        .border_color(rgba(0xcc202020))
        .child(
            view()
                .w_full()
                .h_full()
                .rounded(px(ring.radius))
                .border_1()
                .border_color(rgba(0xffffffff)),
        )
}

fn pin_editor(src: ImageSrc, rx: async_channel::Receiver<Scene>) -> impl IntoElement {
    let bar = super::bar::render::Mounted::new();
    let field = signal(None::<super::editing::Field>);
    let layers = preview::Mounted::new();
    let chrome = signal(hud::Chrome::default());
    let crop = signal(hud::CropChrome::default());
    let eraser = signal(None::<model::session::EraserChrome>);
    spawn(async move {
        while let Ok(scene) = rx.recv().await {
            crop.set(scene.chrome.crop);
            chrome.set(scene.chrome);
            field.set(scene.field);
            eraser.set(scene.eraser);
            bar.update(scene.bar);
            layers.update(scene.preview);
        }
    });
    view()
        .cursor(move || chrome.get().cursor)
        .flex_1()
        .child(image(src).w_full().h_full().object_fit(ResizeMode::Stretch))
        .child(layers.render())
        .child(dynamic(move || chrome.get().render().into_element()))
        .child(dynamic(move || crop.get().render().into_element()))
        .child(dynamic(move || eraser.get().map(eraser_ring)))
        .child(dynamic(move || {
            field.get().map(|f| f.render().into_element())
        }))
        .child(bar.view())
}

#[cfg(any(not(target_os = "linux"), test))]
fn pin_view(
    src: ImageSrc,
    rx: async_channel::Receiver<Scene>,
    actions: async_channel::Sender<super::pins::Command>,
) -> impl IntoElement {
    use super::pins::Command::*;
    let c = ui::theme::c();
    let frame = signal(src);
    let ghost = signal(false);
    spawn(async move {
        while let Ok(scene) = rx.recv().await {
            if let Some(f) = scene.pin {
                frame.set(ImageSrc::rgba(f.width, f.height, Buffer(f)));
            }
            ghost.set(scene.ghost);
        }
    });
    let border = model::settings::current().pin().show_border;
    let mut content = view().cursor(Cursor::Grab).flex_1().child(dynamic(move || {
        let layer = view().absolute().left_0().top_0().w_full().h_full().child(
            image(frame.get())
                .w_full()
                .h_full()
                .object_fit(ResizeMode::Stretch),
        );
        // An in-flow border would shrink the image and resample every pixel.
        if border {
            layer.child(
                view()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w_full()
                    .h_full()
                    .border_1()
                    .border_color(rgba(c.pin_border)),
            )
        } else {
            layer
        }
    }));
    {
        let unlock = actions.clone();
        content = content.child(dynamic(move || {
            let tx = unlock.clone();
            ghost.get().then(|| {
                super::pins::popup::unlock_button()
                    .absolute()
                    .right_0()
                    .top_0()
                    .on_press(move || {
                        if let Err(e) = tx.try_send(UnlockOne) {
                            eprintln!("[shotori] unlock: {e}")
                        }
                    })
                    .into_element()
            })
        }));
    }
    content
        .on_context_menu(move |ev: &nsh_core::ContextMenuEvent| {
            if !ghost.get() {
                let at = ev.page_position;
                if let Err(e) = actions.try_send(Menu(Some((at.x.0, at.y.0)))) {
                    eprintln!("[shotori] open pin menu: {e}");
                }
            }
        })
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_consecutive_targets_in_the_same_snap_mode_ease() {
        assert!(Snap::Range.animates_from(Snap::Range));
        assert!(Snap::Hover.animates_from(Snap::Hover));
        assert!(!Snap::Range.animates_from(Snap::Hover));
        assert!(!Snap::Direct.animates_from(Snap::Range));
        assert!(!Snap::Hover.animates_from(Snap::Range));
        assert!(!Snap::Direct.animates_from(Snap::Direct));
    }

    #[test]
    fn hover_edges_ease_together_and_finish_exactly_even_after_a_slow_frame() {
        let a = [0., 10., 80., 42.];
        let b = [16., 2., 48., 50.];
        assert_eq!(hover_step(a, b, 0.), a);
        assert_eq!(hover_step(a, b, HOVER_MS / 2.), [14., 3., 52., 49.]);
        assert_eq!(hover_step(a, b, HOVER_MS), b);
        assert_eq!(hover_step(a, b, HOVER_MS * 2.), b);
    }

    #[test]
    fn reversing_mid_flight_starts_at_the_painted_edges() {
        let a = [0., 0., 1., 1.];
        let b = [140.5, 200., 280., 300.];
        let current = hover_step(a, b, 31.);
        assert_eq!(hover_step(current, a, 0.), current);
        let [l, t, r, bottom] = hover_step(current, a, 42.);
        assert!(0. < l && l < current[0] && l < r);
        assert!(0. < t && t < current[1] && t < bottom);
    }
}

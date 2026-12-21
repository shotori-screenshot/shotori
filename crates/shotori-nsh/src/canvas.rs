//! Native Shell paints one immutable RGBA image and four reactive dimming strips.
pub(super) mod hud;
pub(super) mod lens;
#[cfg(target_os = "linux")]
pub(super) mod pin_board;
pub(super) mod preview;
use nsh_core::{
    element::{AnyValue, ImageSrc, NoEvent, PropError, PropSpec, Root, TsTypes},
    prelude::*,
};
use platform::capture::Capture;
use std::sync::Arc;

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
    pub eraser: Option<model::session::EraserChrome>,
    pub hover: bool,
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
const HOVER_MS: f32 = 110.;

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
        // Keep the capture and crosshair mounted as the handle moves.
        let loupe_visible = signal(false);
        let loupe = signal([0_f32; 4]);
        let cfg = model::settings::current();
        let side = cfg.capture().loupe_size.side_px();
        let zoom = f32::from(cfg.capture().loupe_zoom);
        let eraser = signal(None::<model::session::EraserChrome>);
        let source = src.clone();
        let lens_image = src.clone();
        let draft = signal(None::<lens::Draft>);
        let c = ui::theme::c();
        let hover = signal(false);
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
                if let Some(lens) = next.loupe {
                    let bounds = ui::hud::loupe_frame_sized(
                        lens.focus,
                        lens.outward,
                        geometry::size(geometry::px(w), geometry::px(h)),
                        side,
                    );
                    loupe.set([
                        bounds.left().into(),
                        bounds.top().into(),
                        side / 2. - f32::from(lens.focus.x) * zoom,
                        side / 2. - f32::from(lens.focus.y) * zoom,
                    ]);
                }
                loupe_visible.set(next.loupe.is_some());
                eraser.set(next.eraser);
                let was_hover = hover.get_untracked();
                if next.rect != target || next.hover != was_hover {
                    if let Some(task) = motion.take() {
                        task.cancel();
                    }
                    target = next.rect;
                    hover.set(next.hover);
                    if was_hover
                        && next.hover
                        && !reduce_motion()
                        && !model::settings::current().capture().reduce_motion
                    {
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
            .child(dynamic(move || hover.get().then(|| hud::hover_frame(rect))))
            .child(dynamic(move || chrome.get().render().into_element()))
            .child(dynamic(move || crop.get().render().into_element()))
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
            .child(dynamic(move || {
                loupe_visible.get().then(|| {
                    view()
                        .absolute()
                        .left(move || px(loupe.get()[0]))
                        .top(move || px(loupe.get()[1]))
                        .w(px(side))
                        .h(px(side))
                        .rounded(px(8.))
                        .overflow_hidden()
                        .bg(rgba(c.chip_bg))
                        .border_1()
                        .border_color(rgba(c.accent))
                        .child(
                            image(source.clone())
                                .absolute()
                                .left(move || px(loupe.get()[2]))
                                .top(move || px(loupe.get()[3]))
                                .w(px(w * zoom))
                                .h(px(h * zoom))
                                .object_fit(ResizeMode::Stretch),
                        )
                        .child(
                            view()
                                .absolute()
                                .left(px(side / 2.))
                                .w(px(1.))
                                .h_full()
                                .bg(rgba(c.accent)),
                        )
                        .child(
                            view()
                                .absolute()
                                .top(px(side / 2.))
                                .h(px(1.))
                                .w_full()
                                .bg(rgba(c.accent)),
                        )
                })
            }))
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
                nsh_base::button()
                    .absolute()
                    .right_0()
                    .top_0()
                    .size(px(super::pins::CHIP as f32))
                    .rounded(px(5.))
                    .bg(rgba(c.toolbar_bg))
                    .items_center()
                    .justify_center()
                    .accessibility_label(i18n::t!("pin.menu.unlock_all").into_owned())
                    .child(
                        image(ImageSrc::svg_markup(&ui::toolbar::glyph("lock").replace(
                            "currentColor",
                            &format!("#{:06x}", c.toolbar_text >> 8),
                        )))
                        .size(px(13.)),
                    )
                    .on_press(move || {
                        if let Err(e) = tx.try_send(Ghost) {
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

#[derive(Clone, Default)]
pub struct Update {
    camera: Camera,
    pub paused: bool,
    pub horizontal: bool,
    pub locked: bool,
    pub peeking: bool,
    pub status: String,
    pub image: Option<(u32, u32, Arc<Vec<u8>>)>,
    pub label: String,
}
#[derive(Clone, Copy, PartialEq, Default)]
struct Camera {
    ratio: f32,
    fraction: f32,
    viewport: Option<(u32, u32)>,
}
impl Update {
    pub fn scrollable(&self) -> bool {
        self.camera.fraction > 0. && self.camera.fraction < 1.
    }

    pub fn viewport(
        &mut self,
        peeking: bool,
        len: u32,
        top: u32,
        rows: u32,
        offset: Option<u32>,
        extent: u32,
    ) -> bool {
        let span = len.saturating_sub(rows);
        let camera = Camera {
            ratio: top.min(span) as f32 / span.max(1) as f32,
            fraction: rows.min(len) as f32 / len.max(1) as f32,
            viewport: offset.map(|o| (o, extent)),
        };
        let changed = self.camera != camera || self.peeking != peeking;
        self.peeking = peeking;
        self.camera = camera;
        changed
    }
}

// The camera must use the same well as the rendered bitmap, including the
// reserved rail. Otherwise part of a tall sheet can never be scrubbed to.
pub(super) fn preview_size(w: i32, h: i32) -> (u32, u32) {
    let header = if h >= 142 {
        44
    } else if h >= 96 {
        22
    } else {
        0
    };
    ((w - 28).max(1) as u32, (h - 48 - header).max(1) as u32)
}

pub enum PreviewCommand {
    Key(&'static str),
    Wheel(i32),
    Seek(f32),
}
#[derive(Clone, Default)]
struct Subscriber(
    Option<async_channel::Receiver<Update>>,
    Option<async_channel::Sender<PreviewCommand>>,
    i32,
    i32,
);
impl PartialEq for Subscriber {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.same_channel(b),
            (None, None) => true,
            _ => false,
        }
    }
}

pub fn progress(
    rx: async_channel::Receiver<Update>,
    tx: async_channel::Sender<PreviewCommand>,
    w: i32,
    h: i32,
) -> Root {
    Root::new::<Progress>(move || Native(Subscriber(Some(rx.clone()), Some(tx.clone()), w, h)))
}
struct Progress;
impl Component for Progress {
    type Props = Native<Subscriber>;
    type Event = NoEvent;
    fn view(Native(Subscriber(rx, tx, w, h)): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let c = ui::theme::c();
        let label = signal(String::new());
        let status = signal(String::new());
        let buttons = signal((false, false, false, false));
        let sample = preview::Mounted::new();
        let fit = signal((0f32, 0f32, 0f32));
        let camera = signal(Camera::default());
        let (iw, ih) = preview_size(w, h);
        let (iw, ih) = (iw as f32, ih as f32);
        if let Some(rx) = rx {
            spawn(async move {
                // Each RGBA source has a fresh texture key. Keep the last
                // bitmap mounted across viewport and status-only updates.
                let mut previous = None;
                while let Ok(update) = rx.recv().await {
                    camera.set(update.camera);
                    label.set(update.label);
                    status.set(update.status);
                    buttons.set((
                        update.paused,
                        update.horizontal,
                        update.locked,
                        update.peeking,
                    ));
                    if let Some((w, h, bytes)) = update.image
                        && !previous
                            .as_ref()
                            .is_some_and(|old| Arc::ptr_eq(old, &bytes))
                    {
                        previous = Some(bytes.clone());
                        let (layers, layout) = preview::Layers::scroll((iw, ih), w, h, bytes);
                        sample.update(layers);
                        fit.set(layout);
                    }
                }
            });
        }
        let mut panel = view()
            .flex_1()
            .p(px(6.))
            .gap(px(4.))
            .rounded(px(12.))
            .bg(rgba(c.toolbar_bg))
            .border_1()
            .border_color(rgba(c.toolbar_border))
            .when(cfg!(target_os = "macos"), |s| {
                s.bg(rgba(c.toolbar_bg).opacity(0.75))
                    .backdrop_blur(px(14.))
                    .glass_effect(nsh_core::GlassEffect::Regular)
            })
            .when(cfg!(windows), |s| {
                s.bg(rgba(c.toolbar_bg).opacity(0.88))
                    .windows_backdrop(Some(nsh_core::WindowsBackdrop::default()))
            });
        if h >= 96 {
            panel = panel.child(
                text(move || label.get())
                    .h(px(18.))
                    .text_color(rgba(c.toolbar_text))
                    .text_sm(),
            );
        }
        if h >= 142 {
            panel = panel.child(
                text(move || status.get())
                    .h(px(18.))
                    .text_color(rgba(c.hint_text))
                    .text_xs(),
            );
        }
        let wheel = tx.clone();
        let scrub = tx.clone();
        let grab = signal(0f32);
        let thumb = move || (ih * camera.get().fraction).clamp(ih.min(18.), ih);
        let seek = move |y: f32| {
            let travel = ih - thumb();
            if travel > 0.
                && let Some(tx) = &scrub
                && let Err(err) = tx.try_send(PreviewCommand::Seek(
                    ((y - grab.get()) / travel).clamp(0., 1.),
                ))
            {
                eprintln!("[shotori] scroll seek: {err}");
            }
        };
        let press = seek.clone();
        panel
            .child(
                view()
                    .w(px(iw + 14.))
                    .h(px(ih))
                    .flex_row()
                    .overflow_hidden()
                    .on_wheel(move |event: &WheelEvent| {
                        let delta = event.delta.points(px(40.));
                        let d = if delta.x.0.abs() > delta.y.0.abs() {
                            delta.x.0
                        } else {
                            delta.y.0
                        };
                        let step = (d * 18. / 40.).round() as i32;
                        if step != 0
                            && fit.get().2 > 0.
                            && let Some(tx) = &wheel
                            && let Err(e) = tx.try_send(PreviewCommand::Wheel(step))
                        {
                            eprintln!("[shotori] scroll wheel: {e}");
                        }
                    })
                    .child(
                        view()
                            .w(px(iw))
                            .h(px(ih))
                            .items_center()
                            .overflow_hidden()
                            .child(sample.render())
                            .child(
                                view()
                                    .w(move || px(fit.get().0))
                                    .h(move || px(fit.get().1))
                                    .overflow_hidden()
                                    .child(dynamic(move || {
                                        let (sw, sh, scale) = fit.get();
                                        let (o, n) = camera.get().viewport?;
                                        let horizontal = buttons.get().1;
                                        let (o, n) = (o as f32 * scale, n as f32 * scale);
                                        if n + 1. >= if horizontal { sw } else { sh } {
                                            return None;
                                        }
                                        let mark = view()
                                            .absolute()
                                            .border_1()
                                            .border_color(rgba(c.accent));
                                        Some(if horizontal {
                                            mark.left(px(o)).w(px(n)).h_full()
                                        } else {
                                            mark.top(px(o)).h(px(n)).w_full()
                                        })
                                    })),
                            ),
                    )
                    .child(when(
                        move || camera.get().fraction > 0. && camera.get().fraction < 1.,
                        move || {
                            let press = press.clone();
                            let seek = seek.clone();
                            view()
                                .w(px(14.))
                                .h(px(ih))
                                .items_center()
                                .claim_touches(
                                    TouchClaim::on_start().ask(|r: &ClaimRequest| r.claim()),
                                )
                                .keep_touches(true)
                                .on_responder_grant(move |e: &ResponderEvent| {
                                    let y = e.location.y.0;
                                    let off = y - camera.get().ratio * (ih - thumb());
                                    grab.set(if (0.0..=thumb()).contains(&off) {
                                        off
                                    } else {
                                        thumb() / 2.
                                    });
                                    press(y);
                                })
                                .on_responder_move(move |e: &ResponderEvent| seek(e.location.y.0))
                                .child(
                                    view()
                                        .pointer_events(PointerEvents::None)
                                        .w(px(4.))
                                        .h_full()
                                        .rounded(px(2.))
                                        .bg(rgba(c.toolbar_border)),
                                )
                                .child(
                                    view()
                                        .absolute()
                                        .pointer_events(PointerEvents::None)
                                        .w(px(8.))
                                        .h(move || px(thumb()))
                                        .top(move || px(camera.get().ratio * (ih - thumb())))
                                        .rounded(px(4.))
                                        .bg(rgba(c.accent)),
                                )
                        },
                    )),
            )
            .child(dynamic(move || {
                let (pause, horizontal, locked, peeking) = buttons.get();
                let mut row = nsh_base::toolbar()
                    .flex_row()
                    .h(px(30.))
                    .items_center()
                    .justify_center();
                let Some(tx) = &tx else { return row };
                for (cmd, icon, key) in [
                    if pause {
                        ("space", "play", "scroll.action.resume")
                    } else {
                        ("space", "pause", "scroll.action.pause")
                    },
                    if horizontal {
                        ("axis", "arrow-down", "scroll.action.axis_vertical")
                    } else {
                        ("axis", "arrow-right", "scroll.action.axis_horizontal")
                    },
                    ("follow", "eye", "scroll.action.follow"),
                    ("p", "pin", "toolbar.pin"),
                    ("s", "save", "toolbar.save"),
                    ("c", "copy", "toolbar.copy"),
                    ("escape", "x", "scroll.action.cancel"),
                ] {
                    if (cmd == "axis" && locked) || (cmd == "follow" && !peeking) {
                        continue;
                    }
                    let send = tx.clone();
                    let label = i18n::t!(key).into_owned();
                    let side = ((w - 16) as f32 / 7.).min(30.);
                    row = row.child(
                        nsh_base::button()
                            .size(px(side))
                            .rounded(px(6.))
                            .items_center()
                            .justify_center()
                            .hover(move |s| s.bg(rgba(c.toolbar_hover)))
                            .accessibility_label(label.clone())
                            .tooltip(
                                view()
                                    .p_2()
                                    .bg(rgba(c.toolbar_bg))
                                    .child(text(label).text_color(rgba(c.toolbar_text))),
                            )
                            .child(
                                image(ImageSrc::svg_markup(&ui::toolbar::glyph(icon).replace(
                                    "currentColor",
                                    &format!("#{:06x}", c.toolbar_text >> 8),
                                )))
                                .size(px(16.)),
                            )
                            .on_press(move || {
                                if let Err(e) = send.try_send(PreviewCommand::Key(cmd)) {
                                    eprintln!("[shotori] scroll command: {e}")
                                }
                            }),
                    );
                }
                row
            }))
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Debug, PartialEq)]
pub enum RecordHudUpdate {
    Recording {
        elapsed: String,
        paused: bool,
    },
    Progress {
        label: String,
        fraction: Option<f32>,
        pulse: u32,
    },
}

#[cfg(any(target_os = "linux", test))]
fn progress_bar_geometry(track_w: f32, fraction: Option<f32>, pulse: u32) -> (f32, f32) {
    match fraction {
        Some(f) => {
            let f = f.clamp(0., 1.);
            let width = if f > 0. { (track_w * f).max(6.) } else { 0. };
            (0., width.min(track_w))
        }
        None => {
            let bar_w = (track_w * 0.30).max(24.).min(track_w);
            let step = pulse % 32;
            let t = if step <= 16 {
                step as f32 / 16.
            } else {
                (32 - step) as f32 / 16.
            };
            ((track_w - bar_w) * t, bar_w)
        }
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug)]
pub enum RecordHudCmd {
    TogglePause,
    Save,
    Copy,
    Cancel,
}

#[cfg(target_os = "linux")]
#[derive(Clone, Default)]
struct RecordSub(
    Option<async_channel::Receiver<RecordHudUpdate>>,
    Option<async_channel::Sender<RecordHudCmd>>,
    i32,
    i32,
);
#[cfg(target_os = "linux")]
impl PartialEq for RecordSub {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.same_channel(b),
            (None, None) => true,
            _ => false,
        }
    }
}

#[cfg(target_os = "linux")]
pub fn record_bar(
    rx: async_channel::Receiver<RecordHudUpdate>,
    tx: async_channel::Sender<RecordHudCmd>,
    w: i32,
    h: i32,
) -> Root {
    Root::new::<RecordBar>(move || Native(RecordSub(Some(rx.clone()), Some(tx.clone()), w, h)))
}

#[cfg(target_os = "linux")]
pub fn record_progress_bar(rx: async_channel::Receiver<RecordHudUpdate>, w: i32, h: i32) -> Root {
    Root::new::<RecordBar>(move || Native(RecordSub(Some(rx.clone()), None, w, h)))
}

#[cfg(target_os = "linux")]
struct RecordBar;
#[cfg(target_os = "linux")]
impl Component for RecordBar {
    type Props = Native<RecordSub>;
    type Event = NoEvent;

    fn view(Native(RecordSub(rx, tx, w, h)): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let c = ui::theme::c();
        let in_progress = signal(tx.is_none());
        let elapsed = signal("00:00".to_owned());
        let paused = signal(false);
        let prog_label = signal(i18n::t!("record.hud.finalizing").into_owned());
        let prog_frac = signal::<Option<f32>>(None);
        let prog_pulse = signal(0u32);
        if let Some(rx) = rx {
            spawn(async move {
                while let Ok(update) = rx.recv().await {
                    match update {
                        RecordHudUpdate::Recording {
                            elapsed: e,
                            paused: p,
                        } => {
                            in_progress.set(false);
                            elapsed.set(e);
                            paused.set(p);
                        }
                        RecordHudUpdate::Progress {
                            label,
                            fraction,
                            pulse,
                        } => {
                            in_progress.set(true);
                            prog_label.set(label);
                            prog_frac.set(fraction);
                            prog_pulse.set(pulse);
                        }
                    }
                }
            });
        }

        let track_w = (w - 22).max(40) as f32;
        view()
            .w(px(w as f32))
            .h(px(h as f32))
            .rounded(px(12.))
            .bg(rgba(c.toolbar_bg))
            .border_1()
            .border_color(rgba(c.toolbar_border))
            .child(dynamic(move || {
                if in_progress.get() {
                    return view()
                        .w_full()
                        .h_full()
                        .px(px(10.))
                        .py(px(5.))
                        .justify_between()
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .child(
                                    text(move || prog_label.get())
                                        .text_xs()
                                        .text_color(rgba(c.toolbar_text)),
                                )
                                .child(
                                    text(move || {
                                        prog_frac
                                            .get()
                                            .map(|f| {
                                                format!(
                                                    "{}%",
                                                    (f.clamp(0., 1.) * 100.).round() as u32
                                                )
                                            })
                                            .unwrap_or_default()
                                    })
                                    .text_xs()
                                    .text_color(rgba(c.hint_text)),
                                ),
                        )
                        .child(
                            view()
                                .w(px(track_w))
                                .h(px(4.))
                                .rounded(px(2.))
                                .bg(rgba(c.toolbar_border))
                                .overflow_hidden()
                                .child(
                                    view()
                                        .absolute()
                                        .top(px(0.))
                                        .h_full()
                                        .rounded(px(2.))
                                        .bg(rgba(c.accent))
                                        .left(move || {
                                            px(progress_bar_geometry(
                                                track_w,
                                                prog_frac.get(),
                                                prog_pulse.get(),
                                            )
                                            .0)
                                        })
                                        .w(move || {
                                            px(progress_bar_geometry(
                                                track_w,
                                                prog_frac.get(),
                                                prog_pulse.get(),
                                            )
                                            .1)
                                        }),
                                ),
                        );
                }

                let mut row = view()
                    .w_full()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(10.))
                    .gap(px(6.))
                    .child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap(px(6.))
                            .child(view().size(px(8.)).rounded(px(4.)).bg(move || {
                                if paused.get() {
                                    rgba(0xf5a623ff)
                                } else {
                                    rgba(0xe5484dff)
                                }
                            }))
                            .child(
                                text(move || elapsed.get())
                                    .text_color(rgba(c.toolbar_text))
                                    .text_sm(),
                            ),
                    );

                let pause_tx = tx.clone();
                row = row.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(4.))
                        .child(dynamic(move || {
                            let is_paused = paused.get();
                            let send = pause_tx.clone();
                            let (icon, key) = if is_paused {
                                ("play", "record.hud.resume")
                            } else {
                                ("pause", "record.hud.pause")
                            };
                            let label = i18n::t!(key).into_owned();
                            nsh_base::button()
                                .size(px(28.))
                                .rounded(px(6.))
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(rgba(c.toolbar_hover)))
                                .accessibility_label(label.clone())
                                .child(
                                    image(ImageSrc::svg_markup(&ui::toolbar::glyph(icon).replace(
                                        "currentColor",
                                        &format!("#{:06x}", c.toolbar_text >> 8),
                                    )))
                                    .size(px(15.)),
                                )
                                .on_press(move || {
                                    if let Some(send) = &send
                                        && let Err(e) = send.try_send(RecordHudCmd::TogglePause)
                                    {
                                        eprintln!("[shotori] record command: {e}");
                                    }
                                })
                        }))
                        .child({
                            let send = tx.clone();
                            let label = i18n::t!("record.hud.save").into_owned();
                            nsh_base::button()
                                .size(px(28.))
                                .rounded(px(6.))
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(rgba(c.toolbar_hover)))
                                .accessibility_label(label)
                                .child(
                                    image(ImageSrc::svg_markup(
                                        &ui::toolbar::glyph("save").replace(
                                            "currentColor",
                                            &format!("#{:06x}", c.toolbar_text >> 8),
                                        ),
                                    ))
                                    .size(px(15.)),
                                )
                                .on_press(move || {
                                    if let Some(send) = &send
                                        && let Err(e) = send.try_send(RecordHudCmd::Save)
                                    {
                                        eprintln!("[shotori] record command: {e}");
                                    }
                                })
                        })
                        .child({
                            let send = tx.clone();
                            let label = i18n::t!("record.hud.copy").into_owned();
                            nsh_base::button()
                                .size(px(28.))
                                .rounded(px(6.))
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(rgba(c.toolbar_hover)))
                                .accessibility_label(label)
                                .child(
                                    image(ImageSrc::svg_markup(
                                        &ui::toolbar::glyph("copy").replace(
                                            "currentColor",
                                            &format!("#{:06x}", c.toolbar_text >> 8),
                                        ),
                                    ))
                                    .size(px(15.)),
                                )
                                .on_press(move || {
                                    if let Some(send) = &send
                                        && let Err(e) = send.try_send(RecordHudCmd::Copy)
                                    {
                                        eprintln!("[shotori] record command: {e}");
                                    }
                                })
                        })
                        .child({
                            let send = tx.clone();
                            let label = i18n::t!("record.hud.cancel").into_owned();
                            nsh_base::button()
                                .size(px(28.))
                                .rounded(px(6.))
                                .items_center()
                                .justify_center()
                                .hover(move |s| s.bg(rgba(c.toolbar_hover)))
                                .accessibility_label(label)
                                .child(
                                    image(ImageSrc::svg_markup(&ui::toolbar::glyph("x").replace(
                                        "currentColor",
                                        &format!("#{:06x}", c.toolbar_text >> 8),
                                    )))
                                    .size(px(15.)),
                                )
                                .on_press(move || {
                                    if let Some(send) = &send
                                        && let Err(e) = send.try_send(RecordHudCmd::Cancel)
                                    {
                                        eprintln!("[shotori] record command: {e}");
                                    }
                                })
                        }),
                );
                row
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn progress_bar_geometry_stays_within_track_for_determinate_and_indeterminate() {
        let track = 226.;
        assert_eq!(progress_bar_geometry(track, Some(0.), 0), (0., 0.));
        assert_eq!(progress_bar_geometry(track, Some(0.5), 0), (0., 113.));
        assert_eq!(progress_bar_geometry(track, Some(1.5), 0), (0., track));
        assert_eq!(progress_bar_geometry(track, Some(0.001), 0), (0., 6.));

        for pulse in 0..64 {
            let (left, width) = progress_bar_geometry(track, None, pulse);
            assert!(left >= 0., "left negative at pulse {pulse}: {left}");
            assert!(width >= 24. && width <= track);
            assert!(left + width <= track + 0.01);
        }
        assert_eq!(progress_bar_geometry(track, None, 0).0, 0.);
        let mid = progress_bar_geometry(track, None, 16);
        assert!(((mid.0 + mid.1) - track).abs() < 0.01);
    }
}

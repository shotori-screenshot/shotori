//! Native Shell paints one immutable RGBA image and four reactive dimming strips.
pub(super) mod hud;
pub(super) mod preview;
use nsh_core::{
    element::{AnyValue, ImageSrc, NoEvent, PropError, PropSpec, Root, TsTypes},
    prelude::*,
};
use platform::capture::Capture;
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Scene {
    pub pin: Option<Arc<Capture>>,
    pub ghost: bool,
    pub annotating: bool,
    pub(super) field: Option<super::editing::Field>,
    pub(super) chrome: hud::Chrome,
    pub label: Option<String>,
    pub crosshair: Option<[f32; 2]>,
    pub loupe: Option<model::session::Loupe>,
    pub eraser: Option<model::session::EraserChrome>,
    pub rect: [f32; 4],
    pub bar: Option<super::bar::Bar>,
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
struct PinControls {
    actions: async_channel::Sender<super::pins::Command>,
    messages: async_channel::Receiver<String>,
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
        if self.1.is_some() != other.1.is_some() {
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
struct Native<T>(T);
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
        if let Some(actions) = props.1 {
            return container.child(pin_view(src, rx, actions));
        }
        platform::boot_mark("overlay first render");
        let chrome = signal(hud::Chrome::default());
        let label = signal(None::<String>);
        let crosshair = signal(None::<[f32; 2]>);
        let loupe = signal(None::<model::session::Loupe>);
        let eraser = signal(None::<model::session::EraserChrome>);
        let source = src.clone();
        let c = ui::theme::c();
        let rect = signal([0f32; 4]);
        let field = signal(None::<super::editing::Field>);
        let bar = super::bar::render::Mounted::new();
        let layers = preview::Mounted::new();
        spawn(async move {
            while let Ok(next) = rx.recv().await {
                field.set(next.field);
                chrome.set(next.chrome);
                label.set(next.label);
                crosshair.set(next.crosshair);
                loupe.set(next.loupe);
                eraser.set(next.eraser);
                rect.set(next.rect);
                bar.update(next.bar);
                layers.update(next.preview);
            }
        });
        let shade = || view().absolute().bg(rgba(ui::theme::c().dim()));
        container
            .cursor(move || chrome.get().cursor)
            .child(image(src).w_full().h_full().object_fit(ResizeMode::Stretch))
            .child(layers.render())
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
            .child(dynamic(move || chrome.get().render().into_element()))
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
            .child(dynamic(move || {
                eraser.get().map(|ring| {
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
                })
            }))
            .child(dynamic(move || {
                label
                    .get()
                    .map(|value| hud::selection_label(value, rect.get(), w, h))
            }))
            .child(dynamic(move || {
                loupe.get().map(|lens| {
                    let cfg = model::settings::current();
                    let side = cfg.capture().loupe_size.side_px();
                    let zoom = f32::from(cfg.capture().loupe_zoom);
                    let bounds = ui::hud::loupe_frame_sized(
                        lens.focus,
                        lens.outward,
                        geometry::size(geometry::px(w), geometry::px(h)),
                        side,
                    );
                    view()
                        .absolute()
                        .left(px(f32::from(bounds.left())))
                        .top(px(f32::from(bounds.top())))
                        .w(px(side))
                        .h(px(side))
                        .overflow_hidden()
                        .bg(rgba(c.chip_bg))
                        .border_1()
                        .border_color(rgba(c.accent))
                        .child(
                            image(source.clone())
                                .absolute()
                                .left(px(side / 2. - f32::from(lens.focus.x) * zoom))
                                .top(px(side / 2. - f32::from(lens.focus.y) * zoom))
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

pub fn pin(
    frame: Arc<Capture>,
    rx: async_channel::Receiver<Scene>,
    actions: async_channel::Sender<super::pins::Command>,
    messages: async_channel::Receiver<String>,
) -> Root {
    Root::new::<Canvas>(move || {
        Native(Frame(
            Some((frame.clone(), rx.clone())),
            Some(PinControls {
                actions: actions.clone(),
                messages: messages.clone(),
            }),
        ))
    })
}
fn pin_view(
    src: ImageSrc,
    rx: async_channel::Receiver<Scene>,
    PinControls { actions, messages }: PinControls,
) -> impl IntoElement {
    use super::pins::Command::*;
    use nsh_core::element::desktop::{MenuItem, popup_menu};
    let c = ui::theme::c();
    let notice = signal(None::<String>);
    let generation = signal(0u64);
    spawn(async move {
        while let Ok(message) = messages.recv().await {
            let id = generation.get().wrapping_add(1);
            generation.set(id);
            notice.set(Some(message));
            nsh_core::element::set_timeout(std::time::Duration::from_millis(1200), move || {
                if generation.get() == id {
                    notice.set(None);
                }
            });
        }
    });
    let frame = signal(src);
    let ghost = signal(false);
    let size = signal((0f32, 0f32));
    let editing = signal(false);
    let bar = super::bar::render::Mounted::new();
    let field = signal(None::<super::editing::Field>);
    let layers = preview::Mounted::new();
    let chrome = signal(hud::Chrome::default());
    spawn(async move {
        while let Ok(scene) = rx.recv().await {
            if let Some(f) = scene.pin {
                frame.set(ImageSrc::rgba(f.width, f.height, Buffer(f)));
            }
            ghost.set(scene.ghost);
            editing.set(scene.annotating);
            chrome.set(scene.chrome);
            field.set(scene.field);
            bar.update(scene.bar);
            layers.update(scene.preview);
        }
    });

    let mut content = view()
        .cursor(move || {
            if editing.get() {
                chrome.get().cursor
            } else {
                Cursor::Grab
            }
        })
        .flex_1()
        .on_layout(move |b: &Bounds<Points>| size.set((b.size.width.0, b.size.height.0)))
        .child(dynamic(move || {
            image(frame.get())
                .w_full()
                .h_full()
                .object_fit(ResizeMode::Stretch)
        }))
        .child(layers.render())
        .child(dynamic(move || chrome.get().render().into_element()))
        .child(dynamic(move || {
            field.get().map(|f| f.render().into_element())
        }))
        .child(bar.view());
    content = content.child(dynamic(move || {
        notice.get().map(|label| {
            view()
                .absolute()
                .top(px(6.))
                .left(px(6.))
                .px_2()
                .py(px(2.))
                .rounded(px(16.))
                .bg(rgba(c.capsule_surface()))
                .border_1()
                .border_color(rgba(c.capsule_border()))
                .child(text(label).text_xs().text_color(rgba(c.toolbar_text)))
        })
    }));
    if model::settings::current().pin().show_border {
        content = content.border_1().border_color(rgba(c.pin_border));
    }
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
    let menu_open = signal(false);
    content.on_context_menu(move |_: &nsh_core::ContextMenuEvent| {
        if editing.get() || ghost.get() || menu_open.get() {
            return;
        }
        let (width, height) = size.get();
        let mut items = Vec::new();
        for (cmd, key) in [
            (Annotate(width, height), "pin.menu.annotate"),
            (Copy, "toolbar.copy"),
            (Save, "toolbar.save"),
            (RotateLeft, "pin.menu.rotate_ccw"),
            (RotateRight, "pin.menu.rotate_cw"),
            (FlipH, "pin.menu.flip_h"),
            (FlipV, "pin.menu.flip_v"),
            (Gray, "pin.menu.grayscale"),
            (Invert, "pin.menu.invert"),
            (Reset, "pin.menu.reset_zoom"),
            (Collapse, "pin.menu.collapse"),
            (Ghost, "pin.menu.click_through"),
            (History, "pin.menu.history"),
            (Restore, "pin.menu.restore_closed"),
            (Paste, "pin.menu.paste"),
            (Ocr, "pin.menu.ocr"),
            (Qr, "pin.menu.qr"),
            #[cfg(target_os = "linux")]
            (Unlock, "pin.menu.unlock_all"),
            (Close, "common.close"),
        ] {
            if matches!(cmd, RotateLeft | Reset | History | Ocr | Close) {
                items.push(MenuItem::separator());
            }
            let tx = actions.clone();
            items.push(
                MenuItem::new(i18n::t!(key).into_owned()).on_select(move || {
                    if let Err(e) = tx.try_send(cmd) {
                        eprintln!("[shotori] pin command: {e}");
                    }
                }),
            );
        }
        if let Err(e) = actions.try_send(Menu(true)) {
            eprintln!("[shotori] open pin menu: {e}");
            return;
        }
        menu_open.set(true);
        let closed = popup_menu(items);
        let tx = actions.clone();
        // Dismissal by Escape or an outside click also releases the host's input guard.
        spawn(async move {
            closed.await;
            menu_open.set(false);
            if let Err(e) = tx.try_send(Menu(false)) {
                eprintln!("[shotori] close pin menu: {e}");
            }
        });
    })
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
struct Sample(Arc<Vec<u8>>);
impl AsRef<[u8]> for Sample {
    fn as_ref(&self) -> &[u8] {
        self.0.as_slice()
    }
}
impl Component for Progress {
    type Props = Native<Subscriber>;
    type Event = NoEvent;
    fn view(Native(Subscriber(rx, tx, w, h)): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let c = ui::theme::c();
        let label = signal(String::new());
        let status = signal(String::new());
        let buttons = signal((false, false, false, false));
        let sample = signal(ImageSrc::rgba(1, 1, [0u8; 4]));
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
                        let scale = (iw / w as f32).min(ih / h as f32);
                        fit.set((w as f32 * scale, h as f32 * scale, scale));
                        sample.set(ImageSrc::rgba(w, h, Sample(bytes)));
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
                            .child(
                                view()
                                    .w(move || px(fit.get().0))
                                    .h(move || px(fit.get().1))
                                    .overflow_hidden()
                                    .child(
                                        image(move || sample.get())
                                            .size_full()
                                            .object_fit(ResizeMode::Contain),
                                    )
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

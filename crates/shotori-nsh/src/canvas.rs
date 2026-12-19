//! Native Shell paints one immutable RGBA image and four reactive dimming strips.
pub(super) mod hud;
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
    pub preview: Option<Arc<model::session::RasterSelection>>,
    pub origin: [f32; 2],
}

struct Crop(Arc<model::session::RasterSelection>);
impl AsRef<[u8]> for Crop {
    fn as_ref(&self) -> &[u8] {
        &self.0.rgba
    }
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
        let bar = signal(None::<super::bar::Bar>);
        let layer = signal(None::<(ImageSrc, [f32; 4])>);
        spawn(async move {
            while let Ok(next) = rx.recv().await {
                field.set(next.field);
                chrome.set(next.chrome);
                label.set(next.label);
                crosshair.set(next.crosshair);
                loupe.set(next.loupe);
                eraser.set(next.eraser);
                rect.set(next.rect);
                if bar.get() != next.bar {
                    bar.set(next.bar);
                }
                layer.set(next.preview.map(|p| {
                    let b = p.bounds;
                    let box_ = [
                        f32::from(b.left()) - next.origin[0],
                        f32::from(b.top()) - next.origin[1],
                        b.size.width.into(),
                        b.size.height.into(),
                    ];
                    (ImageSrc::rgba(p.width, p.height, Crop(p)), box_)
                }));
            }
        });
        let shade = || view().absolute().bg(rgba(ui::theme::c().dim()));
        container
            .cursor(move || chrome.get().cursor)
            .child(image(src).w_full().h_full().object_fit(ResizeMode::Stretch))
            .child(dynamic(move || {
                layer.get().map(|(img, [x, y, w, h])| {
                    image(img)
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .object_fit(ResizeMode::Stretch)
                })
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
            .child(dynamic(move || {
                bar.get().map(|b| b.render().into_element())
            }))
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
    use nsh_base::{ContextMenuEvents, context_menu, menu_item};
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
    let bar = signal(None::<super::bar::Bar>);
    let field = signal(None::<super::editing::Field>);
    let preview = signal(None::<ImageSrc>);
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
            bar.set(scene.bar);
            preview.set(
                scene
                    .preview
                    .map(|p| ImageSrc::rgba(p.width, p.height, Crop(p))),
            );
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
            image(preview.get().unwrap_or_else(|| frame.get()))
                .w_full()
                .h_full()
                .object_fit(ResizeMode::Stretch)
        }))
        .child(dynamic(move || chrome.get().render().into_element()))
        .child(dynamic(move || {
            field.get().map(|f| f.render().into_element())
        }))
        .child(dynamic(move || {
            bar.get().map(|b| b.render().into_element())
        }));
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
    let notify = actions.clone();
    let mut menu = context_menu()
        .disabled(move || editing.get() || ghost.get())
        .flex_1()
        .trigger(content)
        .popup_style(move |s| {
            s.p_1()
                .rounded(px(12.))
                .bg(rgba(c.toolbar_bg))
                .border_1()
                .border_color(rgba(c.toolbar_border))
        })
        .on_open_change(move |event: &ContextMenuEvents| {
            if let ContextMenuEvents::OpenChange(open, _) = event
                && let Err(e) = notify.try_send(Menu(*open))
            {
                eprintln!("[shotori] pin menu: {e}")
            }
        });
    let mut list = view().w(px(174.));
    for (cmd, key) in [
        (Annotate(0., 0.), "pin.menu.annotate"),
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
        let tx = actions.clone();
        let label = i18n::t!(key).into_owned();
        list = list.child(
            menu_item()
                .accessibility_label(label.clone())
                .px_2()
                .h(px(28.))
                .justify_center()
                .rounded(px(6.))
                .hover(move |s| s.bg(rgba(c.toolbar_hover)))
                .child(text(label).text_sm().text_color(rgba(c.toolbar_text)))
                .on_select(move || {
                    let cmd = if matches!(cmd, Annotate(..)) {
                        let (w, h) = size.get();
                        Annotate(w, h)
                    } else {
                        cmd
                    };
                    if let Err(e) = tx.try_send(cmd) {
                        eprintln!("[shotori] pin command: {e}")
                    }
                }),
        );
    }
    menu = menu.child(scroll().max_h(px(310.)).child(list));
    menu
}

#[derive(Clone, Default)]
pub struct Update {
    pub ratio: Option<f64>,
    pub paused: bool,
    pub horizontal: bool,
    pub locked: bool,
    pub peeking: bool,
    pub status: String,
    pub image: Option<(u32, u32, Arc<Vec<u8>>)>,
    pub label: String,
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
        let sample = signal(None::<ImageSrc>);
        let ratio = signal(None::<f64>);
        if let Some(rx) = rx {
            spawn(async move {
                while let Ok(update) = rx.recv().await {
                    ratio.set(update.ratio);
                    label.set(update.label);
                    status.set(update.status);
                    buttons.set((
                        update.paused,
                        update.horizontal,
                        update.locked,
                        update.peeking,
                    ));
                    if let Some((w, h, bytes)) = update.image {
                        sample.set(Some(ImageSrc::rgba(w, h, Sample(bytes))));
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
            .border_color(rgba(c.toolbar_border));
        if h >= 110 {
            panel = panel.child(
                text(move || label.get())
                    .text_color(rgba(c.toolbar_text))
                    .text_sm(),
            );
        }
        if h >= 142 {
            panel = panel.child(
                text(move || status.get())
                    .text_color(rgba(c.hint_text))
                    .text_xs(),
            );
        }
        let wheel = tx.clone();
        let scrub = tx.clone();
        panel
            .child(
                view()
                    .flex_1()
                    .flex_row()
                    .min_h_0()
                    .on_wheel(move |event: &WheelEvent| {
                        let delta = event.delta.points(px(40.));
                        let d = if delta.x.0.abs() > delta.y.0.abs() {
                            delta.x.0
                        } else {
                            delta.y.0
                        };
                        let step = (d * 18. / 40.).round() as i32;
                        if step != 0
                            && sample.get().is_some()
                            && let Some(tx) = &wheel
                            && let Err(e) = tx.try_send(PreviewCommand::Wheel(step))
                        {
                            eprintln!("[shotori] scroll wheel: {e}");
                        }
                    })
                    .child(dynamic(move || {
                        sample
                            .get()
                            .map(|src| image(src).flex_1().h_full().object_fit(ResizeMode::Contain))
                    }))
                    .child(dynamic(move || {
                        if ratio.get().is_none() || h < 150 {
                            return None;
                        }
                        let tx = scrub.clone()?;
                        Some(
                            nsh_base::slider()
                                .axis(nsh_core::geometry::Axis::Vertical)
                                .min(0.)
                                .max(1000.)
                                .step(1.)
                                .value(move || {
                                    Some(nsh_base::SliderValue::Single(
                                        1000. * (1. - ratio.get().unwrap_or_default()),
                                    ))
                                })
                                .track_style(move |s| {
                                    s.w(px(14.)).h(px((h - 104).max(32) as f32)).items_center()
                                })
                                .indicator_style(move |s| {
                                    s.w(px(4.)).rounded(px(2.)).bg(rgba(c.toolbar_border))
                                })
                                .thumb_style(move |s| {
                                    s.w(px(9.)).h(px(18.)).rounded(px(5.)).bg(rgba(c.accent))
                                })
                                .on_change(move |v: &nsh_base::SliderValue| {
                                    if let Err(e) = tx.try_send(PreviewCommand::Seek(
                                        1. - v.start() as f32 / 1000.,
                                    )) {
                                        eprintln!("[shotori] scroll seek: {e}");
                                    }
                                })
                                .into_element(),
                        )
                    })),
            )
            .child(dynamic(move || {
                let (pause, horizontal, locked, peeking) = buttons.get();
                let mut row = nsh_base::toolbar().flex_row().flex_wrap().justify_center();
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
                    let side = if w < 180 {
                        24.
                    } else {
                        ((w - 16) as f32 / 7.).min(30.)
                    };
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

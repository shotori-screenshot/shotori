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

// Rust-only root props carry the original buffer across the engine boundary.
// No image encoding, script bindings or global frame registry are needed.
#[derive(Clone, Default)]
struct Frame(
    Option<(Arc<Capture>, async_channel::Receiver<Scene>)>,
    Option<async_channel::Sender<super::pins::Command>>,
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
) -> Root {
    Root::new::<Canvas>(move || {
        Native(Frame(
            Some((frame.clone(), rx.clone())),
            Some(actions.clone()),
        ))
    })
}
fn pin_view(
    src: ImageSrc,
    rx: async_channel::Receiver<Scene>,
    actions: async_channel::Sender<super::pins::Command>,
) -> impl IntoElement {
    use super::pins::Command::*;
    use nsh_base::{ContextMenuEvents, context_menu, menu_item};
    let c = ui::theme::c();
    let frame = signal(src);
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
    if model::settings::current().pin().show_border {
        content = content.border_1().border_color(rgba(c.pin_border));
    }
    let notify = actions.clone();
    let mut menu = context_menu()
        .disabled(move || editing.get())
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
        (History, "pin.menu.history"),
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
    pub paused: bool,
    pub horizontal: bool,
    pub locked: bool,
    pub peeking: bool,
    pub status: String,
    pub image: Option<(u32, u32, Arc<Vec<u8>>)>,
    pub label: String,
}
#[derive(Clone, Default)]
struct Subscriber(
    Option<async_channel::Receiver<Update>>,
    Option<async_channel::Sender<&'static str>>,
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
    tx: async_channel::Sender<&'static str>,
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
        if let Some(rx) = rx {
            spawn(async move {
                while let Ok(update) = rx.recv().await {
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
        panel
            .child(dynamic(move || {
                sample
                    .get()
                    .map(|src| image(src).flex_1().w_full().object_fit(ResizeMode::Contain))
            }))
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
                                if let Err(e) = send.try_send(cmd) {
                                    eprintln!("[shotori] scroll command: {e}")
                                }
                            }),
                    );
                }
                row
            }))
    }
}

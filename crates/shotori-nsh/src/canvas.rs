//! Native Shell paints one immutable RGBA image and four reactive dimming strips.
use nsh_core::{
    element::{AnyValue, ImageSrc, NoEvent, PropError, PropSpec, Root, TsTypes},
    prelude::*,
};
use platform::capture::Capture;
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Scene {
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
    Root::new::<Canvas>(move || Native(Frame(Some((frame.clone(), rx.clone())), false)))
}

// Rust-only root props carry the original buffer across the engine boundary.
// No image encoding, script bindings or global frame registry are needed.
#[derive(Clone, Default)]
struct Frame(Option<(Arc<Capture>, async_channel::Receiver<Scene>)>, bool);
impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        if self.1 != other.1 {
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
        if props.1 {
            return container.child(image(src).w_full().h_full().object_fit(ResizeMode::Stretch));
        }
        platform::boot_mark("overlay first render");
        let label = signal(None::<String>);
        let crosshair = signal(None::<[f32; 2]>);
        let loupe = signal(None::<model::session::Loupe>);
        let eraser = signal(None::<model::session::EraserChrome>);
        let source = src.clone();
        let c = ui::theme::c();
        let rect = signal([0f32; 4]);
        let bar = signal(None::<super::bar::Bar>);
        let layer = signal(None::<(ImageSrc, [f32; 4])>);
        spawn(async move {
            while let Ok(next) = rx.recv().await {
                label.set(next.label);
                crosshair.set(next.crosshair);
                loupe.set(next.loupe);
                eraser.set(next.eraser);
                rect.set(next.rect);
                bar.set(next.bar);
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
            .child(dynamic(move || {
                let [l, t, r, b] = rect.get();
                (r > l && b > t).then(|| {
                    view()
                        .absolute()
                        .left(px(l))
                        .top(px(t))
                        .w(px(r - l))
                        .h(px(b - t))
                        .border_1()
                        .border_color(rgba(ui::theme::c().accent))
                })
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
                        .border_color(rgba(c.accent))
                })
            }))
            .child(dynamic(move || {
                label.get().map(|value| {
                    let [l, t, _, _] = rect.get();
                    view()
                        .absolute()
                        .left(px(l.min((w - 160.).max(0.))))
                        .top(px(if t >= 30. { t - 29. } else { t + 4. }))
                        .bg(rgba(c.chip_bg))
                        .rounded(px(5.))
                        .px_2()
                        .py_1()
                        .child(text(value).text_sm().text_color(rgba(c.hint_text)))
                })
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
                bar.get().map(|b| b.render().into_element())
            }))
    }
}

pub fn pin(frame: Arc<Capture>) -> Root {
    let (_, rx) = async_channel::bounded(1);
    Root::new::<Canvas>(move || Native(Frame(Some((frame.clone(), rx.clone())), true)))
}

pub struct Update {
    pub image: Option<(u32, u32, Arc<Vec<u8>>)>,
    pub label: String,
}
#[derive(Clone, Default)]
struct Subscriber(Option<async_channel::Receiver<Update>>);
impl PartialEq for Subscriber {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.same_channel(b),
            (None, None) => true,
            _ => false,
        }
    }
}

pub fn progress(rx: async_channel::Receiver<Update>) -> Root {
    Root::new::<Progress>(move || Native(Subscriber(Some(rx.clone()))))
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
    fn view(Native(Subscriber(rx)): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let c = ui::theme::c();
        let label = signal(String::new());
        let sample = signal(None::<ImageSrc>);
        if let Some(rx) = rx {
            spawn(async move {
                while let Ok(update) = rx.recv().await {
                    label.set(update.label);
                    if let Some((w, h, bytes)) = update.image {
                        sample.set(Some(ImageSrc::rgba(w, h, Sample(bytes))));
                    }
                }
            });
        }
        view()
            .flex_1()
            .p_2()
            .gap_2()
            .bg(rgba(c.toolbar_bg))
            .child(
                text(move || label.get())
                    .text_sm()
                    .text_color(rgba(c.toolbar_text)),
            )
            .child(dynamic(move || {
                sample
                    .get()
                    .map(|src| image(src).flex_1().w_full().object_fit(ResizeMode::Contain))
            }))
    }
}

//! Native Shell paints one immutable RGBA image and four reactive dimming strips.
use nsh_core::{
    element::{AnyValue, ImageSrc, NoEvent, PropError, PropSpec, Root, TsTypes},
    prelude::*,
};
use platform::capture::Capture;
use std::sync::Arc;

pub type Rect = [f32; 4];
struct Buffer(Arc<Capture>);
impl AsRef<[u8]> for Buffer {
    fn as_ref(&self) -> &[u8] {
        &self.0.rgba
    }
}

pub fn root(frame: Arc<Capture>, rx: async_channel::Receiver<Rect>) -> Root {
    Root::new::<Canvas>(move || Frame(Some((frame.clone(), rx.clone()))))
}

// Rust-only root props carry the original buffer across the engine boundary.
// No image encoding, script bindings or global frame registry are needed.
#[derive(Clone, Default)]
struct Frame(Option<(Arc<Capture>, async_channel::Receiver<Rect>)>);
impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some((a, x)), Some((b, y))) => Arc::ptr_eq(a, b) && x.same_channel(y),
            (None, None) => true,
            _ => false,
        }
    }
}
impl Props for Frame {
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

struct Canvas;
impl Component for Canvas {
    type Props = Frame;
    type Event = NoEvent;
    fn view(props: Frame, _: Scope<NoEvent>) -> impl IntoElement {
        let container = view().flex_1().overflow_hidden();
        let Some((frame, rx)) = props.0 else {
            return container;
        };
        let src = ImageSrc::rgba(frame.width, frame.height, Buffer(frame));
        let rect = signal([0f32; 4]);
        spawn(async move {
            while let Ok(next) = rx.recv().await {
                rect.set(next);
            }
        });
        let shade = || view().absolute().bg(rgba(0x00000066));
        container
            .child(image(src).w_full().h_full().object_fit(ResizeMode::Stretch))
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
    }
}

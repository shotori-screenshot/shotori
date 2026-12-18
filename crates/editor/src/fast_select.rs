//! Replay early input without blocking the editor on native preview setup.
use crate::overlay::Overlay;
use desktop::{
    capture::Capture,
    preview::{self, Handoff, Input},
};
use gpui_kit::{App, Entity, ScrollDelta, ScrollEvent, Window, point, px};
use model::session::ScreenshotSession;
use std::sync::{Arc, atomic::Ordering};

pub struct Preview(Handoff);

pub fn start(c: Arc<Capture>) -> Option<Preview> {
    if super::e2e::needs_editor() {
        return None;
    }
    preview::start(c, ui::theme::c().dim().to_be_bytes()).map(Preview)
}

trait Replay {
    fn apply(self, output: &str, session: &mut ScreenshotSession);
    fn deliver(
        self,
        output: &str,
        session: &Entity<ScreenshotSession>,
        overlay: &Entity<Overlay>,
        window: &mut Window,
        cx: &mut App,
    );
}
impl Replay for Input {
    fn apply(self, output: &str, session: &mut ScreenshotSession) {
        match self {
            Self::Down(p) => session.pointer_down(output, p, false, false),
            Self::Move(p) => {
                session.pointer_move(output, p, false);
                session.hover_at(output, p);
            }
            Self::Up(p) => session.pointer_up(output, p, false),
            Self::SecondaryDown
            | Self::Scroll { .. }
            | Self::Escape
            | Self::Closed
            | Self::Keys(_) => {}
        }
    }

    fn deliver(
        self,
        output: &str,
        session: &Entity<ScreenshotSession>,
        overlay: &Entity<Overlay>,
        window: &mut Window,
        cx: &mut App,
    ) {
        match self {
            Input::SecondaryDown => overlay.update(cx, |view, cx| view.right_click(window, cx)),
            Input::Escape => overlay.update(cx, |view, cx| view.escape(window, cx)),
            Input::Scroll { position, pixels } => overlay.update(cx, |view, cx| {
                view.wheel(
                    &ScrollEvent {
                        position,
                        delta: ScrollDelta::Pixels(point(px(0.), px(pixels))),
                        ..Default::default()
                    },
                    cx,
                )
            }),
            Input::Closed => {
                window.remove_window();
                cx.quit();
            }
            Input::Keys(strokes) => {
                for stroke in strokes {
                    window.dispatch_keystroke(stroke, cx);
                }
            }
            event => session.update(cx, |s, cx| {
                event.apply(output, s);
                cx.notify();
            }),
        }
    }
}

impl Preview {
    pub fn handoff(
        self,
        session: Entity<ScreenshotSession>,
        overlay: Entity<Overlay>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Handoff {
            output,
            events,
            mapped,
        } = self.0;
        ::platform::boot_mark("preview editor ready");
        // Apply the queued pointer prefix before the first layout. A fast
        // drag can already have ended, so the first frame needs the toolbar.
        for _ in 0..events.len() {
            let Ok(input) = events.try_recv() else {
                break;
            };
            input.deliver(&output, &session, &overlay, window, cx);
        }
        // The first callback can precede gpui's first buffer attach.
        window.on_next_frame(move |window, _| {
            window.on_next_frame(move |_, _| {
                mapped.store(true, Ordering::Release);
                ::platform::boot_mark("editor frame callback");
            })
        });
        window
            .spawn(cx, async move |cx| {
                while let Ok(input) = events.recv().await {
                    if cx
                        .update(|window, cx| input.deliver(&output, &session, &overlay, window, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{point, px};

    fn session() -> ScreenshotSession {
        ScreenshotSession::new(
            vec![Arc::new(Capture::for_test((-100, 20), 1.25))],
            Vec::new(),
        )
    }

    #[test]
    fn early_reverse_drag_can_finish_before_or_after_handoff() {
        let mut s = session();
        let start = point(px(1080.), px(760.));
        let end = point(px(280.), px(200.));
        Input::Down(start).apply("test-output", &mut s);
        Input::Move(point(px(800.), px(400.))).apply("test-output", &mut s);
        assert!(s.selection().is_dragging());
        Input::Up(end).apply("test-output", &mut s);
        let b = s.local_bounds("test-output").unwrap();
        assert_eq!(b.origin, end);
        assert_eq!(b.size, gpui_kit::size(px(800.), px(560.)));
        assert_eq!(s.active_output_name(), Some("test-output"));
    }

    #[test]
    fn escape_during_preview_grab_ignores_late_release() {
        let mut s = session();
        Input::Down(point(px(10.), px(20.))).apply("test-output", &mut s);
        assert!(s.escape_interaction());
        Input::Up(point(px(90.), px(120.))).apply("test-output", &mut s);
        assert!(s.selection().bounds().is_none());
    }
}

//! Native Shell capture entry point. All hosts drive one selection session.
use anyhow::{Context, Result, ensure};
use gpui_kit::{point, px};
use model::session::ScreenshotSession;
use platform::capture::{Capture, DisplayTarget};
use std::sync::Arc;

mod canvas;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod windows;

fn main() -> Result<()> {
    desktop::initialize();
    if let Some(result) = clipboard::run_helper(std::env::args_os().nth(1).as_deref()) {
        return result;
    }
    model::settings::init(false);
    let frames = desktop::capture::capture_all_outputs()?;
    let (session, screens) = Session::prepare(frames)?;
    #[cfg(target_os = "linux")]
    return linux::run(session, screens);
    #[cfg(windows)]
    return windows::run(session, screens);
}

struct Screen {
    frame: Arc<Capture>,
    root: nsh_core::element::Root,
}

struct Session {
    editor: ScreenshotSession,
    masks: Vec<(String, async_channel::Sender<canvas::Rect>)>,
    pressed: Option<usize>,
}

enum Input {
    Press,
    Motion,
    Release,
}

impl Session {
    fn prepare(frames: Vec<Capture>) -> Result<(Self, Vec<Screen>)> {
        ensure!(!frames.is_empty(), "no screens captured");
        let mut screens = Vec::new();
        let mut masks = Vec::new();
        for frame in frames {
            let name = frame.native_name().filter(|s| !s.is_empty());
            ensure!(
                name.is_some() && !masks.iter().any(|(n, _)| n == &frame.output_name),
                "missing or ambiguous output identity"
            );
            let (w, h) = frame.logical_size_f32();
            ensure!(
                w.is_finite()
                    && h.is_finite()
                    && w > 0.
                    && h > 0.
                    && !frame.rgba.is_empty()
                    && pixels::frame_matches(&frame.rgba, (frame.width, frame.height)),
                "invalid frame for {}",
                frame.output_name
            );
            let (tx, rx) = async_channel::bounded(1);
            masks.push((frame.output_name.clone(), tx));
            let frame = Arc::new(frame);
            let root = canvas::root(frame.clone(), rx);
            screens.push(Screen { frame, root });
        }
        let editor =
            ScreenshotSession::new(screens.iter().map(|s| s.frame.clone()).collect(), vec![]);
        Ok((
            Self {
                editor,
                masks,
                pressed: None,
            },
            screens,
        ))
    }

    // Native capture keeps delivering coordinates relative to the press window
    // beyond its edges. Clamping here would silently truncate multi-screen crops.
    fn input(&mut self, index: usize, event: Input, x: f32, y: f32) -> Result<bool> {
        if let Some((w, h, rgba)) = self.select(index, event, x, y)? {
            let png = model::export::encode_clipboard_png(w, h, &rgba)?;
            clipboard::copy_image(w, h, &rgba, &png)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn select(
        &mut self,
        index: usize,
        event: Input,
        x: f32,
        y: f32,
    ) -> Result<Option<(u32, u32, Vec<u8>)>> {
        let (name, _) = self.masks.get(index).context("unknown press window")?;
        let p = point(px(x), px(y));
        match event {
            Input::Press => {
                self.pressed = Some(index);
                self.editor.begin(name, p);
            }
            _ if self.pressed != Some(index) => return Ok(None),
            Input::Motion => {
                self.editor.drag_to(name, p);
            }
            Input::Release => {
                self.pressed = None;
                self.editor.end(name, p);
                if self.editor.selection().is_selected() {
                    return self
                        .editor
                        .crop(name)
                        .map(Some)
                        .context("could not crop selection");
                }
            }
        }
        for (name, tx) in &self.masks {
            let rect = self
                .editor
                .local_bounds(name)
                .map(|r| {
                    [
                        r.left().into(),
                        r.top().into(),
                        r.right().into(),
                        r.bottom().into(),
                    ]
                })
                .unwrap_or_default();
            tx.force_send(rect)
                .map_err(|_| anyhow::anyhow!("lost overlay on {name}"))?;
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform::capture::OutputIdentity;

    fn screen(x: i32, red: u8) -> Capture {
        Capture {
            output_name: format!("display-{x}"),
            identity: OutputIdentity::Native,
            logical_pos: (x, 0),
            logical_size: Some((16, 16)),
            width: 16,
            height: 16,
            scale: 1.,
            rgba: [red, 20, 30, 255].repeat(256),
            transform: pixels::Transform::Normal,
        }
    }

    #[test]
    fn release_on_press_window_copies_both_sides_of_negative_seam() -> Result<()> {
        let (mut session, _screens) = Session::prepare(vec![screen(-16, 10), screen(0, 90)])?;
        session.select(1, Input::Press, 5., 10.)?;
        session.select(1, Input::Motion, -4., 3.)?;
        assert!(session.select(0, Input::Release, 12., 3.)?.is_none());
        let (w, h, rgba) = session.select(1, Input::Release, -4., 3.)?.unwrap();
        assert_eq!((w, h), (9, 7));
        for row in rgba.as_chunks::<36>().0 {
            assert_eq!(&row[..16], [10, 20, 30, 255].repeat(4));
            assert_eq!(&row[16..], [90, 20, 30, 255].repeat(5));
        }
        Ok(())
    }

    #[test]
    fn fractional_crop_rounds_edges_and_ignores_clicks() -> Result<()> {
        let mut frame = screen(0, 1);
        frame.width = 20;
        frame.height = 20;
        frame.rgba = [1, 20, 30, 255].repeat(400);
        let (mut session, _screens) = Session::prepare(vec![frame])?;
        session.select(0, Input::Press, 2., 2.)?;
        assert!(session.select(0, Input::Release, 2., 2.)?.is_none());
        session.select(0, Input::Press, 2., 2.)?;
        let (w, h, _) = session.select(0, Input::Release, 7., 7.)?.unwrap();
        assert_eq!((w, h), (6, 6));
        Ok(())
    }

    #[test]
    fn refuse_ambiguous_targets_and_truncated_frames() {
        assert!(Session::prepare(vec![]).is_err());
        assert!(Session::prepare(vec![screen(0, 1), screen(0, 2)]).is_err());
        let mut frame = screen(0, 1);
        frame.identity = OutputIdentity::SessionOnly;
        assert!(Session::prepare(vec![frame]).is_err());
        let mut frame = screen(0, 1);
        frame.rgba.pop();
        assert!(Session::prepare(vec![frame]).is_err());
    }
}

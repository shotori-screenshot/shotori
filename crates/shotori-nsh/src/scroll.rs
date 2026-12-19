//! Keep the preview outside the sampled pixels and pass the wheel through.
use super::*;
use model::scroll_sheet::{Axis, Phase};
use scroll_capture::{ScrollControls, ScrollEvent, ScrollSpec};

pub struct Hud {
    pub output: String,
    #[cfg(windows)]
    pub origin: (i32, i32),
    #[cfg(windows)]
    pub scale: f32,
    pub rect: (i32, i32, i32, i32),
    pub root: nsh_core::element::Root,
}

fn placement(r: model::session::ScrollRect, w: i32, h: i32) -> Option<(i32, i32, i32, i32)> {
    let right = r.x + r.width + 8;
    let bottom = r.y + r.height + 8;
    let width = (w - right).max(r.x - 8).min(232);
    let height = (h - bottom).max(r.y - 8).min(144);
    if width >= 108 && h >= 128 {
        Some((
            if w - right >= width { right } else { 0 },
            0,
            width,
            h.min(540),
        ))
    } else if height >= 72 && w >= 180 {
        Some((
            0,
            if h - bottom >= height { bottom } else { 0 },
            w.min(460),
            height,
        ))
    } else {
        None
    }
}

pub struct Controller {
    updates: async_channel::Sender<canvas::Update>,
    update: canvas::Update,
    buttons: async_channel::Receiver<canvas::PreviewCommand>,
    phase: Phase,

    controls: ScrollControls,
    events: async_channel::Receiver<ScrollEvent>,
    paused: bool,
    action: &'static str,
    result: Option<ScrollEvent>,
}

impl Controller {
    pub fn key(&mut self, key: &str, ctrl: bool) {
        match (key, ctrl) {
            ("escape", _) => self.controls.cancel(),
            ("space", _) => {
                self.paused = !self.paused;
                self.controls.set_paused(self.paused);
                self.notify();
            }
            ("axis", _) if !self.update.locked => {
                self.controls.set_axis(if self.update.horizontal {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                });
            }
            ("follow", _) => {
                self.controls.peek(None);
            }
            ("enter", _) | ("c", true) | ("s", true) | ("p", true) => {
                self.action = match key {
                    "s" => "save",
                    "p" => "pin",
                    _ => "copy",
                };
                self.controls.finish();
            }
            _ => {}
        }
    }
    fn notify(&mut self) {
        self.update.paused = self.paused;
        self.update.status = if self.paused {
            i18n::t!("scroll.status.paused").into_owned()
        } else {
            match self.phase {
                Phase::Following => i18n::t!("scroll.status.following").to_string(),
                Phase::Waiting => i18n::t!("scroll.status.waiting").to_string(),
                Phase::NoOverlap => i18n::t!("scroll.status.no_overlap").to_string(),
                Phase::Unstable => i18n::t!("scroll.status.unstable").to_string(),
                Phase::Stalled => i18n::t!("scroll.status.stalled").to_string(),
                Phase::MaxLength => i18n::t!("scroll.status.max_length").to_string(),
                Phase::LayoutShift => i18n::t!("scroll.status.layout_shift").to_string(),
            }
        };
        // A newer preview replaces the pending one, including all HUD state.
        if let Err(err) = self.updates.force_send(self.update.clone())
            && !self.buttons.is_closed()
        {
            eprintln!("[shotori] preview closed: {err}");
        }
    }
    pub fn done(&mut self) -> bool {
        while let Ok(key) = self.buttons.try_recv() {
            match key {
                canvas::PreviewCommand::Key(key) => self.key(key, true),
                canvas::PreviewCommand::Seek(ratio) => self.controls.peek_ratio(ratio),
                canvas::PreviewCommand::Wheel(step) => self.controls.peek(Some(step)),
            }
        }
        loop {
            match self.events.try_recv() {
                Ok(
                    ev @ (ScrollEvent::Cancelled
                    | ScrollEvent::Failed { .. }
                    | ScrollEvent::Finished { .. }),
                ) => {
                    self.result = Some(ev);
                    return true;
                }
                Ok(ScrollEvent::Started { width, height }) => {
                    self.update.label = format!("{width} × {height}")
                }
                Ok(ScrollEvent::Progress { total, .. }) => {
                    self.update.label = format!("{total} px")
                }
                Ok(ScrollEvent::Preview {
                    width,
                    height,
                    rgba,
                    ..
                }) => {
                    self.update.image = Some((width, height, rgba));
                }
                Ok(ScrollEvent::Axis { axis, locked }) => {
                    self.update.horizontal = axis == Axis::Horizontal;
                    self.update.locked = locked;
                }
                Ok(ScrollEvent::Phase(phase)) => self.phase = phase,
                Ok(ScrollEvent::Viewport {
                    peeking,
                    sheet_len,
                    window_top,
                    window_rows,
                    ..
                }) => {
                    let span = sheet_len.saturating_sub(window_rows);
                    let ratio =
                        (span > 0).then(|| f64::from(window_top.min(span)) / f64::from(span));
                    if peeking == self.update.peeking && ratio == self.update.ratio {
                        continue;
                    }
                    self.update.ratio = ratio;
                    self.update.peeking = peeking;
                }
                Err(async_channel::TryRecvError::Empty) => return false,
                Err(async_channel::TryRecvError::Closed) => return true,
            }
            self.notify();
        }
    }
}

pub fn scroll(spec: ScrollSpec) -> Result<Option<desktop::pin::PinSpec>> {
    let rect = *spec.rect.lock().unwrap_or_else(|e| e.into_inner());
    let output = desktop::capture::probe_outputs()?
        .into_iter()
        .map(platform::capture::DisplayGeometry::from)
        .find(|o| o.output_name == spec.output)
        .context("scroll display disconnected")?;
    let origin = output.logical_pos;
    let (tx, rx) = async_channel::bounded(1);
    let (buttons, commands) = async_channel::unbounded();
    let hud = placement(
        rect,
        output.logical_size.0 as i32,
        output.logical_size.1 as i32,
    )
    .map(|(x, y, w, h)| {
        let (along, cross) = match spec.axis {
            model::scroll_sheet::Axis::Vertical => ((h - 94).max(1), w - 16),
            model::scroll_sheet::Axis::Horizontal => (w - 16, (h - 94).max(1)),
        };
        spec.preview.set_box(
            along as u32,
            cross as u32,
            model::scroll_sheet::PreviewGeometry::sample_width_for(
                cross as f32,
                output.display_scale,
            ),
        );
        Hud {
            output: spec.output.clone(),
            #[cfg(windows)]
            origin,
            #[cfg(windows)]
            scale: output.display_scale,
            rect: (x, y, w, h),
            root: canvas::progress(rx, buttons, w, h),
        }
    });
    let config = settings::current();
    let (controls, events, start) = scroll_capture::prepare(
        spec,
        model::scroll_sheet::SheetLimits {
            max_height: config.scroll().max_length,
            ..Default::default()
        },
    );
    let controller = Rc::new(RefCell::new(Controller {
        updates: tx,
        phase: Phase::Waiting,
        buttons: commands,
        update: Default::default(),
        controls,
        events,
        action: "copy",
        paused: false,
        result: None,
    }));
    notification::send(
        &i18n::t!("scroll.notify.running.title"),
        &i18n::t!("scroll.notify.running.body"),
    );
    #[cfg(target_os = "linux")]
    super::linux::scroll(controller.clone(), hud, start)?;
    #[cfg(windows)]
    super::windows::scroll(controller.clone(), hud, start)?;
    #[cfg(target_os = "macos")]
    super::macos::scroll(controller.clone(), hud, start)?;
    let mut state = controller.borrow_mut();
    match state
        .result
        .take()
        .context("scroll worker closed without a result")?
    {
        ScrollEvent::Finished {
            width,
            height,
            rgba,
        } => match state.action {
            "save" => save_dialog::stash(width, height, Arc::unwrap_or_clone(rgba)),
            "pin" => {
                let scale = rect.width as f32 / width.max(1) as f32;
                let bounds = Bounds::new(
                    point(
                        px((rect.x + origin.0) as f32),
                        px((rect.y + origin.1) as f32),
                    ),
                    geometry::size(px(width as f32 * scale), px(height as f32 * scale)),
                );
                return Ok(Some(desktop::pin::PinSpec::new(
                    width,
                    height,
                    Arc::unwrap_or_clone(rgba),
                    bounds,
                )));
            }
            _ => copy(width, height, &rgba)?,
        },
        ScrollEvent::Failed {
            reason,
            partial: Some((w, h, rgba)),
        } => {
            copy(w, h, &rgba)?;
            notification::send(
                &i18n::t!("scroll.notify.stopped_early.title"),
                &i18n::t!("scroll.notify.stopped_early.partial", reason = reason),
            );
        }
        ScrollEvent::Failed { reason, .. } => {
            notification::send(&i18n::t!("scroll.notify.failed.title"), &reason);
            anyhow::bail!("{reason}");
        }
        _ => {}
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::session::ScrollRect;
    #[test]
    fn preview_never_overlaps_the_sample() {
        for (x, y, width, height) in [
            (0, 0, 600, 600),
            (180, 0, 620, 600),
            (0, 100, 800, 500),
            (0, 0, 800, 460),
        ] {
            let r = ScrollRect {
                x,
                y,
                width,
                height,
            };
            let (l, t, w, h) = placement(r, 800, 600).unwrap();
            assert!(l >= 0 && t >= 0 && l + w <= 800 && t + h <= 600);
            assert!(l + w <= x || t + h <= y || l >= x + width || t >= y + height);
        }
        assert!(
            placement(
                ScrollRect {
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 600
                },
                800,
                600
            )
            .is_none()
        );
    }
}

//! Keep the preview outside the sampled pixels and pass the wheel through.
use super::*;
use model::scroll_sheet::{Axis, Phase};
use scroll_capture::{PreviewRequest, ScrollControls, ScrollEvent, ScrollSpec};

pub struct Hud {
    pub output: String,
    #[cfg(windows)]
    pub origin: (i32, i32),
    #[cfg(windows)]
    pub scale: f32,
    pub rect: (i32, i32, i32, i32),
    pub root: nsh_core::element::Root,
}

use model::placement::{frame_grab_chip, move_scroll_frame, scroll_deck};
use model::session::ScrollRect;

struct Drag {
    ready: async_channel::Receiver<()>,
    start: ScrollRect,
    dy: f32,
    active: bool,
    released: bool,
}

/// One rectangle drives drawing, input and the sampler. Until the worker
/// grants the drag, leave even the old border in place.
pub(super) struct Frame {
    pub output: String,
    #[cfg(windows)]
    pub scale: f32,
    pub size: (i32, i32),
    pub rect: ScrollRect,
    pub panel: Option<ScrollRect>,
    pub grip: Option<Bounds<Pixels>>,
    shared: Arc<std::sync::Mutex<ScrollRect>>,
    drag: Option<Drag>,
}

impl Frame {
    // Native strip windows must stop at their monitor's edge even when
    // the desktop continues on a neighbouring screen.
    pub fn strokes(&self) -> [Bounds<Pixels>; 4] {
        let screen = Bounds::new(
            point(px(0.), px(0.)),
            geometry::size(px(self.size.0 as f32), px(self.size.1 as f32)),
        );
        model::placement::frame_strokes(self.rect).map(|b| b.intersect(&screen))
    }

    pub fn begin(&mut self, controls: &ScrollControls) {
        if self.grip.is_some()
            && self.drag.is_none()
            && let Some(ready) = controls.hold_frame()
        {
            self.drag = Some(Drag {
                ready,
                start: self.rect,
                dy: 0.,
                active: false,
                released: false,
            });
        }
    }
    #[cfg(any(windows, target_os = "linux"))]
    pub fn release(&mut self) {
        if let Some(d) = &mut self.drag {
            d.released = true;
        }
    }
    pub fn motion(&mut self, dy: f32, released: bool) {
        if let Some(d) = &mut self.drag {
            d.dy = dy;
            d.released |= released;
        }
    }
    pub fn tick(&mut self, enabled: bool) -> bool {
        let previous = (self.rect, self.grip);
        if !enabled {
            self.drag = None;
        }
        if let Some(d) = &mut self.drag {
            if !d.active {
                match d.ready.try_recv() {
                    Ok(()) => d.active = true,
                    Err(async_channel::TryRecvError::Closed) => {
                        self.drag = None;
                        return false;
                    }
                    Err(async_channel::TryRecvError::Empty) => return false,
                }
            }
            self.rect = move_scroll_frame(d.start, d.dy, self.size.1, self.panel);
            if let Some(p) = &mut self.panel
                && (p.x >= self.rect.x + self.rect.width || p.x + p.width <= self.rect.x)
            {
                p.y = model::placement::panel_top(self.rect, self.size.1 as f32, p.height as f32)
                    as i32;
            }
            if d.released {
                *self.shared.lock().unwrap_or_else(|e| e.into_inner()) = self.rect;
                self.drag = None;
            }
        }
        self.grip = if enabled {
            frame_grab_chip(self.rect, self.size.0 as f32, self.size.1 as f32)
        } else {
            None
        };
        previous != (self.rect, self.grip)
    }
}

struct Well {
    geometry: model::scroll_sheet::PreviewGeometry,
    width: i32,
    height: i32,
    scale: f32,
}
impl Well {
    fn publish(&self, horizontal: bool) {
        let (w, h) = canvas::preview_size(self.width, self.height);
        let (along, cross) = if horizontal { (w, h) } else { (h, w) };
        self.geometry.set_box(
            along,
            cross,
            model::scroll_sheet::PreviewGeometry::sample_width_for(cross as f32, self.scale),
        );
    }
}

pub struct Controller {
    pub(super) frame: Frame,
    well: Option<Well>,
    seed: (u32, u32),
    updates: async_channel::Sender<canvas::Update>,
    update: canvas::Update,
    buttons: async_channel::Receiver<canvas::PreviewCommand>,
    phase: Phase,
    pending: PreviewRequest,
    #[cfg(target_os = "linux")]
    input: async_channel::Sender<canvas::PreviewCommand>,

    controls: ScrollControls,
    events: async_channel::Receiver<ScrollEvent>,
    paused: bool,
    action: &'static str,
    result: Option<ScrollEvent>,
}

impl Controller {
    // Linux delivers wheel events straight to the shell. Queue them
    // alongside NSH releases so they cannot overtake the last seek.
    #[cfg(target_os = "linux")]
    pub fn preview_wheel(&self, step: i32) {
        if step != 0
            && let Err(err) = self.input.try_send(canvas::PreviewCommand::Wheel(step))
        {
            eprintln!("[shotori] preview wheel: {err}");
        }
    }
    pub fn begin_drag(&mut self) {
        self.frame.begin(&self.controls);
    }
    pub fn frame_changed(&mut self) -> bool {
        self.frame
            .tick(!self.paused && (!self.update.horizontal || !self.update.locked))
    }
    pub fn key(&mut self, key: &str, ctrl: bool) {
        // A release can precede the next native timer tick. The worker
        // serializes a queued finish behind the final region refresh.
        let finishing = matches!((key, ctrl), ("enter", _) | ("c" | "s" | "p", true));
        if let Some(drag) = &self.frame.drag
            && !(drag.released && finishing)
        {
            if key == "escape" {
                self.frame.drag = None;
                self.controls.cancel();
            }
            return;
        }
        match (key, ctrl) {
            ("escape", _) => self.controls.cancel(),
            ("space", _) => {
                self.paused = !self.paused;
                self.controls.set_paused(self.paused);
                self.notify();
            }
            ("axis", _) if !self.update.locked => {
                if let Some(well) = &self.well {
                    well.publish(!self.update.horizontal);
                }
                self.controls.set_axis(if self.update.horizontal {
                    Axis::Vertical
                } else {
                    Axis::Horizontal
                });
            }
            ("follow", _) => {
                self.pending.follow();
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
                canvas::PreviewCommand::Seek(ratio, id) => self.pending.seek(ratio, id),
                canvas::PreviewCommand::Wheel(step) => {
                    if self.update.scrollable() {
                        self.pending.wheel(step);
                    }
                }
            }
        }
        self.controls.flush_preview(&mut self.pending);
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
                    self.seed = (width, height);
                    self.update.label = format!("{width} × {height}")
                }
                Ok(ScrollEvent::Progress { total, .. }) => {
                    self.update.overview = None;
                    let (w, h) = self.seed;
                    self.update.label = if self.update.horizontal {
                        format!("{total} × {h}")
                    } else {
                        format!("{w} × {total}")
                    }
                }
                Ok(ScrollEvent::Overview {
                    width,
                    height,
                    rgba,
                    viewport,
                    sheet_len,
                    window_rows,
                }) => {
                    self.update.overview = Some(canvas::Overview {
                        image: (width, height, rgba),
                        viewport,
                        sheet_len,
                        window_rows,
                    });
                }
                Ok(ScrollEvent::Preview {
                    seek_id,
                    width,
                    height,
                    rgba,
                    peeking,
                    sheet_len,
                    window_top,
                    window_rows,
                    viewport_top,
                    viewport_height,
                    ..
                }) => {
                    self.update.seek_id = seek_id;
                    self.update.image = Some((width, height, rgba));
                    self.update.viewport(
                        peeking,
                        sheet_len,
                        window_top,
                        window_rows,
                        viewport_top,
                        viewport_height,
                    );
                }
                Ok(ScrollEvent::Axis { axis, locked }) => {
                    self.update.horizontal = axis == Axis::Horizontal;
                    if let Some(well) = &self.well {
                        well.publish(self.update.horizontal);
                    }
                    self.update.locked = locked;
                }
                Ok(ScrollEvent::Phase(phase)) => self.phase = phase,
                Ok(ScrollEvent::Viewport {
                    peeking,
                    sheet_len,
                    window_top,
                    window_rows,
                    top,
                    height,
                    ..
                }) => {
                    if !self.update.viewport(
                        peeking,
                        sheet_len,
                        window_top,
                        window_rows,
                        Some(top),
                        height,
                    ) {
                        continue;
                    }
                }
                Err(async_channel::TryRecvError::Empty) => return false,
                Err(async_channel::TryRecvError::Closed) => return true,
            }
            self.notify();
        }
    }
}

pub fn scroll(spec: ScrollSpec) -> Result<Option<desktop::pin::PinSpec>> {
    #[cfg(target_os = "macos")]
    crate::macos::refresh_appearance();
    let rect = *spec.rect.lock().unwrap_or_else(|e| e.into_inner());
    let mut outputs = desktop::capture::probe_outputs()?
        .into_iter()
        .map(platform::capture::DisplayGeometry::from)
        .collect::<Vec<_>>();
    let index = outputs
        .iter()
        .position(|o| o.output_name == spec.output)
        .context("scroll display disconnected")?;
    let output = outputs.remove(index);
    let origin = output.logical_pos;
    let size = (output.logical_size.0 as i32, output.logical_size.1 as i32);
    let panel = scroll_deck(rect, size.0, size.1);
    let frame = Frame {
        output: spec.output.clone(),
        #[cfg(windows)]
        scale: output.display_scale,
        rect,
        size,
        panel,
        shared: spec.rect.clone(),
        grip: None,
        drag: None,
    };
    let (tx, rx) = async_channel::bounded(1);
    let (buttons, commands) = async_channel::unbounded();
    let target = panel.map(|p| (&output, p)).or_else(|| {
        let other = outputs
            .iter()
            .find(|o| o.logical_size.0 >= 284. && o.logical_size.1 >= 204.)?;
        Some((
            other,
            ScrollRect {
                x: 10,
                y: 10,
                width: model::placement::SCROLL_PANEL_W as i32,
                height: rect.height.clamp(184, other.logical_size.1 as i32 - 20),
            },
        ))
    });
    let well = target.map(|(display, p)| Well {
        geometry: spec.preview.clone(),
        width: p.width,
        height: p.height,
        scale: display.display_scale,
    });
    if let Some(well) = &well {
        well.publish(spec.axis == Axis::Horizontal);
    }
    let hud = target.map(|(display, p)| Hud {
        output: display.output_name.clone(),
        #[cfg(windows)]
        origin: display.logical_pos,
        #[cfg(windows)]
        scale: display.display_scale,
        rect: (p.x, p.y, p.width, p.height),
        root: canvas::progress(rx, buttons.clone(), p.width, p.height),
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
        frame,
        well,
        seed: (0, 0),
        updates: tx,
        phase: Phase::Waiting,
        pending: PreviewRequest::default(),
        #[cfg(target_os = "linux")]
        input: buttons,
        buttons: commands,
        update: Default::default(),
        controls,
        events,
        action: "copy",
        paused: false,
        result: None,
    }));
    // The scroll preview's own keys stay fixed; format them for the
    // platform so macOS users see Command glyphs.
    let copy_hint = actions::pretty_keystroke("ctrl-c");
    let save_hint = actions::pretty_keystroke("ctrl-s");
    let pin_hint = actions::pretty_keystroke("ctrl-p");
    notification::send(
        &i18n::t!("scroll.notify.running.title"),
        &i18n::t!(
            "scroll.notify.running.body",
            copy = copy_hint.as_str(),
            save = save_hint.as_str(),
            pin = pin_hint.as_str()
        ),
    );
    #[cfg(target_os = "linux")]
    super::linux::scroll(controller.clone(), hud, start)?;
    #[cfg(windows)]
    super::windows::scroll(controller.clone(), hud, start)?;
    #[cfg(target_os = "macos")]
    super::macos::scroll(controller.clone(), hud, start)?;
    let mut state = controller.borrow_mut();
    let rect = state.frame.rect;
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
            _ => copy_interactive(width, height, &rgba)?,
        },
        ScrollEvent::Failed {
            reason,
            partial: Some((w, h, rgba)),
        } => {
            copy_interactive(w, h, &rgba)?;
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
            let ScrollRect {
                x: l,
                y: t,
                width: w,
                height: h,
            } = scroll_deck(r, 800, 600).unwrap();
            assert!(l >= 0 && t >= 0 && l + w <= 800 && t + h <= 600);
            assert!(l + w <= x || t + h <= y || l >= x + width || t >= y + height);
        }
        assert!(
            scroll_deck(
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

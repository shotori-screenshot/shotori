//! Keep the preview outside the sampled pixels and pass the wheel through.
#[cfg(target_os = "linux")]
use super::linux as host;
#[cfg(target_os = "macos")]
use super::macos as host;
#[cfg(windows)]
use super::windows as host;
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Action {
    Copy,
    Save,
    Pin,
    Cancel,
}

#[derive(Clone, Copy)]
enum Problem {
    Copy,
    Save,
}

// A terminal capture event ends sampling, not necessarily the UI session.
// Only a confirmed handoff or an explicit discard releases the full image.
enum Stage {
    Sampling,
    Finishing(Action),
    Copying(async_channel::Receiver<Result<()>>),
    Retry(Problem),
    Closed(Action),
    Failed(String),
}

struct Sheet {
    width: u32,
    height: u32,
    rgba: Arc<Vec<u8>>,
    interruption: Option<String>,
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
    stage: Stage,
    sheet: Option<Sheet>,
    viewport: (u32, u32),
    peek_end: Option<u32>,
    frozen: Option<scroll_capture::FrozenPreview>,
}

impl Controller {
    #[cfg(target_os = "linux")]
    pub(super) fn has_sheet(&self) -> bool {
        self.sheet.is_some()
    }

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
        if matches!(self.stage, Stage::Sampling) {
            self.frame.begin(&self.controls);
        }
    }
    pub fn frame_changed(&mut self) -> bool {
        self.frame.tick(
            (matches!(self.stage, Stage::Sampling) || self.frame.drag.is_some())
                && !self.paused
                && (!self.update.horizontal || !self.update.locked),
        )
    }
    pub fn key(&mut self, key: &str, ctrl: bool) {
        let action = match (key, ctrl) {
            ("escape", _) => Some(Action::Cancel),
            ("enter", _) | ("c", true) => Some(Action::Copy),
            ("s", true) => Some(Action::Save),
            ("p", true) => Some(Action::Pin),
            _ => None,
        };
        match self.stage {
            Stage::Sampling => {}
            Stage::Retry(_) => {
                if let Some(action) = action {
                    self.deliver(action);
                } else if key == "follow" {
                    self.pending.follow();
                }
                return;
            }
            // A repeated key press cannot change a pending handoff.
            _ => return,
        }
        // A release can precede the next native timer tick. The worker
        // serializes a queued finish behind the final region refresh.
        let finishing = action.is_some() && action != Some(Action::Cancel);
        if let Some(drag) = &self.frame.drag
            && !(drag.released && finishing)
        {
            if key == "escape" {
                self.frame.drag = None;
                self.stage = Stage::Finishing(Action::Cancel);
                self.controls.cancel();
            }
            return;
        }
        if let Some(action) = action {
            self.stage = Stage::Finishing(action);
            if action == Action::Cancel {
                self.controls.cancel();
            } else {
                self.controls.finish();
            }
            self.notify();
            return;
        }
        match (key, ctrl) {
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
            _ => {}
        }
    }

    fn deliver(&mut self, action: Action) {
        if action != Action::Copy {
            self.stage = Stage::Closed(action);
            return;
        }
        let Some(sheet) = &self.sheet else {
            self.stage = Stage::Failed("missing finished scroll sheet".into());
            return;
        };
        let (w, h, rgba) = (sheet.width, sheet.height, sheet.rgba.clone());
        let (tx, rx) = async_channel::bounded(1);
        // Encoding and the native clipboard acknowledgement can both block.
        // Keep pumping the host and keep the original pixels in the controller.
        self.stage = Stage::Copying(rx);
        self.notify();
        if let Err(error) = std::thread::Builder::new()
            .name("shotori-scroll-copy".into())
            .spawn(move || {
                let result = copy_interactive(w, h, &rgba);
                drop(rgba);
                if tx.try_send(result).is_err() {
                    eprintln!("[shotori] scroll preview closed during copy");
                }
            })
        {
            self.retry(Problem::Copy, error.into());
        }
    }

    fn retry(&mut self, problem: Problem, error: anyhow::Error) {
        eprintln!("[shotori] long screenshot export failed: {error:#}");
        self.stage = Stage::Retry(problem);
        self.resume_preview();
        self.notify();
    }

    fn resume_preview(&mut self) {
        if self.frozen.is_some() {
            return;
        }
        let (Some(sheet), Some(well)) = (&self.sheet, &self.well) else {
            return;
        };
        if well.geometry.get_box().is_none() {
            return;
        }
        let axis = if self.update.horizontal {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        match scroll_capture::frozen_preview(
            well.geometry.clone(),
            axis,
            (sheet.width, sheet.height),
            sheet.rgba.clone(),
            self.viewport,
            self.peek_end,
            self.update.seek_id,
        ) {
            Ok((controls, events, guard)) => {
                self.controls = controls;
                self.events = events;
                self.frozen = Some(guard);
            }
            Err(error) => {
                // A failed preview renderer must not disable Save or Copy.
                self.update.overview = None;
                self.update.viewport(false, 1, 0, 1, None, 0);
                eprintln!("[shotori] frozen scroll preview unavailable: {error:#}");
            }
        }
    }

    fn terminal(&mut self, event: ScrollEvent) {
        let action = match self.stage {
            Stage::Finishing(action) => action,
            _ => Action::Copy,
        };
        let (width, height, rgba, interruption) = match event {
            ScrollEvent::Finished {
                width,
                height,
                rgba,
            } => (width, height, rgba, None),
            ScrollEvent::Failed {
                partial: Some((width, height, rgba)),
                reason,
            } => (width, height, rgba, Some(reason)),
            ScrollEvent::Failed {
                reason,
                partial: None,
            } => {
                self.stage = Stage::Failed(reason);
                return;
            }
            ScrollEvent::Cancelled => {
                self.stage = Stage::Closed(Action::Cancel);
                return;
            }
            _ => return,
        };
        self.frame.drag = None;
        self.update.label = format!("{width} × {height}");
        self.sheet = Some(Sheet {
            width,
            height,
            rgba,
            interruption,
        });
        self.deliver(action);
    }

    fn notify(&mut self) {
        let Some(well) = &self.well else {
            return;
        };
        self.update.paused = self.paused;
        self.update.finished = !matches!(self.stage, Stage::Sampling);
        self.update.busy = matches!(self.stage, Stage::Finishing(_) | Stage::Copying(_));
        self.update.status = match self.stage {
            Stage::Copying(_) | Stage::Finishing(Action::Copy) => {
                i18n::t!("scroll.status.copying").into_owned()
            }
            Stage::Retry(problem) if !canvas::preview_has_status(well.width, well.height) => {
                match problem {
                    Problem::Copy => i18n::t!("common.hud_copy_failed"),
                    Problem::Save => i18n::t!("common.hud_save_failed"),
                }
                .into_owned()
            }
            Stage::Retry(Problem::Copy)
                if self
                    .sheet
                    .as_ref()
                    .is_some_and(|s| s.interruption.is_some()) =>
            {
                i18n::t!("scroll.status.partial_copy_failed").into_owned()
            }
            Stage::Retry(Problem::Copy) => i18n::t!("scroll.status.copy_failed").into_owned(),
            Stage::Retry(Problem::Save) => i18n::t!("scroll.status.save_failed").into_owned(),
            _ if self.paused => i18n::t!("scroll.status.paused").into_owned(),
            _ => match self.phase {
                Phase::Following => i18n::t!("scroll.status.following").to_string(),
                Phase::Waiting => i18n::t!("scroll.status.waiting").to_string(),
                Phase::NoOverlap => i18n::t!("scroll.status.no_overlap").to_string(),
                Phase::Unstable => i18n::t!("scroll.status.unstable").to_string(),
                Phase::Stalled => i18n::t!("scroll.status.stalled").to_string(),
                Phase::MaxLength => i18n::t!("scroll.status.max_length").to_string(),
                Phase::LayoutShift => i18n::t!("scroll.status.layout_shift").to_string(),
            },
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
        if let Stage::Copying(rx) = &self.stage {
            let result = match rx.try_recv() {
                Ok(result) => result,
                Err(async_channel::TryRecvError::Empty) => return false,
                Err(async_channel::TryRecvError::Closed) => {
                    Err(anyhow::anyhow!("copy worker closed without a result"))
                }
            };
            match result {
                Ok(()) => self.stage = Stage::Closed(Action::Copy),
                Err(error) => self.retry(Problem::Copy, error),
            }
        }
        match self.stage {
            Stage::Closed(_) | Stage::Failed(_) => return true,
            // No original panel fitted beside the live sample. After sampling
            // ends it is safe to put a real retry panel over that region.
            Stage::Retry(_) if self.well.is_none() => return true,
            Stage::Retry(_) if self.frozen.is_none() => return false,
            _ => {}
        }
        // A seek sent behind Finish could be accepted by the sampler's
        // queue but never acknowledged. Leave it for the frozen camera.
        if !matches!(self.stage, Stage::Finishing(_)) {
            self.controls.flush_preview(&mut self.pending);
        }
        loop {
            match self.events.try_recv() {
                Ok(
                    ev @ (ScrollEvent::Cancelled
                    | ScrollEvent::Failed { .. }
                    | ScrollEvent::Finished { .. }),
                ) => {
                    self.terminal(ev);
                    return !matches!(self.stage, Stage::Copying(_) | Stage::Retry(_));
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
                    sheet_viewport_top,
                    sheet_viewport_len,
                }) => {
                    self.viewport = (sheet_viewport_top, sheet_viewport_len);
                    self.peek_end = peeking.then_some(window_top.saturating_add(window_rows));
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
                    self.viewport = (
                        0,
                        if self.update.horizontal {
                            self.seed.0
                        } else {
                            self.seed.1
                        },
                    );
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
                    sheet_viewport_top,
                    sheet_viewport_len,
                }) => {
                    self.viewport = (sheet_viewport_top, sheet_viewport_len);
                    self.peek_end = peeking.then_some(window_top.saturating_add(window_rows));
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
                Err(async_channel::TryRecvError::Closed) => {
                    if matches!(self.stage, Stage::Retry(_)) {
                        return false;
                    }
                    self.stage = Stage::Failed("scroll worker closed without a result".into());
                    return true;
                }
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
    let geometry = spec.preview.clone();
    let make_well = |(display, p): (&platform::capture::DisplayGeometry, ScrollRect)| Well {
        geometry: geometry.clone(),
        width: p.width,
        height: p.height,
        scale: display.display_scale,
    };
    let well = target.map(make_well);
    if let Some(well) = &well {
        well.publish(spec.axis == Axis::Horizontal);
    }
    let make_hud =
        |(display, p): (&platform::capture::DisplayGeometry, ScrollRect), rx, buttons| Hud {
            output: display.output_name.clone(),
            #[cfg(windows)]
            origin: display.logical_pos,
            #[cfg(windows)]
            scale: display.display_scale,
            rect: (p.x, p.y, p.width, p.height),
            root: canvas::progress(rx, buttons, p.width, p.height),
        };
    let hud = target.map(|pos| make_hud(pos, rx, buttons.clone()));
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
        paused: false,
        stage: Stage::Sampling,
        sheet: None,
        frozen: None,
        viewport: (0, 0),
        peek_end: None,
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
    host::scroll(controller.clone(), hud, start)?;
    loop {
        let mut state = controller.borrow_mut();
        let rect = state.frame.rect;
        match &state.stage {
            Stage::Failed(reason) => {
                notification::send(&i18n::t!("scroll.notify.failed.title"), reason);
                anyhow::bail!("{reason}");
            }
            Stage::Closed(Action::Cancel) => return Ok(None),
            Stage::Closed(Action::Copy) => {
                if let Some(reason) = state
                    .sheet
                    .as_ref()
                    .and_then(|sheet| sheet.interruption.as_ref())
                {
                    notification::send(
                        &i18n::t!("scroll.notify.stopped_early.title"),
                        &i18n::t!("scroll.notify.stopped_early.partial", reason = reason),
                    );
                }
                return Ok(None);
            }
            Stage::Closed(Action::Pin) => {
                drop(state.frozen.take());
                let Sheet {
                    width,
                    height,
                    rgba,
                    ..
                } = state.sheet.take().context("missing scroll sheet")?;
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
            Stage::Closed(Action::Save) => {
                let sheet = state.sheet.as_ref().context("missing scroll sheet")?;
                let (w, h, pixels) = (sheet.width, sheet.height, sheet.rgba.clone());
                drop(state);
                // All native surfaces are closed before a blocking picker.
                // Keep the controller alive in case the picker itself fails.
                match save_dialog::save_sheet(w, h, &pixels) {
                    Ok(_) => return Ok(None),
                    Err(error) => {
                        state = controller.borrow_mut();
                        state.retry(Problem::Save, error);
                    }
                }
            }
            Stage::Retry(_) => {}
            _ => anyhow::bail!("scroll preview closed before delivery"),
        }
        // Only a keyboard-only capture or a failed native picker needs a
        // fresh host. Ordinary copy failures keep the original deck mounted.
        let position = target
            .map(|(display, p)| (display, state.frame.panel.unwrap_or(p)))
            .unwrap_or_else(|| {
                let width = (size.0 - 20).clamp(160, model::placement::SCROLL_PANEL_W as i32);
                let height = (size.1 - 20).clamp(142, 400);
                (
                    &output,
                    ScrollRect {
                        x: (size.0 - width).max(0) / 2,
                        y: (size.1 - height).max(0) / 2,
                        width,
                        height,
                    },
                )
            });
        let well = make_well(position);
        well.publish(state.update.horizontal);
        state.well = Some(well);
        let (tx, rx) = async_channel::bounded(1);
        let (buttons, commands) = async_channel::unbounded();
        state.buttons = commands;
        #[cfg(target_os = "linux")]
        {
            state.input = buttons.clone();
        }
        state.updates = tx;
        state.resume_preview();
        state.notify();
        drop(state);
        host::scroll(
            controller.clone(),
            Some(make_hud(position, rx, buttons)),
            || {},
        )?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::session::ScrollRect;

    fn pending_copy(partial: bool) -> (Controller, async_channel::Sender<Result<()>>) {
        let rect = ScrollRect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let well = Well {
            geometry: Default::default(),
            width: 264,
            height: 250,
            scale: 1.,
        };
        well.publish(false);
        let (tx, rx) = async_channel::bounded(1);
        let (updates, _) = async_channel::bounded(1);
        let (_input, buttons) = async_channel::unbounded();
        let state = Controller {
            frame: Frame {
                output: "test".into(),
                #[cfg(windows)]
                scale: 1.,
                size: (640, 480),
                rect,
                panel: None,
                grip: None,
                shared: Arc::new(std::sync::Mutex::new(rect)),
                drag: None,
            },
            well: Some(well),
            seed: (100, 100),
            updates,
            update: Default::default(),
            buttons,
            phase: Phase::Following,
            pending: Default::default(),
            #[cfg(target_os = "linux")]
            input: _input,
            controls: ScrollControls::dead(),
            events: async_channel::unbounded().1,
            paused: false,
            stage: Stage::Copying(rx),
            sheet: Some(Sheet {
                width: 100,
                height: 200,
                rgba: Arc::new(vec![7; 100 * 200 * 4]),
                interruption: partial.then(|| "stopped early".into()),
            }),
            viewport: (100, 100),
            peek_end: None,
            frozen: None,
        };
        (state, tx)
    }

    #[test]
    fn rejected_sheet_copy_keeps_the_same_pixels_for_save_pin_or_cancel() {
        for partial in [false, true] {
            for (key, expected) in [
                ("s", Action::Save),
                ("p", Action::Pin),
                ("escape", Action::Cancel),
            ] {
                let (mut state, tx) = pending_copy(partial);
                let original = state.sheet.as_ref().unwrap().rgba.clone();
                for key in ["s", "p", "enter", "escape"] {
                    state.key(key, true);
                }
                assert!(!state.done());
                tx.try_send(Err(anyhow::anyhow!("clipboard refused")))
                    .unwrap();
                assert!(!state.done());
                assert!(matches!(state.stage, Stage::Retry(Problem::Copy)));
                assert!(state.update.finished && !state.update.busy);
                assert!(state.frozen.is_some());
                state.key("space", false);
                state.key("axis", true);
                assert!(!state.paused && !state.update.horizontal);
                state.key(key, true);
                assert!(state.done());
                assert!(matches!(state.stage, Stage::Closed(chosen) if chosen == expected));
                assert!(Arc::ptr_eq(&state.sheet.as_ref().unwrap().rgba, &original));
            }
        }
    }

    #[test]
    fn compact_copy_failure_uses_the_short_label_and_keeps_save_enabled() {
        for height in [48, 96] {
            let (mut state, tx) = pending_copy(false);
            let well = state.well.as_mut().unwrap();
            well.height = height;
            well.publish(false);
            drop(tx);
            assert!(!state.done());
            assert_eq!(state.update.status, i18n::t!("common.hud_copy_failed"));
            state.key("s", true);
            assert!(state.done());
            assert!(matches!(state.stage, Stage::Closed(Action::Save)));
        }
    }

    #[test]
    fn sheet_copy_requires_positive_acknowledgement_even_after_the_sampler_exits() {
        let (mut state, tx) = pending_copy(false);
        drop(tx);
        assert!(!state.done());
        let (tx, rx) = async_channel::bounded(1);
        state.stage = Stage::Copying(rx);
        assert!(!state.done());
        tx.try_send(Ok(())).unwrap();
        assert!(state.done());
        assert!(matches!(state.stage, Stage::Closed(Action::Copy)));
    }

    #[test]
    fn keyboard_only_copy_failure_requests_a_visible_preview() {
        let (mut state, tx) = pending_copy(false);
        state.well = None;
        tx.try_send(Err(anyhow::anyhow!("copy failed"))).unwrap();
        assert!(state.done());
        assert!(matches!(state.stage, Stage::Retry(Problem::Copy)));
        assert!(state.sheet.is_some());
    }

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

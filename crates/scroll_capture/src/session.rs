//! Pure scroll-session coordinator and preview camera.
//!
//! Separated from Wayland wire mechanics behind [`Sampler`] so the
//! idle timeout, pause/resume clock, height-cap handling, HiDPI preview
//! scaling and backpressure guarantees are unit-tested deterministically
//! without a compositor.

use std::sync::Arc;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};

use super::Sampler;
#[cfg(test)]
use super::ScrollRect;
use super::{CameraTarget, Cmd, PreviewRequest, ScrollEvent, ScrollSpec, StartupError};
use ::platform::scroll::Geometry;
#[cfg(test)]
use ::platform::scroll::RegionFrame;
use model::scroll_sheet::{
    Axis, Fold, Phase, PreviewGeometry, Refusal, ScrollSheet, SheetLimits, phase_of,
    preview_scale_for, preview_window,
};

mod frozen;
pub use frozen::{FrozenPreview, frozen_preview};

/// Polling cadence. One capture interval is the largest scroll step the
/// matcher ever has to bridge, and it is also the preview's refresh
/// period. We sleep only the REMAINDER of this budget after capture +
/// matching so the real cadence is `max(capture_cost, MANUAL_POLL)`.
const MANUAL_POLL: Duration = Duration::from_millis(28);

/// True inactivity timeout measured from the last accepted fold (and
/// refreshed on resume after a pause). Actively scrolling sessions stay
/// alive indefinitely; an abandoned session stops after ten idle
/// minutes while preserving everything captured so far.
const IDLE_DEADLINE: Duration = Duration::from_secs(600);

/// Polls with nothing changed for this long read as "the user stopped
/// scrolling" rather than "the capture is broken": the HUD says
/// *waiting*, which is what a reader pausing mid-capture is doing.
const WAIT_HINT: Duration = Duration::from_millis(1200);

/// Maximum unconsumed events in the channel before preview
/// bitmaps skip slicing. Terminal and state events always go through
/// (the channel is unbounded); this bounds preview memory and CPU when
/// the UI event loop lags behind the capture thread.
const MAX_QUEUED_EVENTS: usize = 3;

/// Timing parameters for [`run_session`], injectable by unit tests.
#[derive(Clone, Copy)]
struct SessionTimings {
    pub poll: Duration,
    pub idle_deadline: Duration,
    pub wait_hint: Duration,
}

impl Default for SessionTimings {
    fn default() -> Self {
        Self {
            poll: MANUAL_POLL,
            idle_deadline: IDLE_DEADLINE,
            wait_hint: WAIT_HINT,
        }
    }
}

/// All drivers use the same first-frame scale, memory budget and event order.
pub(super) fn run(
    mut source: impl Sampler,
    spec: &ScrollSpec,
    limits: SheetLimits,
    events: &Sender<ScrollEvent>,
    cmds: &Receiver<Cmd>,
) -> Result<(), StartupError> {
    let (geometry, rgba) = source.capture_once()?.into_parts();
    let Geometry {
        rect,
        width,
        height,
    } = geometry;
    let scale = (width as f32 / rect.width as f32).max(1.);
    let axis = spec.axis;
    let sheet =
        ScrollSheet::new_with_axis(width, height, &rgba, limits.scaled_for_display(scale), axis)
            .map_err(|reason| {
                eprintln!("[shotori] scroll: cannot seed selection ({reason:?})");
                if reason == Refusal::TooTall {
                    StartupError::SelectionTooLarge
                } else {
                    StartupError::SelectionTooSmall
                }
            })?;
    // The sheet owns the seed now. Do not keep another viewport until exit.
    drop(rgba);
    println!(
        "[shotori] scroll: started {width}x{height} (scale {scale:.2}x, cap {}) on {}",
        sheet.height_limit(),
        spec.output
    );
    drop(events.try_send(ScrollEvent::Started {
        width,
        height,
        axis,
    }));
    run_session(
        sheet,
        geometry,
        source,
        events,
        cmds,
        &mut Preview::new(spec.preview.clone()),
        SessionTimings::default(),
    );
    Ok(())
}

fn fail_with_partial(sheet: ScrollSheet, reason: String) -> ScrollEvent {
    // The partial image must be in OUTPUT orientation: a horizontal
    // session's canvas is still transposed internally.
    let (w, h, rgba) = sheet.into_output();
    eprintln!("[shotori] scroll: failing with partial canvas: {reason}");
    ScrollEvent::Failed {
        reason,
        partial: Some((w, h, Arc::new(rgba))),
    }
}

/// Finish can beat the last repaint to the worker. Keep the normal poll
/// cadence until three consecutive duplicates or six samples. The time
/// budget limits starting more work, not an in-flight native capture.
/// Never reseed here: an optional read must not lose the existing sheet
/// or turn a pending Save or Pin into partial-failure clipboard delivery.
fn settle_before_finish(
    sheet: &mut ScrollSheet,
    geometry: Geometry,
    capturer: &mut impl Sampler,
    events: &Sender<ScrollEvent>,
    poll: Duration,
) {
    const MAX_SAMPLES: u32 = 6;
    let deadline = Instant::now() + MANUAL_POLL * MAX_SAMPLES;
    let mut repeats = 0;
    for attempt in 0..MAX_SAMPLES {
        let tick = Instant::now();
        if tick >= deadline || events.is_closed() {
            break;
        }
        let (sampled, frame) = match capturer.capture_once() {
            Ok(frame) => frame.into_parts(),
            Err(error) => {
                eprintln!("[shotori] scroll: final sample unavailable: {error:#}");
                break;
            }
        };
        if sampled != geometry {
            eprintln!("[shotori] scroll: region changed during finish");
            break;
        }
        let outcome = sheet.push(&frame);
        if outcome == Fold::Unchanged {
            repeats += 1;
            if repeats == 3 {
                break;
            }
        } else {
            println!("[shotori] scroll: final sample → {outcome:?}");
            if matches!(outcome, Fold::Refused(Refusal::TooSmall | Refusal::TooTall)) {
                break;
            }
            repeats = 0;
        }
        if attempt + 1 < MAX_SAMPLES {
            std::thread::sleep(poll.min(MANUAL_POLL).saturating_sub(tick.elapsed()));
        }
    }
}

fn finished(sheet: ScrollSheet) -> ScrollEvent {
    let (pushed, accepted) = sheet.stats();
    let (w, h, rgba) = sheet.into_output();
    println!("[shotori] scroll: finished {w}x{h} ({accepted}/{pushed} frames folded)");
    ScrollEvent::Finished {
        width: w,
        height: h,
        rgba: Arc::new(rgba),
    }
}

/// The live preview's camera.
///
/// The panel is a **viewfinder**, not a scrollable second copy of the
/// sheet: it paints [a window the size of its own well](preview_window)
/// at a fixed downscale derived from the panel's published physical
/// sample width, keeping the viewport's bottom edge on the window's
/// bottom edge.
struct Preview {
    geom: PreviewGeometry,
    /// Identity of the bitmap the panel currently holds: `(window top,
    /// rows, sample_w, sheet top-shift revision, peeking, horizontal)`.
    /// Including `sample_w`, `peeking` and axis ensures a geometry,
    /// axis or scrub update immediately refreshes the panel state.
    shown: Option<(u32, u32, u32, u32, bool, bool)>,
    /// The panel stepped off the live edge: the sheet row the window
    /// should end at. `None` = follow the viewport.
    peek_end: Option<u32>,
    seek_id: u64,
    overview_revision: Option<u32>,
    /// Last delivered phase, recorded only after `try_send` succeeds.
    phase: Option<Phase>,
}

/// Both the live sheet and a finished image use sheet-space camera
/// coordinates. Only the final read of the pixels depends on orientation.
#[derive(Clone, Copy)]
struct Window {
    sheet_len: u32,
    top: u32,
    rows: u32,
    sample_w: u32,
    viewport: (u32, u32),
    peeking: bool,
}

impl Window {
    fn bitmap(
        self,
        axis: Axis,
        seek_id: u64,
        (width, height, rgba): (u32, u32, Vec<u8>),
    ) -> ScrollEvent {
        let along = match axis {
            Axis::Vertical => height,
            Axis::Horizontal => width,
        };
        let (viewport_top, viewport_height) =
            Preview::mapping(self.viewport, self.top, self.rows, along);
        ScrollEvent::Preview {
            seek_id,
            width,
            height,
            rgba: Arc::new(rgba),
            viewport_top,
            viewport_height,
            sheet_len: self.sheet_len,
            window_top: self.top,
            window_rows: self.rows,
            sheet_viewport_top: self.viewport.0,
            sheet_viewport_len: self.viewport.1,
            peeking: self.peeking,
        }
    }

    fn outline(self, width: u32) -> Option<ScrollEvent> {
        let (_, pw) = preview_scale_for(width, self.sample_w);
        let along = (u64::from(self.rows) * u64::from(pw)).div_ceil(u64::from(width)) as u32;
        let (top, height) = Preview::mapping(self.viewport, self.top, self.rows, along);
        Some(ScrollEvent::Viewport {
            top: top?,
            height,
            sheet_len: self.sheet_len,
            window_top: self.top,
            window_rows: self.rows,
            sheet_viewport_top: self.viewport.0,
            sheet_viewport_len: self.viewport.1,
            peeking: self.peeking,
        })
    }
}

impl Preview {
    fn new(geom: PreviewGeometry) -> Self {
        Self {
            geom,
            shown: None,
            peek_end: None,
            seek_id: 0,
            overview_revision: None,
            phase: None,
        }
    }

    /// True when no preview panel has published metrics (chrome-free
    /// full-screen single-monitor session).
    fn is_chrome_free(&self) -> bool {
        self.geom.get_box().is_none()
    }

    fn window(&self, (width, sheet_len): (u32, u32), viewport: (u32, u32)) -> Option<Window> {
        let (well_along, well_cross, sample_w) = self.geom.get_box()?;
        if width == 0 {
            return None;
        }
        let window = PreviewGeometry::window_rows_for(width, well_along, well_cross);
        let (vt, vh) = viewport;
        let aimed = self.peek_end.map_or(vt, |end| end.saturating_sub(vh));
        let (top, rows) = preview_window(sheet_len, aimed, vh, window);
        Some(Window {
            sheet_len,
            top,
            rows,
            sample_w,
            viewport,
            peeking: self.peek_end.is_some(),
        })
    }

    /// Snap back to live-edge following when new page scroll movement folds in.
    fn resume_follow(&mut self) {
        self.peek_end = None;
        self.overview_revision = None;
    }

    /// Wait for a quiet poll. Rebuilding a full-length thumbnail on each
    /// accepted scroll would compete with capture and waste texture uploads.
    fn prepare_overview(&mut self, sheet: &ScrollSheet, events: &Sender<ScrollEvent>) {
        if self.overview_revision == Some(sheet.top_revision())
            || events.is_closed()
            || events.len() >= MAX_QUEUED_EVENTS
        {
            return;
        }
        let Some((_, rows, sample_w, ..)) = self.shown else {
            return;
        };
        let sheet_len = sheet.dimensions().1;
        if rows >= sheet_len {
            return;
        }
        let (width, height, rgba) = PreviewGeometry::scrub_overview(sheet, sample_w);
        if events
            .try_send(ScrollEvent::Overview {
                width,
                height,
                rgba: Arc::new(rgba),
                viewport: sheet.viewport_span(),
                sheet_len,
                window_rows: rows,
            })
            .is_ok()
        {
            self.overview_revision = Some(sheet.top_revision());
        }
    }

    /// Aim, then repaint the panel if its bitmap is out of date. `force`
    /// rebuilds even when nothing moved (axis switch, peek, first frame).
    fn push(&mut self, sheet: &ScrollSheet, events: &Sender<ScrollEvent>, force: bool) {
        let (w, h) = sheet.dimensions();
        let Some(window) = self.window((w, h), sheet.viewport_span()) else {
            return;
        };
        let Window {
            top,
            rows,
            sample_w,
            peeking,
            ..
        } = window;
        let axis = sheet.axis();
        let identity = (
            top,
            rows,
            sample_w,
            sheet.top_revision(),
            peeking,
            axis == Axis::Horizontal,
        );
        if force || self.shown != Some(identity) {
            if events.len() >= MAX_QUEUED_EVENTS {
                // Coalesce even forced scrubs. Retry the latest camera
                // position after draining, including while paused.
                self.shown = None;
                return;
            }
            let pixels =
                PreviewGeometry::slice_oriented(sheet.canvas(), w, h, top, rows, sample_w, axis);
            if events
                .try_send(window.bitmap(axis, self.seek_id, pixels))
                .is_ok()
            {
                self.shown = Some(identity);
            }
        } else if events.len() < MAX_QUEUED_EVENTS
            && let Some(event) = window.outline(w)
        {
            drop(events.try_send(event));
        }
    }

    /// Where the viewport sits inside `[top, top + rows)` in preview
    /// along-axis pixels (`0..preview_along`).
    fn mapping(
        (vt, vh): (u32, u32),
        top: u32,
        rows: u32,
        preview_along: u32,
    ) -> (Option<u32>, u32) {
        let preview_along = preview_along.max(1);
        let rows = rows.max(1);
        // Map the visible intersection, otherwise a sliver at the
        // boundary jumps back to full height when a drag settles.
        let start = vt.saturating_sub(top);
        let end = vt.saturating_add(vh).saturating_sub(top).min(rows);
        if start >= end {
            return (None, 0);
        }
        let scaled = |v| u64::from(v) * u64::from(preview_along);
        let first = scaled(start) / u64::from(rows);
        let last = scaled(end).div_ceil(u64::from(rows));
        (Some(first as u32), (last - first) as u32)
    }

    fn peek(&mut self, request: PreviewRequest, sheet: &ScrollSheet, events: &Sender<ScrollEvent>) {
        self.aim(request, sheet.dimensions(), sheet.viewport_span());
        self.push(sheet, events, true);
    }

    fn aim(&mut self, request: PreviewRequest, (w, h): (u32, u32), (vt, vh): (u32, u32)) {
        let Some((along, cross, _)) = self.geom.get_box() else {
            return;
        };
        let window = PreviewGeometry::window_rows_for(w, along, cross);
        let (_, rows) = preview_window(h, vt, vh, window);
        self.seek_id = self.seek_id.max(request.seek_id);
        self.peek_end = match request.target {
            CameraTarget::Current => self.peek_end,
            CameraTarget::Follow => None,
            CameraTarget::Ratio(ratio) => {
                let span = h.saturating_sub(rows);
                Some(rows + (f64::from(span) * f64::from(ratio)).round() as u32)
            }
        };
        if request.delta != 0 {
            // Wheel steps are in logical preview points. Near the start
            // the camera can extend beyond the live viewport's bottom.
            let base = self
                .peek_end
                .unwrap_or_else(|| vt.saturating_add(vh))
                .max(rows);
            let delta = i64::from(request.delta);
            let step = if rows > window {
                delta * i64::from(rows) / i64::from(along)
            } else {
                delta * i64::from(w) / i64::from(cross)
            };
            let step = if step == 0 { delta.signum() } else { step };
            self.peek_end =
                Some((i64::from(base) - step).clamp(i64::from(rows), i64::from(h)) as u32);
        }
    }

    /// First paint once the panel publishes its dimensions.
    fn ensure_first(&mut self, sheet: &ScrollSheet, events: &Sender<ScrollEvent>) {
        if self.shown.is_none() {
            self.push(sheet, events, true);
        }
    }

    /// Report a phase transition, recording `self.phase` ONLY after the
    /// event actually enters the channel so a transient send failure
    /// retries on the next poll instead of desynchronising the HUD.
    fn report(&mut self, phase: Phase, events: &Sender<ScrollEvent>) {
        if self.phase != Some(phase) && events.try_send(ScrollEvent::Phase(phase)).is_ok() {
            self.phase = Some(phase);
        }
    }
}

/// Pure capture-and-fold loop: watches `capturer`, folds into `sheet`,
/// drives `preview`, and honours commands until a terminal condition.
fn run_session(
    mut sheet: ScrollSheet,
    mut geometry: Geometry,
    mut capturer: impl Sampler,
    events: &Sender<ScrollEvent>,
    cmds: &Receiver<Cmd>,
    preview: &mut Preview,
    timings: SessionTimings,
) {
    println!("[shotori] scroll: started — you scroll, the engine folds");
    preview.push(&sheet, events, true);
    let mut streak: Option<(u32, Refusal)> = None;
    let mut last_accept = Instant::now();
    let mut paused = false;
    let terminal = loop {
        let tick = Instant::now();
        if !paused && last_accept.elapsed() > timings.idle_deadline {
            break fail_with_partial(sheet, i18n::t!("scroll.fail.idle_timeout").into_owned());
        }
        let mut released = false;
        match cmds.try_recv() {
            Ok(Cmd::HoldFrame(ready)) => {
                if paused
                    || (sheet.axis_locked() && sheet.axis() == Axis::Horizontal)
                    || ready.try_send(()).is_err()
                {
                    continue;
                }
                // The UI owns the only receiver and drops it on release,
                // cancellation or teardown. Sample the release before draining
                // a queued save, even for an immediate drag → save gesture.
                while !ready.is_closed() && !events.is_closed() && !cmds.is_closed() {
                    std::thread::sleep(timings.poll);
                }
                if events.is_closed() {
                    return;
                }
                released = true;
                // Let the compositor retire the old strokes and grip.
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok(Cmd::Finish) => {
                if !paused && !matches!(streak, Some((_, Refusal::TooTall))) {
                    let accepted = sheet.stats().1;
                    settle_before_finish(&mut sheet, geometry, &mut capturer, events, timings.poll);
                    // A final repaint can move the viewport in either
                    // direction. The editor needs the new Follow target
                    // only if delivery fails. Skip another bitmap here.
                    if sheet.stats().1 != accepted {
                        preview.resume_follow();
                        if let Some(window) =
                            preview.window(sheet.dimensions(), sheet.viewport_span())
                            && let Some(outline) = window.outline(sheet.dimensions().0)
                        {
                            drop(events.try_send(outline));
                        }
                    }
                }
                break finished(sheet);
            }
            Ok(Cmd::Cancel) => break ScrollEvent::Cancelled,
            Ok(command @ (Cmd::Pause | Cmd::Resume)) => {
                paused = matches!(command, Cmd::Pause);
                if !paused {
                    // Give the user a fresh idle budget from the moment
                    // sampling resumes, even after a long deliberate pause.
                    last_accept = Instant::now();
                }
                if events.try_send(ScrollEvent::Paused(paused)).is_err() {
                    return;
                }
                continue;
            }
            Ok(Cmd::SetAxis(next)) => {
                if sheet.set_axis(next) {
                    println!("[shotori] scroll: axis → {next:?}");
                    preview.push(&sheet, events, true);
                }
                drop(events.try_send(ScrollEvent::Axis {
                    axis: sheet.axis(),
                    locked: sheet.axis_locked(),
                }));
                continue;
            }
            Ok(Cmd::Peek(request)) => {
                preview.peek(request, &sheet, events);
                continue;
            }
            Err(async_channel::TryRecvError::Empty) => {}
            Err(async_channel::TryRecvError::Closed) => {
                // The UI dropped its command channel: deliver what we
                // have rather than leaking a zombie capture thread.
                break finished(sheet);
            }
        }
        preview.ensure_first(&sheet, events);
        if paused || last_accept.elapsed() >= MANUAL_POLL * 3 {
            preview.prepare_overview(&sheet, events);
        }
        if paused {
            std::thread::sleep(timings.poll);
            continue;
        }
        let (sampled, frame) = match capturer.capture_once() {
            Ok(frame) => frame.into_parts(),
            Err(e) => {
                break fail_with_partial(
                    sheet,
                    i18n::t!("scroll.fail.capture_lost", error = format!("{e:#}")).into_owned(),
                );
            }
        };
        let sheet_was_locked = sheet.axis_locked();
        let outcome = if sampled == geometry {
            sheet.push(&frame)
        } else if sampled.width != geometry.width
            || sampled.height != geometry.height
            || sampled.rect.width != geometry.rect.width
            || sampled.rect.height != geometry.rect.height
        {
            Fold::Refused(Refusal::TooSmall)
        } else if released && sheet_was_locked && sampled.rect.x == geometry.rect.x {
            // A vertical grip move exposes rows just like page scrolling.
            // Trust the matcher, not the pointer delta: the page may also
            // have moved while held. Refusals keep the old sheet anchor.
            geometry = sampled;
            sheet.push(&frame)
        } else if sheet.reseed(&frame).is_ok() {
            geometry = sampled;
            last_accept = Instant::now();
            streak = None;
            preview.resume_follow();
            preview.push(&sheet, events, true);
            Fold::Still
        } else {
            break fail_with_partial(sheet, i18n::t!("scroll.fail.region_moved").into_owned());
        };
        if !matches!(outcome, Fold::Unchanged) {
            println!(
                "[shotori] scroll: frame #{} → {outcome:?} ({}ms)",
                sheet.stats().0,
                tick.elapsed().as_millis()
            );
        }
        match outcome {
            Fold::GrewBottom { .. } | Fold::GrewTop { .. } | Fold::Shifted { .. } => {
                if !sheet_was_locked && sheet.axis_locked() {
                    drop(events.try_send(ScrollEvent::Axis {
                        axis: sheet.axis(),
                        locked: true,
                    }));
                }
                last_accept = Instant::now();
                streak = None;
                // Scrolling the live page immediately exits wheel-peek so
                // the preview never stays frozen on historical rows.
                preview.resume_follow();
                drop(events.try_send(ScrollEvent::Progress {
                    extent: sheet.captured_extent(),
                    total: sheet.dimensions().1,
                }));
            }
            Fold::Refused(Refusal::TooTall) => {
                if preview.is_chrome_free() {
                    // No panel exists to show a truncation chip: stop
                    // now with a localized partial-delivery notice so
                    // the user knows why the image stopped growing.
                    break fail_with_partial(
                        sheet,
                        i18n::t!("scroll.fail.max_length").into_owned(),
                    );
                }
                // Panel session: keep the window open and surface
                // `Phase::MaxLength` in the chip so the truncation is
                // unmistakable and the user can choose Copy or Save.
                streak = Some((1, Refusal::TooTall));
            }
            Fold::Refused(Refusal::TooSmall) => {
                break fail_with_partial(
                    sheet,
                    i18n::t!("scroll.fail.region_changed").into_owned(),
                );
            }
            Fold::Refused(reason) => {
                streak = Some(match streak {
                    Some((count, _)) => (count.saturating_add(1), reason),
                    None => (1, reason),
                });
            }
            // A still frame clears transient refusal streaks, EXCEPT
            // `TooTall`: pausing at the height cap does not make room
            // for more rows, so the truncation chip must stay visible.
            Fold::Still => {
                if !matches!(streak, Some((_, Refusal::TooTall))) {
                    streak = None;
                }
            }
            // Seeing the same rejected pixels again confirms the page
            // settled there. Surface the warning, but do not keep counting
            // duplicates toward Stalled while the reader is stationary.
            Fold::Unchanged => {
                if let Some((1, reason)) = streak {
                    streak = Some((2, reason));
                }
            }
        }
        let phase = match streak {
            None if sheet.has_incomplete_column() => Phase::Unstable,
            None if last_accept.elapsed() >= timings.wait_hint => Phase::Waiting,
            None => Phase::Following,
            Some((count, reason)) => phase_of(count, reason),
        };
        preview.report(phase, events);
        if !matches!(outcome, Fold::Unchanged | Fold::Still) {
            preview.push(&sheet, events, false);
        }
        std::thread::sleep(timings.poll.saturating_sub(tick.elapsed()));
    };
    // The UI can exit the process as soon as it sees a terminal event.
    // Give the sampler's effects guard time to restore the desktop first.
    drop(capturer);
    drop(events.try_send(terminal));
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::*;

    const W: u32 = 160;
    const H: u32 = 160;

    /// Non-periodic textured page so `ScrollSheet` matches exact offsets.
    fn frame_at(y0: u32) -> Vec<u8> {
        let mut rgba = vec![248u8; (W * H * 4) as usize];
        for y in 0..H {
            let py = y0 + y;
            for x in 0..W {
                let ink = ((py.wrapping_mul(131) ^ x.wrapping_mul(17)).wrapping_add(py / 7))
                    .is_multiple_of(29)
                    && (12..W - 12).contains(&x);
                let i = ((y * W + x) * 4) as usize;
                let v = if ink { 28 } else { 248 };
                rgba[i] = v;
                rgba[i + 1] = v;
                rgba[i + 2] = (py % 251) as u8;
                rgba[i + 3] = 255;
            }
        }
        rgba
    }

    struct ScriptedFrames {
        frames: VecDeque<Vec<u8>>,
        last: Vec<u8>,
    }

    impl ScriptedFrames {
        fn new(frames: impl IntoIterator<Item = Vec<u8>>) -> Self {
            let mut frames: VecDeque<Vec<u8>> = frames.into_iter().collect();
            let last = frames.back().cloned().unwrap_or_else(|| frame_at(0));
            if frames.is_empty() {
                frames.push_back(last.clone());
            }
            Self { frames, last }
        }
    }

    const GEOMETRY: Geometry = Geometry {
        rect: ScrollRect {
            x: 0,
            y: 0,
            width: W as i32,
            height: H as i32,
        },
        width: W,
        height: H,
    };

    impl Sampler for ScriptedFrames {
        fn capture_once(&mut self) -> anyhow::Result<RegionFrame> {
            RegionFrame::new(
                GEOMETRY.rect,
                W,
                H,
                self.frames.pop_front().unwrap_or_else(|| self.last.clone()),
            )
        }
    }

    // A finite native stream makes both startup and disconnect deterministic.
    struct OneFrame(Option<RegionFrame>);

    impl Sampler for OneFrame {
        fn capture_once(&mut self) -> anyhow::Result<RegionFrame> {
            self.0.take().ok_or_else(|| anyhow::anyhow!("disconnected"))
        }
    }

    fn spec(axis: Axis) -> ScrollSpec {
        ScrollSpec {
            output: "synthetic".into(),
            rect: Arc::new(std::sync::Mutex::new(GEOMETRY.rect)),
            axis,
            preview: PreviewGeometry::new(),
            effects: Default::default(),
        }
    }

    #[test]
    fn sampler_drops_before_any_terminal_event() {
        struct Guard(Receiver<ScrollEvent>);
        impl Drop for Guard {
            fn drop(&mut self) {
                while let Ok(event) = self.0.try_recv() {
                    assert!(!matches!(
                        event,
                        ScrollEvent::Cancelled
                            | ScrollEvent::Finished { .. }
                            | ScrollEvent::Failed { .. }
                    ));
                }
            }
        }

        for commands in [vec![Cmd::Cancel], vec![Cmd::Pause, Cmd::Finish], vec![]] {
            let (events, output) = async_channel::unbounded();
            let (input, cmds) = async_channel::unbounded();
            for cmd in commands {
                input.try_send(cmd).unwrap();
            }
            let guard = Guard(output.clone());
            let mut stream = OneFrame(Some(
                RegionFrame::new(GEOMETRY.rect, W, H, frame_at(0)).unwrap(),
            ));
            let source = move || {
                let _keep_alive = &guard;
                stream.capture_once()
            };
            run(
                source,
                &spec(Axis::Vertical),
                SheetLimits::default(),
                &events,
                &cmds,
            )
            .unwrap();
            assert!(matches!(
                output.try_recv(),
                Ok(ScrollEvent::Cancelled
                    | ScrollEvent::Finished { .. }
                    | ScrollEvent::Failed { .. })
            ));
        }
    }

    #[test]
    fn vertical_drag_after_growth_keeps_old_rows_and_adds_only_new_rows() {
        // Start at row 50, scroll by 24, then drag. The last case lands
        // on a blank area with no overlap and must preserve both frames.
        for (end, first, last) in [(0, 24, 74), (80, 50, 104), (300, 50, 74)] {
            let spec = spec(Axis::Vertical);
            let rect = spec.rect.clone();
            rect.lock().unwrap().y = 50;
            let (controls, events, start) =
                super::super::prepare_with(spec, SheetLimits::default(), |spec| {
                    let shared = spec.rect.clone();
                    let mut offsets = [0].into_iter().chain(std::iter::repeat_n(24, 50));
                    Ok(move || {
                        let r = *shared.lock().unwrap();
                        let offset = offsets
                            .next()
                            .ok_or_else(|| anyhow::anyhow!("script exhausted"))?;
                        let frame = if r.y == 300 {
                            vec![255; (W * H * 4) as usize]
                        } else {
                            frame_at(r.y as u32 + offset)
                        };
                        RegionFrame::new(r, W, H, frame)
                    })
                });
            start();
            while !matches!(
                events.recv_blocking().unwrap(),
                ScrollEvent::Axis { locked: true, .. }
            ) {}
            let held = controls.hold_frame().unwrap();
            held.recv_blocking().unwrap();
            rect.lock().unwrap().y = end;
            controls.finish();
            drop(held);
            let mut expected = frame_at(first);
            expected.extend_from_slice(&frame_at(last)[((H - (last - first)) * W * 4) as usize..]);
            loop {
                if let ScrollEvent::Finished { rgba, .. } = events.recv_blocking().unwrap() {
                    assert_eq!(rgba.len(), expected.len());
                    assert!(rgba.as_ref() == &expected);
                    break;
                }
            }
        }
    }

    #[test]
    fn save_queued_during_frame_drag_uses_the_released_region() {
        let spec = spec(Axis::Vertical);
        let rect = spec.rect.clone();
        let (controls, events, start) =
            super::super::prepare_with(spec, SheetLimits::default(), |spec| {
                let shared = spec.rect.clone();
                Ok(move || {
                    let r = *shared.lock().unwrap();
                    RegionFrame::new(r, W, H, frame_at(r.y as u32))
                })
            });
        let held = controls.hold_frame().unwrap();
        start();
        held.recv_blocking().unwrap();
        rect.lock().unwrap().y += 25;
        controls.finish();
        drop(held);
        while let Ok(event) = events.recv_blocking() {
            if let ScrollEvent::Finished { rgba, .. } = event {
                assert_eq!(rgba.as_ref(), &frame_at(rect.lock().unwrap().y as u32));
                return;
            }
        }
        panic!("missing finished image");
    }

    #[test]
    fn mock_driver_runs_the_scroll_worker_and_recovers_the_seed() {
        let spec = spec(Axis::Vertical);
        *spec.rect.lock().unwrap() = ScrollRect {
            x: 0,
            y: 0,
            width: 160,
            height: 120,
        };
        let (_controls, events, start) = super::super::prepare_for(
            &::platform::mock::MockPlatform,
            spec,
            SheetLimits::default(),
        );
        assert!(events.is_empty());
        start();
        assert!(matches!(
            events.recv_blocking().unwrap(),
            ScrollEvent::Started {
                width: 160,
                height: 120,
                axis: Axis::Vertical,
            }
        ));
        let mut partial = None;
        while let Ok(event) = events.recv_blocking() {
            if let ScrollEvent::Failed { partial: image, .. } = event {
                partial = image;
            }
        }
        let (w, h, rgba) = partial.expect("disconnect should preserve the seed");
        assert_eq!((w, h), (160, 120));
        assert_eq!(rgba.as_ref(), &vec![255; 160 * 120 * 4]);
    }

    #[test]
    fn region_frame_rejects_invalid_geometry_and_byte_counts() {
        let rect = GEOMETRY.rect;
        for invalid in [
            ScrollRect { x: -1, ..rect },
            ScrollRect { height: 0, ..rect },
        ] {
            assert!(RegionFrame::new(invalid, W, H, frame_at(0)).is_err());
        }
        assert!(RegionFrame::new(rect, u32::MAX, u32::MAX, vec![0; 4]).is_err());
        assert!(RegionFrame::new(rect, W, H, vec![0; 4]).is_err());
        assert!(RegionFrame::new(rect, 0, H, Vec::new()).is_err());
    }

    #[test]
    fn native_source_scales_from_sampled_rect_and_preserves_horizontal_seed() {
        // The current UI width is 160, but this request sampled 128 logical
        // units. Only 1.25x scaling makes the 160-pixel horizontal seed fit.
        let rect = ScrollRect {
            x: 10,
            y: 20,
            width: 128,
            height: 96,
        };
        let pixels = frame_at(0)[..160 * 120 * 4].to_vec();
        let seed = RegionFrame::new(rect, 160, 120, pixels.clone()).unwrap();
        let limits = SheetLimits {
            max_height: 128,
            ..SheetLimits::default()
        };
        let (_controls, events, start) =
            super::super::prepare_with(spec(Axis::Horizontal), limits, move |_| {
                Ok(OneFrame(Some(seed)))
            });
        assert!(events.is_empty());
        start();
        assert!(matches!(
            events.recv_blocking().unwrap(),
            ScrollEvent::Started {
                width: 160,
                height: 120,
                axis: Axis::Horizontal,
            }
        ));
        let mut failures = 0;
        while let Ok(event) = events.recv_blocking() {
            match event {
                ScrollEvent::Failed {
                    partial: Some((w, h, bytes)),
                    ..
                } => {
                    assert_eq!((w, h), (160, 120));
                    assert_eq!(bytes.as_ref(), &pixels);
                    failures += 1;
                }
                ScrollEvent::Failed { .. }
                | ScrollEvent::Finished { .. }
                | ScrollEvent::Cancelled => panic!("unexpected terminal event"),
                _ => {}
            }
        }
        assert_eq!(failures, 1);
    }

    #[test]
    fn closed_preview_skips_native_acquisition() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (_controls, events, start) =
            super::super::prepare_with(spec(Axis::Vertical), SheetLimits::default(), move |_| {
                tx.send(()).unwrap();
                Ok(OneFrame(None))
            });
        drop(events);
        start();
        assert!(rx.recv().is_err());
    }

    #[test]
    fn startup_failure_never_announces_a_sheet_or_partial_image() {
        for denied in [true, false] {
            let (_controls, events, start) = super::super::prepare_with(
                spec(Axis::Vertical),
                SheetLimits::default(),
                move |_| {
                    if denied {
                        return Err(super::super::StartupError::Other(
                            desktop::BackendError::PermissionDenied("region capture").into(),
                        ));
                    }
                    Ok(OneFrame(Some(RegionFrame::new(
                        GEOMETRY.rect,
                        1,
                        1,
                        vec![0; 4],
                    )?)))
                },
            );
            start();
            let ScrollEvent::Failed {
                reason,
                partial: None,
            } = events.recv_blocking().unwrap()
            else {
                panic!("startup must fail without a partial image");
            };
            if denied {
                assert!(reason.contains("region capture"));
            } else {
                assert_eq!(reason, i18n::t!("scroll.fail.selection_too_small"));
            }
            assert!(events.recv_blocking().is_err());
        }
    }

    #[test]
    fn scrub_burst_cannot_displace_pause_axis_or_finish() {
        let (controls, events, start) =
            crate::prepare_with(spec(Axis::Vertical), SheetLimits::default(), |_| {
                Ok(ScriptedFrames::new([frame_at(0), frame_at(24)]))
            });
        // Hold the worker at startup so all inputs arrive between samples.
        let mut input = PreviewRequest::default();
        for id in 1..=100 {
            input.seek(id as f32 / 100., id);
            controls.flush_preview(&mut input);
        }
        assert_eq!(controls.tx.len(), 1);
        assert!(controls.set_paused(true));
        assert!(controls.set_axis(Axis::Horizontal));
        assert!(controls.set_paused(false));
        assert!(controls.set_paused(true));
        controls.finish();
        start();
        let events: Vec<_> = std::iter::from_fn(|| events.recv_blocking().ok()).collect();
        let acknowledgements: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                ScrollEvent::Paused(paused) => Some(*paused),
                _ => None,
            })
            .collect();
        assert_eq!(acknowledgements, [true, false, true]);
        assert!(events.iter().any(|event| matches!(
            event,
            ScrollEvent::Axis {
                axis: Axis::Horizontal,
                ..
            }
        )));
        assert!(
            matches!(events.last(), Some(ScrollEvent::Finished { rgba, .. })
            if **rgba == frame_at(0))
        );
    }

    #[test]
    fn terminal_controls_survive_a_full_scrub_queue() {
        for finish in [false, true] {
            let (tx, rx) = async_channel::bounded(2);
            let controls = super::super::ScrollControls { tx };
            let mut input = PreviewRequest::default();
            for (id, ratio) in [(1, 0.2), (2, 0.6)] {
                input.seek(ratio, id);
                controls.flush_preview(&mut input);
            }
            if finish {
                controls.finish()
            } else {
                controls.cancel()
            }
            assert!(matches!(rx.try_recv(), Ok(Cmd::Peek(..))));
            assert!(matches!(
                (finish, rx.try_recv()),
                (true, Ok(Cmd::Finish)) | (false, Ok(Cmd::Cancel))
            ));
        }
    }

    #[test]
    fn moving_or_resizing_a_locked_region_preserves_the_last_canvas() {
        struct ChangedRegion {
            resized: bool,
            captured: bool,
        }
        impl Sampler for ChangedRegion {
            fn capture_once(&mut self) -> anyhow::Result<RegionFrame> {
                anyhow::ensure!(!self.captured);
                self.captured = true;
                let mut rect = GEOMETRY.rect;
                // Even identical byte lengths can describe different rows.
                let (width, height) = if self.resized {
                    (W * 2, H / 2)
                } else {
                    rect.y += 1;
                    (W, H)
                };
                RegionFrame::new(rect, width, height, frame_at(48))
            }
        }
        for resized in [false, true] {
            let mut sheet = ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).unwrap();
            assert!(matches!(sheet.push(&frame_at(24)), Fold::GrewBottom { .. }));
            let expected = sheet.canvas().to_vec();
            let (tx, rx) = async_channel::unbounded();
            let (_commands, cmds) = async_channel::bounded(2);
            run_session(
                sheet,
                GEOMETRY,
                ChangedRegion {
                    resized,
                    captured: false,
                },
                &tx,
                &cmds,
                &mut Preview::new(PreviewGeometry::new()),
                SessionTimings::default(),
            );
            drop(tx);
            let mut delivered = false;
            while let Ok(event) = rx.try_recv() {
                if let ScrollEvent::Failed {
                    reason,
                    partial: Some((_, _, pixels)),
                } = event
                {
                    assert_eq!(
                        reason,
                        if resized {
                            i18n::t!("scroll.fail.region_changed")
                        } else {
                            i18n::t!("scroll.fail.region_moved")
                        }
                    );
                    assert!(pixels.as_slice() == expected);
                    delivered = true;
                }
            }
            assert!(delivered);
        }
    }

    #[test]
    fn active_scrolling_refreshes_idle_deadline_until_truly_idle() {
        let sheet =
            ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).expect("valid seed");
        // Each step takes 8 ms (`poll`); idle deadline is 22 ms. Four
        // active scroll steps span ~32 ms (> 22 ms wall clock) and MUST
        // all succeed because each accepted fold refreshes `last_accept`;
        // once scrolling stops, the session times out and preserves the
        // partial canvas.
        let src = ScriptedFrames::new([frame_at(24), frame_at(48), frame_at(72), frame_at(96)]);
        let (ev_tx, ev_rx) = async_channel::unbounded();
        let (_cmd_tx, cmd_rx) = async_channel::bounded(4);
        let mut preview = Preview::new(PreviewGeometry::new());
        run_session(
            sheet,
            GEOMETRY,
            src,
            &ev_tx,
            &cmd_rx,
            &mut preview,
            SessionTimings {
                poll: Duration::from_millis(8),
                idle_deadline: Duration::from_millis(22),
                wait_hint: Duration::from_millis(10),
            },
        );
        let mut partial_h = None;
        let mut reason_msg = String::new();
        while let Ok(ev) = ev_rx.try_recv() {
            if let ScrollEvent::Failed {
                reason,
                partial: Some((_, h, _)),
            } = ev
            {
                reason_msg = reason;
                partial_h = Some(h);
            }
        }
        assert_eq!(
            partial_h,
            Some(H + 96),
            "all four folds past wall deadline must be preserved before idle expiry"
        );
        assert!(
            !reason_msg.is_empty(),
            "idle timeout must carry localized reason"
        );
    }

    #[test]
    fn pause_suspends_idle_timeout_and_resume_refreshes_budget() {
        let sheet =
            ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).expect("valid seed");
        let src = ScriptedFrames::new([frame_at(24)]);
        let (ev_tx, ev_rx) = async_channel::unbounded();
        let (cmd_tx, cmd_rx) = async_channel::bounded(8);
        cmd_tx.try_send(Cmd::Pause).expect("queue pause");

        let handle = std::thread::spawn(move || {
            let mut preview = Preview::new(PreviewGeometry::new());
            run_session(
                sheet,
                GEOMETRY,
                src,
                &ev_tx,
                &cmd_rx,
                &mut preview,
                SessionTimings {
                    poll: Duration::from_millis(4),
                    idle_deadline: Duration::from_millis(20),
                    wait_hint: Duration::from_millis(10),
                },
            );
            ev_rx
        });

        // Stay paused well past `idle_deadline`, then resume + finish.
        std::thread::sleep(Duration::from_millis(40));
        cmd_tx.try_send(Cmd::Resume).expect("queue resume");
        std::thread::sleep(Duration::from_millis(10));
        cmd_tx.try_send(Cmd::Finish).expect("queue finish");

        let ev_rx = handle.join().expect("session thread");
        let mut finished_h = None;
        while let Ok(ev) = ev_rx.try_recv() {
            if let ScrollEvent::Finished { height, .. } = ev {
                finished_h = Some(height);
            }
        }
        assert_eq!(finished_h, Some(H + 24));
    }

    #[test]
    fn height_cap_surfaces_max_length_phase_on_panel_and_waits_for_finish() {
        let limits = SheetLimits {
            max_height: H + 40,
            ..SheetLimits::default()
        };
        let sheet = ScrollSheet::new(W, H, &frame_at(0), limits).expect("valid seed");
        // First scroll reaches H + 30 (ok); second would reach H + 60
        // (`TooTall`), then stays still until user finishes.
        let src = ScriptedFrames::new([frame_at(30), frame_at(60), frame_at(60)]);
        let (ev_tx, ev_rx) = async_channel::unbounded();
        let (cmd_tx, cmd_rx) = async_channel::bounded(4);
        let geom = PreviewGeometry::new();
        geom.set(320, PreviewGeometry::sample_width_for_scale(2.0));

        let handle = std::thread::spawn(move || {
            let mut preview = Preview::new(geom);
            run_session(
                sheet,
                GEOMETRY,
                src,
                &ev_tx,
                &cmd_rx,
                &mut preview,
                SessionTimings {
                    poll: Duration::from_millis(3),
                    idle_deadline: Duration::from_secs(5),
                    wait_hint: Duration::from_secs(1),
                },
            );
        });

        let mut phases = Vec::new();
        let mut preview_widths = Vec::new();
        let mut finished_h = None;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if let Ok(ev) = ev_rx.try_recv() {
                let hit_cap = matches!(ev, ScrollEvent::Phase(Phase::MaxLength));
                match ev {
                    ScrollEvent::Phase(p) => phases.push(p),
                    ScrollEvent::Preview { width, .. } => preview_widths.push(width),
                    ScrollEvent::Finished { height, .. } => finished_h = Some(height),
                    _ => {}
                }
                if hit_cap {
                    // Let several still frames poll at the cap before finishing.
                    std::thread::sleep(Duration::from_millis(12));
                    break;
                }
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        cmd_tx.try_send(Cmd::Finish).expect("finish after cap");
        handle.join().expect("session thread");

        while let Ok(ev) = ev_rx.try_recv() {
            match ev {
                ScrollEvent::Phase(p) => phases.push(p),
                ScrollEvent::Preview { width, .. } => preview_widths.push(width),
                ScrollEvent::Finished { height, .. } => finished_h = Some(height),
                _ => {}
            }
        }
        assert!(
            phases.contains(&Phase::MaxLength),
            "panel must surface Phase::MaxLength and keep it across still frames, got {phases:?}"
        );
        assert_eq!(
            phases.last().copied(),
            Some(Phase::MaxLength),
            "still frames at the cap must not clear the MaxLength chip: {phases:?}"
        );
        assert!(
            preview_widths.contains(&W),
            "2× sample_w (508) >= W (160) must keep k=1 crisp width, got {preview_widths:?}"
        );
        assert_eq!(finished_h, Some(H + 30));
    }

    #[test]
    fn height_cap_delivers_partial_with_notice_when_chrome_free() {
        let limits = SheetLimits {
            max_height: H + 40,
            ..SheetLimits::default()
        };
        let sheet = ScrollSheet::new(W, H, &frame_at(0), limits).expect("valid seed");
        let src = ScriptedFrames::new([frame_at(30), frame_at(60)]);
        let (ev_tx, ev_rx) = async_channel::unbounded();
        let (_cmd_tx, cmd_rx) = async_channel::bounded(4);
        // Chrome-free: `PreviewGeometry::new()` stays unset (`None`).
        let mut preview = Preview::new(PreviewGeometry::new());
        run_session(
            sheet,
            GEOMETRY,
            src,
            &ev_tx,
            &cmd_rx,
            &mut preview,
            SessionTimings {
                poll: Duration::from_millis(1),
                idle_deadline: Duration::from_secs(5),
                wait_hint: Duration::from_secs(1),
            },
        );

        let mut got_partial = None;
        while let Ok(ev) = ev_rx.try_recv() {
            if let ScrollEvent::Failed {
                reason,
                partial: Some((_, h, _)),
            } = ev
            {
                got_partial = Some((reason, h));
            }
        }
        let (reason, h) = got_partial.expect("chrome-free cap must deliver partial");
        assert_eq!(h, H + 30);
        assert!(!reason.is_empty());
    }

    /// Queue commands before the first poll so finish ordering is deterministic.
    fn run_queued(
        source: &mut impl Sampler,
        commands: impl IntoIterator<Item = Cmd>,
    ) -> Vec<ScrollEvent> {
        let sheet = ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).unwrap();
        let (events, output) = async_channel::unbounded();
        let (input, cmds) = async_channel::unbounded();
        for cmd in commands {
            input.try_send(cmd).unwrap();
        }
        run_session(
            sheet,
            GEOMETRY,
            || source.capture_once(),
            &events,
            &cmds,
            &mut Preview::new(PreviewGeometry::new()),
            SessionTimings {
                poll: Duration::ZERO,
                ..SessionTimings::default()
            },
        );
        drop(events);
        std::iter::from_fn(|| output.try_recv().ok()).collect()
    }

    #[test]
    fn a_frozen_rejection_keeps_its_warning_until_overlap_returns() {
        let mut frames =
            std::iter::repeat_n(vec![255; (W * H * 4) as usize], 50).chain([frame_at(24)]);
        let events = run_queued(
            &mut || {
                let frame = frames
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("end of script"))?;
                RegionFrame::new(GEOMETRY.rect, W, H, frame)
            },
            [],
        );
        let phases: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                ScrollEvent::Phase(phase) => Some(*phase),
                _ => None,
            })
            .collect();
        assert_eq!(
            phases,
            [Phase::Following, Phase::NoOverlap, Phase::Following]
        );
    }

    #[test]
    fn finish_folds_late_repaints_once_and_stops_when_settled() {
        // A stale compositor frame, two queued scroll repaints and a
        // shorter final step. The later unrelated page must stay out.
        let mut src = ScriptedFrames::new([0, 24, 31, 31, 31, 31, 90].map(frame_at));
        let events = run_queued(&mut src, [Cmd::Finish]);
        let Some(ScrollEvent::Finished { height, rgba, .. }) = events.last() else {
            panic!("missing finished sheet");
        };
        assert_eq!(*height, H + 31);
        let mut expected = frame_at(0);
        expected.extend_from_slice(&frame_at(31)[((H - 31) * W * 4) as usize..]);
        assert!(rgba.as_ref() == &expected);
        assert_eq!(src.frames.len(), 1);
    }

    #[test]
    fn final_repaint_updates_the_follow_target_without_resampling_a_bitmap() {
        let sheet = ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).unwrap();
        let frames = ScriptedFrames::new([frame_at(24)]);
        let geom = PreviewGeometry::new();
        geom.set_box(H, W, W);
        let (tx, events) = async_channel::unbounded();
        let (input, commands) = async_channel::bounded(1);
        input.try_send(Cmd::Finish).unwrap();
        run_session(
            sheet,
            GEOMETRY,
            frames,
            &tx,
            &commands,
            &mut Preview::new(geom),
            SessionTimings {
                poll: Duration::ZERO,
                ..SessionTimings::default()
            },
        );
        assert!(matches!(
            events.try_recv(),
            Ok(ScrollEvent::Preview { window_top: 0, .. })
        ));
        assert!(matches!(
            events.try_recv(),
            Ok(ScrollEvent::Viewport {
                sheet_viewport_top: 24,
                sheet_viewport_len: H,
                peeking: false,
                ..
            })
        ));
        assert!(matches!(
            events.try_recv(),
            Ok(ScrollEvent::Finished { .. })
        ));
    }

    #[test]
    fn finish_limits_continuous_motion_and_ignores_rejected_pixels() {
        let mut src = ScriptedFrames::new((1..=10).map(|i| frame_at(8 * i)));
        let events = run_queued(&mut src, [Cmd::Finish]);
        assert!(
            matches!(events.last(), Some(ScrollEvent::Finished { height, .. }) if *height == H + 48)
        );
        assert_eq!(src.frames.len(), 4);

        let mut src = ScriptedFrames::new([frame_at(24), vec![255; (W * H * 4) as usize]]);
        let events = run_queued(&mut src, [Cmd::Finish]);
        assert!(
            matches!(events.last(), Some(ScrollEvent::Finished { height, rgba, .. })
            if *height == H + 24 && rgba.ends_with(&frame_at(24)))
        );
    }

    #[test]
    fn paused_finish_and_cancel_never_sample() {
        let mut src = ScriptedFrames::new([frame_at(24)]);
        let events = run_queued(&mut src, [Cmd::Pause, Cmd::Finish]);
        assert!(matches!(
            events.last(),
            Some(ScrollEvent::Finished { height: H, .. })
        ));
        let events = run_queued(&mut src, [Cmd::Cancel]);
        assert!(matches!(events.last(), Some(ScrollEvent::Cancelled)));
        assert_eq!(src.frames.len(), 1);
    }

    #[test]
    fn finish_preserves_the_sheet_on_a_lost_or_moved_source() {
        let moved = ScrollRect {
            y: 24,
            ..GEOMETRY.rect
        };
        for sample in [
            None,
            Some(RegionFrame::new(moved, W, H, frame_at(24)).unwrap()),
        ] {
            let events = run_queued(&mut OneFrame(sample), [Cmd::Finish]);
            assert!(
                matches!(events.last(), Some(ScrollEvent::Finished { height: H, rgba, .. })
                if rgba.as_ref() == &frame_at(0))
            );
        }
    }

    #[test]
    fn closed_command_channel_delivers_sheet_instead_of_hanging() {
        let sheet =
            ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).expect("valid seed");
        let (ev_tx, ev_rx) = async_channel::unbounded();
        let (cmd_tx, cmd_rx) = async_channel::bounded(1);
        drop(cmd_tx);
        let mut preview = Preview::new(PreviewGeometry::new());
        run_session(
            sheet,
            GEOMETRY,
            || panic!("closed command channel should not sample again"),
            &ev_tx,
            &cmd_rx,
            &mut preview,
            SessionTimings::default(),
        );
        let mut finished = false;
        while let Ok(ev) = ev_rx.try_recv() {
            if matches!(ev, ScrollEvent::Finished { height: H, .. }) {
                finished = true;
            }
        }
        assert!(finished);
    }

    #[test]
    fn overview_is_lazy_and_reused_until_the_live_sheet_moves() {
        let mut sheet = ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).unwrap();
        let geom = PreviewGeometry::new();
        geom.set_box(160, 160, 160);
        let mut preview = Preview::new(geom);
        let (tx, rx) = async_channel::unbounded();
        preview.push(&sheet, &tx, false);
        assert!(matches!(rx.try_recv(), Ok(ScrollEvent::Preview { .. })));
        preview.prepare_overview(&sheet, &tx);
        assert!(rx.is_empty());

        for (position, length) in [(40, 200), (80, 240), (40, 240)] {
            assert!(matches!(
                sheet.push(&frame_at(position)),
                Fold::GrewBottom { .. } | Fold::Shifted { .. }
            ));
            preview.resume_follow();
            preview.push(&sheet, &tx, false);
            assert!(matches!(rx.try_recv(), Ok(ScrollEvent::Preview { .. })));
            preview.prepare_overview(&sheet, &tx);
            assert!(matches!(rx.try_recv(), Ok(ScrollEvent::Overview {
                width: W, height, rgba, viewport, sheet_len, window_rows: H,
            }) if height == length && sheet_len == length && viewport == (position, H)
                && rgba.as_slice() == sheet.canvas()));
            let mut request = PreviewRequest::default();
            request.seek(0., 1);
            preview.peek(request, &sheet, &tx);
            assert!(matches!(rx.try_recv(), Ok(ScrollEvent::Preview { .. })));
            preview.prepare_overview(&sheet, &tx);
            assert!(rx.is_empty());
        }
    }

    #[test]
    fn preview_release_preserves_later_input_even_if_the_queue_was_full() {
        let mut sheet = ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).unwrap();
        sheet.push(&frame_at(40));
        let geom = PreviewGeometry::new();
        geom.set_box(80, 80, 160);
        let mut preview = Preview::new(geom);
        let (tx, rx) = async_channel::bounded(1);
        let controls = super::super::ScrollControls { tx };
        let (events, frames) = async_channel::unbounded();
        assert!(controls.set_paused(true));
        let mut request = PreviewRequest::default();
        request.seek(0.75, 1);
        controls.flush_preview(&mut request);
        assert!(matches!(rx.try_recv(), Ok(Cmd::Pause)));
        request.wheel(5);
        controls.flush_preview(&mut request);
        let Cmd::Peek(input) = rx.try_recv().unwrap() else {
            panic!("missing seek")
        };
        preview.peek(input, &sheet, &events);
        assert!(matches!(
            frames.try_recv(),
            Ok(ScrollEvent::Preview {
                seek_id: 1,
                window_top: 20,
                peeking: true,
                ..
            })
        ));

        request.seek(0., 2);
        request.wheel(-5);
        request.follow();
        controls.flush_preview(&mut request);
        controls.flush_preview(&mut request);
        let Cmd::Peek(input) = rx.try_recv().unwrap() else {
            panic!("missing follow")
        };
        preview.peek(input, &sheet, &events);
        assert!(matches!(
            frames.try_recv(),
            Ok(ScrollEvent::Preview {
                seek_id: 2,
                window_top: 40,
                peeking: false,
                ..
            })
        ));
        controls.flush_preview(&mut request);
        assert!(rx.is_empty());
    }

    #[test]
    fn viewport_outline_remains_clipped_when_a_drag_settles() {
        let mut sheet = ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).unwrap();
        for position in [40, 80, 120, 160, 200] {
            sheet.push(&frame_at(position));
        }
        assert_eq!(
            Preview::mapping(sheet.viewport_span(), 0, 160, 80),
            (None, 0)
        );
        assert_eq!(
            Preview::mapping(sheet.viewport_span(), 60, 160, 80),
            (Some(70), 10)
        );
        assert_eq!(
            Preview::mapping(sheet.viewport_span(), 200, 160, 80),
            (Some(0), 80)
        );
        sheet.push(&frame_at(160));
        assert_eq!(
            Preview::mapping(sheet.viewport_span(), 200, 160, 80),
            (Some(0), 60)
        );
    }

    #[test]
    fn forced_scrubs_are_bounded_and_retry_the_latest_position() {
        let mut sheet = ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).unwrap();
        sheet.push(&frame_at(40));
        let geom = PreviewGeometry::new();
        geom.set_box(160, 160, 160);
        let mut preview = Preview::new(geom);
        let (tx, rx) = async_channel::unbounded();
        let mut request = PreviewRequest::default();
        for id in 1..=20 {
            request.seek(0., id);
            preview.peek(request, &sheet, &tx);
        }
        request.seek(1., 21);
        preview.peek(request, &sheet, &tx);
        assert_eq!(tx.len(), MAX_QUEUED_EVENTS);
        while rx.try_recv().is_ok() {}
        preview.ensure_first(&sheet, &tx);
        assert!(matches!(
            rx.try_recv(),
            Ok(ScrollEvent::Preview {
                window_top: 40,
                seek_id: 21,
                ..
            })
        ));
    }

    #[test]
    fn wheel_peek_scrubs_history_and_live_scroll_auto_resumes_following() {
        let mut sheet =
            ScrollSheet::new(W, H, &frame_at(0), SheetLimits::default()).expect("valid seed");
        for step in [40, 80, 120, 160, 200] {
            assert!(matches!(
                sheet.push(&frame_at(step)),
                Fold::GrewBottom { .. }
            ));
        }
        let geom = PreviewGeometry::new();
        geom.set_box(160, 160, 160);
        let mut preview = Preview::new(geom);
        let (ev_tx, ev_rx) = async_channel::unbounded();

        let mut request = PreviewRequest::default();
        request.seek(0., 1);
        preview.peek(request, &sheet, &ev_tx);
        let mut last_preview = None;
        while let Ok(ev) = ev_rx.try_recv() {
            if let ScrollEvent::Preview {
                window_top,
                peeking,
                sheet_len,
                ..
            } = ev
            {
                last_preview = Some((window_top, peeking, sheet_len));
            }
        }
        assert_eq!(last_preview, Some((0, true, H + 200)));

        // Now run a live scroll step (frame_at(240)): `run_session` must
        // clear `peek_end` automatically and emit `peeking == false`
        // anchored back at the live bottom tail.
        let src = ScriptedFrames::new([frame_at(240)]);
        let (cmd_tx, cmd_rx) = async_channel::bounded(4);
        let handle = std::thread::spawn(move || {
            run_session(
                sheet,
                GEOMETRY,
                src,
                &ev_tx,
                &cmd_rx,
                &mut preview,
                SessionTimings {
                    poll: Duration::from_millis(3),
                    idle_deadline: Duration::from_secs(5),
                    wait_hint: Duration::from_secs(1),
                },
            );
        });
        let mut resumed_tail = None;
        let deadline = Instant::now() + Duration::from_secs(2);
        while resumed_tail.is_none() && Instant::now() < deadline {
            if let Ok(ev) = ev_rx.try_recv() {
                if let ScrollEvent::Preview {
                    window_top,
                    window_rows,
                    sheet_len,
                    peeking,
                    ..
                } = ev
                    && sheet_len == H + 240
                {
                    resumed_tail = Some((window_top + window_rows, sheet_len, peeking));
                }
            } else {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        cmd_tx.try_send(Cmd::Finish).expect("finish");
        handle.join().expect("session thread");
        assert_eq!(
            resumed_tail,
            Some((H + 240, H + 240, false)),
            "live page scroll must clear peeking and re-anchor at sheet tail"
        );
    }
}

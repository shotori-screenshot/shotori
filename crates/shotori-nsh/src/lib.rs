//! One shared editing session. Native windows own input capture and NSH paints
//! each view. Return the requested exit only after all native windows close.
use annotation::ShapeKind;
use anyhow::{Context, Result, ensure};
use geometry::{Bounds, Pixels, point, px};
use i18n::_rust_i18n_try_translate;
use model::{
    session::{RasterSelection, ScreenshotSession},
    settings,
};
use platform::capture::{Capture, DisplayTarget};
use platform::windowsnap::CompositorSnapshot;
use std::{cell::RefCell, rc::Rc, sync::Arc};

mod bar;
mod canvas;
mod capsule;
#[cfg(target_os = "linux")]
pub mod collage;
mod editing;
mod pins;
mod record;
#[cfg(target_os = "linux")]
mod regions;
mod scroll;
pub use pins::pin;
#[cfg(target_os = "linux")]
pub use pins::pin_with_ready;
pub mod panels;
pub use record::{RecordLaunchSpec, record};
pub use scroll::scroll;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

pub enum Exit {
    Pin(desktop::pin::PinSpec),
    Image {
        action: String,
        output: String,
        crop: RasterSelection,
        annotated: bool,
    },
    #[cfg(target_os = "linux")]
    Collage {
        output: String,
        crop: RasterSelection,
        finish: Option<collage::Finish>,
    },
    Scroll(scroll_capture::ScrollSpec),
    Record(RecordLaunchSpec),
}

/// Take one new selection for a collection. For a replacement, `count`
/// excludes the item that will be replaced. Closing the editor without a
/// crop leaves the caller's committed collection intact.
#[cfg(target_os = "linux")]
pub fn edit_collage(
    frames: Vec<Arc<Capture>>,
    mut editor: ScreenshotSession,
    snapshot: CompositorSnapshot,
    count: usize,
) -> Result<Option<Exit>> {
    editor.start_collage_round(count);
    edit(frames, editor, snapshot)
}

pub fn edit(
    frames: Vec<Arc<Capture>>,
    editor: ScreenshotSession,
    snapshot: CompositorSnapshot,
) -> Result<Option<Exit>> {
    #[cfg(target_os = "macos")]
    crate::macos::refresh_appearance();
    platform::boot_mark("nsh run entered");
    let (mut session, screens) = Session::prepare(frames, editor)?;
    session.seed_focus(&snapshot);
    let anchors = snapshot.rects;
    let scene = &*ui::e2e::SCENE;
    if let Some(out) = session
        .outputs
        .iter()
        .find(|out| scene.target.as_ref().is_none_or(|name| name == &out.name))
    {
        if let Some(bounds) = scene.selection.bounds() {
            session.editor.begin(&out.name, bounds.origin);
            session.editor.end(&out.name, bounds.bottom_right());
        }
        ui::e2e::debug_editing_scene(&mut session.editor, &out.name);
    }
    let pixels = settings::current().smart_region();
    let semantic = settings::current().semantic_regions() && !anchors.is_empty();
    #[cfg(target_os = "linux")]
    let discovery = semantic
        .then(|| regions::discover(anchors, session.first_pointer.clone()))
        .flatten();
    if pixels || semantic {
        let frames: Vec<_> = screens.iter().map(|s| s.frame.clone()).collect();
        let (tx, rx) = std::sync::mpsc::channel();
        session.detectors = Some(rx);
        let dispatch = session.dispatch.clone();
        #[cfg(windows)]
        let wake = windows::detector_waker();
        if let Err(err) = std::thread::Builder::new()
            .name("shotori-regions".into())
            .spawn(move || {
                let publish = |f: &Capture, detector| {
                    let delivered = tx.send((f.output_name.clone(), detector)).is_ok()
                        && dispatch.try_send(bar::Action::RegionsReady).is_ok();
                    #[cfg(windows)]
                    if delivered {
                        wake();
                    }
                    delivered
                };
                #[cfg(target_os = "linux")]
                let mut pending = Vec::new();
                for f in frames {
                    if f.width < 3 || f.height < 3 {
                        continue;
                    }
                    if pixels {
                        let detector = model::regiondetect::RegionDetector::analyze(
                            &f.rgba, f.width, f.height,
                        );
                        #[cfg(target_os = "linux")]
                        if discovery.is_some() {
                            pending.push((f.clone(), detector.clone()));
                        }
                        if !publish(&f, detector) {
                            return;
                        }
                    } else {
                        #[cfg(target_os = "linux")]
                        pending.push((
                            f.clone(),
                            model::regiondetect::RegionDetector::empty(
                                f.width as i32,
                                f.height as i32,
                            ),
                        ));
                    }
                }
                #[cfg(target_os = "linux")]
                if let Some(rx) = discovery
                    && let Ok(items) = rx.recv()
                {
                    for (f, mut detector) in pending {
                        if regions::merge(&f, &mut detector, &items) && !publish(&f, detector) {
                            return;
                        }
                    }
                }
            })
        {
            eprintln!("[shotori] smart regions unavailable: {err}");
        }
    }
    session.paint()?;
    let result = session.exit.clone();
    #[cfg(target_os = "linux")]
    linux::run(session, screens)?;
    #[cfg(windows)]
    windows::run(session, screens)?;
    #[cfg(target_os = "macos")]
    macos::run(session, screens)?;
    Ok(result.take())
}

/// Open a standalone cached image in the annotation editor without capturing
/// the live desktop or running region detection.
pub fn edit_image(frame: Arc<Capture>, editor: ScreenshotSession) -> Result<Option<Exit>> {
    #[cfg(target_os = "macos")]
    crate::macos::refresh_appearance();
    let (mut session, screens) = Session::prepare(vec![frame], editor)?;
    session.controls.image_only = true;
    session.paint()?;
    let result = session.exit.clone();
    #[cfg(target_os = "linux")]
    linux::run(session, screens)?;
    #[cfg(windows)]
    windows::run(session, screens)?;
    #[cfg(target_os = "macos")]
    macos::run(session, screens)?;
    Ok(result.take())
}

struct Screen {
    frame: Arc<Capture>,
    root: nsh_core::element::Root,
}
struct Output {
    scale: f32,
    name: String,
    geometry: platform::capture::DisplayGeometry,
    tx: async_channel::Sender<canvas::Scene>,
    bar: Option<bar::Bar>,
}
struct Session {
    #[cfg(target_os = "linux")]
    effects: Option<linux::Effects>,
    preview: canvas::preview::Cache,
    controls: bar::State,
    inbox: async_channel::Receiver<bar::Action>,
    dispatch: async_channel::Sender<bar::Action>,
    #[cfg(target_os = "linux")]
    first_pointer: Arc<std::sync::OnceLock<geometry::Point<Pixels>>>,
    detectors: Option<std::sync::mpsc::Receiver<(String, model::regiondetect::RegionDetector)>>,
    editor: ScreenshotSession,
    outputs: Vec<Output>,
    // The keyboard grab can land on the last mapped overlay. While idle,
    // the selection has no toolbar host to identify the intended screen.
    screen_focus: Option<usize>,
    pressed: Option<usize>,
    last_drag: Option<(geometry::Point<Pixels>, bool, bool)>,
    wheel: f32,
    loupe_zoom: u8,
    last_press: Option<(std::time::Instant, geometry::Point<Pixels>)>,
    exit: Rc<RefCell<Option<Exit>>>,
    text: Option<editing::Editing>,
    edit_id: u64,
    shift: bool,
    ctrl: bool,
    alt: bool,
}

#[derive(Clone, Copy, Debug)]
enum Input {
    Wheel(f32),
    Right,
    Press,
    Motion,
    Release,
}
impl Session {
    fn prepare(
        frames: Vec<Arc<Capture>>,
        editor: ScreenshotSession,
    ) -> Result<(Self, Vec<Screen>)> {
        ensure!(!frames.is_empty(), "no screens captured");
        let mut screens = vec![];
        let mut outputs = Vec::<Output>::new();
        for frame in frames {
            ensure!(
                frame.native_name().is_some_and(|n| !n.is_empty())
                    && !outputs.iter().any(|o| o.name == frame.output_name),
                "missing or ambiguous output identity"
            );
            ensure!(
                !frame.rgba.is_empty()
                    && pixels::frame_matches(&frame.rgba, (frame.width, frame.height)),
                "invalid frame for {}",
                frame.output_name
            );
            let (tx, rx) = async_channel::bounded(1);
            outputs.push(Output {
                scale: frame.width as f32 / frame.logical_size_f32().0,
                name: frame.output_name.clone(),
                geometry: platform::capture::DisplayGeometry::from(frame.as_ref()),
                tx,
                bar: None,
            });
            let root = canvas::root(frame.clone(), rx);
            screens.push(Screen { frame, root });
        }
        Ok((Self::with_outputs(editor, outputs), screens))
    }
    fn with_outputs(editor: ScreenshotSession, outputs: Vec<Output>) -> Self {
        let (dispatch, inbox) = async_channel::unbounded();
        Self {
            editor,
            dispatch,
            inbox,
            controls: Default::default(),
            #[cfg(target_os = "linux")]
            effects: None,
            preview: Default::default(),
            #[cfg(target_os = "linux")]
            first_pointer: Default::default(),
            detectors: None,
            outputs,
            screen_focus: None,
            pressed: None,
            last_drag: None,
            wheel: 0.,
            loupe_zoom: settings::current()
                .capture()
                .loupe_zoom
                .clamp(settings::LOUPE_ZOOM_MIN, settings::LOUPE_ZOOM_MAX),
            last_press: None,
            exit: Rc::default(),
            text: None,
            edit_id: 0,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    fn step_loupe_zoom(zoom: &mut u8, delta: i32) -> bool {
        let next = (i32::from(*zoom) + delta).clamp(
            i32::from(settings::LOUPE_ZOOM_MIN),
            i32::from(settings::LOUPE_ZOOM_MAX),
        ) as u8;
        let changed = next != *zoom;
        *zoom = next;
        changed
    }

    fn paint(&mut self) -> Result<()> {
        self.publish(true)
    }
    fn publish(&mut self, refresh: bool) -> Result<()> {
        self.publish_frame(refresh, false)
    }

    fn publish_frame(&mut self, refresh: bool, continuing_drag: bool) -> Result<()> {
        let editor = &self.editor;
        let continuing_move = continuing_drag && editor.is_body_moving();
        // The host only paints its intersection, but the chip describes the
        // whole export, including higher-density neighbors.
        let export_scale = self
            .outputs
            .iter()
            .filter(|o| editor.local_bounds(&o.name).is_some())
            .map(|o| o.scale)
            .fold(0., f32::max);
        let lens = match self.outputs.as_slice() {
            [out] => canvas::lens::Draft::collect(editor, &out.name),
            _ => None,
        };
        #[cfg(target_os = "linux")]
        let native = self.effects.as_mut().is_some_and(|e| {
            e.finish(editor, &mut self.preview, export_scale);
            e.update(editor, lens.is_some(), continuing_move)
        });
        #[cfg(not(target_os = "linux"))]
        let native = false;
        let retained = if continuing_move {
            self.preview.translate_move(editor, export_scale, native)
        } else {
            continuing_drag && self.preview.update_number_pointer(editor, export_scale)
        };
        if lens.is_none() && !retained {
            self.preview
                .update_stack(editor, &self.outputs[0].name, export_scale, native);
        }
        for index in 0..self.outputs.len() {
            let field = self.field(&self.outputs[index].name);
            let out = &mut self.outputs[index];
            let name = &out.name;
            let selection = editor.local_bounds(name);
            let bounds = selection.or_else(|| editor.hover_bounds(name));
            let rect = bounds
                .map(|r| {
                    [
                        r.left().into(),
                        r.top().into(),
                        r.right().into(),
                        r.bottom().into(),
                    ]
                })
                .unwrap_or_default();
            if refresh {
                out.bar = editor
                    .toolbar_bounds(name)
                    .filter(|_| self.pressed.is_none())
                    .and_then(|b| {
                        let size = editor.overlay_size(name)?;
                        Some(bar::Bar::new(
                            b,
                            [size.width.into(), size.height.into()],
                            out.scale,
                            editor.annotations(),
                            editor.collage_count(),
                            &self.controls,
                            self.dispatch.clone(),
                        ))
                    });
            }
            let origin = editor.screen_origin(name);
            let label = editor
                .selection()
                .bounds()
                .filter(|_| editor.active_on(name))
                .and_then(|b| {
                    let size = ui::hud::format_size_label(
                        settings::current().capture().size_label,
                        b.size,
                        b.origin,
                        export_scale,
                    )?;
                    Some(if let Some(count) = editor.collage_count() {
                        format!(
                            "{} · {size}",
                            i18n::t!("toolbar.collage_count", count = count)
                        )
                    } else {
                        size
                    })
                });
            let scene = canvas::Scene {
                #[cfg(any(not(target_os = "linux"), test))]
                pin: None,
                #[cfg(any(not(target_os = "linux"), test))]
                ghost: false,
                field,
                chrome: canvas::hud::Chrome::collect(editor, name),
                label,
                crosshair: editor
                    .local_crosshair(name)
                    .map(|p| [p.x.into(), p.y.into()]),
                loupe: editor.local_loupe(name),
                loupe_zoom: self.loupe_zoom,
                eraser: editor.eraser_chrome(name),
                rect,
                snap: if selection.is_some() && editor.is_dragging_smart_range() {
                    canvas::Snap::Range
                } else if selection.is_none() && bounds.is_some() {
                    canvas::Snap::Hover
                } else {
                    canvas::Snap::Direct
                },
                bar: out.bar.clone(),
                lens,
                preview: if lens.is_some() {
                    Default::default()
                } else {
                    self.preview.project(editor.local_bounds(name), origin)
                },
            };
            out.tx
                .force_send(scene)
                .map_err(|_| anyhow::anyhow!("lost overlay on {name}"))?;
        }
        Ok(())
    }

    fn seed_focus(&mut self, snapshot: &CompositorSnapshot) {
        let index = |name: &str| self.outputs.iter().position(|o| o.name == name);
        self.screen_focus = snapshot
            .focused_output
            .as_deref()
            .and_then(index)
            .or_else(|| {
                let window = snapshot.focused_window()?;
                self.editor
                    .dominant_output_for(window.bounds())
                    .and_then(index)
            });
    }

    fn hover(&mut self, index: usize, x: f32, y: f32, initial: bool) -> Result<()> {
        let name = &self
            .outputs
            .get(index)
            .context("unknown hover window")?
            .name;
        let p = point(px(x), px(y));
        let global = self.editor.to_global(name, p);
        // A stationary pointer can be on a different monitor from the
        // focused app. Mapping and layout replays still seed its hover.
        if self.screen_focus.is_none() || (!initial && self.editor.pointer_global() != Some(global))
        {
            self.screen_focus = Some(index);
        }
        let before = canvas::hud::cursor(&self.editor);
        #[cfg(target_os = "linux")]
        self.first_pointer.get_or_init(|| global);
        let moved = self.editor.pointer_move_with(name, p, self.shift, self.alt);
        if self.editor.hover_at(name, p)
            || moved
            || self.editor.pointer_hud_follows_pointer()
            || self.editor.eraser_ring_follows_pointer()
            || before != canvas::hud::cursor(&self.editor)
        {
            self.paint()?;
        }
        Ok(())
    }

    fn input(&mut self, index: usize, event: Input, x: f32, y: f32) -> Result<bool> {
        if matches!(event, Input::Right | Input::Press) {
            if self.dismiss_controls() {
                self.paint()?;
                return Ok(false);
            }
            let editing_text = self.text.as_ref().is_some_and(|edit| edit.badge.is_none());
            self.finish_input(true);
            if editing_text && matches!(event, Input::Press) {
                // A click away commits once. Starting another input here would
                // cover the just-committed mark and intercept its next drag.
                self.last_press = None;
                self.paint()?;
                return Ok(false);
            }
        }
        let output = self.outputs.get(index).context("unknown press window")?;
        if matches!(event, Input::Press | Input::Wheel(_)) && self.pressed.is_none() {
            self.screen_focus = Some(index);
        }
        let name = &output.name;
        let p = point(px(x), px(y));
        if self.editor.toolbar_drag_active() {
            match event {
                Input::Release => self.editor.toolbar_drag_end(),
                Input::Right => self.editor.cancel_drag(),
                _ => {
                    // GTK replays motion when the grip moves under the pointer.
                    // Rebuilding an unchanged toolbar would schedule more layout.
                    if !self.editor.toolbar_drag_move(name, p) {
                        return Ok(false);
                    }
                }
            }
            self.paint()?;
            return Ok(false);
        }
        match event {
            Input::Wheel(delta) => {
                if self.text.is_some() || !delta.is_finite() {
                    return Ok(false);
                }
                self.wheel = (self.wheel + delta).clamp(-32., 32.);
                let mut changed = false;
                while self.wheel.abs() >= 1. {
                    let step = self.wheel.signum();
                    self.wheel -= step;
                    if !self.controls.pin && self.ctrl && self.editor.local_loupe(name).is_some() {
                        changed |= Self::step_loupe_zoom(&mut self.loupe_zoom, step as i32);
                    } else if self.editor.annotations().edit_kind().is_some() {
                        let position = self.editor.to_global(name, p);
                        use annotation::SpotlightAdjustment::*;
                        let adjustment = if self.ctrl {
                            Outline
                        } else if self.shift {
                            Region
                        } else {
                            Opacity
                        };
                        self.editor.edit_annotations(|a| {
                            if a.edit_kind() == Some(ShapeKind::Spotlight) {
                                changed |= a.step_spotlight(adjustment, step > 0.);
                            } else {
                                changed |= a.step_size_at(position, step > 0.);
                            }
                        });
                    } else if !self.controls.pin && self.editor.selection().is_selected() {
                        changed |= self.editor.zoom_selection(step as i32);
                    } else if !self.controls.pin {
                        changed |= self.editor.smart_step(step as i32);
                    }
                }
                if !changed {
                    return Ok(false);
                }
            }
            Input::Right => {
                if settings::current().capture().right_click_cancel {
                    return self.key("escape", false, false, false);
                }

                self.editor.finish_or_exit_annotation();
            }
            Input::Press => {
                if output.bar.as_ref().is_some_and(|b| b.grip(x, y)) {
                    self.editor.toolbar_drag_begin(name, p);
                    return Ok(false);
                }
                let global = self.editor.to_global(name, p);
                let now = std::time::Instant::now();
                let double = self
                    .last_press
                    .replace((now, global))
                    .is_some_and(|(then, last)| {
                        now.duration_since(then) < std::time::Duration::from_millis(400)
                            && f32::from(global.x - last.x).hypot(f32::from(global.y - last.y))
                                <= 4.
                    });
                if double {
                    self.last_press = None;
                    let a = self.editor.annotations();
                    if matches!(a.tool(), None | Some(ShapeKind::Select | ShapeKind::Text))
                        && let Some(ix) = a.hit_test(global)
                        && let Some(shape) = a.shape(ix).filter(|s| s.kind == ShapeKind::Text)
                        && let Some(bounds) = self.editor.text_bounds(
                            name,
                            shape.bounds.origin - self.editor.screen_origin(name),
                            shape.size(),
                        )
                    {
                        let value = shape.text.clone().unwrap_or_default();
                        if self.editor.begin_text_edit(ix) {
                            self.edit_id += 1;
                            self.text = Some(editing::Editing {
                                output: index,
                                bounds,
                                value,
                                badge: None,
                                id: self.edit_id,
                            });
                            self.paint()?;
                            return Ok(false);
                        }
                    }
                    if let Some((ix, _)) = self.editor.number_at_double_click(name, p)
                        && let Some(before) = self.editor.annotations().shape(ix).cloned()
                    {
                        self.edit_id += 1;
                        self.text = Some(editing::Editing {
                            output: index,
                            bounds: before.bounds,
                            value: before.number.unwrap_or(1).to_string(),
                            badge: Some((ix, before)),
                            id: self.edit_id,
                        });
                        self.editor.set_blocked(true);
                        self.paint()?;
                        return Ok(false);
                    }
                    if self.editor.straighten_at_double_click(name, p) {
                        self.paint()?;
                        return Ok(false);
                    }
                    if !self.controls.pin
                        && settings::current().capture().double_click_copy
                        && matches!(
                            self.editor.annotations().tool(),
                            None | Some(ShapeKind::Select)
                        )
                        && self.editor.selection().is_selected()
                        && self
                            .editor
                            .selection()
                            .bounds()
                            .is_some_and(|b| b.contains(&global))
                        && self
                            .editor
                            .annotations()
                            .interaction_hit_test(global)
                            .is_none()
                    {
                        return self.act("copy");
                    }
                }
                if self.editor.annotations().tool() == Some(ShapeKind::Text)
                    && self
                        .editor
                        .annotations()
                        .interaction_hit_test(global)
                        .is_none()
                    && self
                        .editor
                        .annotations()
                        .selected()
                        .is_none_or(|shape| shape.handle_at(global).is_none())
                    && let Some(bounds) =
                        self.editor
                            .text_bounds(name, p, self.editor.annotations().text_size())
                {
                    self.editor.edit_annotations(|a| a.deselect());
                    // Hover motion would otherwise resize the text draft like
                    // a rectangle between the insertion point and the pointer.
                    self.editor.set_blocked(true);
                    self.edit_id += 1;
                    self.text = Some(editing::Editing {
                        output: index,
                        bounds,
                        value: String::new(),
                        badge: None,
                        id: self.edit_id,
                    });
                } else {
                    self.last_drag = None;
                    self.pressed = Some(index);
                    self.editor.pointer_down(name, p, self.alt, self.shift);
                }
            }
            Input::Motion if self.pressed.is_none() => {
                self.hover(index, x, y, false)?;
                return Ok(false);
            }
            _ if self.pressed != Some(index) => return Ok(false),
            Input::Motion => {
                // GTK may synthesize another motion when the canvas under the
                // pointer changes size. Feeding it into the smoothing filter
                // twice moves the ink even though the pointer stood still.
                let sample = (p, self.shift, self.alt);
                if self.last_drag.replace(sample) == Some(sample) {
                    return Ok(false);
                }
                // Only adjacent motion samples can reuse a split. Keys, actions,
                // release and a fresh press all publish a full scene.
                let continuing = self.editor.is_body_moving()
                    || matches!(
                        self.editor.handle_drag_anchor(),
                        Some((ShapeKind::Number, _))
                    )
                    || self
                        .editor
                        .annotations()
                        .draft_shape()
                        .is_some_and(|s| s.kind == ShapeKind::Number);
                self.editor.pointer_move_with(name, p, self.shift, self.alt);
                self.publish_frame(true, continuing)?;
                return Ok(false);
            }
            Input::Release => {
                self.pressed = None;
                #[cfg(target_os = "linux")]
                let (count, moving) = (
                    self.editor.annotations().committed().len(),
                    self.editor.is_body_moving(),
                );
                self.editor.pointer_up_with(name, p, self.shift, self.alt);
                #[cfg(target_os = "linux")]
                if (moving || self.editor.annotations().committed().len() == count + 1)
                    && self
                        .effects
                        .as_mut()
                        .is_some_and(|e| e.refine(&self.editor, self.dispatch.clone()))
                {
                    return Ok(false);
                }
            }
        }
        self.paint()?;
        Ok(false)
    }

    fn key_on(
        &mut self,
        index: usize,
        key: &str,
        ctrl: bool,
        shift: bool,
        alt: bool,
    ) -> Result<bool> {
        // Use the key recipient only if neither the compositor nor the
        // pointer identified a screen.
        self.screen_focus.get_or_insert(index);
        self.key(key, ctrl, shift, alt)
    }

    fn key(&mut self, key: &str, ctrl: bool, shift: bool, alt: bool) -> Result<bool> {
        if key == "escape" && self.dismiss_controls() {
            self.paint()?;
            return Ok(false);
        }
        self.ctrl = ctrl;
        self.shift = shift;
        self.alt = alt;
        if self.text.is_some() {
            self.finish_input(key == "enter");
            self.editor.finish_or_exit_annotation();
            self.paint()?;
            return Ok(false);
        }
        if key == "escape" {
            self.pressed = None;
            if !self.editor.escape_interaction() {
                return Ok(true);
            }
        } else if key == "enter" {
            if self.editor.annotations().is_drawing_polyline() {
                self.editor.finish_or_exit_annotation();
            } else {
                return self.shortcut("copy");
            }
        } else {
            let chord = format!(
                "{}{}{}{}",
                if ctrl { "ctrl-" } else { "" },
                if alt { "alt-" } else { "" },
                if shift { "shift-" } else { "" },
                key
            );
            let settings = settings::current();
            if let Some((id, _)) = settings
                .keys()
                .iter()
                .find(|(_, v)| actions::normalized_chord(v).as_deref() == Some(&chord))
            {
                return self.shortcut(id.strip_prefix("tool_").unwrap_or(id));
            }
            for action in settings.custom_actions() {
                if action
                    .shortcut
                    .as_deref()
                    .and_then(actions::normalized_chord)
                    .as_deref()
                    == Some(&chord)
                {
                    return self.shortcut(&format!("custom:{}", action.id));
                }
            }
            let step = if shift { 10. } else { 1. };
            match key {
                "left" | "right" | "up" | "down" if !ctrl => {
                    let (x, y) = match key {
                        "left" => (-step, 0.),
                        "right" => (step, 0.),
                        "up" => (0., -step),
                        _ => (0., step),
                    };
                    self.editor.nudge(point(px(x), px(y)));
                }
                "[" | "]" if ctrl => {
                    use annotation::LayerOrder::*;
                    self.editor
                        .reorder_selected_annotations(match (key, shift) {
                            ("[", true) => SendToBack,
                            ("]", true) => BringToFront,
                            ("[", false) => SendBackward,
                            _ => BringForward,
                        });
                }
                "z" if ctrl && shift => return self.act("redo"),
                "backspace" if ctrl && shift => return self.act("clear"),
                "d" if ctrl => {
                    self.editor.duplicate_selected_annotations();
                }
                "backspace" => {
                    self.editor.pop_polyline_vertex();
                }
                "]" | "+" | "=" | "plus" | "equal" => return self.act("larger"),
                "[" | "-" | "minus" => return self.act("smaller"),
                _ => return Ok(false),
            }
        }
        self.paint()?;
        Ok(false)
    }

    fn command_allowed(&self, id: &str) -> bool {
        if id == "collage" {
            return cfg!(target_os = "linux")
                && !self.controls.pin
                && !self.controls.image_only
                && !self.editor.is_image_editor();
        }
        self.editor.collage_count().is_none()
            || (!id.starts_with("custom:")
                && settings::ToolbarButton::from_id(id)
                    .is_none_or(settings::ToolbarButton::allowed_in_collage))
    }

    fn shortcut(&mut self, id: &str) -> Result<bool> {
        // Reject unavailable commands before confirming a drag or hover.
        if !self.command_allowed(id) {
            return Ok(false);
        }
        let capture = matches!(
            id,
            "copy" | "save" | "pin" | "ocr" | "qr" | "scroll" | "record" | "collage"
        );
        let export = capture || id.starts_with("custom:");
        let drag = (export || bar::kind(id).is_some()) && self.editor.confirm_selection_drag();
        if drag {
            // The physical release may arrive after a tool has been activated.
            self.pressed = None;
            self.last_drag = None;
            self.last_press = None;
        }
        let confirmed = drag || (capture && self.editor.select_hovered());
        let close = self.act(id)?;
        // Exports can leave the editor open without repainting the selection.
        if confirmed && export && !close {
            self.paint()?;
        }
        Ok(close)
    }

    fn scripted_action(&mut self) -> Result<bool> {
        match ui::e2e::SCENE.action.as_deref() {
            Some("quit") => Ok(true),
            Some(id @ ("save" | "copy" | "ocr" | "qr" | "pin" | "scroll" | "record" | "clear")) => {
                self.act(id)
            }
            _ => Ok(false),
        }
    }

    fn act(&mut self, id: &str) -> Result<bool> {
        if !self.command_allowed(id) {
            return Ok(false);
        }
        let editor = &mut self.editor;
        let idle_screen = self
            .screen_focus
            .filter(|_| {
                id == "select_screen"
                    && matches!(editor.selection(), model::selection::Selection::Idle)
            })
            .and_then(|i| self.outputs.get(i));
        let output = idle_screen
            .or_else(|| self.outputs.iter().find(|o| editor.active_on(&o.name)))
            .unwrap_or(&self.outputs[0])
            .name
            .clone();
        match id {
            "cancel" => return Ok(true),
            "settings" => {
                launcher::launch_detached("settings");
                return Ok(true);
            }
            "select_screen" => {
                editor.cycle_select_all(&output);
            }
            "undo" => editor.undo(),
            "redo" => editor.redo(),
            "clear" => editor.clear_annotations(),
            "delete" => editor.delete_selected_annotations(),
            "larger" | "smaller" => editor.edit_annotation_settings(|a| {
                a.step_size(id == "larger");
            }),
            x if x.starts_with("color:") => {
                let ix = x[6..].parse::<usize>()?;
                if ix < editor.annotations().palette().len() {
                    editor.edit_annotation_settings(|a| a.set_color(ix));
                }
            }
            x if x.starts_with("expand_") || x.starts_with("shrink_") => {
                let n = if x.starts_with("expand_") { 1 } else { -1 };
                let (l, t, r, b) = match &x[7..] {
                    "left" => (-n, 0, 0, 0),
                    "right" => (0, 0, n, 0),
                    "top" => (0, -n, 0, 0),
                    _ => (0, 0, 0, n),
                };
                editor.step_selection_edges(l, r, t, b);
            }
            _ if !editor.selection().is_selected() => return Ok(false),
            #[cfg(target_os = "linux")]
            "collage" | "copy" | "save" | "pin"
                if id == "collage" || editor.collage_count().is_some() =>
            {
                // A draft redaction may still be moving under the pointer.
                // Wait for release before materializing this round's pixels.
                if self.pressed.is_some() || editor.blocked() {
                    return Ok(false);
                }
                let finish = match id {
                    "copy" => Some(collage::Finish::Copy),
                    "save" => Some(collage::Finish::Save),
                    "pin" => Some(collage::Finish::Pin),
                    _ => None,
                };
                if editor.annotations().is_drawing_polyline() {
                    editor.edit_annotations(|a| {
                        a.finish_polyline();
                    });
                }
                let crop = editor
                    .crop_for_pin(&output)
                    .context("could not crop collage selection")?;
                self.exit.replace(Some(Exit::Collage {
                    output,
                    crop,
                    finish,
                }));
                return Ok(true);
            }
            "scroll" => {
                if self.controls.image_only {
                    return Ok(false);
                }
                let Some(rect) = editor.scroll_region(&output) else {
                    return Ok(false);
                };
                let config = settings::current();
                self.exit
                    .replace(Some(Exit::Scroll(scroll_capture::ScrollSpec {
                        output,
                        rect: Arc::new(std::sync::Mutex::new(rect)),
                        axis: config.scroll().default_axis.to_axis(),
                        preview: model::scroll_sheet::PreviewGeometry::new(),
                        effects: scroll_capture::ScrollEffectsConfig::from_settings(
                            config.scroll(),
                        ),
                    })));
                return Ok(true);
            }
            "record" => {
                if self.controls.image_only {
                    return Ok(false);
                }
                let Some(rect) = editor.scroll_region(&output) else {
                    return Ok(false);
                };
                if rect.width < platform::record::RecordRegion::MIN_DIM
                    || rect.height < platform::record::RecordRegion::MIN_DIM
                {
                    return Ok(false);
                }
                let config = settings::current();
                let rec = config.record();
                let max_duration = (rec.max_duration_secs > 0)
                    .then(|| std::time::Duration::from_secs(u64::from(rec.max_duration_secs)));
                self.exit.replace(Some(Exit::Record(RecordLaunchSpec {
                    output,
                    region: platform::record::RecordRegion {
                        x: rect.x,
                        y: rect.y,
                        width: rect.width,
                        height: rect.height,
                    },
                    fps: rec.fps,
                    show_cursor: rec.show_cursor,
                    draggable: rec.draggable,
                    max_duration,
                    outputs: self.outputs.iter().map(|o| o.geometry.clone()).collect(),
                })));
                return Ok(true);
            }
            _ if matches!(id, "copy" | "save" | "ocr" | "qr" | "pin")
                || id.starts_with("custom:") =>
            {
                let cfg = settings::current();
                let custom = id
                    .strip_prefix("custom:")
                    .and_then(|id| cfg.custom_action(id));
                if custom.is_some() {
                    editor.edit_annotations(|a| {
                        a.finish_polyline();
                    });
                }
                let raw = matches!(id, "ocr" | "qr")
                    || custom.is_some_and(|a| a.source == settings::CustomActionSource::Raw);
                let crop = if editor.is_image_editor() {
                    editor.export_image_selection(!raw, true)
                } else if raw {
                    editor.original_selection(&output)
                } else {
                    editor.crop_for_pin(&output)
                }
                .context("could not crop selection")?;
                if let Some(action) = custom.filter(|a| !a.close_overlay) {
                    let action = action.clone();
                    let bounds = crop.bounds;
                    let payload = custom_action::ActionPayload {
                        width: crop.width,
                        height: crop.height,
                        rgba: crop.rgba,
                        bounds_logical: bounds,
                        output_name: output,
                        annotated: !raw,
                    };
                    let tx = self.dispatch.clone();
                    std::thread::Builder::new()
                        .name("capture-action".into())
                        .spawn(move || {
                            use custom_action::ActionOutcome;
                            match custom_action::execute(&action, payload) {
                                ActionOutcome::Done => {}
                                ActionOutcome::Failed { title, reason } => {
                                    notification::send(&title, &reason)
                                }
                                ActionOutcome::PinImage {
                                    width,
                                    height,
                                    rgba,
                                } => {
                                    if tx
                                        .try_send(bar::Action::Pin(
                                            bounds,
                                            width,
                                            height,
                                            Arc::new(rgba),
                                        ))
                                        .is_err()
                                    {
                                        eprintln!(
                                            "[shotori] editor closed before action pin completed"
                                        );
                                    }
                                }
                            }
                        })?;
                    return Ok(false);
                }
                if id == "copy" {
                    let record = editor.should_record_copy_history();
                    match copy_with_history(crop.width, crop.height, &crop.rgba, record) {
                        Ok(()) => return Ok(!settings::current().capture().keep_open_after_copy),
                        Err(e) => {
                            eprintln!("[shotori] copy: {e:#}");
                            notification::send(
                                &i18n::t!("notify.copy.failed.title"),
                                &i18n::t!("notify.copy.failed.body"),
                            );
                            return Ok(false);
                        }
                    }
                }
                if id == "save" && save_dialog::auto_save() {
                    return Ok(save_dialog::save_direct_and_notify(
                        crop.width,
                        crop.height,
                        &crop.rgba,
                    ) && !settings::current().capture().keep_open_after_save);
                }
                self.exit.replace(Some(Exit::Image {
                    action: id.into(),
                    output,
                    crop,
                    annotated: !raw
                        && (custom.is_some() || !editor.annotations().committed().is_empty()),
                }));
                return Ok(true);
            }
            _ => {
                if let Some(kind) = bar::kind(id) {
                    editor.toggle_annotation_tool(kind);
                }
            }
        }
        self.paint()?;
        Ok(false)
    }
}

pub fn copy(w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    copy_with_history(w, h, rgba, false)
}

pub fn copy_interactive(w: u32, h: u32, rgba: &[u8]) -> Result<()> {
    copy_with_history(w, h, rgba, true)
}

fn copy_with_history(w: u32, h: u32, rgba: &[u8], record_history: bool) -> Result<()> {
    let png = model::export::encode_clipboard_png(w, h, rgba)?;
    clipboard::copy_image(w, h, rgba, &png)?;
    if record_history {
        let cfg = settings::current();
        let history = cfg.history();
        if history.enabled
            && let Err(error) = model::screenshot_history::ScreenshotHistoryStore::default_store()
                .and_then(|store| store.record_png(w, h, &png, history.max_entries))
        {
            eprintln!("[shotori] screenshot history: {error:#}");
        }
    }
    if settings::current().export().save_on_copy
        && let Err(error) = model::export::save_to_default_dir(w, h, rgba)
    {
        eprintln!("[shotori] save_on_copy: {error:#}");
    }
    notification::copied(&png);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use platform::capture::OutputIdentity;

    fn press_default(session: &mut Session, id: &str) -> Result<bool> {
        let chord = settings::current()
            .keys()
            .get(id)
            .cloned()
            .context("missing shortcut")?;
        let parsed = actions::parse_keystroke(&chord)
            .map_err(|_| anyhow::anyhow!("invalid shortcut {chord:?}"))?;
        session.key(
            &parsed.key,
            parsed.modifiers.control,
            parsed.modifiers.shift,
            parsed.modifiers.alt,
        )
    }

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
    fn select_screen_cycles_from_pre_capture_focus_despite_another_key_recipient() -> Result<()> {
        let (mut s, _screens) = prepare(vec![screen(0, 10), screen(-16, 90)])?;
        s.seed_focus(&CompositorSnapshot {
            focused_output: Some("display--16".into()),
            ..Default::default()
        });
        // GTK maps an overlay under the stationary mouse on the other
        // display and may replay its coordinates during the first layout.
        s.hover(0, 1., 2., true)?;
        s.input(0, Input::Motion, 1., 2.)?;
        assert_eq!(s.editor.active_output_name(), None);
        for width in [16, 32, 16] {
            assert!(!s.key_on(0, "a", true, false, false)?);
            assert!(s.editor.active_on("display--16"));
            let crop = s.editor.crop_for_pin("display--16").unwrap();
            assert_eq!((crop.width, crop.height), (width, 16));
            assert_eq!(crop.rgba[0], 90);
            assert_eq!(
                crop.rgba[4 * (width as usize - 1)],
                if width == 32 { 10 } else { 90 }
            );
        }
        Ok(())
    }

    #[test]
    fn select_screen_tracks_deliberate_pointer_input_before_selection() -> Result<()> {
        for crossing in [false, true] {
            let (mut s, _screens) = prepare(vec![screen(0, 10), screen(16, 90)])?;
            s.seed_focus(&CompositorSnapshot {
                focused_output: Some("display-0".into()),
                ..Default::default()
            });
            if crossing {
                // A single fast crossing can deliver only an enter.
                s.hover(1, 0., 2., false)?;
            } else {
                s.hover(1, 1., 2., true)?;
                s.input(1, Input::Motion, 2., 2.)?;
            }
            s.key_on(0, "a", true, false, false)?;
            assert!(s.editor.active_on("display-16"));
            let crop = s.editor.crop_for_pin("display-16").unwrap();
            assert_eq!(crop.rgba, [90, 20, 30, 255].repeat(256));
        }
        Ok(())
    }

    #[test]
    fn select_screen_falls_back_to_window_pointer_then_keyboard() -> Result<()> {
        for source in ["window", "pointer", "keyboard"] {
            let (mut s, _screens) = prepare(vec![screen(0, 10), screen(16, 90)])?;
            let mut snapshot = CompositorSnapshot {
                focused_output: Some("unplugged".into()),
                ..Default::default()
            };
            if source == "window" {
                snapshot
                    .rects
                    .push(platform::windowsnap::SnapRect::from_xywh(
                        14.,
                        1.,
                        12.,
                        10.,
                        "fixture".into(),
                        true,
                        0,
                    ));
            }
            s.seed_focus(&snapshot);
            if source == "pointer" {
                s.hover(1, 2., 3., true)?;
            }
            s.key_on(usize::from(source == "keyboard"), "a", true, false, false)?;
            assert!(s.editor.active_on("display-16"), "{source}");
        }
        Ok(())
    }

    #[test]
    fn select_screen_respects_an_existing_crop_on_another_display() -> Result<()> {
        let (mut s, _screens) = prepare(vec![screen(0, 10), screen(16, 90)])?;
        s.seed_focus(&CompositorSnapshot {
            focused_output: Some("display-0".into()),
            ..Default::default()
        });
        s.editor.begin("display-16", point(px(1.), px(1.)));
        s.editor.end("display-16", point(px(7.), px(7.)));
        s.input(0, Input::Motion, 1., 2.)?;
        s.key_on(0, "a", true, false, false)?;
        assert!(s.editor.active_on("display-16"));
        assert_eq!(s.editor.crop_for_pin("display-16").unwrap().width, 16);
        Ok(())
    }

    #[test]
    fn release_on_press_window_copies_both_sides_of_negative_seam() -> Result<()> {
        let (mut session, _screens) = prepare(vec![screen(-16, 10), screen(0, 90)])?;
        session.input(1, Input::Press, 5., 10.)?;
        session.input(1, Input::Motion, -4., 3.)?;
        assert!(!session.input(0, Input::Release, 12., 3.)?);
        session.input(1, Input::Release, -4., 3.)?;
        let (w, h, rgba) = session.editor.crop("display-0").unwrap();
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
        let (mut session, _screens) = prepare(vec![frame])?;
        session.input(0, Input::Press, 2., 2.)?;
        assert!(!session.input(0, Input::Release, 2., 2.)?);
        assert!(!session.editor.selection().is_selected());
        session.input(0, Input::Press, 2., 2.)?;
        session.input(0, Input::Release, 7., 7.)?;
        let (w, h, _) = session.editor.crop("display-0").unwrap();
        assert_eq!((w, h), (6, 6));
        Ok(())
    }

    #[test]
    fn refuse_ambiguous_targets_and_truncated_frames() {
        assert!(prepare(vec![]).is_err());
        assert!(prepare(vec![screen(0, 1), screen(0, 2)]).is_err());
        let mut frame = screen(0, 1);
        frame.identity = OutputIdentity::SessionOnly;
        assert!(prepare(vec![frame]).is_err());
        let mut frame = screen(0, 1);
        frame.rgba.pop();
        assert!(prepare(vec![frame]).is_err());
    }

    fn prepare(frames: Vec<Capture>) -> Result<(Session, Vec<Screen>)> {
        let frames: Vec<_> = frames.into_iter().map(Arc::new).collect();
        let editor = ScreenshotSession::new(frames.clone(), vec![]);
        Session::prepare(frames, editor)
    }

    pub(super) fn selected_session() -> Result<(Session, Vec<Screen>)> {
        let mut frame = screen(0, 10);
        frame.width = 800;
        frame.height = 600;
        frame.logical_size = Some((800, 600));
        frame.rgba = [10, 20, 30, 255].repeat(800 * 600);
        let (mut s, _screens) = prepare(vec![frame])?;
        for (event, x, y) in [
            (Input::Press, 60., 60.),
            (Input::Motion, 510., 330.),
            (Input::Release, 510., 330.),
        ] {
            assert!(!s.input(0, event, x, y)?);
        }
        assert!(s.outputs[0].bar.is_some());
        Ok((s, _screens))
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn collage_add_requires_a_desktop_crop_and_retains_marks() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        let plain = s.editor.crop("display-0").unwrap();
        s.act("rectangle")?;
        s.input(0, Input::Press, 90., 90.)?;
        s.input(0, Input::Motion, 200., 200.)?;
        assert!(!s.key("j", true, false, false)?);
        assert!(s.exit.take().is_none());
        s.input(0, Input::Release, 200., 200.)?;
        let marked = s.editor.crop("display-0").unwrap();
        assert!(plain != marked);

        for (pin, image_only) in [(true, false), (false, true)] {
            s.controls.pin = pin;
            s.controls.image_only = image_only;
            assert!(!s.key("j", true, false, false)?);
            assert!(!s.execute(bar::Action::Command("collage".into()))?);
            assert!(s.exit.take().is_none());
        }
        s.controls.image_only = false;
        assert!(s.key("j", true, false, false)?);
        let Some(Exit::Collage {
            output,
            crop,
            finish,
        }) = s.exit.take()
        else {
            panic!("expected a marked crop for the collection");
        };
        assert_eq!(output, "display-0");
        assert_eq!(finish, None);
        assert!((crop.width, crop.height, crop.rgba) == marked);
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn collage_round_routes_exports_and_cancels_without_a_crop() -> Result<()> {
        use collage::Finish;
        let (mut s, _screens) = selected_session()?;
        s.editor.start_collage_round(2);
        assert_eq!(s.editor.collage_count(), Some(3));
        for id in ["ocr", "qr", "scroll", "record", "custom:raw", "settings"] {
            assert!(!s.shortcut(id)?);
            assert!(!s.execute(bar::Action::Command(id.into()))?);
            assert!(s.exit.take().is_none());
        }
        for (key, finish) in [
            ("enter", Some(Finish::Copy)),
            ("c", Some(Finish::Copy)),
            ("s", Some(Finish::Save)),
            ("p", Some(Finish::Pin)),
            ("j", None),
        ] {
            assert!(s.key(key, key != "enter", false, false)?);
            let Some(Exit::Collage { finish: actual, .. }) = s.exit.take() else {
                panic!("{key} bypassed the collection");
            };
            assert_eq!(actual, finish);
        }
        assert!(s.key("escape", false, false, false)?);
        assert!(s.exit.take().is_none());
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn collage_shortcuts_during_selection_respect_the_hover_and_drag() -> Result<()> {
        let (mut s, _scenes) = smart_hover()?;
        s.editor.start_collage_round(0);
        assert!(!s.key("o", true, false, false)?);
        assert!(!s.editor.selection().is_selected());
        s.input(0, Input::Press, 70., 60.)?;
        s.input(0, Input::Motion, 100., 61.)?;
        assert!(!s.key("j", true, false, false)?);
        s.input(0, Input::Motion, 100., 80.)?;
        assert!(!s.key("r", true, false, false)?);
        assert!(s.editor.selection().is_dragging());
        assert!(s.key("j", true, false, false)?);
        let Some(Exit::Collage {
            crop, finish: None, ..
        }) = s.exit.take()
        else {
            panic!("missing crop from selection drag");
        };
        assert_eq!((crop.width, crop.height), (30, 20));
        Ok(())
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn collage_double_click_and_rebound_shortcuts_use_the_collection() -> Result<()> {
        // Settings are process-global. Exercise the enabled mouse path
        // without publishing test settings to sibling sessions.
        const CHILD: &str = "SHOTORI_TEST_COLLAGE_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let dir = tempfile::tempdir()?;
            let config = dir.path().join(platform::APP_ID);
            std::fs::create_dir_all(&config)?;
            std::fs::write(
                config.join(settings::FILE_NAME),
                "[capture]\ndouble_click_copy = true\n[keys]\ncopy = 'ctrl-b'\ncollage = 'ctrl-i'\n",
            )?;
            let status = std::process::Command::new(std::env::current_exe()?)
                .arg("--exact")
                .arg("tests::collage_double_click_and_rebound_shortcuts_use_the_collection")
                .env("XDG_CONFIG_HOME", dir.path())
                .env("XDG_RUNTIME_DIR", dir.path())
                .env_remove("WAYLAND_DISPLAY")
                .env_remove("DISPLAY")
                .env(CHILD, "1")
                .status()?;
            assert!(status.success());
            return Ok(());
        }
        settings::init(false);
        let (mut s, _screens) = selected_session()?;
        s.editor.start_collage_round(1);
        assert!(!s.key("j", true, false, false)?);
        assert!(s.key("i", true, false, false)?);
        assert!(matches!(
            s.exit.take(),
            Some(Exit::Collage { finish: None, .. })
        ));
        assert!(s.key("b", true, false, false)?);
        assert!(matches!(
            s.exit.take(),
            Some(Exit::Collage {
                finish: Some(collage::Finish::Copy),
                ..
            })
        ));
        s.input(0, Input::Press, 200., 140.)?;
        s.input(0, Input::Release, 200., 140.)?;
        assert!(s.input(0, Input::Press, 200., 140.)?);
        assert!(matches!(
            s.exit.take(),
            Some(Exit::Collage {
                finish: Some(collage::Finish::Copy),
                ..
            })
        ));
        Ok(())
    }

    #[test]
    fn toolbar_drag_skips_replayed_motion_but_publishes_release() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        let (tx, scenes) = async_channel::bounded(1);
        s.outputs[0].tx = tx;
        let name = s.outputs[0].name.clone();
        let start = s.editor.toolbar_bounds(&name).unwrap();
        assert!(s.editor.toolbar_drag_begin(&name, start.origin));
        for y in [100., -50.] {
            assert!(!s.route_control(0, &Input::Motion, 40., y));
            s.input(0, Input::Motion, 40., y)?;
            assert!(scenes.try_recv()?.bar.is_some());
            s.input(0, Input::Motion, 40., y)?;
            assert!(scenes.is_empty());
        }
        let moved = s.editor.toolbar_bounds(&name);
        assert_ne!(moved, Some(start));
        s.input(0, Input::Release, 40., -50.)?;
        assert!(!s.editor.toolbar_drag_active());
        assert_eq!(s.editor.toolbar_bounds(&name), moved);
        assert!(scenes.try_recv()?.bar.is_some());
        Ok(())
    }

    fn smart_hover() -> Result<(Session, async_channel::Receiver<canvas::Scene>)> {
        let mut frame = screen(0, 10);
        frame.width = 240;
        frame.height = 160;
        frame.logical_size = Some((240, 160));
        frame.rgba = [32, 32, 36, 255].repeat(240 * 160);
        let pixels = frame.rgba.as_chunks_mut::<4>().0;
        for y in 30..90 {
            pixels[y * 240 + 40..y * 240 + 160].fill([220, 220, 225, 255]);
        }
        let detector = model::regiondetect::RegionDetector::analyze(&frame.rgba, 240, 160);
        let frames = vec![Arc::new(frame)];
        let window = platform::windowsnap::SnapRect::from_xywh(
            10.,
            10.,
            210.,
            130.,
            "fixture".into(),
            true,
            0,
        );
        let editor = ScreenshotSession::new(frames.clone(), vec![window]);
        let (mut session, _screens) = Session::prepare(frames, editor)?;
        let (tx, scenes) = async_channel::bounded(1);
        session.outputs[0].tx = tx;
        session.input(0, Input::Motion, 70., 60.)?;
        assert_eq!(scenes.try_recv()?.rect, [10., 10., 220., 140.]);

        let (tx, rx) = std::sync::mpsc::channel();
        session.detectors = Some(rx);
        tx.send(("display-0".into(), detector))
            .map_err(|_| anyhow::anyhow!("detector receiver dropped"))?;
        session.execute(bar::Action::RegionsReady)?;
        Ok((session, scenes))
    }

    #[test]
    fn ready_detector_publishes_stationary_hover_and_click_matches_it() -> Result<()> {
        let (mut session, scenes) = smart_hover()?;
        let preview = scenes.try_recv()?;
        assert_eq!(preview.snap, canvas::Snap::Hover);
        assert!((preview.rect[0] - 40.).abs() <= 2.);
        session.input(0, Input::Press, 70., 60.)?;
        session.input(0, Input::Release, 70., 60.)?;
        let selected = scenes.try_recv()?;
        assert_eq!(selected.snap, canvas::Snap::Direct);
        assert_eq!(selected.rect, preview.rect);
        Ok(())
    }

    #[test]
    fn shift_range_release_stops_snap_motion_even_without_movement() -> Result<()> {
        let (mut session, scenes) = smart_hover()?;
        let preview = scenes.try_recv()?;
        session.shift = true;
        session.input(0, Input::Press, 70., 60.)?;
        let held = scenes.try_recv()?;
        assert_eq!(held.snap, canvas::Snap::Range);
        assert_eq!(held.rect, preview.rect);
        session.input(0, Input::Release, 70., 60.)?;
        let released = scenes.try_recv()?;
        assert_eq!(released.snap, canvas::Snap::Direct);
        assert_eq!(released.rect, held.rect);
        Ok(())
    }

    #[test]
    fn pin_shortcut_uses_the_smart_preview_without_a_click() -> Result<()> {
        let (mut session, scenes) = smart_hover()?;
        let preview = scenes.try_recv()?;
        assert_eq!(preview.snap, canvas::Snap::Hover);
        assert!(press_default(&mut session, "pin")?);
        let Some(Exit::Image { action, crop, .. }) = session.exit.take() else {
            panic!("missing pin crop")
        };
        assert_eq!(action, "pin");
        let [l, t, r, b] = preview.rect;
        assert_eq!((crop.width, crop.height), ((r - l) as u32, (b - t) as u32));
        assert_eq!(crop.bounds.origin, point(px(l), px(t)));
        Ok(())
    }

    #[test]
    fn shortcut_uses_live_drag_over_hover_and_ignores_slivers() -> Result<()> {
        let (mut session, _screens) = prepare(vec![screen(0, 10)])?;
        for id in ["copy", "pin", "save"] {
            assert!(!press_default(&mut session, id)?);
        }
        let (mut session, _scenes) = smart_hover()?;
        session.key("r", false, false, false)?;
        assert!(!session.editor.selection().is_selected());
        session.input(0, Input::Press, 70., 60.)?;
        session.input(0, Input::Motion, 100., 61.)?;
        assert!(!press_default(&mut session, "pin")?);
        assert!(session.editor.selection().is_dragging());
        assert!(session.exit.take().is_none());
        session.input(0, Input::Motion, 100., 80.)?;
        assert!(press_default(&mut session, "pin")?);
        let Some(Exit::Image { action, crop, .. }) = session.exit.take() else {
            panic!("missing pin crop")
        };
        assert_eq!(action, "pin");
        assert_eq!((crop.width, crop.height), (30, 20));
        assert_eq!(crop.bounds.origin, point(px(70.), px(60.)));
        Ok(())
    }

    #[test]
    fn tool_shortcut_confirms_reverse_drag_and_ignores_late_release() -> Result<()> {
        let (mut session, _scenes) = smart_hover()?;
        session.input(0, Input::Press, 100., 80.)?;
        session.input(0, Input::Motion, 70., 60.)?;
        assert!(!session.key("r", false, false, false)?);
        assert!(session.editor.annotations().enabled());
        assert!(session.editor.selection().is_selected());
        let bounds = session.editor.selection().bounds();
        session.input(0, Input::Motion, 40., 20.)?;
        session.input(0, Input::Release, 40., 20.)?;
        assert_eq!(session.editor.selection().bounds(), bounds);
        assert!(session.editor.annotations().committed().is_empty());
        Ok(())
    }

    #[test]
    fn shortcut_commits_live_resize_as_one_undo_step() -> Result<()> {
        let (mut session, _screens) = selected_session()?;
        let before = session.editor.selection().bounds();
        session.input(0, Input::Press, 510., 330.)?;
        session.input(0, Input::Motion, 550., 350.)?;
        assert!(session.editor.selection().is_editing());
        let resized = session.editor.selection().bounds();
        assert_ne!(before, resized);
        session.key("r", false, false, false)?;
        session.input(0, Input::Release, 570., 380.)?;
        assert_eq!(session.editor.selection().bounds(), resized);
        session.editor.undo();
        assert_eq!(session.editor.selection().bounds(), before);
        Ok(())
    }

    #[test]
    fn wheel_batches_match_single_ticks_and_only_publish_changes() -> Result<()> {
        let (mut batch, _screens) = selected_session()?;
        let (mut single, _other) = selected_session()?;
        let (tx, rx) = async_channel::bounded(1);
        batch.outputs[0].tx = tx;
        for delta in [f32::NAN, 0.25, 0.25] {
            batch.input(0, Input::Wheel(delta), 200., 170.)?;
            assert!(rx.is_empty());
        }
        let before = batch.editor.selection().bounds();
        batch.input(0, Input::Wheel(1.5), 200., 170.)?;
        assert!(!rx.is_empty());
        for _ in 0..2 {
            single.input(0, Input::Wheel(1.), 200., 170.)?;
        }
        let after = batch.editor.selection().bounds();
        assert_ne!(before, after);
        assert_eq!(after, single.editor.selection().bounds());
        batch.act("rectangle")?;
        let size = batch.editor.annotations().tool_size();
        batch.input(0, Input::Wheel(3.), 200., 170.)?;
        assert_eq!(batch.editor.annotations().tool_size(), size + 3.);
        assert_eq!(batch.editor.selection().bounds(), after);
        Ok(())
    }

    #[test]
    fn native_menu_takes_escape_and_enter_only_until_dismissed() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        for open in [true, false] {
            s.execute(bar::Action::NativeMenu(open))?;
            assert_eq!(s.forward_key("escape", false), open);
            assert_eq!(s.forward_key("enter", false), open);
            assert_eq!(s.route_control(0, &Input::Press, 0., 0.), open);
        }
        Ok(())
    }

    #[test]
    fn text_input_preserves_selection_and_ignores_stale_changes() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        s.act("text")?;
        s.input(0, Input::Press, 125., 120.)?;
        let id = s.text.as_ref().unwrap().id;
        assert!(s.forward_key("a", false));
        assert!(!s.forward_key("enter", false));
        s.change_text(id, "abc".into());
        s.key("enter", false, false, false)?;
        let shape = s.editor.annotations().shape(0).unwrap();
        assert_eq!(shape.text.as_deref(), Some("abc"));
        assert!(shape.bounds.size.width < px(200.));
        s.act("undo")?;
        assert!(s.editor.annotations().committed().is_empty());
        if s.editor.annotations().tool() != Some(ShapeKind::Text) {
            s.act("text")?;
        }
        s.input(0, Input::Press, 240., 165.)?;
        s.change_text(id, "stale".into());
        assert!(s.text.as_ref().unwrap().value.is_empty());
        s.key("escape", false, false, false)?;
        assert!(s.editor.annotations().committed().is_empty());
        Ok(())
    }
    #[test]
    fn text_hover_preserves_layout_and_click_away_allows_drag() -> Result<()> {
        for (x, y) in [(90., 85.), (375., 235.)] {
            let (mut s, _screens) = selected_session()?;
            s.act("text")?;
            s.input(0, Input::Press, 150., 130.)?;
            s.input(0, Input::Release, 150., 130.)?;
            s.change_text(s.text.as_ref().unwrap().id, "hello".into());
            let original = s.editor.annotations().editing_text().unwrap().bounds;
            assert!(s.field_hit(0, 175., 145.));
            assert!(!s.route_control(0, &Input::Motion, x, y));
            s.input(0, Input::Motion, x, y)?;
            assert_eq!(
                s.editor.annotations().editing_text().unwrap().bounds,
                original
            );
            s.input(0, Input::Press, x, y)?;
            s.input(0, Input::Release, x, y)?;
            assert!(s.text.is_none());
            assert!(!s.editor.blocked());
            assert_eq!(s.editor.annotations().tool(), Some(ShapeKind::Text));
            if x > 150. {
                s.editor.edit_annotations(|a| a.deselect());
            }
            s.input(0, Input::Press, 175., 145.)?;
            s.input(0, Input::Motion, 245., 195.)?;
            s.input(0, Input::Release, 245., 195.)?;
            let marks = s.editor.annotations().committed();
            assert_eq!(marks.len(), 1);
            assert_eq!(
                marks[0].bounds.origin,
                original.origin + point(px(70.), px(50.))
            );
            assert_eq!(marks[0].bounds.size, original.size);
            s.act("undo")?;
            assert_eq!(s.editor.annotations().committed()[0].bounds, original);
        }
        Ok(())
    }

    #[test]
    fn badge_double_click_rejects_invalid_input_and_groups_undo() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        s.act("number")?;
        s.input(0, Input::Press, 125., 120.)?;
        s.input(0, Input::Release, 125., 120.)?;
        if !s.editor.annotations().parks_click_select() {
            s.act("select")?;
        }
        for value in ["0", "no", "42"] {
            s.last_press = None;
            for _ in 0..2 {
                s.input(0, Input::Press, 125., 120.)?;
                s.input(0, Input::Release, 125., 120.)?;
            }
            let id = s.text.as_ref().expect("badge edit").id;
            s.change_text(id, "11".into());
            s.change_text(id, value.into());
            s.key("enter", false, false, false)?;
            assert_eq!(
                s.editor.annotations().shape(0).unwrap().number,
                Some(if value == "42" { 42 } else { 1 })
            );
        }
        s.act("undo")?;
        assert_eq!(s.editor.annotations().shape(0).unwrap().number, Some(1));
        Ok(())
    }
    #[test]
    fn resizing_the_canvas_under_a_pencil_does_not_resample_stationary_ink() -> Result<()> {
        let stroke = |repeat: usize| -> Result<_> {
            let (mut session, _screens) = selected_session()?;
            session.act("pencil")?;
            session.input(0, Input::Press, 100., 100.)?;
            for (x, y) in [(130., 126.), (220., 145.), (290., 235.)] {
                for _ in 0..repeat {
                    session.input(0, Input::Motion, x, y)?;
                }
            }
            session.input(0, Input::Release, 290., 235.)?;
            let shape = session.editor.annotations().shape(0).unwrap();
            assert_eq!(shape.kind, ShapeKind::Pencil);
            Ok(shape.points.clone())
        };
        assert_eq!(stroke(1)?, stroke(2)?);
        Ok(())
    }

    #[test]
    fn selection_survives_release_and_marks_roundtrip_through_history() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        let plain = s.editor.crop("display-0").unwrap();
        s.key("r", false, false, false)?;
        assert_eq!(s.editor.annotations().tool(), Some(ShapeKind::Rectangle));
        let width = s.editor.annotations().size_of(ShapeKind::Rectangle);
        s.key("]", false, false, false)?;
        assert!(s.editor.annotations().size_of(ShapeKind::Rectangle) > width);
        s.key("[", false, false, false)?;
        assert_eq!(s.editor.annotations().size_of(ShapeKind::Rectangle), width);
        s.input(0, Input::Press, 90., 90.)?;
        s.input(0, Input::Motion, 200., 200.)?;
        s.input(0, Input::Release, 200., 200.)?;
        let marked = s.editor.crop("display-0").unwrap();
        assert!(plain != marked);
        s.act("undo")?;
        assert!(s.editor.crop("display-0").unwrap() == plain);
        s.act("redo")?;
        assert!(s.act("qr")?);
        let Some(Exit::Image { crop, .. }) = s.exit.take() else {
            panic!("no QR crop")
        };
        assert!(crop.rgba == plain.2);
        assert!(s.act("pin")?);
        let Some(Exit::Image { crop, .. }) = s.exit.take() else {
            panic!("no pin")
        };
        assert!(crop.rgba == marked.2);
        Ok(())
    }

    #[test]
    fn ctrl_wheel_steps_live_loupe_zoom_only_when_loupe_is_visible() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        let (tx, scenes) = async_channel::bounded(1);
        s.outputs[0].tx = tx;
        let start = s.loupe_zoom;
        assert!((settings::LOUPE_ZOOM_MIN..=settings::LOUPE_ZOOM_MAX).contains(&start));

        // With selection finalized (loupe hidden), Ctrl+wheel still zooms the selection.
        assert!(s.editor.local_loupe("display-0").is_none());
        let bounds_before = s.editor.selection().bounds();
        s.ctrl = true;
        s.input(0, Input::Wheel(1.), 200., 170.)?;
        assert_eq!(s.loupe_zoom, start);
        assert_ne!(s.editor.selection().bounds(), bounds_before);
        drop(scenes.try_recv());

        // Start a corner resize drag (selection bottom-right shifted by wheel zoom).
        let br = s.editor.selection().bounds().unwrap().bottom_right();
        let (bx, by) = (f32::from(br.x), f32::from(br.y));
        s.ctrl = false;
        s.input(0, Input::Press, bx, by)?;
        s.input(0, Input::Motion, bx + 12., by + 10.)?;
        assert!(matches!(
            s.editor.selection(),
            model::selection::Selection::Resizing { .. }
        ));
        assert!(s.editor.local_loupe("display-0").is_some());
        drop(scenes.try_recv());

        // Bare wheel during corner drag must not change loupe zoom.
        s.input(0, Input::Wheel(1.), bx + 12., by + 10.)?;
        assert_eq!(s.loupe_zoom, start);

        // Ctrl+wheel while corner-resizing steps and clamps loupe zoom live.
        s.ctrl = true;
        s.input(0, Input::Wheel(1.), bx + 12., by + 10.)?;
        let expected = (start + 1).min(settings::LOUPE_ZOOM_MAX);
        assert_eq!(s.loupe_zoom, expected);
        assert_eq!(scenes.try_recv()?.loupe_zoom, expected);
        assert!(matches!(
            s.editor.selection(),
            model::selection::Selection::Resizing { .. }
        ));

        s.input(0, Input::Wheel(20.), bx + 12., by + 10.)?;
        assert_eq!(s.loupe_zoom, settings::LOUPE_ZOOM_MAX);
        assert_eq!(scenes.try_recv()?.loupe_zoom, settings::LOUPE_ZOOM_MAX);

        s.input(0, Input::Wheel(-20.), bx + 12., by + 10.)?;
        assert_eq!(s.loupe_zoom, settings::LOUPE_ZOOM_MIN);
        assert_eq!(scenes.try_recv()?.loupe_zoom, settings::LOUPE_ZOOM_MIN);

        s.ctrl = false;
        s.input(0, Input::Release, bx + 12., by + 10.)?;
        assert!(s.editor.selection().is_selected());

        // Resting Spotlight selected (loupe hidden): Ctrl+wheel adjusts outline, not loupe zoom.
        let zoom_after_resize = s.loupe_zoom;
        let area = s.editor.selection().bounds().unwrap();
        s.editor.edit_annotations(|a| {
            a.toggle(ShapeKind::Spotlight);
            a.set_spotlight_outline(true);
            a.begin(area.origin + point(px(20.), px(20.)), area, false);
            a.drag_to(area.origin + point(px(160.), px(120.)), area, false);
            a.end();
            a.select_index(0);
        });
        assert!(s.editor.local_loupe("display-0").is_none());
        let outline_before = s.editor.annotations().spotlight_outline().1;
        s.ctrl = true;
        s.input(0, Input::Wheel(1.), 200., 170.)?;
        assert_eq!(s.loupe_zoom, zoom_after_resize);
        let outline_after = s.editor.annotations().spotlight_outline().1;
        assert!(outline_after > outline_before);

        // During an active annotation handle drag (loupe visible), Ctrl+wheel zooms the loupe.
        let handle = s
            .editor
            .annotations()
            .selected()
            .unwrap()
            .bounds
            .bottom_right();
        s.ctrl = false;
        s.input(0, Input::Press, f32::from(handle.x), f32::from(handle.y))?;
        s.input(
            0,
            Input::Motion,
            f32::from(handle.x) + 10.,
            f32::from(handle.y) + 8.,
        )?;
        assert!(s.editor.local_loupe("display-0").is_some());
        drop(scenes.try_recv());
        s.ctrl = true;
        s.input(
            0,
            Input::Wheel(2.),
            f32::from(handle.x) + 10.,
            f32::from(handle.y) + 8.,
        )?;
        assert_eq!(s.loupe_zoom, zoom_after_resize + 2);
        assert_eq!(scenes.try_recv()?.loupe_zoom, zoom_after_resize + 2);
        s.ctrl = false;
        s.input(
            0,
            Input::Release,
            f32::from(handle.x) + 10.,
            f32::from(handle.y) + 8.,
        )?;
        Ok(())
    }
}

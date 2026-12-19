//! Preserve the desktop pin protocol and durable history across native hosts.
use super::*;
use desktop::pin::{self, PinSpec};
use model::pin_history::{NewPinRecord, PinHistoryStore};
use platform::capture::{DisplayGeometry, OutputIdentity};
#[derive(Clone, Copy, Debug)]
pub(super) enum Command {
    Annotate(f32, f32),

    Menu(bool),
    Copy,
    Save,
    RotateLeft,
    RotateRight,
    FlipH,
    FlipV,
    Gray,
    Invert,
    Reset,
    History,
    Close,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum WindowChange {
    None,
    Swap,
    Reset,
    Close,
}
pub struct Pin {
    pub menu: bool,
    pub editing: Option<Session>,
    gray: bool,
    invert: bool,
    original: Option<Vec<u8>>,
    updates: Option<async_channel::Sender<canvas::Scene>>,
    pub frame: Arc<Capture>,
    pub opacity: u8,
    pub rect: Bounds<Pixels>,
    pub target: DisplayGeometry,
}

pub fn wheel(ctrl: bool, shift: bool, alt: bool) -> Option<settings::PinWheelAction> {
    let config = settings::current();
    let pin = config.pin();
    settings::resolve_pin_wheel_action(
        &actions::Modifiers {
            control: ctrl,
            shift,
            alt,
            ..Default::default()
        },
        pin.zoom_modifier,
        pin.opacity_modifier,
    )
}

impl Pin {
    pub fn new(spec: PinSpec, layout: &[DisplayGeometry]) -> Result<Self> {
        ensure!(
            spec.w > 0 && spec.h > 0 && pixels::frame_matches(&spec.rgba, (spec.w, spec.h)),
            "invalid pin buffer"
        );
        let config = settings::current();
        let opacity = spec.opacity.unwrap_or(config.pin().opacity);
        let target = layout
            .iter()
            .max_by_key(|g| {
                let intersection = spec.rect.intersect(&bounds(g));
                (f32::from(intersection.size.width).max(0.)
                    * f32::from(intersection.size.height).max(0.)) as u64
            })
            .context("no display for pin")?;
        let mut rect = spec.rect;
        rect.origin = model::pin::clamp_to_output(rect.origin, rect.size, bounds(target));
        if spec.history_id.is_none()
            && config.pin().max_history > 0
            && let Err(error) = PinHistoryStore::default_store().and_then(|store| {
                store.record(
                    NewPinRecord {
                        width: spec.w,
                        height: spec.h,
                        rgba: &spec.rgba,
                        rect,
                        opacity,
                        label: spec.label,
                    },
                    config.pin().max_history,
                )
            })
        {
            eprintln!("[shotori] pin history: {error:#}");
        }
        let frame = Arc::new(Capture {
            output_name: target.output_name.clone(),
            logical_pos: target.logical_pos,
            scale: target.display_scale,
            identity: OutputIdentity::Native,
            logical_size: None,
            transform: pixels::Transform::Normal,
            width: spec.w,
            height: spec.h,
            rgba: spec.rgba,
        });
        Ok(Self {
            menu: false,
            editing: None,
            gray: false,
            invert: false,
            original: None,
            updates: None,
            frame,
            rect,
            opacity,
            target: DisplayGeometry {
                identity: target.identity,
                output_name: target.output_name.clone(),
                logical_pos: target.logical_pos,
                logical_size: target.logical_size,
                display_scale: target.display_scale,
            },
        })
    }
    pub fn attach(&mut self) -> (nsh_core::element::Root, async_channel::Receiver<Command>) {
        let (tx, rx) = async_channel::bounded(1);
        self.updates = Some(tx);
        let (actions, inbox) = async_channel::unbounded();
        (canvas::pin(self.frame.clone(), rx, actions), inbox)
    }
    pub fn apply(&mut self, cmd: Command) -> Result<WindowChange> {
        use Command::*;
        use model::pin::*;
        match cmd {
            Menu(open) => self.menu = open,
            Annotate(w, h) => {
                let size = geometry::size(px(w.max(1.)), px(h.max(1.)));
                let editor = ScreenshotSession::for_pin(
                    self.frame.width,
                    self.frame.height,
                    self.frame.rgba.clone(),
                    size,
                    Default::default(),
                );
                let out = Output {
                    name: "pin".into(),
                    tx: self.updates.clone().context("pin not mounted")?,
                    scale: self.frame.width as f32 / w.max(1.),
                    bar: None,
                };
                let mut session = Session::with_outputs(editor, vec![out]);
                session.controls.pin = true;
                session.act("rectangle")?;
                self.editing = Some(session);
            }
            Copy => self.copy()?,
            Save => self.save(),
            History => launcher::launch_detached_args(&["pin", "--history"]),
            Close => return Ok(WindowChange::Close),
            Reset => return Ok(WindowChange::Reset),
            RotateLeft | RotateRight | FlipH | FlipV | Gray | Invert => {
                let frame = &self.frame;
                let (mut w, mut h) = (frame.width, frame.height);
                // Always filter the unmodified colors. Grayscale in particular loses
                // information, and toggling it off must recover every original byte.
                let mut bytes = self.original.take().unwrap_or_else(|| frame.rgba.clone());
                match cmd {
                    RotateLeft => (w, h, bytes) = rotate_rgba_ccw(w, h, &bytes),
                    RotateRight => (w, h, bytes) = rotate_rgba_cw(w, h, &bytes),
                    FlipH => flip_rgba_horizontal(w, h, &mut bytes),
                    FlipV => flip_rgba_vertical(w, h, &mut bytes),
                    Gray => self.gray = !self.gray,
                    Invert => self.invert = !self.invert,
                    _ => {}
                }
                if self.gray || self.invert {
                    self.original = Some(bytes.clone());
                    apply_color_effects(&mut bytes, self.gray, self.invert);
                }
                self.frame = Arc::new(Capture {
                    output_name: frame.output_name.clone(),
                    identity: frame.identity,
                    logical_pos: frame.logical_pos,
                    scale: frame.scale,
                    transform: frame.transform,
                    logical_size: None,
                    width: w,
                    height: h,
                    rgba: bytes,
                });
                if let Some(tx) = &self.updates {
                    tx.force_send(canvas::Scene {
                        pin: Some(self.frame.clone()),
                        ..Default::default()
                    })
                    .map_err(|_| anyhow::anyhow!("pin closed"))?;
                }
                if matches!(cmd, RotateLeft | RotateRight) {
                    std::mem::swap(&mut self.rect.size.width, &mut self.rect.size.height);
                    return Ok(WindowChange::Swap);
                }
            }
        }
        Ok(WindowChange::None)
    }
    pub fn pointer(&mut self, input: Input, x: f32, y: f32) -> Result<bool> {
        self.pump_edit()?;
        let Some(session) = self.editing.as_mut() else {
            return Ok(false);
        };
        if session.route_control(0, &input, x, y) {
            return Ok(false);
        }
        session.input(0, input, x, y)?;
        Ok(true)
    }
    pub fn pump_edit(&mut self) -> Result<()> {
        while let Some(session) = self.editing.as_mut() {
            let Ok(action) = session.inbox.try_recv() else {
                break;
            };
            self.edit_action(action)?;
        }
        Ok(())
    }
    pub fn edit_action(&mut self, action: bar::Action) -> Result<()> {
        if let bar::Action::Command(id) = &action
            && matches!(id.as_str(), "finish_pin" | "cancel_pin")
        {
            return self.finish_edit(id == "finish_pin");
        }
        if let Some(session) = &mut self.editing {
            session.execute(action)?;
        }
        Ok(())
    }
    pub fn edit_key(&mut self, key: &str, ctrl: bool, shift: bool, alt: bool) -> Result<bool> {
        self.pump_edit()?;
        let Some(session) = self.editing.as_mut() else {
            return Ok(false);
        };
        if session.editing_key(key, shift) {
            return Ok(false);
        }
        if session.text.is_none()
            && key == "enter"
            && !session.editor.annotations().is_drawing_polyline()
        {
            self.finish_edit(true)?;
        } else if session.text.is_none() && key == "escape" {
            if session.dismiss_controls() {
                session.paint()?;
            } else {
                self.finish_edit(false)?;
            }
        } else if session.text.is_some()
            || ctrl && matches!(key, "z" | "y")
            || matches!(key, "delete" | "backspace" | "enter" | "escape" | "[" | "]")
        {
            session.key(key, ctrl, shift, alt)?;
        } else if let Some((id, _)) = settings::current()
            .keys()
            .iter()
            .find(|(id, k)| id.starts_with("tool_") && k.as_str() == key)
            && !ctrl
            && !alt
        {
            session.act(id.trim_start_matches("tool_"))?;
        }
        Ok(true)
    }
    fn finish_edit(&mut self, commit: bool) -> Result<()> {
        if let Some(mut session) = self.editing.take() {
            session.finish_input(commit);
            if commit && !session.editor.annotations().committed().is_empty() {
                let (w, h, rgba) = session
                    .editor
                    .crop("pin")
                    .context("pin annotation crop failed")?;
                let previous = &self.frame;
                self.frame = Arc::new(Capture {
                    output_name: previous.output_name.clone(),
                    identity: previous.identity,
                    logical_pos: previous.logical_pos,
                    scale: previous.scale,
                    transform: previous.transform,
                    logical_size: None,
                    width: w,
                    height: h,
                    rgba,
                });
                self.original = None;
                self.gray = false;
                self.invert = false;
            }
            if let Some(tx) = &self.updates {
                tx.force_send(canvas::Scene {
                    pin: Some(self.frame.clone()),
                    ..Default::default()
                })
                .map_err(|_| anyhow::anyhow!("pin closed"))?;
            }
        }
        Ok(())
    }
    pub fn copy(&self) -> Result<()> {
        copy(self.frame.width, self.frame.height, &self.frame.rgba)
    }
    pub fn save(&self) {
        save_dialog::save_pin(self.frame.width, self.frame.height, &self.frame.rgba);
    }
}

fn bounds(g: &DisplayGeometry) -> Bounds<Pixels> {
    Bounds::new(
        point(px(g.logical_pos.0 as f32), px(g.logical_pos.1 as f32)),
        geometry::size(px(g.logical_size.0), px(g.logical_size.1)),
    )
}
pub fn pin(spec: PinSpec, layout: Vec<DisplayGeometry>) -> Result<()> {
    let Some(scene) = pin::prepare(spec)?.into_scene()? else {
        return Ok(());
    };
    let first = Pin::new(scene.spec, &layout)?;
    #[cfg(target_os = "linux")]
    {
        let mut board = super::linux::Board::new()?;
        board.add(first)?;
        board.run(move |board| {
            if let Some(rx) = &scene.requests {
                while let Ok(req) = rx.try_recv() {
                    let outcome = match req.incoming {
                        pin::Incoming::Add(spec) => {
                            Pin::new(spec, &layout).and_then(|p| board.add(p))
                        }
                        pin::Incoming::Control(pin::ControlCommand::RestoreLast) => restore()
                            .and_then(|spec| Pin::new(spec, &layout))
                            .and_then(|p| board.add(p)),
                        pin::Incoming::Control(cmd) => {
                            board.control(cmd);
                            Ok(())
                        }
                    };
                    if req.reply.send(outcome.map_err(|e| e.to_string())).is_err() {
                        eprintln!("[shotori] pin client disconnected");
                    }
                }
            }
        });
        Ok(())
    }
    #[cfg(windows)]
    {
        super::windows::pin(first)
    }
    #[cfg(target_os = "macos")]
    {
        super::macos::pin(first)
    }
}

#[cfg(target_os = "linux")]
fn restore() -> Result<PinSpec> {
    let store = PinHistoryStore::default_store()?;
    let latest = store.latest().context("pin history empty")?;
    let (entry, rgba) = store.load_entry(&latest.id)?;
    let mut spec = PinSpec::new(entry.width, entry.height, rgba, entry.logical_bounds());
    spec.opacity = Some(entry.opacity);
    spec.history_id = Some(entry.id);
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pin_annotations_can_be_cancelled_or_applied_without_changing_dimensions() -> Result<()> {
        let pixels = [32, 60, 92, 255].repeat(480 * 300);
        let mut spec = PinSpec::new(
            480,
            300,
            pixels.clone(),
            Bounds::new(point(px(0.), px(0.)), geometry::size(px(480.), px(300.))),
        );
        spec.history_id = Some("test".into());
        let mut pin = Pin::new(
            spec,
            &[DisplayGeometry {
                output_name: "a".into(),
                identity: OutputIdentity::Native,
                logical_pos: (0, 0),
                logical_size: (1024., 768.),
                display_scale: 1.,
            }],
        )?;
        let (_root, _commands) = pin.attach();
        for key in ["escape", "enter"] {
            pin.apply(Command::Annotate(480., 300.))?;
            pin.pointer(Input::Press, 70., 50.)?;
            pin.pointer(Input::Motion, 180., 110.)?;
            pin.pointer(Input::Release, 180., 110.)?;
            pin.edit_key(key, false, false, false)?;
            assert!(pin.editing.is_none());
            assert_eq!(pin.frame.rgba == pixels, key == "escape");
            assert_eq!((pin.frame.width, pin.frame.height), (480, 300));
        }
        Ok(())
    }
    #[test]
    fn pin_rotates_unfiltered_pixels_and_restores_original_colors() -> Result<()> {
        let original = vec![255, 0, 0, 255, 10, 20, 30, 128];
        let mut spec = PinSpec::new(
            2,
            1,
            original.clone(),
            Bounds::new(point(px(0.), px(0.)), geometry::size(px(2.), px(1.))),
        );
        spec.history_id = Some("test".into());
        let mut pin = Pin::new(
            spec,
            &[DisplayGeometry {
                output_name: "a".into(),
                identity: OutputIdentity::Native,
                logical_pos: (0, 0),
                logical_size: (1024., 768.),
                display_scale: 1.,
            }],
        )?;
        pin.apply(Command::Gray)?;
        assert_ne!(pin.frame.rgba, original);
        assert_eq!(pin.apply(Command::RotateRight)?, WindowChange::Swap);
        assert_eq!((pin.frame.width, pin.frame.height), (1, 2));
        pin.apply(Command::Invert)?;
        pin.apply(Command::Gray)?;
        pin.apply(Command::RotateLeft)?;
        pin.apply(Command::Invert)?;
        assert_eq!(pin.frame.rgba, original);
        assert!(pin.original.is_none());
        Ok(())
    }
}

//! Preserve the desktop pin protocol and durable history across native hosts.
mod manager;
pub(super) mod popup;
use super::*;
use desktop::pin::{self, PinSpec};
use manager::{Membership, PinManager};
use model::pin_history::{NewPinRecord, PinHistoryStore};
use platform::capture::{DisplayGeometry, OutputIdentity};
#[derive(Clone, Copy, Debug)]
pub(super) enum Command {
    Annotate,
    Paste,
    Restore,
    Ocr,
    SetupFinished,
    Qr,
    CopyClose,
    Collapse,
    Opacity(i16),
    Nudge(i32, i32),
    Ghost,
    UnlockOne,
    #[cfg(target_os = "linux")]
    Unlock,
    Menu(Option<(f32, f32)>),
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
    Setup(bool),
    Edit,
    Menu(Option<(f32, f32)>),
    None,
    Resize(geometry::Size<Pixels>),
    Move(i32, i32),
    Alpha,
    Input,
    Swap,
    Reset,
    Close,
}
pub const CHIP: i32 = 18;

fn stepped_opacity(current: u8, delta: i16) -> u8 {
    i16::from(current).saturating_add(delta).clamp(20, 100) as u8
}

/// Pin-window history shortcut: Option+H on macOS because ⌘H is
/// AppKit's Hide command (same convention as the overlay's Option exits).
pub(super) fn history_chord() -> &'static str {
    if cfg!(target_os = "macos") {
        "alt-h"
    } else {
        "ctrl-h"
    }
}
pub struct Pin {
    pub menu: bool,
    #[cfg(not(target_os = "linux"))]
    pub recognition: popup::Recognition,
    commands: Option<async_channel::WeakSender<Command>>,
    pub(super) setting_up: bool,
    pub collapsed: Option<model::pin::CollapsedPin>,
    pub ghost: bool,
    history_id: Option<String>,
    label: Option<String>,
    pub editing: Option<Session>,
    pub placement: Option<Bounds<Pixels>>,
    gray: bool,
    invert: bool,
    original: Option<Vec<u8>>,
    member: Membership,
    #[cfg(any(not(target_os = "linux"), test))]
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
    pub fn new(spec: &mut PinSpec, layout: &[DisplayGeometry]) -> Result<Self> {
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
        let frame = Arc::new(Capture {
            output_name: target.output_name.clone(),
            logical_pos: target.logical_pos,
            scale: target.display_scale,
            identity: OutputIdentity::Native,
            logical_size: None,
            transform: pixels::Transform::Normal,
            width: spec.w,
            height: spec.h,
            rgba: std::mem::take(&mut spec.rgba),
        });
        Ok(Self {
            menu: false,
            #[cfg(not(target_os = "linux"))]
            recognition: Default::default(),
            collapsed: None,
            ghost: false,
            history_id: spec.history_id.clone(),
            label: spec.label.clone(),
            editing: None,
            placement: None,
            gray: false,
            invert: false,
            original: None,
            member: Default::default(),
            #[cfg(any(not(target_os = "linux"), test))]
            updates: None,
            commands: None,
            setting_up: false,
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
    // Only publish a history entry after the native host has a surface.
    // Otherwise a failed attempt followed by Retry creates two entries.
    pub(super) fn record_history(&mut self) {
        let limit = settings::current().pin().max_history;
        if self.history_id.is_some() || limit == 0 {
            return;
        }
        let record = NewPinRecord {
            width: self.frame.width,
            height: self.frame.height,
            rgba: &self.frame.rgba,
            rect: self.rect,
            opacity: self.opacity,
            label: self.label.take(),
        };
        match PinHistoryStore::default_store().and_then(|store| store.record(record, limit)) {
            Ok(entry) => self.history_id = entry.map(|e| e.id),
            Err(error) => eprintln!("[shotori] pin history: {error:#}"),
        }
    }

    #[cfg(target_os = "linux")]
    pub fn history_id(&self) -> Option<&str> {
        self.history_id.as_deref()
    }

    #[cfg(target_os = "linux")]
    pub fn close_snapshot(&mut self, local: Bounds<Pixels>, retain: bool) -> Option<PinSpec> {
        self.rect = local;
        self.rect.origin += point(
            px(self.target.logical_pos.0 as f32),
            px(self.target.logical_pos.1 as f32),
        );
        if let Some(saved) = self.collapsed {
            self.rect.size = saved.expanded_size;
        }
        self.persist(false);
        if !retain {
            return None;
        }
        let mut spec = PinSpec::new(
            self.frame.width,
            self.frame.height,
            self.frame.rgba.clone(),
            self.rect,
        );
        spec.opacity = Some(self.opacity);
        spec.history_id = self.history_id.clone();
        spec.label = self.label.clone();
        Some(spec)
    }
    pub fn connect(
        &mut self,
    ) -> (
        async_channel::Receiver<Command>,
        async_channel::Sender<Command>,
    ) {
        let (actions, inbox) = async_channel::unbounded();
        self.commands = Some(actions.downgrade());
        (inbox, actions)
    }

    #[cfg(any(not(target_os = "linux"), test))]
    pub fn attach(
        &mut self,
    ) -> (
        nsh_core::element::Root,
        async_channel::Receiver<Command>,
        async_channel::Sender<Command>,
    ) {
        let (tx, rx) = async_channel::bounded(1);
        self.updates = Some(tx);
        let (inbox, actions) = self.connect();
        (
            canvas::pin(
                self.frame.clone(),
                rx,
                canvas::PinControls::Image(actions.clone()),
            ),
            inbox,
            actions,
        )
    }

    pub fn subscribe(&mut self) -> async_channel::Receiver<Option<String>> {
        self.member.subscribe()
    }

    pub(super) fn badge(&self, label: String) {
        if self.menu {
            return;
        }
        self.member.notify(Some(label));
    }
    pub fn dismiss_badge(&self) {
        self.member.notify(None);
    }
    pub fn opacity_badge(&self) {
        self.badge(format!("{}%", self.opacity));
    }
    #[cfg(not(target_os = "linux"))]
    pub fn zoom(&self, width: f32, lines: f32) -> f32 {
        let base = f32::from(self.rect.size.width).max(1.);
        let step = 1. + f32::from(settings::current().pin().zoom_step.clamp(5, 50)) / 100.;
        let ratio = (width / base * step.powf(lines)).clamp(0.05, 24.);
        let target = (ratio * base).clamp(1., 8192.);
        self.badge(format!("{:.0}%", target * 100. / base));
        target / width.max(1.)
    }
    fn persist(&self, raster: bool) {
        if let Some(id) = &self.history_id
            && let Err(e) = PinHistoryStore::default_store().and_then(|store| {
                store.update_entry(
                    id,
                    self.rect,
                    self.opacity,
                    raster.then_some((self.frame.width, self.frame.height, &self.frame.rgba)),
                )
            })
        {
            eprintln!("[shotori] update pin history: {e:#}");
        }
    }
    pub fn shortcut(&self, key: &str, ctrl: bool, shift: bool, alt: bool) -> Option<Command> {
        use Command::*;
        if self.menu || self.editing.is_some() {
            return None;
        }
        // macOS rides the exit/history family on Option because the
        // Command forms belong to AppKit menus (⌘O Open, ⌘P Print, ⌘Q
        // Quit, ⌘H Hide); this mirrors the overlay's Option defaults.
        #[cfg(target_os = "macos")]
        if alt {
            if ctrl || shift {
                return None;
            }
            return match key {
                "h" => Some(History),
                "o" => Some(Ocr),
                "q" => Some(Qr),
                _ => None,
            };
        }
        #[cfg(not(target_os = "macos"))]
        if alt {
            return None;
        }
        let step = if shift { 10 } else { 1 };
        Some(match (ctrl, shift, key) {
            (true, true, "t") => Restore,
            (false, _, "left") => Nudge(-step, 0),
            (false, _, "right") => Nudge(step, 0),
            (false, _, "up") => Nudge(0, -step),
            (false, _, "down") => Nudge(0, step),
            (false, true, "r") => RotateLeft,
            (_, true, _) => return None,
            (true, _, "c") => Copy,
            (true, _, "s") => Save,
            (true, _, "v") => Paste,
            #[cfg(not(target_os = "macos"))]
            (true, _, "h") => History,
            #[cfg(not(target_os = "macos"))]
            (true, _, "o") => Ocr,
            #[cfg(not(target_os = "macos"))]
            (true, _, "q") => Qr,
            (_, _, "0") => Reset,
            (_, _, "l") => Ghost,
            (true, _, _) => return None,
            (_, _, "escape" | "delete" | "backspace") => Close,
            (_, _, "t") => Collapse,
            (_, _, "r") => RotateRight,
            (_, _, "g") => Gray,
            (_, _, "i") => Invert,
            (_, _, "h") => FlipH,
            (_, _, "v") => FlipV,
            (_, _, "bracketleft" | "[") => Opacity(-10),
            (_, _, "bracketright" | "]") => Opacity(10),
            (_, _, "a" | "space" | " ") => Annotate,
            _ => return None,
        })
    }
    pub fn double_click(&self) -> Option<Command> {
        use settings::PinDoubleClick::*;
        Some(match settings::current().pin().double_click {
            None => return Option::None,
            Close => Command::Close,
            CopyAndClose => Command::CopyClose,
            ResetZoom => Command::Reset,
            Collapse => Command::Collapse,
        })
    }
    pub fn display_frame(&self) -> Arc<Capture> {
        if self.collapsed.is_some() {
            let f = &self.frame;
            let (width, height, rgba) = model::pin::center_square_crop(f.width, f.height, &f.rgba);
            Arc::new(Capture {
                output_name: f.output_name.clone(),
                identity: f.identity,
                logical_pos: f.logical_pos,
                scale: f.scale,
                transform: f.transform,
                logical_size: None,
                width,
                height,
                rgba,
            })
        } else {
            self.frame.clone()
        }
    }
    fn refresh(&self) -> Result<()> {
        #[cfg(any(not(target_os = "linux"), test))]
        if let Some(tx) = &self.updates {
            let pin = self.display_frame();
            tx.force_send(canvas::Scene {
                pin: Some(pin),
                ghost: self.ghost,
                ..Default::default()
            })
            .map_err(|_| anyhow::anyhow!("pin closed"))?;
        }
        Ok(())
    }
    #[cfg(any(not(target_os = "linux"), test))]
    pub fn apply(&mut self, cmd: Command) -> Result<WindowChange> {
        self.apply_at(cmd, self.rect)
    }

    pub fn apply_at(&mut self, cmd: Command, _rect: Bounds<Pixels>) -> Result<WindowChange> {
        use Command::*;
        use model::pin::*;
        if matches!(
            cmd,
            Annotate | Nudge(..) | Reset | Collapse | RotateLeft | RotateRight | Menu(Some(_))
        ) {
            self.dismiss_badge();
        }
        match cmd {
            Menu(at) => {
                if at.is_some() && (self.menu || self.editing.is_some() || self.ghost) {
                    return Ok(WindowChange::None);
                }
                self.menu = at.is_some();
                return Ok(WindowChange::Menu(at));
            }
            Paste => launcher::launch_detached_args(&["pin", "--clipboard"]),
            Restore => launcher::launch_detached_args(&["pin", "--restore"]),
            SetupFinished => {
                self.setting_up = false;
                return Ok(WindowChange::Setup(false));
            }
            Ocr if self.setting_up => return Ok(WindowChange::None),
            Ocr | Qr => {
                let needs_setup = matches!(cmd, Ocr) && ocr_service::components_missing();
                let resume = if needs_setup {
                    Some(
                        self.commands
                            .as_ref()
                            .context("missing pin command queue")?
                            .clone(),
                    )
                } else {
                    None
                };
                let frame = self.frame.clone();
                #[cfg(target_os = "linux")]
                let output = self.target.output_name.clone();
                #[cfg(not(target_os = "linux"))]
                let progress = matches!(cmd, Ocr).then(|| self.recognition.start());
                std::thread::Builder::new()
                    .name("pin-recognition".into())
                    .spawn(move || {
                        let (w, h) = (frame.width, frame.height);
                        if matches!(cmd, Ocr) {
                            if let Some(resume) = resume {
                                // Retain the frame here. Only the setup request crosses processes.
                                let setup = std::env::current_exe().and_then(|exe| {
                                    std::process::Command::new(exe)
                                        .arg(crate::panels::OCR_SETUP_ARG)
                                        .status()
                                });
                                let Some(tx) = resume.upgrade() else { return };
                                if tx.try_send(SetupFinished).is_err() {
                                    return;
                                }
                                match setup {
                                    Ok(status) if status.success() => {}
                                    Ok(status) if status.code() == Some(2) => return,
                                    other => {
                                        ocr_service::deliver_text(
                                            w,
                                            h,
                                            Err(anyhow::anyhow!("OCR setup failed: {other:?}")),
                                        );
                                        return;
                                    }
                                }
                            }
                            let result = {
                                #[cfg(target_os = "linux")]
                                let _progress = crate::linux::ocr_osd::pin_progress(output, _rect);
                                #[cfg(not(target_os = "linux"))]
                                let _progress = progress;
                                ocr_service::run_ocr(&frame.rgba, w, h)
                            };
                            ocr_service::deliver_text(w, h, result);
                        } else if let Err(e) = qr::scan_qr(&frame.rgba, w, h).and_then(|payloads| {
                            if payloads.is_empty() {
                                notification::send(
                                    &i18n::t!("notify.qr.empty.title"),
                                    &i18n::t!("notify.qr.empty.body"),
                                );
                            } else {
                                let text = qr::join_payloads(&payloads);
                                clipboard::copy_text(text.clone())?;
                                notification::qr_copied(
                                    &text,
                                    &notification::preview_snippet(&text),
                                );
                            }
                            Ok(())
                        }) {
                            eprintln!("[shotori] pin QR: {e:#}");
                        }
                    })?;
                if needs_setup {
                    self.setting_up = true;
                    self.dismiss_badge();
                    return Ok(WindowChange::Setup(true));
                }
            }
            Copy | CopyClose => return Ok(self.copy_result(matches!(cmd, CopyClose), self.copy())),
            Nudge(x, y) => return Ok(WindowChange::Move(x, y)),
            Opacity(d) => {
                self.opacity = stepped_opacity(self.opacity, d);
                self.opacity_badge();
                self.persist(false);
                return Ok(WindowChange::Alpha);
            }
            #[cfg(target_os = "linux")]
            Unlock => launcher::launch_detached_args(&["pin", "--unlock"]),
            // A global unlock can land between pressing and releasing the chip.
            UnlockOne if !self.ghost => return Ok(WindowChange::None),
            Ghost | UnlockOne => {
                self.ghost = !self.ghost;
                self.badge(
                    if self.ghost {
                        i18n::t!("pin.hud.ghost_on")
                    } else {
                        i18n::t!("pin.hud.ghost_off")
                    }
                    .into_owned(),
                );
                self.refresh()?;
                return Ok(WindowChange::Input);
            }
            Collapse => {
                let size = if let Some(saved) = self.collapsed.take() {
                    saved.expanded_size
                } else {
                    let (thumb, saved) = collapse_bounds(self.rect, &[bounds(&self.target)]);
                    self.collapsed = Some(saved);
                    thumb.size
                };
                self.refresh()?;
                return Ok(WindowChange::Resize(size));
            }
            Annotate if !self.ghost && self.editing.is_none() => return Ok(WindowChange::Edit),
            Annotate => {}
            Save => self.save(),
            History => launcher::launch_detached_args(&["pin", "--history"]),
            Close => return Ok(WindowChange::Close),
            Reset => {
                self.collapsed = None;
                self.refresh()?;
                return Ok(WindowChange::Reset);
            }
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

                let label = match cmd {
                    RotateLeft => "90° ↺".into(),
                    RotateRight => "90° ↻".into(),
                    FlipH => i18n::t!("pin.hud.flipped_h"),
                    FlipV => i18n::t!("pin.hud.flipped_v"),
                    Gray if self.gray => i18n::t!("pin.hud.grayscale_on"),
                    Gray => i18n::t!("pin.hud.grayscale_off"),
                    _ if self.invert => i18n::t!("pin.hud.invert_on"),
                    _ => i18n::t!("pin.hud.invert_off"),
                };
                self.badge(label.into_owned());
                if matches!(cmd, RotateLeft | RotateRight) {
                    std::mem::swap(&mut self.rect.size.width, &mut self.rect.size.height);
                    self.persist(true);
                    if let Some(saved) = &mut self.collapsed {
                        std::mem::swap(
                            &mut saved.expanded_size.width,
                            &mut saved.expanded_size.height,
                        );
                    } else {
                        self.refresh()?;
                        return Ok(WindowChange::Swap);
                    }
                } else {
                    self.persist(true);
                }
                self.refresh()?;
            }
        }
        Ok(WindowChange::None)
    }
    pub fn begin_edit(
        &mut self,
        mut rect: Bounds<Pixels>,
        screen: geometry::Size<Pixels>,
        density: f32,
    ) -> Result<nsh_core::element::Root> {
        ensure!(
            self.editing.is_none() && !self.ghost,
            "pin cannot be edited"
        );
        if let Some(saved) = self.collapsed {
            rect.size = saved.expanded_size;
        }
        let (editor, preview) = ScreenshotSession::pin_layer(&self.frame, rect, screen, density)?;
        let (tx, rx) = async_channel::bounded(1);
        let out = Output {
            #[cfg(target_os = "linux")]
            ime: None,
            name: "pin".into(),
            geometry: platform::capture::DisplayGeometry::from(self.frame.as_ref()),
            tx,
            scale: density,
            bar: None,
        };
        let mut session = Session::with_outputs(editor, vec![out]);
        session.controls.pin = true;
        session.act("rectangle")?;
        self.placement = None;
        self.editing = Some(session);
        Ok(canvas::pin(preview, rx, canvas::PinControls::Editor))
    }
    pub fn pointer(&mut self, input: Input, x: f32, y: f32) -> Result<bool> {
        self.pump_edit()?;
        let Some(session) = self.editing.as_mut() else {
            return Ok(false);
        };
        if session.route_control(0, &input, x, y) {
            return Ok(false);
        }
        if matches!(input, Input::Right) && settings::current().capture().right_click_cancel {
            return self.edit_key("escape", false, false, false);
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
        let modified = ctrl || shift || alt;
        if session.forward_key(key, modified) {
            return Ok(false);
        }
        if !modified
            && session.text.is_none()
            && key == "enter"
            && !session.editor.annotations().is_drawing_polyline()
        {
            self.finish_edit(true)?;
        } else if !modified && session.text.is_none() && key == "escape" {
            if session.dismiss_controls() {
                session.paint()?;
            } else {
                self.finish_edit(false)?;
            }
        } else {
            session.key(key, ctrl, shift, alt)?;
        }
        Ok(true)
    }
    pub fn finish_edit(&mut self, commit: bool) -> Result<()> {
        let Some(session) = self.editing.as_mut() else {
            return Ok(());
        };
        session.finish_input(commit);
        if commit && !session.editor.annotations().committed().is_empty() {
            // Finish all fallible raster work before releasing the editable session.
            let crop = match session.editor.render_pin(&self.frame) {
                Ok(crop) => crop,
                Err(err) => {
                    eprintln!("[shotori] cannot apply pin annotations: {err:#}");
                    return session.paint();
                }
            };
            let old = session.editor.pin_anchor().context("missing pin anchor")?;
            let zoom = f32::from(old.size.width) / f32::from(self.rect.size.width).max(1.);
            let previous = &self.frame;
            self.rect.origin = crop.bounds.origin
                + point(
                    px(self.target.logical_pos.0 as f32),
                    px(self.target.logical_pos.1 as f32),
                );
            self.rect.size.width += (crop.bounds.size.width - old.size.width) / zoom;
            self.rect.size.height += (crop.bounds.size.height - old.size.height) / zoom;
            self.placement = Some(crop.bounds);
            self.frame = Arc::new(Capture {
                output_name: previous.output_name.clone(),
                identity: previous.identity,
                logical_pos: previous.logical_pos,
                scale: previous.scale,
                transform: previous.transform,
                logical_size: None,
                width: crop.width,
                height: crop.height,
                rgba: crop.rgba,
            });
            self.collapsed = None;
            self.original = None;
            self.gray = false;
            self.invert = false;
            self.persist(true);
        }
        self.editing = None;
        self.refresh()
    }
    fn copy_result(&self, close: bool, result: Result<()>) -> WindowChange {
        match result {
            Ok(()) if close => return WindowChange::Close,
            Ok(()) => self.badge(i18n::t!("pin.hud.copied").into_owned()),
            Err(error) if self.menu => delivery::copy_failed(&error),
            Err(error) => {
                eprintln!("[shotori] pin copy: {error:#}");
                self.badge(i18n::t!("common.hud_copy_failed").into_owned());
            }
        }
        WindowChange::None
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
    pin_with_ready(spec, layout, || {})
}

/// The Linux pin owner may run indefinitely. Release any capture draft
/// only after forwarding succeeded or the new board accepted its first pin.
pub fn pin_with_ready(
    mut spec: PinSpec,
    layout: Vec<DisplayGeometry>,
    ready: impl FnOnce(),
) -> Result<()> {
    offer(&mut spec, layout, ready)
}

pub(super) fn offer(
    spec: &mut PinSpec,
    layout: Vec<DisplayGeometry>,
    ready: impl FnOnce(),
) -> Result<()> {
    let Some(_scene) = pin::prepare(spec)?.into_scene()? else {
        ready();
        return Ok(());
    };
    #[cfg(target_os = "macos")]
    crate::macos::refresh_appearance();
    let mut manager = PinManager::new(layout);
    let first = manager.open(spec)?;
    present(spec, first, ready, |first, accepted| {
        #[cfg(target_os = "linux")]
        {
            let mut board = super::linux::Board::new()?;
            board.add(first)?;
            accepted();
            board.run(move |board| {
                if let Some(rx) = &_scene.requests {
                    while let Ok(req) = rx.try_recv() {
                        let outcome = match req.incoming {
                            pin::Incoming::Add(mut spec) => {
                                manager.open(&mut spec).and_then(|p| board.add(p))
                            }
                            pin::Incoming::Control(pin::ControlCommand::RestoreLast) => board
                                .restore()
                                .and_then(|mut spec| manager.open(&mut spec))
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
            super::windows::pin(first, accepted)
        }
        #[cfg(target_os = "macos")]
        {
            super::macos::pin(first, accepted)
        }
    })
}

// Keep a handle to the same allocation until the first pin is visible.
// The resident event loop can outlive the entire scroll session. Once
// accepted, a later host error must never replay a delivered pin.
fn present(
    spec: &mut PinSpec,
    first: Pin,
    ready: impl FnOnce(),
    show: impl FnOnce(Pin, &mut dyn FnMut()) -> Result<()>,
) -> Result<()> {
    let mut pending = Some((first.frame.clone(), ready));
    let result = show(first, &mut || {
        if let Some((frame, ready)) = pending.take() {
            drop(frame);
            ready();
        }
    });
    if let Some((frame, _)) = pending {
        spec.rgba = match Arc::try_unwrap(frame) {
            Ok(frame) => frame.rgba,
            Err(frame) => frame.rgba.clone(),
        };
        result?;
        anyhow::bail!("pin closed before acceptance");
    }
    result
}

#[cfg(target_os = "linux")]
pub fn restore(active: impl Fn(&str) -> bool) -> Result<PinSpec> {
    let store = PinHistoryStore::default_store()?;
    let (entry, rgba) = store
        .load_first(|id| !active(id))?
        .context("no closed pin")?;
    let mut spec = PinSpec::new(entry.width, entry.height, rgba, entry.logical_bounds());
    spec.opacity = Some(entry.opacity);
    spec.history_id = Some(entry.id);
    Ok(spec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_setup_returns_the_original_allocation_only_before_acceptance() -> Result<()> {
        let display = DisplayGeometry {
            output_name: "test".into(),
            identity: OutputIdentity::Native,
            logical_pos: (0, 0),
            logical_size: (400., 300.),
            display_scale: 1.,
        };
        let mut spec = PinSpec::new(2, 1, vec![7; 8], bounds(&display));
        let pixels = spec.rgba.as_ptr();
        let mut manager = PinManager::new(vec![display]);
        assert!(Pin::new(&mut spec, &[]).is_err());
        assert_eq!(spec.rgba.as_ptr(), pixels);
        let first = manager.open(&mut spec)?;
        let mut accepted = false;
        let failed = present(
            &mut spec,
            first,
            || accepted = true,
            |pin, _| {
                assert_eq!(pin.frame.rgba.as_ptr(), pixels);
                anyhow::bail!("disconnected before showing")
            },
        );
        assert!(failed.is_err() && !accepted);
        assert_eq!(spec.rgba.as_ptr(), pixels);
        assert_eq!(spec.rgba, [7; 8]);

        let retry = manager.open(&mut spec)?;
        let failed = present(
            &mut spec,
            retry,
            || accepted = true,
            |pin, ready| {
                ready();
                assert_eq!(Arc::strong_count(&pin.frame), 1);
                anyhow::bail!("host stopped after showing")
            },
        );
        assert!(failed.is_err() && accepted);
        assert!(spec.rgba.is_empty());
        Ok(())
    }

    #[test]
    fn pin_edit_distinguishes_shifted_tools_and_only_plain_enter_accepts() -> Result<()> {
        let mut spec = PinSpec::new(
            160,
            100,
            vec![255; 160 * 100 * 4],
            Bounds::new(point(px(0.), px(0.)), geometry::size(px(160.), px(100.))),
        );
        spec.history_id = Some("fixture".into());
        let mut pin = Pin::new(
            &mut spec,
            &[DisplayGeometry {
                output_name: "a".into(),
                identity: OutputIdentity::Native,
                logical_pos: (0, 0),
                logical_size: (1024., 768.),
                display_scale: 1.,
            }],
        )?;
        pin.history_id = None;
        let (_root, _commands, _tx) = pin.attach();
        let _layer = pin.begin_edit(pin.rect, geometry::size(px(1024.), px(768.)), 1.)?;
        for (key, shift, expected) in [
            ("h", true, ShapeKind::Spotlight),
            ("h", false, ShapeKind::Highlighter),
        ] {
            pin.edit_key(key, false, shift, false)?;
            assert_eq!(
                pin.editing.as_ref().unwrap().editor.annotations().tool(),
                Some(expected)
            );
        }
        pin.edit_key("enter", true, false, false)?;
        pin.edit_key("escape", false, false, true)?;
        assert!(pin.editing.is_some());
        pin.edit_key("enter", false, false, false)?;
        assert!(pin.editing.is_none());
        Ok(())
    }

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
            &mut spec,
            &[DisplayGeometry {
                output_name: "a".into(),
                identity: OutputIdentity::Native,
                logical_pos: (0, 0),
                logical_size: (1024., 768.),
                display_scale: 1.,
            }],
        )?;
        pin.history_id = None;
        let (_root, _commands, _tx) = pin.attach();
        for key in ["escape", "enter"] {
            let _layer = pin.begin_edit(pin.rect, geometry::size(px(1024.), px(768.)), 1.)?;
            pin.pointer(Input::Press, 70., 50.)?;
            pin.pointer(Input::Motion, 180., 110.)?;
            pin.pointer(Input::Release, 180., 110.)?;
            pin.edit_key(key, false, false, false)?;
            assert!(pin.editing.is_none());
            assert_eq!(pin.frame.rgba == pixels, key == "escape");
            assert_eq!((pin.frame.width, pin.frame.height), (480, 300));
        }
        // A second edit after moving and shrinking to 50% must retain
        // source resolution and preserve ink on the new transparent margin.
        let anchor = Bounds::new(
            point(px(200.), px(180.)),
            geometry::size(px(240.), px(150.)),
        );
        let _layer = pin.begin_edit(anchor, geometry::size(px(1024.), px(768.)), 1.)?;
        pin.pointer(Input::Press, 120., 200.)?;
        pin.pointer(Input::Motion, 280., 260.)?;
        pin.pointer(Input::Release, 280., 260.)?;
        pin.edit_key("enter", false, false, false)?;
        let placed = pin.placement.context("missing expanded placement")?;
        assert_eq!(placed.left(), px(120.));
        assert_eq!(placed.right(), anchor.right());
        assert_eq!((pin.frame.width, pin.frame.height), (640, 300));
        assert_eq!(pin.frame.rgba[3], 0);
        assert!(
            pin.frame
                .rgba
                .as_chunks::<2560>()
                .0
                .iter()
                .any(|row| row[80 * 4 + 3] > 0)
        );
        assert_eq!(&pin.frame.rgba[160 * 4..161 * 4], &pixels[..4]);
        Ok(())
    }
    #[test]
    fn failed_copy_and_close_keeps_pin_retryable() -> Result<()> {
        let mut spec = PinSpec::new(
            1,
            1,
            vec![0, 0, 0, 255],
            Bounds::new(point(px(0.), px(0.)), geometry::size(px(1.), px(1.))),
        );
        spec.history_id = Some("fixture".into());
        let mut pin = Pin::new(
            &mut spec,
            &[DisplayGeometry {
                output_name: "a".into(),
                identity: OutputIdentity::Native,
                logical_pos: (0, 0),
                logical_size: (1024., 768.),
                display_scale: 1.,
            }],
        )?;
        let badge = pin.subscribe();
        for close in [false, true] {
            assert_eq!(
                pin.copy_result(close, Err(anyhow::anyhow!("clipboard busy"))),
                WindowChange::None
            );
            assert_eq!(
                badge.try_recv()?.as_deref(),
                Some(i18n::t!("common.hud_copy_failed").as_ref())
            );
        }
        assert_eq!(pin.copy_result(true, Ok(())), WindowChange::Close);
        assert_eq!(pin.frame.rgba, [0, 0, 0, 255]);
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
            &mut spec,
            &[DisplayGeometry {
                output_name: "a".into(),
                identity: OutputIdentity::Native,
                logical_pos: (0, 0),
                logical_size: (1024., 768.),
                display_scale: 1.,
            }],
        )?;
        pin.history_id = None;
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

    #[test]
    fn collapsed_pin_keeps_pixels_and_rotates_expanded_size() -> Result<()> {
        let original = [20, 50, 60, 255].repeat(240 * 120);
        let mut spec = PinSpec::new(
            240,
            120,
            original.clone(),
            Bounds::new(point(px(0.), px(0.)), geometry::size(px(120.), px(60.))),
        );
        spec.history_id = Some("test".into());
        let mut pin = Pin::new(
            &mut spec,
            &[DisplayGeometry {
                output_name: "a".into(),
                identity: OutputIdentity::Native,
                logical_pos: (0, 0),
                logical_size: (400., 300.),
                display_scale: 2.,
            }],
        )?;
        pin.history_id = None;
        let (_root, _rx, _tx) = pin.attach();
        let shortcut =
            |p: &Pin, key, shift| p.shortcut(key, false, shift, false).context("unbound");
        let cmd = shortcut(&pin, "t", false)?;
        assert_eq!(
            pin.apply(cmd)?,
            WindowChange::Resize(geometry::size(px(56.), px(56.)))
        );
        assert_eq!(pin.frame.rgba, original);
        assert_eq!(pin.apply(shortcut(&pin, "r", true)?)?, WindowChange::None);
        assert_eq!(
            pin.apply(cmd)?,
            WindowChange::Resize(geometry::size(px(60.), px(120.)))
        );
        assert_eq!(
            pin.apply(shortcut(&pin, "left", true)?)?,
            WindowChange::Move(-10, 0)
        );
        assert_eq!(pin.apply(shortcut(&pin, "l", false)?)?, WindowChange::Input);
        assert!(pin.ghost);
        assert_eq!(pin.apply(Command::UnlockOne)?, WindowChange::Input);
        assert_eq!(pin.apply(Command::UnlockOne)?, WindowChange::None);
        assert!(!pin.ghost);
        pin.apply(Command::Opacity(-120))?;
        assert_eq!(pin.opacity, 20);
        pin.apply(Command::Menu(Some((1., 1.))))?;
        assert!(shortcut(&pin, "escape", false).is_err());
        assert!(shortcut(&pin, "left", false).is_err());
        pin.apply(Command::Menu(None))?;
        assert!(matches!(shortcut(&pin, "escape", false)?, Command::Close));
        assert!(matches!(
            shortcut(&pin, "left", false)?,
            Command::Nudge(-1, 0)
        ));
        Ok(())
    }

    #[test]
    fn exit_and_history_keys_ride_option_on_macos() -> Result<()> {
        let pixels = [1, 2, 3, 255].repeat(2);
        let mut spec = PinSpec::new(
            2,
            1,
            pixels,
            Bounds::new(point(px(0.), px(0.)), geometry::size(px(2.), px(1.))),
        );
        spec.history_id = Some("test".into());
        let mut pin = Pin::new(
            &mut spec,
            &[DisplayGeometry {
                output_name: "a".into(),
                identity: OutputIdentity::Native,
                logical_pos: (0, 0),
                logical_size: (2., 1.),
                display_scale: 1.,
            }],
        )?;
        pin.history_id = None;
        #[cfg(target_os = "macos")]
        {
            assert!(matches!(
                pin.shortcut("h", false, false, true),
                Some(Command::History)
            ));
            assert!(matches!(
                pin.shortcut("o", false, false, true),
                Some(Command::Ocr)
            ));
            assert!(matches!(
                pin.shortcut("q", false, false, true),
                Some(Command::Qr)
            ));
            for key in ["h", "o", "q", "p"] {
                assert!(
                    pin.shortcut(key, true, false, false).is_none(),
                    "{key}: Command must not fire"
                );
            }
            assert_eq!(history_chord(), "alt-h");
        }
        #[cfg(not(target_os = "macos"))]
        {
            assert!(matches!(
                pin.shortcut("h", true, false, false),
                Some(Command::History)
            ));
            assert!(matches!(
                pin.shortcut("o", true, false, false),
                Some(Command::Ocr)
            ));
            assert!(matches!(
                pin.shortcut("q", true, false, false),
                Some(Command::Qr)
            ));
            for key in ["h", "o", "q"] {
                assert!(
                    pin.shortcut(key, false, false, true).is_none(),
                    "{key}: Option must not fire"
                );
            }
            assert_eq!(history_chord(), "ctrl-h");
        }
        Ok(())
    }
}

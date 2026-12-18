//! Preserve the desktop pin protocol and durable history across native hosts.
use super::*;
use desktop::pin::{self, PinSpec};
use model::pin_history::{NewPinRecord, PinHistoryStore};
use platform::capture::{DisplayGeometry, OutputIdentity};
pub struct Pin {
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

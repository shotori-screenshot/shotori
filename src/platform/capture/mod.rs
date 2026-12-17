//! # Screen capture library: a multi-output wrapper over the Wayland backend
//!
//! Submodules:
//! - [`pixels`]: pure pixel processing (format conversion / transform
//!   rotation), unit-tested
//! - `wayland`: the wlr-screencopy event state machine
//!
//! One-shot synchronous capture: ~15ms for a single output, ~350ms for
//! three on Linux (including encoding). The backend runs on a dedicated
//! Wayland connection and does not interfere with gpui's.

mod pixels;

// Re-exported at crate level for the microbenchmark harness (`--bench`)
pub(crate) use pixels::convert_to_rgba;
pub(crate) use pixels::shm_bytes_per_pixel;
pub(crate) use pixels::{rotate_clockwise, rotate_rgba, transpose_rgba};

mod wayland;

/// Output orientation, platform-neutral (converted from
/// `wl_output::Transform`)
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Transform {
    #[default]
    Normal,
    Rot90,
    Rot180,
    Rot270,
    Flipped,
    Flipped90,
    Flipped180,
    Flipped270,
}

impl Transform {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Rot90 => "90",
            Self::Rot180 => "180",
            Self::Rot270 => "270",
            Self::Flipped => "flipped",
            Self::Flipped90 => "flipped-90",
            Self::Flipped180 => "flipped-180",
            Self::Flipped270 => "flipped-270",
        }
    }
}

/// Lightweight output metadata queried from `wl_output` + `zxdg_output_v1`
/// without copying any framebuffers (`shotori outputs`, `shotori pin <FILE>`).
#[derive(Clone, Debug, PartialEq)]
pub struct OutputInfo {
    pub name: String,
    pub description: String,
    pub make: String,
    pub model: String,
    pub logical_pos: (i32, i32),
    /// Physical size AFTER applying `transform` (matches [`Capture::width`] / [`Capture::height`])
    pub physical_size: (u32, u32),
    /// True logical size after fractional scale and transform
    pub logical_size: (i32, i32),
    /// Integer `wl_output` scale factor (fallback when `zxdg_output_v1` is absent)
    pub wl_scale: f32,
    pub transform: Transform,
    pub refresh_mhz: Option<i32>,
}

impl OutputInfo {
    /// Effective physical-to-logical scale factor (e.g. `1.5` on a fractional HiDPI panel).
    pub fn effective_scale(&self) -> f32 {
        let lw = self.logical_size.0.max(1) as f32;
        if self.physical_size.0 > 0 {
            (self.physical_size.0 as f32 / lw).max(1.)
        } else {
            self.wl_scale.max(1.)
        }
    }

    /// Geometry-only [`Capture`] shell (empty `rgba`) so [`crate::platform::display::await_display_ids`]
    /// can pin layer surfaces without running `zwlr_screencopy_manager_v1`.
    pub fn into_geometry_capture(self) -> Capture {
        Capture {
            output_name: self.name,
            logical_pos: self.logical_pos,
            logical_size: Some(self.logical_size),
            scale: self.wl_scale,
            transform: self.transform,
            width: self.physical_size.0.max(1),
            height: self.physical_size.1.max(1),
            rgba: Vec::new(),
        }
    }
}

/// One successful capture (one output)
pub struct Capture {
    pub output_name: String,
    /// Global logical position of the output (wl_output::Geometry,
    /// refined by zxdg_output_v1::LogicalPosition when available)
    pub logical_pos: (i32, i32),
    /// Logical size: the TRUE size after fractional scale and transform
    /// (zxdg_output_v1's LogicalSize; None without the protocol —
    /// consumers fall back to width÷scale × height÷scale)
    pub logical_size: Option<(i32, i32)>,
    /// The physical-to-logical pixel ratio: the **integer** scale from
    /// `wl_output` (a 1.5x output reports 2). Used as a fallback when
    /// `zxdg_output_v1` does not provide [`Self::logical_size`].
    pub scale: f32,
    /// Output orientation: the wl_output transform (a 90° panel's
    /// physical buffer is landscape)
    pub transform: Transform,
    /// Physical size (**already rotated per transform**, matching what the
    /// screen shows)
    pub width: u32,
    pub height: u32,
    /// Pixels already converted to RGBA8, Y-flip applied, rotated per transform
    pub rgba: Vec<u8>,
}

impl Capture {
    /// Lightweight session geometry for preflight and the native preview.
    pub fn geometry_only(&self) -> Self {
        Self {
            output_name: self.output_name.clone(),
            logical_pos: self.logical_pos,
            logical_size: self.logical_size,
            scale: self.scale,
            transform: self.transform,
            width: self.width,
            height: self.height,
            rgba: Vec::new(),
        }
    }

    /// UI density for output chrome and scroll handoffs. Precise crop
    /// ratios can be below one and must not use this display floor.
    pub fn display_scale(&self, logical_width: f32) -> f32 {
        (self.width as f32 / logical_width.max(1.)).max(1.)
    }

    /// Whether the output has a rotation transform (for logs/debugging)
    pub fn rotated(&self) -> bool {
        self.transform != Transform::Normal
    }

    /// The TRUE logical size (fractional scale + transform aware):
    /// the authoritative value when present, else width÷scale (the
    /// integer-scale fallback — wrong on fractional outputs, corrected
    /// later by the actual window bounds)
    pub fn logical_size_f32(&self) -> (f32, f32) {
        self.logical_size
            .map(|(w, h)| (w as f32, h as f32))
            .unwrap_or((
                self.width as f32 / self.scale,
                self.height as f32 / self.scale,
            ))
    }

    /// Constructor for unit tests in other modules (the normal path is
    /// [`capture_all_outputs`])
    #[cfg(test)]
    pub(crate) fn for_test(logical_pos: (i32, i32), scale: f32) -> Self {
        Self {
            output_name: "test-output".into(),
            logical_pos,
            logical_size: None,
            scale,
            transform: Transform::Normal,
            width: 1920,
            height: 1080,
            rgba: Vec::new(),
        }
    }
}

/// Capture all outputs after temporarily applying the compositor
/// transparency/blur guard (`effects`) and waiting a short repaint beat when
/// compositor state changed. The guard drops immediately on return (both `Ok`
/// and `Err`) so compositor state is restored before overlays open, pins stay
/// alive, or a long capture starts.
pub fn capture_all_outputs_with_effects(
    effects: &crate::platform::effects::EffectsConfig,
) -> anyhow::Result<Vec<Capture>> {
    use crate::platform::effects::{EFFECTS_SETTLE_DELAY, EffectsGuard, EffectsScope};

    let _guard = EffectsGuard::enter(&EffectsScope::AllOutputs, effects);
    if _guard.is_active() {
        std::thread::sleep(EFFECTS_SETTLE_DELAY);
    }
    capture_all_outputs()
}

/// Capture all outputs (at least one is required, otherwise error)
pub fn capture_all_outputs() -> anyhow::Result<Vec<Capture>> {
    let mut caps = Vec::new();
    for o in capture_frames()? {
        let Some(frame) = o.frame else { continue };
        let (w, h, rgba) = match frame.into_rgba() {
            Ok(pixels) => pixels,
            Err(err) => {
                eprintln!("[shotori] capture of {} failed: {err}, skipping", o.name);
                continue;
            }
        };
        let rgba = pixels::rotate_rgba(rgba, w, h, o.transform);
        let (rw, rh) = pixels::rotated_size(w, h, o.transform);
        caps.push(Capture {
            output_name: o.name,
            logical_pos: o.logical_pos,
            logical_size: o.logical_size,
            scale: o.scale,
            transform: o.transform,
            width: rw,
            height: rh,
            rgba,
        });
    }
    if caps.is_empty() {
        anyhow::bail!("all output captures failed");
    }
    Ok(caps)
}

/// Keep all copy requests concurrent, then close the dedicated connection
/// before converting pixels. Only our mappings need to survive the capture.
fn capture_frames() -> anyhow::Result<Vec<wayland::OutputState>> {
    use wayland::*;

    let conn = wayland_client::Connection::connect_to_env()?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());

    let mut app = App::default();
    super::wayland_wait::roundtrip(&conn, &mut queue, &mut app)?; // globals in hand (including all wl_outputs)

    let manager = app
        .manager
        .take()
        .ok_or_else(|| anyhow::anyhow!("compositor does not support zwlr_screencopy_manager_v1"))?;
    if app.outputs.is_empty() {
        anyhow::bail!("no wl_output available");
    }
    // Ask for each output's logical geometry (true scale + transform) via
    // zxdg_output_v1 — the events arrive during the next roundtrip below
    if let Some(xdg) = app.xdg_manager.as_ref() {
        for (i, o) in app.outputs.iter().enumerate() {
            xdg.get_xdg_output(&o.output, &qh, i);
        }
    }
    super::wayland_wait::roundtrip(&conn, &mut queue, &mut app)?; // each output's name/geometry/scale/logical-size in hand

    // One capture frame per output
    for (i, output) in app.outputs.iter_mut().enumerate() {
        manager.capture_output(0, &output.output, &qh, i);
        output.frame = Some(FrameState::default());
    }
    // Buffer announcements are part of the same deadline. An extra
    // blocking roundtrip here would bypass the frame timeout entirely.
    if !super::wayland_wait::dispatch_until(
        &conn,
        &mut queue,
        &mut app,
        std::time::Duration::from_secs(10),
        App::all_frames_done,
    )? {
        for output in &mut app.outputs {
            if let Some(frame) = &mut output.frame
                && frame.expire()
            {
                eprintln!("[shotori] screencopy timed out on {}", output.name);
            }
        }
    }
    Ok(app.outputs)
}

/// Probe connected Wayland outputs (`wl_output` + `zxdg_output_v1`) without
/// copying pixels. Two Wayland roundtrips (~1–2 ms) and works even on
/// compositors that do not expose `zwlr-screencopy`.
pub fn probe_outputs() -> anyhow::Result<Vec<OutputInfo>> {
    use wayland::*;

    let conn = wayland_client::Connection::connect_to_env()?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());

    let mut app = App::default();
    super::wayland_wait::roundtrip(&conn, &mut queue, &mut app)?;
    if app.outputs.is_empty() {
        anyhow::bail!("no wl_output available");
    }
    if let Some(xdg) = app.xdg_manager.as_ref() {
        for (i, o) in app.outputs.iter().enumerate() {
            xdg.get_xdg_output(&o.output, &qh, i);
        }
    }
    super::wayland_wait::roundtrip(&conn, &mut queue, &mut app)?;

    Ok(app
        .outputs
        .into_iter()
        .enumerate()
        .map(|(idx, o)| {
            let physical_size = o
                .mode_size
                .map(|(w, h)| pixels::rotated_size(w, h, o.transform))
                .unwrap_or((0, 0));
            let logical_size = o.logical_size.unwrap_or_else(|| {
                let s = o.scale.max(1.);
                (
                    (physical_size.0 as f32 / s).round() as i32,
                    (physical_size.1 as f32 / s).round() as i32,
                )
            });
            let name = if o.name.is_empty() {
                format!("output-{idx}")
            } else {
                o.name
            };
            OutputInfo {
                name,
                description: o.description,
                make: o.make,
                model: o.model,
                logical_pos: o.logical_pos,
                physical_size,
                logical_size,
                wl_scale: o.scale.max(1.),
                transform: o.transform,
                refresh_mhz: o.refresh_mhz,
            }
        })
        .collect())
}

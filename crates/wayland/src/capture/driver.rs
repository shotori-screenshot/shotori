//! Wayland one-shot capture and metadata discovery. Keep all requests on
//! a dedicated connection independent of GPUI's event loop.

//! **Matching algorithm (one rule only — resist adding complexity)**:
//! `gpui_platform_linux` binds `wl_output` up to v4 and exposes the compositor's
//! `wl_output::Event::Name` through `PlatformDisplay::uuid` as
//! `Uuid::new_v5(&Uuid::NAMESPACE_DNS, name.as_bytes())`. Our capture
//! connection binds the same `wl_output` v4 global and receives the exact
//! same `output_name`. Matching on that UUID is geometry-independent and
//! scale-independent.
//!
//! Why NOT geometry matching: `gpui_platform_linux` does not bind `zxdg_output_v1`
//! and derives `display.bounds().origin` solely from deprecated
//! `wl_output::Event::Geometry`, where many Wayland compositors (Hyprland,
//! wlroots/KWin configs, etc.) report `(0, 0)` for every output. Because
//! GPUI stores outputs in a `HashMap`, origin-based matching randomly
//! assigned `(0, 0)` captures to the wrong monitor while leaving non-zero
//! `xdg_output` captures unmatched (`None`), causing monitors to duplicate,
//! swap, or stay un-dimmed (issue #63).
//!

use super::{BackendError, Capture, DesktopBackend, EffectsConfig, OutputInfo, wayland};
use crate::wayland_wait;
use platform::capture::OutputIdentity;
use uuid::Uuid;

pub struct Wayland;

impl DesktopBackend for Wayland {
    // gpui_platform_linux derives WaylandDisplay::uuid from the connector name.
    fn display_uuid(&self, name: &str) -> Option<Uuid> {
        (!name.is_empty()).then(|| Uuid::new_v5(&Uuid::NAMESPACE_DNS, name.as_bytes()))
    }

    fn outputs(&self) -> anyhow::Result<Vec<OutputInfo>> {
        probe_outputs()
    }

    /// Capture all outputs after temporarily applying the compositor
    /// transparency/blur guard (`effects`) and waiting a short repaint beat when
    /// compositor state changed. The guard drops immediately on return (both `Ok`
    /// and `Err`) so compositor state is restored before overlays open, pins stay
    /// alive, or a long capture starts.
    fn freeze(&self, effects: &EffectsConfig) -> anyhow::Result<Vec<Capture>> {
        use crate::effects::{EFFECTS_SETTLE_DELAY, EffectsGuard};
        use platform::effects::EffectsScope;

        let _guard = EffectsGuard::enter(&EffectsScope::AllOutputs, effects);
        if _guard.is_active() {
            std::thread::sleep(EFFECTS_SETTLE_DELAY);
        }
        capture_all_outputs()
    }
}

/// Convert each successful output independently after closing the connection.
fn capture_all_outputs() -> anyhow::Result<Vec<Capture>> {
    let mut caps = Vec::new();
    for (idx, o) in capture_frames()?.into_iter().enumerate() {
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
        let (output_name, identity) = output_name(o.name, idx);
        caps.push(Capture {
            output_name,
            identity,
            logical_pos: o.logical_pos,
            logical_size: o.logical_size,
            scale: o.scale,
            transform: o.transform,
            width: rw,
            height: rh,
            rgba,
        });
    }
    Ok(caps)
}

/// Discovery needs no screen-recording capability. Capture reuses this
/// connection so a hotplug between two independent probes cannot mix layouts.
fn discover() -> anyhow::Result<(
    wayland_client::Connection,
    wayland_client::EventQueue<wayland::App>,
    wayland::App,
)> {
    use wayland::App;
    let conn = wayland_client::Connection::connect_to_env()?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());

    let mut app = App::default();
    wayland_wait::roundtrip(&conn, &mut queue, &mut app)?; // globals in hand (including all wl_outputs)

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
    wayland_wait::roundtrip(&conn, &mut queue, &mut app)?; // each output's name/geometry/scale/logical-size in hand

    Ok((conn, queue, app))
}

/// Keep all copy requests concurrent, then close the dedicated connection
/// before converting pixels. Only our mappings need to survive the capture.
fn capture_frames() -> anyhow::Result<Vec<wayland::OutputState>> {
    use wayland::*;

    let (conn, mut queue, mut app) = discover()?;
    let qh = queue.handle();
    let manager = app
        .manager
        .take()
        .ok_or(BackendError::Unsupported("zwlr_screencopy_manager_v1"))?;
    // One capture frame per output
    for (i, output) in app.outputs.iter_mut().enumerate() {
        manager.capture_output(0, &output.output, &qh, i);
        output.frame = Some(FrameState::default());
    }
    // Buffer announcements are part of the same deadline. An extra
    // blocking roundtrip here would bypass the frame timeout entirely.
    if !wayland_wait::dispatch_until(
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
fn probe_outputs() -> anyhow::Result<Vec<OutputInfo>> {
    let (_, _, app) = discover()?;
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
            let (name, identity) = output_name(o.name, idx);
            OutputInfo {
                identity,
                name,
                description: o.description,
                make: o.make,
                model: o.model,
                logical_pos: o.logical_pos,
                physical_size,
                logical_size,
                native_scale: o.scale.max(1.),
                transform: o.transform,
                refresh_mhz: o.refresh_mhz,
            }
        })
        .collect())
}

// Legacy compositors may omit connector names. Use the same temporary
// identity in both paths without assuming it survives a hotplug.
fn output_name(name: String, idx: usize) -> (String, OutputIdentity) {
    if name.is_empty() {
        (format!("output-{idx}"), OutputIdentity::SessionOnly)
    } else {
        (name, OutputIdentity::Native)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_labels_do_not_impersonate_native_connectors() {
        let (alias, identity) = output_name(String::new(), 0);
        assert_eq!(identity, OutputIdentity::SessionOnly);
        assert_eq!(output_name(alias, 1).1, OutputIdentity::Native);
    }

    #[test]
    fn connector_identity_matches_gpui_dns_namespace() {
        assert_eq!(Wayland.display_uuid(""), None);
        assert_eq!(
            Wayland.display_uuid("DP-1"),
            Some(Uuid::from_u128(0x09e7b298aad0546da4deadcb9106fd7d))
        );
    }
}

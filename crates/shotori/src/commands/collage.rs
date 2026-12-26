//! A collection outlives each frozen editor. Exactly one surface owner runs
//! at a time, so a canceled picker or round can return to the existing draft.

use super::{
    DisplayGeometry, ScreenshotSession, capture, compute_image_pin_bounds, pin, windowsnap,
};
use anyhow::{Context as _, Result, bail, ensure};
use model::{session::RasterSelection, settings};
use shotori_nsh::{
    Exit,
    collage::{Finish, Request, Strip},
};
use std::sync::Arc;

pub(super) fn run(output: String, crop: RasterSelection, finish: Option<Finish>) -> Result<()> {
    let mut strip = Strip::default();
    let mut pending = strip.commit(output, crop, None, finish);
    loop {
        // A finish request consumes the pending crop *before* attempting
        // any external effect. Retrying cannot add the last crop twice.
        if let Some(action) = pending.take() {
            match export(&mut strip, action) {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(error) => {
                    eprintln!("[shotori] collage export: {error:#}");
                    strip.warn(i18n::t!("collage.export_failed").into_owned());
                }
            }
        }
        match strip.show()? {
            Request::Discard => return Ok(()),
            Request::Finish(action) => pending = Some(action),
            Request::Capture(replace) => {
                let count = strip
                    .images()
                    .items()
                    .len()
                    .saturating_sub(usize::from(replace.is_some()));
                match capture_next(count) {
                    Ok(Some(Exit::Collage {
                        output,
                        crop,
                        finish,
                    })) => {
                        pending = strip.commit(output, crop, replace, finish);
                    }
                    Ok(None) => {}
                    other => {
                        if let Err(error) = other {
                            eprintln!("[shotori] collage capture: {error:#}");
                        } else {
                            eprintln!("[shotori] unexpected exit from collage editor");
                        }
                        strip.warn(i18n::t!("collage.capture_failed").into_owned());
                    }
                }
            }
        }
    }
}

fn capture_next(count: usize) -> Result<Option<Exit>> {
    // Re-query window anchors and outputs together. Even the same connector
    // may have a different scale or origin by the time the strip closes.
    let config = settings::current();
    let snap = config.capture().window_snap;
    let query = (snap || config.semantic_regions())
        .then(windowsnap::SnapshotQuery::start)
        .flatten();
    let frames: Vec<_> = capture::capture_all_outputs()?
        .into_iter()
        .map(Arc::new)
        .collect();
    ensure!(!frames.is_empty(), "no displays available");
    let anchors = query
        .and_then(|q| q.finish_result().ok())
        .unwrap_or_default()
        .rects;
    let editor =
        ScreenshotSession::new(frames.clone(), if snap { anchors.clone() } else { vec![] });
    shotori_nsh::edit_collage(frames, editor, anchors, count)
}

/// True when the session should close. Keep the draft on cancellation,
/// recoverable failure, or a successful keep-open command.
fn export(strip: &mut Strip, action: Finish) -> Result<bool> {
    let images = strip.images();
    let (w, h, rgba) = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("shotori-collage".into())
            .spawn_scoped(scope, || images.compose())?
            .join()
            .map_err(|_| anyhow::anyhow!("collage worker stopped"))?
    })?;
    let config = settings::current();
    match action {
        Finish::Copy => {
            shotori_nsh::copy_interactive(w, h, &rgba)?;
            Ok(!config.capture().keep_open_after_copy)
        }
        Finish::Save => {
            if save_dialog::auto_save() {
                if !save_dialog::save_direct_and_notify(w, h, &rgba) {
                    bail!("direct save failed");
                }
            } else if !save_dialog::save_interactive(w, h, &rgba)? {
                return Ok(false);
            }
            Ok(!config.capture().keep_open_after_save)
        }
        Finish::Pin => {
            let infos = capture::probe_outputs()?;
            let output = infos
                .iter()
                .find(|info| info.name == strip.output())
                .or_else(|| infos.first())
                .context("no display for collage pin")?;
            let bounds = compute_image_pin_bounds(w, h, output, None);
            let layout = infos.into_iter().map(DisplayGeometry::from).collect();
            shotori_nsh::pin_with_ready(pin::PinSpec::new(w, h, rgba, bounds), layout, || {
                *strip = Strip::default();
            })?;
            Ok(true)
        }
    }
}

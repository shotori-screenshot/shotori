//! # Scroll capture chrome: region frame + preview panel
//!
//! The overlays show FROZEN pixels — for the live content to scroll they
//! must unmap, and surfaces replace them for the duration of a long
//! screenshot:
//!
//! - the **region frame** — ONE full-output transparent layer surface
//!   drawing four accent strokes around the selection. Its input region
//!   covers ONLY the move handle (plus the chrome-free toolbar), so
//!   wheel events over the captured content pass through to the app —
//!   manual scrolling keeps working. The ⇕ handle slides the region
//!   VERTICALLY: the shared capture rect updates live and the engine
//!   follows the frame to content that never scrolled into view (for
//!   the sheet, "frame moves down" is indistinguishable from "content
//!   scrolls up"). Horizontal motion is deliberately NOT offered — a
//!   sideways jump desyncs the stitch (the folded columns stop
//!   matching), and free frame movement shipped broken long screenshots.
//! - the **capture HUD** — a floating action bar in the selection
//!   toolbar's own vocabulary (grip-free, neutral 30 px icon tiles)
//!   above a strip of the growing long image. Status and live
//!   size ride as small chips ON the strip, the same language as the
//!   selection's size label. No panel header, no footer, no slab: with
//!   the HUD up, the frame is just the selection outline plus a move
//!   chip — no duplicated toolbar.
//!
//! ## What the strip is, relative to the selection
//!
//! The strip is a **viewfinder on the sheet**, not a second copy of the
//! screen: one sheet row is always the same number of panel pixels
//! ([`model::scroll_sheet::preview_fit_rows`]), the window is
//! exactly as tall as the panel's well, and the camera keeps the
//! selection's bottom edge on the window's bottom edge. So the strip
//! moves at the rate the page scrolls — new rows enter at its bottom as
//! the capture takes them, old ones leave at the top — and the tinted
//! band is the part of the sheet the selection is showing right now.
//! While the selection sits at the growing edge (the normal case) the
//! window is simply the last well-height of the sheet; scrolling back up
//! re-aims the camera and the band rises through the strip instead of
//! the whole image sliding.
//!
//! ## Chrome must never paint inside the capture rect
//!
//! wlr-screencopy captures the fully-COMPOSITED output — our layer
//! surfaces included. Anything drawn over the selection burns into every
//! captured frame (the "full-screen long screenshot contains the layer
//! chrome" bug): the panel floats only on a side with a full free strip
//! ([`model::placement::plan_scroll_panel`]) and hangs BESIDE the
//! region — its launch-time position is frozen and the frame's x is
//! frozen with it, so the region can never slide under the panel. The
//! frame toolbar
//! climbs a placement ladder that never enters the region
//! ([`model::placement::frame_toolbar`]) and hides when nowhere
//! fits, and on a single monitor with a full-screen selection the
//! session goes CHROME-FREE: no panel, no toolbar — the frame window
//! hosts the engine lifecycle alone (strokes stay strictly outside the
//! rect; the keyboard carries the exits) and a notification announces
//! the shortcuts. With a second monitor the panel docks there instead.
//!
//! Keyboard lives on the panel (or, chrome-free, on the frame) and
//! mirrors the selection flow exactly: Enter/Ctrl+C finish+copy,
//! Ctrl+S finish+save, Space pauses/resumes, Esc cancels.

use desktop::surface::{DesktopWindow, SurfaceRole};
use gpui_kit::assets::IconName;
use gpui_kit::*;

use crate::ScrollSpec;
use actions::{ScrollCancel, ScrollFinish, ScrollPause, ScrollPin, ScrollSave};
use model::placement::{
    SCROLL_PANEL_MARGIN, ScrollPanelDock, plan_scroll_panel, scroll_panel_margins,
    scroll_panel_width,
};
use model::scroll_sheet::SheetLimits;

use exits::PinContext;
use frame::FrameView;
use panel::PreviewPanel;

/// Preview well border (the only frame around the page strip).
const PREVIEW_BORDER: f32 = 1.;
/// Gap between the floating action bar, info bar and preview well.
const TOOLBAR_GAP: f32 = 4.;
/// The action bar's height — a compact version of the selection toolbar.
const TOOLBAR_H: f32 = 34.;
/// Dedicated non-occluding status & live-dimensions bar height.
const INFO_BAR_H: f32 = 24.;
/// Gutter between the preview well's border and the page strip.
const PREVIEW_GUTTER: f32 = 4.;
/// Width reserved inside the preview well for the global scrollbar rail.
const RAIL_SLOT_W: f32 = 10.;

/// Launch the scroll-capture chrome and start the engine. Must be called
/// BEFORE the overlays unmap — closing every window would end the app
/// loop with the capture half-started.
pub async fn launch(
    spec: ScrollSpec,
    cx: &mut AsyncApp,
    close_editor: impl FnOnce(&mut App) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let (output, other_output) =
        cx.update(|cx| desktop::display::scroll_outputs(cx, &spec.output))?;
    let width = f32::from(output.bounds.size.width);
    let height = f32::from(output.bounds.size.height);
    let options = SheetLimits {
        max_height: model::settings::current().scroll().max_length,
        ..SheetLimits::default()
    };
    let shared_rect = spec.rect.clone();
    let rect_now = *shared_rect
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());

    // Where may chrome live? Nothing painted over the capture rect can
    // be excluded from wlr-screencopy's composite — plan first, open
    // windows second.

    let dock = plan_scroll_panel(rect_now, width, other_output.is_some());
    let chrome_free = dock == ScrollPanelDock::Hidden;

    // Opening the two surfaces can itself outlast the compositor grace
    // period under load. Start the worker after the caller has closed
    // the overlays, or the first sample may include the selection border.
    let preview_geom = spec.preview.clone();
    let (controls, events, start) = crate::prepare(spec, options);

    // Region frame first: the user must never lose sight of WHAT is
    // being captured, not even for the frames before the panel maps.
    // Chrome-free sessions take the keyboard here (Exclusive + focus):
    // real wheel follows the pointer, so scrolling survives.
    let frame_options = SurfaceRole::ScrollFrame { chrome_free }
        .window_options(output.display_id, size(px(width), px(height)))?;
    let pin_ctx = PinContext {
        output_origin: output.bounds.origin,
        output_scale: output.scale,
        rect: shared_rect.clone(),
    };

    let frame_pin_ctx = pin_ctx.clone();
    let frame = cx
        .open_window(frame_options, move |window, cx| {
            let view = cx.new(|cx| {
                FrameView::new(
                    shared_rect,
                    rect_now,
                    width,
                    height,
                    dock,
                    frame_pin_ctx,
                    cx.focus_handle(),
                )
            });
            // Chrome-free: this window IS the keyboard — focus its handle
            // (WindowOptions::focus only activates the window).
            if chrome_free {
                let handle = view.read(cx).focus.clone();
                window.focus(&handle, cx);
            }
            view
        })
        .await?;

    // Check pass-through while the editor still owns the selection.
    if let Err(error) = frame
        .update(cx, |_, window, _| {
            desktop::surface::restrict_input(window, &[])
        })
        .and_then(|r| r)
    {
        cx.update(|cx| exits::close_surface(frame.into(), cx));
        return Err(error);
    }

    // Chrome-free: no second window — the frame hosts the engine
    // lifecycle and the keyboard alone (strokes outside the region are
    // the only pixels; the notification carries the shortcuts).
    if chrome_free {
        if let Err(error) = frame
            .update(cx, |f, _, cx| {
                f.host_engine(controls, events, frame.into(), cx)
            })
            .and_then(|_| cx.update(close_editor))
        {
            cx.update(|cx| exits::close_surface(frame.into(), cx));
            return Err(error);
        }
        start();
        notification::send(
            i18n::t!("scroll.notify.running.title").as_ref(),
            i18n::t!("scroll.notify.running.body").as_ref(),
        );
        return Ok(());
    }

    // The panel docks on its planned side of the capture output — or,
    // when no side fits, on the OTHER output (display, logical height
    // and physical scale come from the desktop layout; the preview column
    // math needs that output's height and scale, not the capture one's).
    let panel_output = match (dock, other_output) {
        (ScrollPanelDock::OtherOutput, Some(other)) => other,
        _ => output,
    };
    let panel_display = panel_output.display_id;
    let panel_out_h = f32::from(panel_output.bounds.size.height);
    let panel_scale = panel_output.scale;
    let panel_w = scroll_panel_width(rect_now, width, dock);
    // Tall enough to inspect a substantial window of captured content on
    // 1080p/1440p screens (~68% of output height), capped at 720px so 4K
    // users still get a cohesive floating HUD rather than a screen-tall slab.
    let panel_h = (panel_out_h * 0.68)
        .clamp(340., 720.)
        .min((panel_out_h - 2. * SCROLL_PANEL_MARGIN).max(160.));
    let (panel_top, panel_left) =
        scroll_panel_margins(rect_now, width, height, panel_w, panel_h, dock);
    let panel_options = SurfaceRole::ScrollPreview {
        origin: point(px(panel_left), px(panel_top)),
    }
    .window_options(panel_display, size(px(panel_w), px(panel_h)));
    let panel = match panel_options {
        Ok(options) => {
            cx.open_window(options, move |window, cx| {
                cx.new(|cx| {
                    PreviewPanel::new(
                        controls,
                        events,
                        panel_w,
                        panel_h,
                        panel_scale,
                        preview_geom,
                        pin_ctx,
                        window,
                        cx,
                    )
                })
            })
            .await
        }
        Err(e) => Err(e),
    };
    // Keep the editor alive until every control is usable. A partially
    // opened frame must never consume input after a failed handoff.
    let panel = match panel {
        Ok(panel) => panel,
        Err(error) => {
            cx.update(|cx| exits::close_surface(frame.into(), cx));
            return Err(error);
        }
    };
    let mut bind = || -> anyhow::Result<()> {
        let weak_frame = frame.entity(cx)?.downgrade();
        let (controls, weak_panel) = panel.update(cx, |p, _, cx| {
            p.sibling = Some(frame.into());
            p.frame_view = Some(weak_frame);
            (p.controls(), cx.entity().downgrade())
        })?;
        frame.update(cx, |f, _, _| f.bind(controls, weak_panel))
    };
    if let Err(error) = bind().and_then(|_| cx.update(close_editor)) {
        cx.update(|cx| exits::close_surface(panel.into(), cx));
        cx.update(|cx| exits::close_surface(frame.into(), cx));
        return Err(error);
    }
    start();
    Ok(())
}

// ── submodules ───────────────────────────────────────────────────────

mod exits;
mod frame;
mod panel;

#[cfg(test)]
mod tests {
    #[gpui_kit::test]
    async fn unresolved_scroll_output_never_opens_a_window(cx: &mut gpui_kit::TestAppContext) {
        let spec = crate::ScrollSpec {
            output: "gone".into(),
            rect: std::sync::Arc::new(std::sync::Mutex::new(crate::ScrollRect {
                x: 0,
                y: 0,
                width: 300,
                height: 200,
            })),
            axis: crate::ScrollAxis::Vertical,
            preview: crate::PreviewGeometry::new(),
            effects: Default::default(),
        };
        assert!(
            super::launch(spec, &mut cx.to_async(), |_| unreachable!())
                .await
                .is_err()
        );
        cx.update(|cx| assert!(cx.windows().is_empty()));
    }
}

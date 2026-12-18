//! # E2E debug backdoors: entry points for automated headless tests
//!
//! Normal launches are unaffected — everything here is gated on
//! `SHOTORI_DEBUG_*` environment variables:
//! - `SHOTORI_DEBUG_TARGET=<output name>` — with one overlay per screen
//!   all running the same code, enabling all of them makes them fight
//!   each other; this scopes the other two knobs to one overlay
//! - `SHOTORI_DEBUG_SELECTION=x,y,w,h` — inject a ready-made selection
//! - `SHOTORI_DEBUG_ACTION=copy|save|pin|quit|ocr|ocrsetup|clear` —
//!   fire the action(s) automatically after 1.5s; the only entry point
//!   for headless e2e (the virtual pointer is dead on niri). quit/ocr
//!   go through the real dispatch_action pipeline;
//!   "ocrsetup" drives the full first-run flow: OcrSelection at 1.5s
//!   (opens the dialog since models are missing), then
//!   OcrSetupConfirm at 6s (starts the download); "clear" fires the
//!   clear-all annotations action (issue #15)
//!   "textnew", "textmiddle", "textedit" and "textempty" open synthetic
//!   text editing states through keyboard and pointer dispatch
//! - `SHOTORI_DEBUG_EDITING_SCENE=hover|selected|reselect|cancel|textstyles|spotlight|lens|multiselect|numbers|rectangle|ellipse` —
//!   seed annotation and crop interaction states on the target output
//! - `SHOTORI_DEBUG_ACTION=spotlightdraw|lensdrag` replays a pointer gesture
//!   with a held-button pause to inspect asynchronous preview transitions
//! - `SHOTORI_DEBUG_ACTION=stepedges` types the configured edge-resize
//!   chords (issue #65) over the debug selection — grow right ×3, grow
//!   bottom ×2, shrink top ×2 — through `dispatch_keystroke`, so the
//!   screenshot proves the real keymap, not just the action handler
//! - `SHOTORI_DEBUG_SETTINGS_PAGE=general|toolbar|keys|ocr|appearance|about`
//!   — open the settings window on that page. A headless seat has no
//!   pointer AND no keyboard (docs/headless-e2e.md), so without this
//!   there is no way to reach a page while reviewing it
//! - `SHOTORI_DEBUG_APPEARANCE=light|dark` — the appearance every window
//!   resolves the theme follow pair with, instead of the compositor's (a
//!   headless seat has no desktop portal, so its desktop never flips)

use gpui_kit::*;

use crate::overlay::Overlay;
use actions::{
    ClearAnnotations, CopySelection, OcrSelection, QrSelection, QuitOverlay, SaveSelection,
    parse_keystroke,
};
use model::selection::Selection;

pub use ui::e2e::init;
use ui::e2e::{SCENE, debug_editing_scene};

/// Scripted scenes and perf children need the editor without a pointer press.
pub(crate) fn needs_editor() -> bool {
    SCENE.action.is_some()
        || SCENE.editing.is_some()
        || SCENE.selection.is_selected()
        || ui::e2e::APPEARANCE.is_some()
}

pub(crate) fn configure_overlay(
    output: &str,
    session: &Entity<model::session::ScreenshotSession>,
    window: &mut Window,
    cx: &mut Context<Overlay>,
) {
    if SCENE
        .target
        .as_deref()
        .is_some_and(|target| target != output)
    {
        return;
    }
    spawn_debug_action(window, cx);
    if SCENE.selection.bounds().is_some() || SCENE.editing.is_some() {
        session.update(cx, |session, cx| {
            if let Selection::Selected { bounds } = SCENE.selection {
                session.begin(output, bounds.origin);
                session.end(output, bounds.bottom_right());
            }
            debug_editing_scene(session, output);
            cx.notify();
        });
    }
}

/// Fire the configured action(s) after 1.5s.
fn spawn_debug_action(window: &mut Window, cx: &mut Context<Overlay>) {
    let Some(action) = SCENE.action.as_ref().filter(|&a| {
        a == "copy"
            || a == "quit"
            || a == "save"
            || a == "pin"
            || a == "ocr"
            || a == "qr"
            || a == "ocrsetup"
            || a == "clear"
            || a == "scroll"
            || a == "spotlightdraw"
            || a == "lensdrag"
            || a == "stepedges"
            || matches!(
                a.as_str(),
                "textnew" | "textmiddle" | "textedit" | "textempty"
            )
    }) else {
        return;
    };
    let win = window.window_handle();
    cx.spawn(async move |_, cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(1500))
            .await;
        if action == "spotlightdraw" || action == "lensdrag" {
            let Some(bounds) = SCENE.selection.bounds() else {
                eprintln!("[shotori] drag review requires a debug selection");
                return;
            };
            let (start, delta, tool): (_, _, Box<dyn Action>) = if action == "spotlightdraw" {
                (
                    bounds.origin + point(px(820.), px(360.)),
                    point(px(220.), px(190.)),
                    Box::new(actions::ToggleSpotlight),
                )
            } else {
                (
                    bounds.origin + point(px(416.), px(150.)),
                    point(px(200.), px(100.)),
                    Box::new(actions::ToggleSelect),
                )
            };
            if let Err(error) = win.update(cx, |_, window, cx| {
                if action == "spotlightdraw" {
                    window.dispatch_action(Box::new(actions::ToggleSelect), cx);
                }
                window.dispatch_action(tool, cx);
            }) {
                eprintln!("[shotori] drag review tool failed: {error}");
                return;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            if let Err(error) = win.update(cx, |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position: start,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            }) {
                eprintln!("[shotori] drag review press failed: {error}");
                return;
            }
            for step in 1..=16 {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(80))
                    .await;
                let position = start + delta * (step as f32 / 16.);
                if let Err(error) = win.update(cx, |_, window, cx| {
                    window.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position,
                            pressed_button: Some(MouseButton::Left),
                            ..Default::default()
                        }),
                        cx,
                    );
                }) {
                    eprintln!("[shotori] drag review movement failed: {error}");
                    return;
                }
                if step == 8 {
                    eprintln!("[shotori] drag review: hold");
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1500))
                        .await;
                    eprintln!("[shotori] drag review: resume");
                }
            }
            if let Err(error) = win.update(cx, |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position: start + delta,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            }) {
                eprintln!("[shotori] drag review release failed: {error}");
            }
            eprintln!("[shotori] drag review: released");
            return;
        }
        if action == "stepedges" {
            // Edge resizing through the REAL chords resolved from settings
            // (`[keys]` overrides included): a keystroke that never
            // reaches the handler leaves the crop untouched, which is
            // exactly the regression this review must catch.
            if SCENE.selection.bounds().is_none() {
                eprintln!("[shotori] edge-step review requires a debug selection");
                return;
            }
            let settings = model::settings::current();
            let keys = settings.keys();
            for (id, presses) in [("expand_right", 3), ("expand_bottom", 2), ("shrink_top", 2)] {
                let Some(chord) = keys.get(id).map(String::as_str) else {
                    eprintln!("[shotori] edge-step review: no chord for {id}");
                    continue;
                };
                let Ok(key) = parse_keystroke(chord) else {
                    eprintln!("[shotori] edge-step review: cannot parse {chord:?}");
                    continue;
                };
                for _ in 0..presses {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(120))
                        .await;
                    if let Err(error) = win.update(cx, |_, window, cx| {
                        window.dispatch_keystroke(key.clone(), cx);
                    }) {
                        eprintln!("[shotori] edge-step review key failed: {error}");
                        return;
                    }
                }
            }
            eprintln!("[shotori] edge-step review: typed");
            return;
        }
        if matches!(
            action.as_str(),
            "textnew" | "textmiddle" | "textedit" | "textempty"
        ) {
            let Some(bounds) = SCENE.selection.bounds() else {
                eprintln!("[shotori] text review requires a debug selection");
                return;
            };
            let position = bounds.origin + point(px(70.), px(60.));
            if let Err(error) = win.update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(actions::ToggleText), cx);
            }) {
                eprintln!("[shotori] text review could not select the tool: {error}");
                return;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            if let Err(error) = win.update(cx, |_, window, cx| {
                window.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                window.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            }) {
                eprintln!("[shotori] text review could not start: {error}");
                return;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(150))
                .await;
            if action == "textempty" {
                return;
            }
            if let Err(error) = win.update(cx, |_, window, cx| {
                // Every chord sent here is runtime text (characters, or
                // key names picked at runtime), so all of them go through
                // the same parser and the same failure report.
                fn send(chord: &str, window: &mut Window, cx: &mut App) {
                    match parse_keystroke(chord) {
                        Ok(key) => {
                            window.dispatch_keystroke(key, cx);
                        }
                        Err(error) => eprintln!("[shotori] text review key failed: {error}"),
                    }
                }
                for character in "canvas note".chars() {
                    if character == ' ' {
                        send("space", window, cx);
                    } else {
                        send(&character.to_string(), window, cx);
                    }
                }
                if action == "textedit" {
                    send("enter", window, cx);
                } else if action == "textmiddle" {
                    for key in ["home", "right", "right", "right", "right", "right", "right"] {
                        send(key, window, cx);
                    }
                }
            }) {
                eprintln!("[shotori] text review failed: {error}");
                return;
            }
            if action == "textedit" {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                if let Err(error) = win.update(cx, |_, window, cx| {
                    window.dispatch_action(Box::new(actions::ToggleSelect), cx);
                }) {
                    eprintln!("[shotori] text review could not select the tool: {error}");
                    return;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(150))
                    .await;
                if let Err(error) = win.update(cx, |_, window, cx| {
                    let position = position + point(px(30.), px(15.));
                    window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            position,
                            button: MouseButton::Left,
                            click_count: 2,
                            ..Default::default()
                        }),
                        cx,
                    );
                    window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            position,
                            button: MouseButton::Left,
                            click_count: 2,
                            ..Default::default()
                        }),
                        cx,
                    );
                }) {
                    eprintln!("[shotori] text review could not reopen: {error}");
                }
            }
            return;
        }
        if action == "ocrsetup" {
            // phase 1: open the setup dialog (models must be missing)
            if let Err(error) = win.update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(OcrSelection), cx);
            }) {
                eprintln!("[shotori] could not open OCR setup: {error}");
                return;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(4500))
                .await;
            if let Err(error) = win.update(cx, |_, window, cx| {
                window.dispatch_action(Box::new(crate::ocr_setup::OcrSetupConfirm), cx);
            }) {
                eprintln!("[shotori] could not confirm OCR setup: {error}");
            }
            return;
        }
        if let Err(error) = win.update(cx, |_, window, cx| {
            let action: Box<dyn gpui_kit::Action> = match action.as_str() {
                "copy" => Box::new(CopySelection),
                "save" => Box::new(SaveSelection),
                "pin" => Box::new(actions::PinSelection),
                "ocr" => Box::new(OcrSelection),
                "qr" => Box::new(QrSelection),
                "clear" => Box::new(ClearAnnotations),
                "scroll" => Box::new(actions::ScrollSelection),
                _ => Box::new(QuitOverlay),
            };
            window.dispatch_action(action, cx);
        }) {
            eprintln!("[shotori] could not dispatch review action: {error}");
        }
    })
    .detach();
}

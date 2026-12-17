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

use crate::actions::{
    ClearAnnotations, CopySelection, OcrSelection, QrSelection, QuitOverlay, SaveSelection,
    parse_keystroke,
};
use crate::model::selection::Selection;
use crate::ui::overlay::Overlay;

use std::path::PathBuf;
use std::sync::LazyLock;

struct Scene {
    target: Option<String>,
    appearance: Option<WindowAppearance>,
    selection: Selection,
    editing: Option<String>,
    action: Option<String>,
    scroll: Option<f32>,
}

static SCENE: LazyLock<Scene> = LazyLock::new(|| Scene {
    target: std::env::var("SHOTORI_DEBUG_TARGET").ok(),
    appearance: match std::env::var("SHOTORI_DEBUG_APPEARANCE").as_deref() {
        Ok("dark") => Some(WindowAppearance::Dark),
        Ok("light") => Some(WindowAppearance::Light),
        _ => None,
    },
    selection: std::env::var("SHOTORI_DEBUG_SELECTION")
        .ok()
        .as_deref()
        .and_then(parse_selection)
        .unwrap_or(Selection::Idle),
    editing: std::env::var("SHOTORI_DEBUG_EDITING_SCENE").ok(),
    action: std::env::var("SHOTORI_DEBUG_ACTION").ok(),
    scroll: std::env::var("SHOTORI_DEBUG_SETTINGS_SCROLL")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|v| v.is_finite()),
});

fn parse_selection(s: &str) -> Option<Selection> {
    let mut parts = s.split(',');
    let mut next = || {
        parts
            .next()?
            .trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
    };
    let (x, y, w, h) = (next()?, next()?, next()?, next()?);
    (parts.next().is_none() && w > 0. && h > 0.).then(|| Selection::Selected {
        bounds: Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
    })
}

/// Install non-UI overrides before dispatching a capture or pin command.
/// The sheet only receives a sink, keeping file I/O outside the matcher.
pub fn init() {
    if let Some(path) = std::env::var_os("SHOTORI_DEBUG_SAVE_PATH") {
        crate::save_dialog::set_fixed_path(path.into());
    }
    if let Some(path) = std::env::var_os("SHOTORI_DEBUG_SHEET_LOG") {
        use std::io::Write;
        let path = PathBuf::from(path);
        crate::model::scroll_sheet::set_log_sink(move |msg| {
            if let Err(error) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&path)
                .and_then(|mut file| writeln!(file, "{msg}"))
            {
                eprintln!("[shotori] sheet log {}: {error}", path.display());
            }
        });
    }
}

/// Scripted scenes and perf children need the editor without a pointer press.
#[cfg(target_os = "linux")]
pub(crate) fn needs_editor() -> bool {
    SCENE.action.is_some()
        || SCENE.editing.is_some()
        || SCENE.selection.is_selected()
        || SCENE.appearance.is_some()
}

pub(crate) fn window_appearance(window: &Window) -> WindowAppearance {
    SCENE.appearance.unwrap_or_else(|| window.appearance())
}

pub(crate) fn configure_overlay(
    output: &str,
    session: &Entity<crate::model::session::ScreenshotSession>,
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

fn debug_editing_scene(session: &mut crate::model::session::ScreenshotSession, output: &str) {
    let Some(scene) = SCENE.editing.as_deref() else {
        return;
    };
    let Some(bounds) = session.selection().bounds() else {
        return;
    };
    if scene == "rectangle" || scene == "ellipse" {
        session.edit_annotations(|a| {
            let kind = if scene == "rectangle" {
                crate::annotation::ShapeKind::Rectangle
            } else {
                crate::annotation::ShapeKind::Ellipse
            };
            a.toggle(kind);
            a.apply_size(6.);
            a.set_geometry_radius(24.);
            a.begin(bounds.origin + point(px(140.), px(90.)), bounds, false);
            a.drag_to(bounds.origin + point(px(540.), px(330.)), bounds, false);
            a.end();
            a.select_index(0);
        });
        return;
    }
    if scene == "numbers" {
        session.edit_annotations(|a| {
            a.toggle(crate::annotation::ShapeKind::Number);
            for (row, filled) in [(0., true), (64., false)] {
                for color_ix in 0..crate::model::settings::PALETTE {
                    a.deselect();
                    a.set_color(color_ix);
                    a.set_number_fill(filled);
                    a.set_number_format(crate::annotation::NumberFormat::Decimal);
                    let pos = bounds.origin + point(px(60. + color_ix as f32 * 56.), px(60. + row));
                    a.begin(pos, bounds, false);
                    a.end();
                }
            }
            for (index, format) in [
                crate::annotation::NumberFormat::Decimal,
                crate::annotation::NumberFormat::Alphabetic,
                crate::annotation::NumberFormat::Roman,
            ]
            .into_iter()
            .enumerate()
            {
                a.deselect();
                a.set_color(index);
                a.set_number_fill(index != 1);
                a.set_number_format(format);
                a.set_number_value(match index {
                    0 => 11,
                    1 => 14,
                    _ => 15,
                });
                a.begin(
                    bounds.origin + point(px(80. + index as f32 * 130.), px(200.)),
                    bounds,
                    false,
                );
                a.drag_to(
                    bounds.origin + point(px(80. + index as f32 * 130.), px(290.)),
                    bounds,
                    false,
                );
                a.end();
            }
            a.select_index(0);
        });
        return;
    }
    if scene == "lens" || scene == "multiselect" {
        session.edit_annotations(|a| {
            let p = |x, y| bounds.origin + point(px(x), px(y));
            a.toggle(crate::annotation::ShapeKind::Rectangle);
            a.begin(p(100., 110.), bounds, false);
            a.drag_to(p(210., 170.), bounds, false);
            a.end();
            a.toggle(crate::annotation::ShapeKind::Arrow);
            a.begin(p(80., 400.), bounds, false);
            a.drag_to(p(500., 430.), bounds, false);
            a.end();
            a.toggle(crate::annotation::ShapeKind::Magnifier);
            a.begin(p(80., 90.), bounds, false);
            a.drag_to(p(240., 210.), bounds, false);
            a.end();
            if scene == "multiselect" {
                a.finish_interaction();
                a.select_indices(vec![0, 1, 2]);
            }
        });
        return;
    }
    if scene == "spotlight" {
        session.edit_annotations(|a| {
            a.toggle(crate::annotation::ShapeKind::Spotlight);
            a.set_spotlight_outline(true);
            a.set_spotlight_outline_width(3.);
            for (x, ellipse) in [(80., false), (520., true)] {
                a.deselect();
                a.set_spotlight_ellipse(ellipse);
                a.begin(bounds.origin + point(px(x), px(90.)), bounds, false);
                a.drag_to(bounds.origin + point(px(x + 300.), px(320.)), bounds, false);
                a.end();
            }
            a.select_index(1);
        });
        return;
    }
    if scene == "textstyles" {
        session.edit_annotations(|a| {
            a.toggle(crate::annotation::ShapeKind::Text);
            for (row, style) in [
                crate::annotation::text::TextStyle::default(),
                crate::annotation::text::TextStyle {
                    bold: true,
                    italic: true,
                    outline: Some(0xffffffff),
                    ..Default::default()
                },
                crate::annotation::text::TextStyle {
                    background: Some(0x225577bb),
                    outline: Some(0xffffffff),
                    padding: 12.,
                    radius: 10.,
                    ..Default::default()
                },
            ]
            .into_iter()
            .enumerate()
            {
                a.deselect();
                a.set_text_style(style);
                a.preview_text(
                    Bounds::new(
                        bounds.origin + point(px(60.), px(80. + row as f32 * 120.)),
                        size(px(420.), px(76.)),
                    ),
                    "Canvas text 文字样式".into(),
                );
                a.finish_text_edit(true);
            }
            a.select_index(2);
        });
        return;
    }
    if scene == "loupe" {
        let origin = session.to_global(output, point(px(0.), px(0.)));
        let br = bounds.bottom_right() - origin;
        session.pointer_down(output, br, false, false);
        session.pointer_move(output, br + point(px(14.), px(14.)), false);
        return;
    }
    if !matches!(scene, "hover" | "selected" | "reselect" | "cancel") {
        return;
    }
    let p = |x, y| bounds.origin + point(px(x), px(y));
    session.edit_annotations(|a| {
        a.toggle(crate::annotation::ShapeKind::Rectangle);
        a.begin(p(80., 70.), bounds, false);
        a.drag_to(p(290., 220.), bounds, false);
        a.end();
        a.toggle(crate::annotation::ShapeKind::Arrow);
        a.begin(p(350., 150.), bounds, false);
        a.drag_to(p(530., 150.), bounds, false);
        a.end();
        a.toggle(crate::annotation::ShapeKind::Select);
    });
    let origin = session.to_global(output, point(px(0.), px(0.)));
    let local = |x, y| p(x, y) - origin;
    session.pointer_move(output, local(180., 66.), false);
    if scene == "selected" {
        session.pointer_down(output, local(180., 66.), false, false);
        session.pointer_up(output, local(180., 66.), false);
        session.nudge(point(px(10.), px(10.)));
        session.finish_nudge();
    } else if scene == "reselect" || scene == "cancel" {
        session.pointer_down(output, local(-60., -60.), false, false);
        session.pointer_move(output, local(100., 100.), false);
        if scene == "cancel" {
            session.cancel_annotation();
        }
    }
}

pub(crate) struct SettingsScene {
    pub page: Option<String>,
    pub color: Option<(String, bool)>,
    pub custom_colors: bool,
    pub recording: Option<String>,
    pub query: String,
    pub font: Option<f32>,
}

pub(crate) static SETTINGS: LazyLock<SettingsScene> = LazyLock::new(|| {
    let color = std::env::var("SHOTORI_DEBUG_SETTINGS_COLOR")
        .ok()
        .filter(|v| !v.is_empty())
        .map(|value| {
            let (key, tab) = value.split_once(':').unwrap_or((&value, "palette"));
            (key.to_owned(), tab == "hsla")
        });
    SettingsScene {
        page: std::env::var("SHOTORI_DEBUG_SETTINGS_PAGE").ok(),
        custom_colors: color.is_some()
            || std::env::var("SHOTORI_DEBUG_SETTINGS_CUSTOM_COLORS").as_deref() == Ok("1"),
        color,
        recording: std::env::var("SHOTORI_DEBUG_SETTINGS_RECORDING")
            .ok()
            .filter(|id| {
                crate::actions::CONFIGURABLE_KEYS
                    .iter()
                    .any(|(key, _)| key == id)
            }),
        query: std::env::var("SHOTORI_DEBUG_SETTINGS_QUERY").unwrap_or_default(),
        font: std::env::var("SHOTORI_DEBUG_SETTINGS_FONT")
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite() && (12.0..=24.0).contains(value)),
    }
});

/// Inspect the lower part of a settings page on a seat without input.
pub(crate) fn debug_settings_scroll(scroll: &ScrollHandle) {
    if let Some(offset) = SCENE.scroll {
        scroll.set_offset(point(px(0.), px(-offset.max(0.))));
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
                    Box::new(crate::actions::ToggleSpotlight),
                )
            } else {
                (
                    bounds.origin + point(px(416.), px(150.)),
                    point(px(200.), px(100.)),
                    Box::new(crate::actions::ToggleSelect),
                )
            };
            if let Err(error) = win.update(cx, |_, window, cx| {
                if action == "spotlightdraw" {
                    window.dispatch_action(Box::new(crate::actions::ToggleSelect), cx);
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
            let settings = crate::model::settings::current();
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
                window.dispatch_action(Box::new(crate::actions::ToggleText), cx);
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
                    window.dispatch_action(Box::new(crate::actions::ToggleSelect), cx);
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
                window.dispatch_action(Box::new(crate::ui::ocr_setup::OcrSetupConfirm), cx);
            }) {
                eprintln!("[shotori] could not confirm OCR setup: {error}");
            }
            return;
        }
        if let Err(error) = win.update(cx, |_, window, cx| {
            let action: Box<dyn gpui_kit::Action> = match action.as_str() {
                "copy" => Box::new(CopySelection),
                "save" => Box::new(SaveSelection),
                "pin" => Box::new(crate::actions::PinSelection),
                "ocr" => Box::new(OcrSelection),
                "qr" => Box::new(QrSelection),
                "clear" => Box::new(ClearAnnotations),
                "scroll" => Box::new(crate::actions::ScrollSelection),
                _ => Box::new(QuitOverlay),
            };
            window.dispatch_action(action, cx);
        }) {
            eprintln!("[shotori] could not dispatch review action: {error}");
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::parse_selection;

    #[test]
    fn debug_selection_requires_exact_finite_geometry() {
        assert!(parse_selection("-4,0,1.25,2").is_some());
        for invalid in [
            "NaN,0,1,2",
            "1,2,3,inf",
            "1,bad,2,3,4",
            "1,2,3,0",
            "0,0,1,2,3",
        ] {
            assert!(parse_selection(invalid).is_none());
        }
    }
}

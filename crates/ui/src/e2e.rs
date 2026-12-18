//! Shared headless appearance and settings overrides.
use gpui_kit::*;
use std::sync::LazyLock;

pub static APPEARANCE: LazyLock<Option<WindowAppearance>> =
    LazyLock::new(
        || match std::env::var("SHOTORI_DEBUG_APPEARANCE").as_deref() {
            Ok("dark") => Some(WindowAppearance::Dark),
            Ok("light") => Some(WindowAppearance::Light),
            _ => None,
        },
    );
pub fn window_appearance(window: &Window) -> WindowAppearance {
    (*APPEARANCE).unwrap_or_else(|| window.appearance())
}

pub struct SettingsScene {
    pub page: Option<String>,
    pub color: Option<(String, bool)>,
    pub custom_colors: bool,
    pub recording: Option<String>,
    pub query: String,
    pub font: Option<f32>,
}

pub static SETTINGS: LazyLock<SettingsScene> = LazyLock::new(|| {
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
            .filter(|id| actions::CONFIGURABLE_KEYS.iter().any(|(key, _)| key == id)),
        query: std::env::var("SHOTORI_DEBUG_SETTINGS_QUERY").unwrap_or_default(),
        font: std::env::var("SHOTORI_DEBUG_SETTINGS_FONT")
            .ok()
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite() && (12.0..=24.0).contains(value)),
    }
});

/// Inspect the lower part of a settings page on a seat without input.
pub fn debug_settings_scroll(scroll: &ScrollHandle) {
    if let Some(offset) = std::env::var("SHOTORI_DEBUG_SETTINGS_SCROLL")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|v| v.is_finite())
    {
        scroll.set_offset(point(px(0.), px(-offset.max(0.))));
    }
}

/// Install non-UI overrides before dispatching a capture or pin command.
/// The sheet only receives a sink, keeping file I/O outside the matcher.
pub fn init() {
    if let Some(path) = std::env::var_os("SHOTORI_DEBUG_SAVE_PATH") {
        save_dialog::set_fixed_path(path.into());
    }
    if let Some(path) = std::env::var_os("SHOTORI_DEBUG_SHEET_LOG") {
        use std::io::Write;
        let path = std::path::PathBuf::from(path);
        model::scroll_sheet::set_log_sink(move |msg| {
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

use model::selection::Selection;
pub struct Scene {
    pub target: Option<String>,
    pub selection: Selection,
    pub editing: Option<String>,
    pub action: Option<String>,
}

pub static SCENE: LazyLock<Scene> = LazyLock::new(|| Scene {
    target: std::env::var("SHOTORI_DEBUG_TARGET").ok(),
    selection: std::env::var("SHOTORI_DEBUG_SELECTION")
        .ok()
        .as_deref()
        .and_then(parse_selection)
        .unwrap_or(Selection::Idle),
    editing: std::env::var("SHOTORI_DEBUG_EDITING_SCENE").ok(),
    action: std::env::var("SHOTORI_DEBUG_ACTION").ok(),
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

pub fn debug_editing_scene(session: &mut model::session::ScreenshotSession, output: &str) {
    let Some(scene) = SCENE.editing.as_deref() else {
        return;
    };
    let Some(bounds) = session.selection().bounds() else {
        return;
    };
    if scene == "rectangle" || scene == "ellipse" {
        session.edit_annotations(|a| {
            let kind = if scene == "rectangle" {
                annotation::ShapeKind::Rectangle
            } else {
                annotation::ShapeKind::Ellipse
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
            a.toggle(annotation::ShapeKind::Number);
            for (row, filled) in [(0., true), (64., false)] {
                for color_ix in 0..model::settings::PALETTE {
                    a.deselect();
                    a.set_color(color_ix);
                    a.set_number_fill(filled);
                    a.set_number_format(annotation::NumberFormat::Decimal);
                    let pos = bounds.origin + point(px(60. + color_ix as f32 * 56.), px(60. + row));
                    a.begin(pos, bounds, false);
                    a.end();
                }
            }
            for (index, format) in [
                annotation::NumberFormat::Decimal,
                annotation::NumberFormat::Alphabetic,
                annotation::NumberFormat::Roman,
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
            a.toggle(annotation::ShapeKind::Rectangle);
            a.begin(p(100., 110.), bounds, false);
            a.drag_to(p(210., 170.), bounds, false);
            a.end();
            a.toggle(annotation::ShapeKind::Arrow);
            a.begin(p(80., 400.), bounds, false);
            a.drag_to(p(500., 430.), bounds, false);
            a.end();
            a.toggle(annotation::ShapeKind::Magnifier);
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
            a.toggle(annotation::ShapeKind::Spotlight);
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
            a.toggle(annotation::ShapeKind::Text);
            for (row, style) in [
                annotation::text::TextStyle::default(),
                annotation::text::TextStyle {
                    bold: true,
                    italic: true,
                    outline: Some(0xffffffff),
                    ..Default::default()
                },
                annotation::text::TextStyle {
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
        a.toggle(annotation::ShapeKind::Rectangle);
        a.begin(p(80., 70.), bounds, false);
        a.drag_to(p(290., 220.), bounds, false);
        a.end();
        a.toggle(annotation::ShapeKind::Arrow);
        a.begin(p(350., 150.), bounds, false);
        a.drag_to(p(530., 150.), bounds, false);
        a.end();
        a.toggle(annotation::ShapeKind::Select);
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

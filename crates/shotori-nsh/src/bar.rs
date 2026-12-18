//! Native Shell toolbar. Paint and pointer routing share the same wrapped grid.
use super::{Button, ShapeKind, settings};
use gpui_kit::{AssetSource, Pixels, Size};
use nsh_core::{element::ImageSrc, prelude::*};
use settings::ToolbarItem;
use ui::toolbar::{ButtonIcon, ToolbarSource, meta_for};

pub fn kind(id: &str) -> Option<ShapeKind> {
    use ShapeKind::*;
    Some(match id {
        "select" => Select,
        "rectangle" => Rectangle,
        "ellipse" => Ellipse,
        "line" => Line,
        "polyline" => Polyline,
        "arrow" => Arrow,
        "number" => Number,
        "pencil" => Pencil,
        "highlighter" => Highlighter,
        "mosaic" => Mosaic,
        "blur" => Blur,
        "magnifier" => Magnifier,
        "spotlight" => Spotlight,
        "eraser" => Eraser,
        "text" => Text,
        _ => return None,
    })
}

#[derive(Clone, PartialEq)]
pub struct Bar {
    x: f32,
    y: f32,
    columns: usize,
    items: Vec<String>,
    active: Option<ShapeKind>,
    color: usize,
}

const CELL: f32 = 32.;
const PAD: f32 = 5.;
impl Bar {
    pub fn new([l, t, r, b]: [f32; 4], size: Size<Pixels>, a: &annotation::Annotations) -> Self {
        let config = settings::current();
        let mut items: Vec<String> = config
            .row()
            .iter()
            .filter(|item| !matches!(item, ToolbarItem::Separator))
            .map(|item| item.id().into_owned())
            .collect();
        if matches!(a.tool(), Some(ShapeKind::Mosaic | ShapeKind::Blur)) {
            items.push("blur".into());
        }
        if a.tool().is_some() {
            items.extend(["smaller".into(), "larger".into()]);
            items.extend((0..a.palette().len()).map(|n| format!("color:{n}")));
        }
        let w = f32::from(size.width);
        let h = f32::from(size.height);
        let columns = (((w - 2. * PAD) / CELL) as usize).min(items.len()).max(1);
        let width = columns as f32 * CELL + 2. * PAD;
        let height = items.len().div_ceil(columns) as f32 * CELL + 2. * PAD;
        let x = ((l + r - width) / 2.).clamp(0., (w - width).max(0.));
        let y = if b + height + 8. <= h {
            b + 8.
        } else if t >= height + 8. {
            t - height - 8.
        } else {
            (h - height - 6.).max(0.)
        };
        Self {
            x,
            y,
            columns,
            items,
            active: a.tool(),
            color: a.color_index(),
        }
    }
    pub fn hit(&self, x: f32, y: f32) -> Option<String> {
        let x = x - self.x - PAD;
        let y = y - self.y - PAD;
        if x < 0. || y < 0. || x >= self.columns as f32 * CELL {
            return None;
        }
        self.items
            .get((y / CELL) as usize * self.columns + (x / CELL) as usize)
            .cloned()
    }
    pub fn render(&self) -> impl IntoElement {
        let c = ui::theme::c();
        let mut panel = view()
            .absolute()
            .left(px(self.x))
            .top(px(self.y))
            .w(px(self.columns as f32 * CELL + 2. * PAD))
            .h(px(
                self.items.len().div_ceil(self.columns) as f32 * CELL + 2. * PAD
            ))
            .rounded(px(10.))
            .bg(rgba(c.toolbar_bg));
        for (i, id) in self.items.iter().enumerate() {
            let color = id
                .strip_prefix("color:")
                .and_then(|s| s.parse::<usize>().ok());
            let active =
                kind(id).is_some_and(|k| Some(k) == self.active) || color == Some(self.color);
            let mut cell = view()
                .absolute()
                .left(px(PAD + (i % self.columns) as f32 * CELL))
                .top(px(PAD + (i / self.columns) as f32 * CELL))
                .w(px(CELL - 2.))
                .h(px(CELL - 2.))
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .bg(rgba(if active {
                    c.toolbar_selected
                } else {
                    c.toolbar_bg
                }));
            if let Some(index) = color {
                cell = cell.child(
                    view()
                        .rounded(px(9.))
                        .w(px(18.))
                        .h(px(18.))
                        .bg(rgba(settings::current().annotation_colors()[index])),
                );
            } else if let Some(meta) = Button::from_id(id).and_then(meta_for) {
                let path = match meta.icon {
                    ButtonIcon::Kit(name) => name.path().to_string(),
                    ButtonIcon::Own(path) => path.into(),
                };
                match ToolbarSource.load(&path) {
                    Ok(Some(bytes)) => {
                        let svg = String::from_utf8_lossy(&bytes)
                            .replace("currentColor", &format!("#{:06x}", c.toolbar_text >> 8));
                        cell = cell.child(image(ImageSrc::svg_markup(&svg)).w(px(18.)).h(px(18.)));
                    }
                    _ => {
                        cell = cell.child(
                            text(meta.label().into_owned()).text_color(rgba(c.toolbar_text)),
                        );
                    }
                }
            } else {
                let label = match id.as_str() {
                    "smaller" => "−".into(),
                    "larger" => "+".into(),
                    "blur" => i18n::t!("toolbar.filter_blur").into_owned(),
                    _ => settings::current()
                        .custom_action(id.trim_start_matches("custom:"))
                        .map(|a| a.name.chars().take(2).collect())
                        .unwrap_or_default(),
                };
                cell = cell.child(text(label).text_color(rgba(c.toolbar_text)));
            }
            panel = panel.child(cell);
        }
        panel
    }
}

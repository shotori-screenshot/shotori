//! `[annotation]` settings block: initial tool sizes, styles, swatch indices,
//! and editing defaults.

use std::path::Path;

use serde::Deserialize;

use super::{AnnotationSettings, PALETTE};
use ::annotation::text::TextWrap;
use ::annotation::{ArrowStyle, HighlightBlend, NumberFormat};

pub const ARROW_STYLES: [ArrowStyle; 7] = [
    ArrowStyle::Open,
    ArrowStyle::Filled,
    ArrowStyle::Triangle,
    ArrowStyle::Outline,
    ArrowStyle::DoubleOpen,
    ArrowStyle::DoubleTriangle,
    ArrowStyle::Dimension,
];

pub const fn arrow_style_id(style: ArrowStyle) -> &'static str {
    match style {
        ArrowStyle::Open => "open",
        ArrowStyle::DoubleOpen => "double_open",
        ArrowStyle::Outline => "outline",
        ArrowStyle::Filled => "filled",
        ArrowStyle::Dimension => "dimension",
        ArrowStyle::Triangle => "triangle",
        ArrowStyle::DoubleTriangle => "double_triangle",
    }
}

pub fn arrow_style_from_id(id: &str) -> Option<ArrowStyle> {
    ARROW_STYLES
        .iter()
        .copied()
        .find(|s| arrow_style_id(*s) == id.trim())
}

pub const HIGHLIGHT_BLENDS: [HighlightBlend; 2] =
    [HighlightBlend::Multiply, HighlightBlend::Translucent];

pub const fn highlight_blend_id(blend: HighlightBlend) -> &'static str {
    match blend {
        HighlightBlend::Multiply => "multiply",
        HighlightBlend::Translucent => "translucent",
    }
}

pub fn highlight_blend_from_id(id: &str) -> Option<HighlightBlend> {
    HIGHLIGHT_BLENDS
        .iter()
        .copied()
        .find(|b| highlight_blend_id(*b) == id.trim())
}

pub const NUMBER_FORMATS: [NumberFormat; 3] = [
    NumberFormat::Decimal,
    NumberFormat::Alphabetic,
    NumberFormat::Roman,
];

pub const fn number_format_id(format: NumberFormat) -> &'static str {
    match format {
        NumberFormat::Decimal => "decimal",
        NumberFormat::Alphabetic => "alphabetic",
        NumberFormat::Roman => "roman",
    }
}

pub fn number_format_from_id(id: &str) -> Option<NumberFormat> {
    NUMBER_FORMATS
        .iter()
        .copied()
        .find(|f| number_format_id(*f) == id.trim())
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct AnnotationFile {
    text_wrap: Option<String>,
    renumber_on_delete: Option<bool>,
    default_color_index: Option<i64>,
    highlighter_color_index: Option<i64>,
    stroke_width: Option<i64>,
    highlighter_width: Option<i64>,
    highlighter_blend: Option<String>,
    mosaic_strength: Option<i64>,
    eraser_size: Option<i64>,
    text_size: Option<i64>,
    number_size: Option<i64>,
    number_fill: Option<bool>,
    number_format: Option<String>,
    arrow_style: Option<String>,
    smooth_pencil: Option<bool>,
    spotlight_opacity: Option<i64>,
    spotlight_ellipse: Option<bool>,
    magnifier_zoom: Option<i64>,
    magnifier_ellipse: Option<bool>,
    magnifier_shadow: Option<bool>,
    geometry_radius: Option<i64>,
    geometry_fill: Option<bool>,
    text_bold: Option<bool>,
    text_outline: Option<bool>,
}

fn bounded_u8(
    raw: Option<i64>,
    min: i64,
    max: i64,
    default: u8,
    key: &str,
    path: &Path,
    errors: &mut Vec<String>,
) -> u8 {
    match raw {
        None => default,
        Some(v) if (min..=max).contains(&v) => v as u8,
        Some(v) => {
            errors.push(format!(
                "{}: annotation.{key} = {v} must be in {min}..={max} (using {default})",
                path.display()
            ));
            default
        }
    }
}

fn bounded_swatch(
    raw: Option<i64>,
    default: usize,
    key: &str,
    path: &Path,
    errors: &mut Vec<String>,
) -> usize {
    let max = (PALETTE - 1) as i64;
    match raw {
        None => default,
        Some(v) if (0..=max).contains(&v) => v as usize,
        Some(v) => {
            errors.push(format!(
                "{}: annotation.{key} = {v} must be in 0..={max} (using {default})",
                path.display()
            ));
            default
        }
    }
}

impl AnnotationFile {
    pub(super) fn resolve(self, path: &Path, errors: &mut Vec<String>) -> AnnotationSettings {
        let d = AnnotationSettings::default();
        let text_wrap = self.text_wrap.as_deref().map_or(d.text_wrap, |id| {
            TextWrap::from_id(id).unwrap_or_else(|| {
                errors.push(format!(
                    "{}: unknown annotation.text_wrap {id:?} (using word)",
                    path.display()
                ));
                d.text_wrap
            })
        });
        let highlighter_blend =
            self.highlighter_blend
                .as_deref()
                .map_or(d.highlighter_blend, |id| {
                    highlight_blend_from_id(id).unwrap_or_else(|| {
                        errors.push(format!(
                            "{}: unknown annotation.highlighter_blend {id:?} (using multiply)",
                            path.display()
                        ));
                        d.highlighter_blend
                    })
                });
        let number_format = self.number_format.as_deref().map_or(d.number_format, |id| {
            number_format_from_id(id).unwrap_or_else(|| {
                errors.push(format!(
                    "{}: unknown annotation.number_format {id:?} (using decimal)",
                    path.display()
                ));
                d.number_format
            })
        });
        let arrow_style = self.arrow_style.as_deref().map_or(d.arrow_style, |id| {
            arrow_style_from_id(id).unwrap_or_else(|| {
                errors.push(format!(
                    "{}: unknown annotation.arrow_style {id:?} (using open)",
                    path.display()
                ));
                d.arrow_style
            })
        });

        AnnotationSettings {
            text_wrap,
            renumber_on_delete: self.renumber_on_delete.unwrap_or(d.renumber_on_delete),
            default_color_index: bounded_swatch(
                self.default_color_index,
                d.default_color_index,
                "default_color_index",
                path,
                errors,
            ),
            highlighter_color_index: bounded_swatch(
                self.highlighter_color_index,
                d.highlighter_color_index,
                "highlighter_color_index",
                path,
                errors,
            ),
            stroke_width: bounded_u8(
                self.stroke_width,
                1,
                20,
                d.stroke_width,
                "stroke_width",
                path,
                errors,
            ),
            highlighter_width: bounded_u8(
                self.highlighter_width,
                8,
                60,
                d.highlighter_width,
                "highlighter_width",
                path,
                errors,
            ),
            highlighter_blend,
            mosaic_strength: bounded_u8(
                self.mosaic_strength,
                4,
                48,
                d.mosaic_strength,
                "mosaic_strength",
                path,
                errors,
            ),
            eraser_size: bounded_u8(
                self.eraser_size,
                8,
                96,
                d.eraser_size,
                "eraser_size",
                path,
                errors,
            ),
            text_size: bounded_u8(
                self.text_size,
                12,
                72,
                d.text_size,
                "text_size",
                path,
                errors,
            ),
            number_size: bounded_u8(
                self.number_size,
                16,
                64,
                d.number_size,
                "number_size",
                path,
                errors,
            ),
            number_fill: self.number_fill.unwrap_or(d.number_fill),
            number_format,
            arrow_style,
            smooth_pencil: self.smooth_pencil.unwrap_or(d.smooth_pencil),
            spotlight_opacity: bounded_u8(
                self.spotlight_opacity,
                0,
                100,
                d.spotlight_opacity,
                "spotlight_opacity",
                path,
                errors,
            ),
            spotlight_ellipse: self.spotlight_ellipse.unwrap_or(d.spotlight_ellipse),
            magnifier_zoom: bounded_u8(
                self.magnifier_zoom,
                1,
                8,
                d.magnifier_zoom,
                "magnifier_zoom",
                path,
                errors,
            ),
            magnifier_ellipse: self.magnifier_ellipse.unwrap_or(d.magnifier_ellipse),
            magnifier_shadow: self.magnifier_shadow.unwrap_or(d.magnifier_shadow),
            geometry_radius: bounded_u8(
                self.geometry_radius,
                0,
                48,
                d.geometry_radius,
                "geometry_radius",
                path,
                errors,
            ),
            geometry_fill: self.geometry_fill.unwrap_or(d.geometry_fill),
            text_bold: self.text_bold.unwrap_or(d.text_bold),
            text_outline: self.text_outline.unwrap_or(d.text_outline),
        }
    }
}

pub(super) fn write_toml(
    values: &AnnotationSettings,
    root: &mut toml::map::Map<String, toml::Value>,
    path: &Path,
) -> Result<(), String> {
    let section = root
        .entry("annotation")
        .or_insert_with(|| toml::Value::Table(toml::map::Map::new()));
    let Some(t) = section.as_table_mut() else {
        return Err(format!(
            "{}: [annotation] is not a table — refusing to overwrite",
            path.display()
        ));
    };
    t.insert("text_wrap".into(), toml::Value::from(values.text_wrap.id()));
    t.insert(
        "renumber_on_delete".into(),
        toml::Value::from(values.renumber_on_delete),
    );
    t.insert(
        "default_color_index".into(),
        toml::Value::from(values.default_color_index as i64),
    );
    t.insert(
        "highlighter_color_index".into(),
        toml::Value::from(values.highlighter_color_index as i64),
    );
    t.insert(
        "stroke_width".into(),
        toml::Value::from(i64::from(values.stroke_width)),
    );
    t.insert(
        "highlighter_width".into(),
        toml::Value::from(i64::from(values.highlighter_width)),
    );
    t.insert(
        "highlighter_blend".into(),
        toml::Value::from(highlight_blend_id(values.highlighter_blend)),
    );
    t.insert(
        "mosaic_strength".into(),
        toml::Value::from(i64::from(values.mosaic_strength)),
    );
    t.insert(
        "eraser_size".into(),
        toml::Value::from(i64::from(values.eraser_size)),
    );
    t.insert(
        "text_size".into(),
        toml::Value::from(i64::from(values.text_size)),
    );
    t.insert(
        "number_size".into(),
        toml::Value::from(i64::from(values.number_size)),
    );
    t.insert("number_fill".into(), toml::Value::from(values.number_fill));
    t.insert(
        "number_format".into(),
        toml::Value::from(number_format_id(values.number_format)),
    );
    t.insert(
        "arrow_style".into(),
        toml::Value::from(arrow_style_id(values.arrow_style)),
    );
    t.insert(
        "smooth_pencil".into(),
        toml::Value::from(values.smooth_pencil),
    );
    t.insert(
        "spotlight_opacity".into(),
        toml::Value::from(i64::from(values.spotlight_opacity)),
    );
    t.insert(
        "spotlight_ellipse".into(),
        toml::Value::from(values.spotlight_ellipse),
    );
    t.insert(
        "magnifier_zoom".into(),
        toml::Value::from(i64::from(values.magnifier_zoom)),
    );
    t.insert(
        "magnifier_ellipse".into(),
        toml::Value::from(values.magnifier_ellipse),
    );
    t.insert(
        "magnifier_shadow".into(),
        toml::Value::from(values.magnifier_shadow),
    );
    t.insert(
        "geometry_radius".into(),
        toml::Value::from(i64::from(values.geometry_radius)),
    );
    t.insert(
        "geometry_fill".into(),
        toml::Value::from(values.geometry_fill),
    );
    t.insert("text_bold".into(), toml::Value::from(values.text_bold));
    t.insert(
        "text_outline".into(),
        toml::Value::from(values.text_outline),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_enum_ids_round_trip() {
        for style in ARROW_STYLES {
            assert_eq!(arrow_style_from_id(arrow_style_id(style)), Some(style));
        }
        for blend in HIGHLIGHT_BLENDS {
            assert_eq!(
                highlight_blend_from_id(highlight_blend_id(blend)),
                Some(blend)
            );
        }
        for fmt in NUMBER_FORMATS {
            assert_eq!(number_format_from_id(number_format_id(fmt)), Some(fmt));
        }
    }
}

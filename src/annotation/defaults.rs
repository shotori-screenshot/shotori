//! Pure tool defaults and palette shared by the canvas and settings codec.
use super::{ArrowStyle, HighlightBlend, NumberFormat, text::TextWrap};

/// How many swatches the annotation palette carries. Lives here (not
/// in the theme): the swatch board is toolbar configuration — WHICH
/// colors the brushes offer — not part of the visual appearance. The
/// built-in themes never disagreed on it either (every palette
/// inherited dark's board), so the move changed no behavior.
pub const PALETTE: usize = 7;

/// Stable swatch identifiers for diagnostics and translation keys. Index-aligned with [`DEFAULT_ANNOTATION_COLORS`].
pub const PALETTE_NAMES: [&str; PALETTE] =
    ["Red", "Orange", "Yellow", "Green", "Blue", "Black", "White"];

/// The factory swatch board — the historical palette every built-in
/// theme carried. Opaque on purpose: exported PNGs must be solid.
pub const DEFAULT_ANNOTATION_COLORS: [u32; PALETTE] = [
    0xFF4545FF, 0xFF8A32FF, 0xFFD43BFF, 0x40C878FF, 0x409CFFFF, 0x222222FF, 0xFFFFFFFF,
];

/// `[annotation]` configuration block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AnnotationSettings {
    pub text_wrap: TextWrap,
    pub renumber_on_delete: bool,
    /// Initial swatch index (`0..PALETTE`, default `0` = Red) for strokes,
    /// shapes, badges, and text.
    pub default_color_index: usize,
    /// Initial swatch index (`0..PALETTE`, default `2` = Yellow) for highlighter.
    pub highlighter_color_index: usize,
    /// Initial width (`1..=20`, default `3`) for shapes, lines, arrows, and pencil.
    pub stroke_width: u8,
    /// Initial highlighter brush width (`8..=60`, default `20`).
    pub highlighter_width: u8,
    pub highlighter_blend: HighlightBlend,
    /// Initial mosaic / blur strength (`4..=48`, default `16`).
    pub mosaic_strength: u8,
    /// Initial eraser brush diameter (`8..=96`, default `32`).
    pub eraser_size: u8,
    /// Initial text font size (`12..=72`, default `24`).
    pub text_size: u8,
    /// Initial sequence badge diameter (`16..=64`, default `32`).
    pub number_size: u8,
    /// Fill sequence badges by default (`true` = solid circle, `false` = outline ring).
    pub number_fill: bool,
    pub number_format: NumberFormat,
    pub arrow_style: ArrowStyle,
    /// Smooth freehand pencil strokes (`true` by default).
    pub smooth_pencil: bool,
    /// Initial spotlight backdrop opacity percentage (`0..=100`, default `55`).
    pub spotlight_opacity: u8,
    /// Default spotlight cutout shape (`false` = rectangle, `true` = ellipse).
    pub spotlight_ellipse: bool,
    /// Initial magnifier lens zoom (`1..=8`, default `2`).
    pub magnifier_zoom: u8,
    /// Default magnifier lens shape (`false` = rectangle, `true` = circle/ellipse).
    pub magnifier_ellipse: bool,
    /// Default drop shadow on magnifier lenses.
    pub magnifier_shadow: bool,
    /// Default rectangle corner radius (`0..=48`, default `0`).
    pub geometry_radius: u8,
    /// Default filled geometry mode for rectangles and ellipses.
    pub geometry_fill: bool,
    /// Default bold text annotations.
    pub text_bold: bool,
    /// Default high-contrast white outline around text annotations.
    pub text_outline: bool,
}

impl Default for AnnotationSettings {
    fn default() -> Self {
        Self {
            text_wrap: TextWrap::default(),
            renumber_on_delete: false,
            default_color_index: 0,
            highlighter_color_index: 2,
            stroke_width: 3,
            highlighter_width: 20,
            highlighter_blend: HighlightBlend::Multiply,
            mosaic_strength: 16,
            eraser_size: 32,
            text_size: 24,
            number_size: 32,
            number_fill: true,
            number_format: NumberFormat::Decimal,
            arrow_style: ArrowStyle::Open,
            smooth_pencil: true,
            spotlight_opacity: 55,
            spotlight_ellipse: false,
            magnifier_zoom: 2,
            magnifier_ellipse: false,
            magnifier_shadow: false,
            geometry_radius: 0,
            geometry_fill: false,
            text_bold: false,
            text_outline: false,
        }
    }
}

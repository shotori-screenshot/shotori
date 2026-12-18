//! Presentation of settings values, shared by desktop exits and UI controls.
use crate::annotation::{ArrowStyle, HighlightBlend, NumberFormat};
use crate::model::settings::*;

/// Search all shipped languages without switching the process locale.
pub(crate) fn search_matches(keys: &[&str], query: &str) -> bool {
    rust_i18n::available_locales!().iter().any(|locale| {
        keys.iter().any(|key| {
            crate::i18n::t!(*key, locale = locale.as_ref())
                .to_lowercase()
                .contains(query)
        })
    })
}

impl Language {
    /// Sidebar-row label. Only the "Auto" row is translated (languages
    /// name themselves — an English row must read "English" in every
    /// locale). `String` for the same dynamic-key reason as
    /// [`OcrModel::label`].
    pub fn label(self) -> String {
        match self {
            Self::Auto => crate::i18n::t!("settings.general.language.system").to_string(),
            Self::English => crate::i18n::t!("settings.general.language.english").to_string(),
            Self::ChineseSimplified => {
                crate::i18n::t!("settings.general.language.chinese").to_string()
            }
        }
    }
}

impl SizeLabelMode {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Logical => crate::i18n::t!("settings.capture.size_label.logical"),
            Self::Physical => crate::i18n::t!("settings.capture.size_label.physical"),
            Self::Bounds => crate::i18n::t!("settings.capture.size_label.bounds"),
            Self::Hidden => crate::i18n::t!("settings.capture.size_label.hidden"),
        }
    }
}

impl LoupeSize {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Small => crate::i18n::t!("settings.capture.loupe_size.small"),
            Self::Medium => crate::i18n::t!("settings.capture.loupe_size.medium"),
            Self::Large => crate::i18n::t!("settings.capture.loupe_size.large"),
        }
    }
}

impl ScrollAxisSetting {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Vertical => crate::i18n::t!("settings.scroll.axis.vertical"),
            Self::Horizontal => crate::i18n::t!("settings.scroll.axis.horizontal"),
        }
    }
}

impl ScrollTransparencyMode {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Auto => crate::i18n::t!("settings.scroll.transparency_mode.auto"),
            Self::Custom => crate::i18n::t!("settings.scroll.transparency_mode.custom"),
            Self::Off => crate::i18n::t!("settings.scroll.transparency_mode.disabled"),
        }
    }
}

impl PinZoomModifier {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::None => crate::i18n::t!("settings.pin.zoom_modifier.none"),
            Self::Ctrl => crate::i18n::t!("settings.pin.zoom_modifier.ctrl"),
            Self::Alt => crate::i18n::t!("settings.pin.zoom_modifier.alt"),
            Self::Shift => crate::i18n::t!("settings.pin.zoom_modifier.shift"),
        }
    }
}

impl PinOpacityModifier {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Ctrl => crate::i18n::t!("settings.pin.opacity_modifier.ctrl"),
            Self::Alt => crate::i18n::t!("settings.pin.opacity_modifier.alt"),
            Self::Shift => crate::i18n::t!("settings.pin.opacity_modifier.shift"),
            Self::None => crate::i18n::t!("settings.pin.opacity_modifier.none"),
            Self::Disabled => crate::i18n::t!("settings.pin.opacity_modifier.disabled"),
        }
    }
}

impl PinDoubleClick {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::None => crate::i18n::t!("settings.pin.double_click.none"),
            Self::Close => crate::i18n::t!("settings.pin.double_click.close"),
            Self::CopyAndClose => crate::i18n::t!("settings.pin.double_click.copy_close"),
            Self::ResetZoom => crate::i18n::t!("settings.pin.double_click.reset_zoom"),
            Self::Collapse => crate::i18n::t!("settings.pin.double_click.collapse"),
        }
    }
}

impl CustomActionInput {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::File => crate::i18n::t!("settings.custom_actions.input.file"),
            Self::Stdin => crate::i18n::t!("settings.custom_actions.input.stdin"),
            Self::OcrText => crate::i18n::t!("settings.custom_actions.input.ocr_text"),
            Self::None => crate::i18n::t!("settings.custom_actions.input.none"),
        }
    }
}

impl CustomActionSource {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Annotated => crate::i18n::t!("settings.custom_actions.source.annotated"),
            Self::Raw => crate::i18n::t!("settings.custom_actions.source.raw"),
        }
    }
}

impl CustomActionOutput {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::CopyText => crate::i18n::t!("settings.custom_actions.output.copy_text"),
            Self::CopyImage => crate::i18n::t!("settings.custom_actions.output.copy_image"),
            Self::Pin => crate::i18n::t!("settings.custom_actions.output.pin"),
            Self::Notify => crate::i18n::t!("settings.custom_actions.output.notify"),
            Self::Json => crate::i18n::t!("settings.custom_actions.output.json"),
            Self::Ignore => crate::i18n::t!("settings.custom_actions.output.ignore"),
        }
    }
}

impl ExportFormat {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Png => crate::i18n::t!("settings.export.format.png"),
            Self::Jpeg => crate::i18n::t!("settings.export.format.jpeg"),
            Self::Webp => crate::i18n::t!("settings.export.format.webp"),
        }
    }
}

impl PngCompression {
    pub fn label(self) -> std::borrow::Cow<'static, str> {
        match self {
            Self::Fast => crate::i18n::t!("settings.export.png_compression.fast"),
            Self::Balanced => crate::i18n::t!("settings.export.png_compression.balanced"),
            Self::Best => crate::i18n::t!("settings.export.png_compression.best"),
        }
    }
}

impl OcrModel {
    /// Human-readable model name (setup dialog, settings rows).
    /// Locale-dependent since i18n — resolved through the shared table
    /// (`ocr.model.{id}.label`), so this cannot stay `const`. The key
    /// is derived from the stable [`OcrModel::id`] at runtime (hence
    /// `String`, not `Cow<'static>`: rust-i18n's missing-key fallback
    /// borrows the lookup key); a missing column degrades to English.
    pub fn label(self) -> String {
        let key = format!("ocr.model.{}.label", self.id());
        crate::i18n::t!(key.as_str()).to_string()
    }

    /// Which scripts the recognition dictionary covers
    /// (`ocr.model.{id}.langs`).
    pub fn languages(self) -> String {
        let key = format!("ocr.model.{}.langs", self.id());
        crate::i18n::t!(key.as_str()).to_string()
    }

    /// Speed/accuracy/download positioning
    /// (`ocr.model.{id}.tier`).
    pub fn tier(self) -> String {
        let key = format!("ocr.model.{}.tier", self.id());
        crate::i18n::t!(key.as_str()).to_string()
    }
}

pub(crate) fn arrow_style_label(style: ArrowStyle) -> std::borrow::Cow<'static, str> {
    match style {
        ArrowStyle::Open => crate::i18n::t!("toolbar.arrow_open"),
        ArrowStyle::DoubleOpen => crate::i18n::t!("toolbar.arrow_double_open"),
        ArrowStyle::Outline => crate::i18n::t!("toolbar.arrow_outline"),
        ArrowStyle::Filled => crate::i18n::t!("toolbar.arrow_filled"),
        ArrowStyle::Dimension => crate::i18n::t!("toolbar.arrow_dimension"),
        ArrowStyle::Triangle => crate::i18n::t!("toolbar.arrow_triangle"),
        ArrowStyle::DoubleTriangle => crate::i18n::t!("toolbar.arrow_double_triangle"),
    }
}

pub(crate) fn highlight_blend_label(blend: HighlightBlend) -> std::borrow::Cow<'static, str> {
    match blend {
        HighlightBlend::Multiply => crate::i18n::t!("toolbar.highlighter_multiply"),
        HighlightBlend::Translucent => crate::i18n::t!("toolbar.highlighter_translucent"),
    }
}

pub(crate) fn number_format_label(format: NumberFormat) -> std::borrow::Cow<'static, str> {
    match format {
        NumberFormat::Decimal => crate::i18n::t!("settings.annotation.number_format.decimal"),
        NumberFormat::Alphabetic => crate::i18n::t!("settings.annotation.number_format.alphabetic"),
        NumberFormat::Roman => crate::i18n::t!("settings.annotation.number_format.roman"),
    }
}

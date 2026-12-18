//! Presentation of settings values, shared by desktop exits and UI controls.
use ::settings::*;
use annotation::{ArrowStyle, HighlightBlend, NumberFormat};

/// Search all shipped languages without switching the process locale.
pub fn search_matches(keys: &[&str], query: &str) -> bool {
    rust_i18n::available_locales!().iter().any(|locale| {
        keys.iter().any(|key| {
            crate::t!(*key, locale = locale.as_ref())
                .to_lowercase()
                .contains(query)
        })
    })
}

pub trait Label {
    type Text;
    fn label(self) -> Self::Text;
}

pub trait OcrLabels {
    fn languages(self) -> String;
    fn tier(self) -> String;
}

impl Label for Language {
    type Text = String;
    /// Sidebar-row label. Only the "Auto" row is translated (languages
    /// name themselves — an English row must read "English" in every
    /// locale). `String` for the same dynamic-key reason as
    /// [`OcrModel::label`].
    fn label(self) -> Self::Text {
        match self {
            Self::Auto => crate::t!("settings.general.language.system").to_string(),
            Self::English => crate::t!("settings.general.language.english").to_string(),
            Self::ChineseSimplified => crate::t!("settings.general.language.chinese").to_string(),
        }
    }
}

impl Label for SizeLabelMode {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Logical => crate::t!("settings.capture.size_label.logical"),
            Self::Physical => crate::t!("settings.capture.size_label.physical"),
            Self::Bounds => crate::t!("settings.capture.size_label.bounds"),
            Self::Hidden => crate::t!("settings.capture.size_label.hidden"),
        }
    }
}

impl Label for LoupeSize {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Small => crate::t!("settings.capture.loupe_size.small"),
            Self::Medium => crate::t!("settings.capture.loupe_size.medium"),
            Self::Large => crate::t!("settings.capture.loupe_size.large"),
        }
    }
}

impl Label for ScrollAxisSetting {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Vertical => crate::t!("settings.scroll.axis.vertical"),
            Self::Horizontal => crate::t!("settings.scroll.axis.horizontal"),
        }
    }
}

impl Label for ScrollTransparencyMode {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Auto => crate::t!("settings.scroll.transparency_mode.auto"),
            Self::Custom => crate::t!("settings.scroll.transparency_mode.custom"),
            Self::Off => crate::t!("settings.scroll.transparency_mode.disabled"),
        }
    }
}

impl Label for PinZoomModifier {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::None => crate::t!("settings.pin.zoom_modifier.none"),
            Self::Ctrl => crate::t!("settings.pin.zoom_modifier.ctrl"),
            Self::Alt => crate::t!("settings.pin.zoom_modifier.alt"),
            Self::Shift => crate::t!("settings.pin.zoom_modifier.shift"),
        }
    }
}

impl Label for PinOpacityModifier {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Ctrl => crate::t!("settings.pin.opacity_modifier.ctrl"),
            Self::Alt => crate::t!("settings.pin.opacity_modifier.alt"),
            Self::Shift => crate::t!("settings.pin.opacity_modifier.shift"),
            Self::None => crate::t!("settings.pin.opacity_modifier.none"),
            Self::Disabled => crate::t!("settings.pin.opacity_modifier.disabled"),
        }
    }
}

impl Label for PinDoubleClick {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::None => crate::t!("settings.pin.double_click.none"),
            Self::Close => crate::t!("settings.pin.double_click.close"),
            Self::CopyAndClose => crate::t!("settings.pin.double_click.copy_close"),
            Self::ResetZoom => crate::t!("settings.pin.double_click.reset_zoom"),
            Self::Collapse => crate::t!("settings.pin.double_click.collapse"),
        }
    }
}

impl Label for CustomActionInput {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::File => crate::t!("settings.custom_actions.input.file"),
            Self::Stdin => crate::t!("settings.custom_actions.input.stdin"),
            Self::OcrText => crate::t!("settings.custom_actions.input.ocr_text"),
            Self::None => crate::t!("settings.custom_actions.input.none"),
        }
    }
}

impl Label for CustomActionSource {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Annotated => crate::t!("settings.custom_actions.source.annotated"),
            Self::Raw => crate::t!("settings.custom_actions.source.raw"),
        }
    }
}

impl Label for CustomActionOutput {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::CopyText => crate::t!("settings.custom_actions.output.copy_text"),
            Self::CopyImage => crate::t!("settings.custom_actions.output.copy_image"),
            Self::Pin => crate::t!("settings.custom_actions.output.pin"),
            Self::Notify => crate::t!("settings.custom_actions.output.notify"),
            Self::Json => crate::t!("settings.custom_actions.output.json"),
            Self::Ignore => crate::t!("settings.custom_actions.output.ignore"),
        }
    }
}

impl Label for ExportFormat {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Png => crate::t!("settings.export.format.png"),
            Self::Jpeg => crate::t!("settings.export.format.jpeg"),
            Self::Webp => crate::t!("settings.export.format.webp"),
        }
    }
}

impl Label for PngCompression {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Fast => crate::t!("settings.export.png_compression.fast"),
            Self::Balanced => crate::t!("settings.export.png_compression.balanced"),
            Self::Best => crate::t!("settings.export.png_compression.best"),
        }
    }
}

impl Label for OcrModel {
    type Text = String;
    /// Human-readable model name (setup dialog, settings rows).
    /// Locale-dependent since i18n — resolved through the shared table
    /// (`ocr.model.{id}.label`), so this cannot stay `const`. The key
    /// is derived from the stable [`OcrModel::id`] at runtime (hence
    /// `String`, not `Cow<'static>`: rust-i18n's missing-key fallback
    /// borrows the lookup key); a missing column degrades to English.
    fn label(self) -> Self::Text {
        let key = format!("ocr.model.{}.label", self.id());
        crate::t!(key.as_str()).to_string()
    }
}

impl OcrLabels for OcrModel {
    /// Which scripts the recognition dictionary covers
    /// (`ocr.model.{id}.langs`).
    fn languages(self) -> String {
        let key = format!("ocr.model.{}.langs", self.id());
        crate::t!(key.as_str()).to_string()
    }

    /// Speed/accuracy/download positioning
    /// (`ocr.model.{id}.tier`).
    fn tier(self) -> String {
        let key = format!("ocr.model.{}.tier", self.id());
        crate::t!(key.as_str()).to_string()
    }
}

pub fn arrow_style_label(style: ArrowStyle) -> std::borrow::Cow<'static, str> {
    match style {
        ArrowStyle::Open => crate::t!("toolbar.arrow_open"),
        ArrowStyle::DoubleOpen => crate::t!("toolbar.arrow_double_open"),
        ArrowStyle::Outline => crate::t!("toolbar.arrow_outline"),
        ArrowStyle::Filled => crate::t!("toolbar.arrow_filled"),
        ArrowStyle::Dimension => crate::t!("toolbar.arrow_dimension"),
        ArrowStyle::Triangle => crate::t!("toolbar.arrow_triangle"),
        ArrowStyle::DoubleTriangle => crate::t!("toolbar.arrow_double_triangle"),
    }
}

pub fn highlight_blend_label(blend: HighlightBlend) -> std::borrow::Cow<'static, str> {
    match blend {
        HighlightBlend::Multiply => crate::t!("toolbar.highlighter_multiply"),
        HighlightBlend::Translucent => crate::t!("toolbar.highlighter_translucent"),
    }
}

pub fn number_format_label(format: NumberFormat) -> std::borrow::Cow<'static, str> {
    match format {
        NumberFormat::Decimal => crate::t!("settings.annotation.number_format.decimal"),
        NumberFormat::Alphabetic => crate::t!("settings.annotation.number_format.alphabetic"),
        NumberFormat::Roman => crate::t!("settings.annotation.number_format.roman"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ocr_model_metadata_keys_all_resolve() {
        // label/languages/tier derive their table keys from id() at
        // runtime — a typo'd id column would silently fall back to the
        // KEY ITSELF in the UI. Guard: every field must resolve to
        // something other than the key.
        for model in OcrModel::ALL {
            for (field, value) in [
                ("label", model.label()),
                ("langs", model.languages()),
                ("tier", model.tier()),
            ] {
                assert_ne!(
                    value,
                    format!("ocr.model.{}.{}", model.id(), field),
                    "{} table column is missing for {}",
                    field,
                    model.id()
                );
            }
        }
    }
}

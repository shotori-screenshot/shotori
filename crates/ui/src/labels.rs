//! Presentation of settings values, shared by editor and settings controls.
use annotation::{ArrowStyle, HighlightBlend, NumberFormat};
use model::settings::*;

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
            Self::Auto => i18n::t!("settings.general.language.system").to_string(),
            Self::English => i18n::t!("settings.general.language.english").to_string(),
            Self::ChineseSimplified => i18n::t!("settings.general.language.chinese").to_string(),
            Self::ChineseTraditional => {
                i18n::t!("settings.general.language.chinese_traditional").to_string()
            }
            Self::Japanese => i18n::t!("settings.general.language.japanese").to_string(),
            Self::Korean => i18n::t!("settings.general.language.korean").to_string(),
            Self::Spanish => i18n::t!("settings.general.language.spanish").to_string(),
            Self::French => i18n::t!("settings.general.language.french").to_string(),
            Self::German => i18n::t!("settings.general.language.german").to_string(),
            Self::Portuguese => i18n::t!("settings.general.language.portuguese").to_string(),
            Self::Russian => i18n::t!("settings.general.language.russian").to_string(),
        }
    }
}

impl Label for SizeLabelMode {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Logical => i18n::t!("settings.capture.size_label.logical"),
            Self::Physical => i18n::t!("settings.capture.size_label.physical"),
            Self::Bounds => i18n::t!("settings.capture.size_label.bounds"),
            Self::Hidden => i18n::t!("settings.capture.size_label.hidden"),
        }
    }
}

impl Label for LoupeSize {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Small => i18n::t!("settings.capture.loupe_size.small"),
            Self::Medium => i18n::t!("settings.capture.loupe_size.medium"),
            Self::Large => i18n::t!("settings.capture.loupe_size.large"),
        }
    }
}

impl Label for ScrollAxisSetting {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Vertical => i18n::t!("settings.scroll.axis.vertical"),
            Self::Horizontal => i18n::t!("settings.scroll.axis.horizontal"),
        }
    }
}

impl Label for ScrollTransparencyMode {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Auto => i18n::t!("settings.scroll.transparency_mode.auto"),
            Self::Custom => i18n::t!("settings.scroll.transparency_mode.custom"),
            Self::Off => i18n::t!("settings.scroll.transparency_mode.disabled"),
        }
    }
}

impl Label for PinZoomModifier {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::None => i18n::t!("settings.pin.zoom_modifier.none"),
            Self::Ctrl => i18n::t!(if cfg!(target_os = "macos") {
                "settings.pin.zoom_modifier.ctrl_mac"
            } else {
                "settings.pin.zoom_modifier.ctrl"
            }),
            Self::Alt => i18n::t!(if cfg!(target_os = "macos") {
                "settings.pin.zoom_modifier.alt_mac"
            } else {
                "settings.pin.zoom_modifier.alt"
            }),
            Self::Shift => i18n::t!("settings.pin.zoom_modifier.shift"),
        }
    }
}

impl Label for PinOpacityModifier {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Ctrl => i18n::t!(if cfg!(target_os = "macos") {
                "settings.pin.opacity_modifier.ctrl_mac"
            } else {
                "settings.pin.opacity_modifier.ctrl"
            }),
            Self::Alt => i18n::t!(if cfg!(target_os = "macos") {
                "settings.pin.opacity_modifier.alt_mac"
            } else {
                "settings.pin.opacity_modifier.alt"
            }),
            Self::Shift => i18n::t!("settings.pin.opacity_modifier.shift"),
            Self::None => i18n::t!("settings.pin.opacity_modifier.none"),
            Self::Disabled => i18n::t!("settings.pin.opacity_modifier.disabled"),
        }
    }
}

impl Label for PinDoubleClick {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::None => i18n::t!("settings.pin.double_click.none"),
            Self::Close => i18n::t!("settings.pin.double_click.close"),
            Self::CopyAndClose => i18n::t!("settings.pin.double_click.copy_close"),
            Self::ResetZoom => i18n::t!("settings.pin.double_click.reset_zoom"),
            Self::Collapse => i18n::t!("settings.pin.double_click.collapse"),
        }
    }
}

impl Label for CustomActionInput {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::File => i18n::t!("settings.custom_actions.input.file"),
            Self::Stdin => i18n::t!("settings.custom_actions.input.stdin"),
            Self::OcrText => i18n::t!("settings.custom_actions.input.ocr_text"),
            Self::None => i18n::t!("settings.custom_actions.input.none"),
        }
    }
}

impl Label for CustomActionSource {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Annotated => i18n::t!("settings.custom_actions.source.annotated"),
            Self::Raw => i18n::t!("settings.custom_actions.source.raw"),
        }
    }
}

impl Label for CustomActionOutput {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::CopyText => i18n::t!("settings.custom_actions.output.copy_text"),
            Self::CopyImage => i18n::t!("settings.custom_actions.output.copy_image"),
            Self::Pin => i18n::t!("settings.custom_actions.output.pin"),
            Self::Notify => i18n::t!("settings.custom_actions.output.notify"),
            Self::Json => i18n::t!("settings.custom_actions.output.json"),
            Self::Ignore => i18n::t!("settings.custom_actions.output.ignore"),
        }
    }
}

impl Label for ExportFormat {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Png => i18n::t!("settings.export.format.png"),
            Self::Jpeg => i18n::t!("settings.export.format.jpeg"),
            Self::Webp => i18n::t!("settings.export.format.webp"),
        }
    }
}

impl Label for PngCompression {
    type Text = std::borrow::Cow<'static, str>;
    fn label(self) -> Self::Text {
        match self {
            Self::Fast => i18n::t!("settings.export.png_compression.fast"),
            Self::Balanced => i18n::t!("settings.export.png_compression.balanced"),
            Self::Best => i18n::t!("settings.export.png_compression.best"),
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
        i18n::t!(key.as_str()).to_string()
    }
}

impl OcrLabels for OcrModel {
    /// Which scripts the recognition dictionary covers
    /// (`ocr.model.{id}.langs`).
    fn languages(self) -> String {
        let key = format!("ocr.model.{}.langs", self.id());
        i18n::t!(key.as_str()).to_string()
    }

    /// Speed/accuracy/download positioning
    /// (`ocr.model.{id}.tier`).
    fn tier(self) -> String {
        let key = format!("ocr.model.{}.tier", self.id());
        i18n::t!(key.as_str()).to_string()
    }
}

pub fn arrow_style_label(style: ArrowStyle) -> std::borrow::Cow<'static, str> {
    match style {
        ArrowStyle::Open => i18n::t!("toolbar.arrow_open"),
        ArrowStyle::DoubleOpen => i18n::t!("toolbar.arrow_double_open"),
        ArrowStyle::Outline => i18n::t!("toolbar.arrow_outline"),
        ArrowStyle::Filled => i18n::t!("toolbar.arrow_filled"),
        ArrowStyle::Dimension => i18n::t!("toolbar.arrow_dimension"),
        ArrowStyle::Triangle => i18n::t!("toolbar.arrow_triangle"),
        ArrowStyle::DoubleTriangle => i18n::t!("toolbar.arrow_double_triangle"),
    }
}

pub fn highlight_blend_label(blend: HighlightBlend) -> std::borrow::Cow<'static, str> {
    match blend {
        HighlightBlend::Multiply => i18n::t!("toolbar.highlighter_multiply"),
        HighlightBlend::Translucent => i18n::t!("toolbar.highlighter_translucent"),
    }
}

pub fn number_format_label(format: NumberFormat) -> std::borrow::Cow<'static, str> {
    match format {
        NumberFormat::Decimal => i18n::t!("settings.annotation.number_format.decimal"),
        NumberFormat::Alphabetic => i18n::t!("settings.annotation.number_format.alphabetic"),
        NumberFormat::Roman => i18n::t!("settings.annotation.number_format.roman"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alt_wheel_labels_follow_platform_modifier() {
        let expected = if cfg!(target_os = "macos") {
            "⌥"
        } else {
            "Alt"
        };
        let zoom = PinZoomModifier::Alt.label();
        let opacity = PinOpacityModifier::Alt.label();
        assert!(zoom.contains(expected), "{zoom}");
        assert!(opacity.contains(expected), "{opacity}");
    }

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

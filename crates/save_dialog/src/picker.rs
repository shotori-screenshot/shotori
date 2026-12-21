//! The child only chooses a path. Encoding and all file writes stay in
//! the parent, so a late portal reply cannot commit an abandoned save.
use ::system::{DialogBackend, DialogKind, DialogRequest, System};
use model::settings::ExportFormat;
use std::path::{Path, PathBuf};

use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(120);

pub enum Picker {
    Image(ExportFormat),
    Video,
    SaveTemplate,
    OpenTemplate,
    OpenSvg,
    Folder,
}

impl Picker {
    fn request<'a>(&self, directory: Option<&'a Path>, name: &'a str) -> DialogRequest<'a> {
        let mut filters: Vec<(String, &'static [&'static str])> = Vec::new();
        let (kind, title) = match *self {
            Self::Image(preferred) => {
                for fmt in std::iter::once(preferred)
                    .chain(ExportFormat::ALL.into_iter().filter(|&f| f != preferred))
                {
                    filters.push((
                        super::filter_label(fmt).to_string(),
                        fmt.filter_extensions(),
                    ));
                }
                (DialogKind::Save, i18n::t!("save.dialog_title"))
            }
            Self::Video => {
                filters.push((i18n::t!("record.save.mp4_filter").to_string(), &["mp4"]));
                (DialogKind::Save, i18n::t!("record.save.dialog_title"))
            }
            Self::OpenSvg => {
                filters.push((
                    i18n::t!("settings.custom_actions.form.svg_filter").to_string(),
                    &["svg"],
                ));
                (
                    DialogKind::Open,
                    i18n::t!("settings.custom_actions.form.import_svg_title"),
                )
            }
            Self::Folder => (
                DialogKind::Folder,
                i18n::t!("settings.export.save_dir.pick_title"),
            ),
            Self::SaveTemplate | Self::OpenTemplate => {
                filters.push((
                    i18n::t!("settings.ocr_page.custom.toml_filter").to_string(),
                    &["toml"],
                ));
                if matches!(self, Self::SaveTemplate) {
                    (
                        DialogKind::Save,
                        i18n::t!("settings.ocr_page.custom.new_title"),
                    )
                } else {
                    (
                        DialogKind::Open,
                        i18n::t!("settings.ocr_page.custom.pick_title"),
                    )
                }
            }
        };
        DialogRequest {
            kind,
            title: title.into_owned(),
            directory,
            name,
            filters,
        }
    }

    pub fn choose(&self, dir: Option<&Path>, name: &str) -> Option<PathBuf> {
        let result = System::pick(self.request(dir, name), TIMEOUT);
        match result {
            Ok(path) => path,
            Err(error) => {
                eprintln!("[shotori] file picker failed: {error:#}");
                let body = if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::TimedOut)
                {
                    i18n::t!("save.picker_timeout")
                } else {
                    i18n::t!("save.picker_failed")
                };
                notification::send(i18n::t!("save.picker_title").as_ref(), body.as_ref());
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_requests_preserve_intent_and_filter_order() {
        let dir = Path::new("screens");
        for fmt in ExportFormat::ALL {
            let request = Picker::Image(fmt).request(Some(dir), "screen");
            assert!(matches!(request.kind, DialogKind::Save));
            assert_eq!(request.directory, Some(dir));
            assert_eq!(request.filters[0].1, fmt.filter_extensions());
            assert_eq!(request.filters.len(), ExportFormat::ALL.len());
        }
        assert!(matches!(
            Picker::Video.request(Some(dir), "clip.mp4").kind,
            DialogKind::Save
        ));
        assert_eq!(
            Picker::Video.request(Some(dir), "clip.mp4").filters[0].1,
            &["mp4"]
        );
        assert!(matches!(
            Picker::OpenTemplate.request(None, "").kind,
            DialogKind::Open
        ));
        assert!(matches!(
            Picker::Folder.request(None, "").kind,
            DialogKind::Folder
        ));
    }
}

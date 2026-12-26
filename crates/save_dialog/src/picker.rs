//! The child only chooses a path. Encoding and all file writes stay in
//! the parent, so a late portal reply cannot commit an abandoned save.
use super::RecordingFormat;
use ::system::{DialogBackend, DialogKind, DialogRequest, System};
use model::settings::ExportFormat;
use std::path::{Path, PathBuf};

use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(120);

pub enum Picker {
    Image {
        preferred: ExportFormat,
        width: u32,
        height: u32,
    },
    Video(RecordingFormat),
    SaveTemplate,
    OpenTemplate,
    OpenSvg,
    Folder,
}

impl Picker {
    fn request<'a>(&self, directory: Option<&'a Path>, name: &'a str) -> DialogRequest<'a> {
        let mut filters: Vec<(String, &'static [&'static str])> = Vec::new();
        let (kind, title) = match *self {
            Self::Image {
                preferred,
                width,
                height,
            } => {
                let preferred = preferred.for_dimensions(width, height);
                for fmt in std::iter::once(preferred)
                    .chain(ExportFormat::ALL.into_iter().filter(|&f| f != preferred))
                    .filter(|&f| f.for_dimensions(width, height) == f)
                {
                    filters.push((
                        super::filter_label(fmt).to_string(),
                        fmt.filter_extensions(),
                    ));
                }
                (DialogKind::Save, i18n::t!("save.dialog_title"))
            }
            Self::Video(preferred) => {
                let mp4 = (
                    i18n::t!("record.save.mp4_filter").into_owned(),
                    &["mp4"][..],
                );
                let gif = (
                    i18n::t!("record.save.gif_filter").into_owned(),
                    &["gif"][..],
                );
                let title = match preferred {
                    RecordingFormat::Mp4 => {
                        filters.extend([mp4, gif]);
                        i18n::t!("record.save.dialog_title")
                    }
                    RecordingFormat::Gif => {
                        filters.extend([gif, mp4]);
                        i18n::t!("record.save.gif")
                    }
                };
                (DialogKind::Save, title)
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

    /// Only cancellation may discard a finished recording. The caller owns
    /// error feedback because a video can offer a recovery path.
    pub fn choose(&self, dir: Option<&Path>, name: &str) -> anyhow::Result<Option<PathBuf>> {
        System::pick(self.request(dir, name), TIMEOUT)
    }

    pub(super) fn choose_image(
        &self,
        dir: Option<&Path>,
        name: &str,
        retry: bool,
    ) -> anyhow::Result<Option<PathBuf>> {
        let mut request = self.request(dir, name);
        if retry {
            // Notifications may be disabled or hidden behind the picker.
            request.title = i18n::t!("save.retry_title").into_owned();
        }
        System::pick(request, TIMEOUT)
    }
}

pub(super) fn report_error(error: &anyhow::Error) {
    let body = if error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::TimedOut)
        || matches!(
            error.downcast_ref::<std::sync::mpsc::RecvTimeoutError>(),
            Some(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
        i18n::t!("save.picker_timeout")
    } else {
        i18n::t!("save.picker_failed")
    };
    notification::send(i18n::t!("save.picker_title").as_ref(), body.as_ref());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_requests_preserve_intent_and_filter_order() {
        let dir = Path::new("screens");
        for fmt in ExportFormat::ALL {
            let request = Picker::Image {
                preferred: fmt,
                width: 640,
                height: 480,
            }
            .request(Some(dir), "screen");
            assert!(matches!(request.kind, DialogKind::Save));
            assert_eq!(request.directory, Some(dir));
            assert_eq!(request.filters[0].1, fmt.filter_extensions());
            assert_eq!(request.filters.len(), ExportFormat::ALL.len());
        }
        assert!(matches!(
            Picker::Video(RecordingFormat::Mp4)
                .request(Some(dir), "clip.mp4")
                .kind,
            DialogKind::Save
        ));
        assert_eq!(
            Picker::Video(RecordingFormat::Mp4)
                .request(Some(dir), "clip.mp4")
                .filters[0]
                .1,
            &["mp4"]
        );
        let gif = Picker::Video(RecordingFormat::Gif).request(Some(dir), "clip.gif");
        assert_eq!(gif.filters[0].1, &["gif"]);
        assert_eq!(gif.filters[1].1, &["mp4"]);
        assert!(matches!(gif.kind, DialogKind::Save));
        assert!(matches!(
            Picker::OpenTemplate.request(None, "").kind,
            DialogKind::Open
        ));
        assert!(matches!(
            Picker::Folder.request(None, "").kind,
            DialogKind::Folder
        ));
    }

    #[test]
    fn long_sheet_filters_only_offer_encodable_formats() {
        for (height, formats) in [
            (16_384, vec!["webp", "png", "jpg"]),
            (16_385, vec!["png", "jpg"]),
            (65_536, vec!["png"]),
        ] {
            let request = Picker::Image {
                preferred: ExportFormat::Webp,
                width: 200,
                height,
            }
            .request(None, "sheet");
            let offered: Vec<_> = request.filters.iter().map(|(_, ext)| ext[0]).collect();
            assert_eq!(offered, formats);
        }
    }
}

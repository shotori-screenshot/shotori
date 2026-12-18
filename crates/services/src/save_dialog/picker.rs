//! The child only chooses a path. Encoding and all file writes stay in
//! the parent, so a late portal reply cannot commit an abandoned save.
use ::platform::system::{DialogBackend, System};
use anyhow::Context;
use model::settings::ExportFormat;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub const PICKER_ARG: &str = "--file-dialog";
const TIMEOUT: Duration = Duration::from_secs(120);

pub enum Picker {
    Image(ExportFormat),
    SaveTemplate,
    OpenTemplate,
    OpenSvg,
    Folder,
}

impl Picker {
    fn id(&self) -> &'static str {
        match self {
            Self::Image(fmt) => fmt.id(),
            Self::SaveTemplate => "save-template",
            Self::OpenSvg => "open-svg",
            Self::OpenTemplate => "open-template",
            Self::Folder => "folder",
        }
    }

    /// Called outside GPUI dispatch. Only the directory and suggested
    /// name cross the process boundary, never the captured image.
    pub fn choose(&self, dir: Option<&Path>, name: &str) -> Option<PathBuf> {
        let result = std::env::current_exe()
            .map_err(anyhow::Error::from)
            .and_then(|exe| {
                let mut cmd = Command::new(exe);
                cmd.arg(PICKER_ARG)
                    .arg(self.id())
                    .arg(&*rust_i18n::locale())
                    .arg(dir.unwrap_or_else(|| Path::new("")))
                    .arg(name);
                System::request(&mut cmd, TIMEOUT)
            });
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
                crate::notify::send(i18n::t!("save.picker_title").as_ref(), body.as_ref());
                None
            }
        }
    }
}

pub fn picker_main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(2);
    let mode = args.next().context("missing dialog mode")?;
    let locale = args.next().context("missing dialog locale")?;
    let directory = args.next().context("missing dialog directory")?;
    let name = args.next().context("missing dialog filename")?;
    rust_i18n::set_locale(locale.to_str().context("invalid locale")?);
    let mut dialog = rfd::FileDialog::new().set_can_create_directories(true);
    if !directory.is_empty() {
        dialog = dialog.set_directory(directory);
    }
    if !name.is_empty() {
        dialog = dialog.set_file_name(name.to_string_lossy());
    }
    let mode = mode.to_str().context("invalid dialog mode")?;
    let path = match mode {
        "open-svg" => dialog
            .set_title(i18n::t!("settings.custom_actions.form.import_svg_title").as_ref())
            .add_filter(
                i18n::t!("settings.custom_actions.form.svg_filter").as_ref(),
                &["svg"],
            )
            .pick_file(),
        "folder" => dialog
            .set_title(i18n::t!("settings.export.save_dir.pick_title").as_ref())
            .pick_folder(),
        "save-template" | "open-template" => {
            let save = mode == "save-template";
            let title = if save {
                "settings.ocr_page.custom.new_title"
            } else {
                "settings.ocr_page.custom.pick_title"
            };
            dialog = dialog.set_title(i18n::t!(title).as_ref()).add_filter(
                i18n::t!("settings.ocr_page.custom.toml_filter").as_ref(),
                &["toml"],
            );
            if save {
                dialog.save_file()
            } else {
                dialog.pick_file()
            }
        }
        id => {
            let preferred = ExportFormat::from_id(id).context("invalid export format")?;
            dialog = dialog.set_title(i18n::t!("save.dialog_title").as_ref());
            for fmt in std::iter::once(preferred)
                .chain(ExportFormat::ALL.into_iter().filter(|&f| f != preferred))
            {
                dialog =
                    dialog.add_filter(super::filter_label(fmt).as_ref(), fmt.filter_extensions());
            }
            dialog.save_file()
        }
    };
    if let Some(path) = path {
        System::reply(&path)?;
    }
    Ok(())
}

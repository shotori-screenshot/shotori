//! SVG selection, validation and import into the user icon directory.

use super::*;

impl SettingsWindow {
    fn imported_svg_picked(
        &mut self,
        picked: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(src) = picked else {
            return;
        };
        let bytes = match std::fs::read(&src) {
            Ok(b) if toolbar::looks_like_svg(&b) => b,
            Ok(_) => {
                if let Some(ed) = &mut self.custom_actions_page.editing {
                    ed.form_error = Some(
                        crate::i18n::t!("settings.custom_actions.error.invalid_svg").to_string(),
                    );
                }
                cx.notify();
                return;
            }
            Err(e) => {
                if let Some(ed) = &mut self.custom_actions_page.editing {
                    ed.form_error = Some(e.to_string());
                }
                cx.notify();
                return;
            }
        };

        let icon_value = if let Some(cfg) = self.effective_config_dir() {
            let dest_dir = icons_dir(&cfg);
            let stem = self
                .custom_actions_page
                .editing
                .as_ref()
                .map(|ed| ed.id_input.read(cx).value().trim().to_ascii_lowercase())
                .filter(|s| is_valid_custom_action_id(s))
                .or_else(|| {
                    src.file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| s.to_ascii_lowercase())
                        .filter(|s| is_valid_custom_action_id(s))
                })
                .unwrap_or_else(|| "custom-icon".to_owned());
            let file_name = format!("{stem}.svg");
            let dest_path = dest_dir.join(&file_name);
            if std::fs::create_dir_all(&dest_dir)
                .and_then(|_| std::fs::write(&dest_path, &bytes))
                .is_ok()
            {
                file_name
            } else {
                src.display().to_string()
            }
        } else {
            src.display().to_string()
        };

        if let Some(ed) = &mut self.custom_actions_page.editing {
            ed.form_error = None;
            ed.icon_input
                .update(cx, |inp, cx| inp.set_value(icon_value, window, cx));
        }
        cx.notify();
    }
}

pub(super) fn pick_svg_file(entity: Entity<SettingsWindow>, cx: &mut App) {
    let mut dialog = rfd::FileDialog::new()
        .set_title(crate::i18n::t!("settings.custom_actions.form.import_svg_title").as_ref())
        .add_filter(
            crate::i18n::t!("settings.custom_actions.form.svg_filter").as_ref(),
            &["svg"],
        );
    if let Some(dir) = crate::model::settings::config_dir()
        .map(|d| icons_dir(&d))
        .filter(|d| d.is_dir())
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
    {
        dialog = dialog.set_directory(dir);
    }
    let (tx, rx) = async_channel::bounded::<Option<PathBuf>>(1);
    std::thread::spawn(move || {
        let picked = dialog.pick_file();
        drop(tx.send_blocking(picked));
    });
    cx.spawn(async move |cx| {
        if let Ok(picked) = rx.recv().await {
            cx.update(|cx| {
                // Find the settings window to update the InputState with `&mut Window`.
                for handle in cx.windows() {
                    if let Ok(()) = handle.update(cx, |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            this.imported_svg_picked(picked.clone(), window, cx);
                        });
                    }) {
                        break;
                    }
                }
            });
        }
    })
    .detach();
}

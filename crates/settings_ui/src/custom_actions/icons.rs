//! SVG selection, validation and import into the user icon directory.

use super::*;
use ::platform::system::{DirectoryBackend, System};

impl SettingsWindow {
    fn imported_svg_picked(&mut self, src: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let bytes = match toolbar::read_svg(&src) {
            Ok(Some(b)) => b,
            Ok(_) => {
                if let Some(ed) = &mut self.custom_actions_page.editing {
                    ed.form_error =
                        Some(i18n::t!("settings.custom_actions.error.invalid_svg").to_string());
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
            match std::fs::create_dir_all(&dest_dir)
                .and_then(|_| std::fs::write(&dest_path, &bytes))
            {
                Ok(()) => file_name,
                Err(error) => {
                    eprintln!(
                        "[shotori] could not copy icon to {}: {error}",
                        dest_path.display()
                    );
                    src.display().to_string()
                }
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

pub(super) fn pick_svg_file(entity: Entity<SettingsWindow>, window: &Window, cx: &mut App) {
    let Some(draft) = entity.read(cx).custom_actions_page.editing.as_ref() else {
        return;
    };
    let input = draft.icon_input.entity_id();
    let handle = window.window_handle();
    let dir = entity
        .read(cx)
        .effective_config_dir()
        .map(|d| icons_dir(&d))
        .filter(|d| d.is_dir())
        .or_else(|| System::home().map(PathBuf::from));
    let task = cx
        .background_executor()
        .spawn(async move { services::save_dialog::Picker::OpenSvg.choose(dir.as_deref(), "") });
    cx.spawn(async move |cx| {
        let Some(path) = task.await else { return };
        if let Err(error) = handle.update(cx, |_, window, cx| {
            entity.update(cx, |this, cx| {
                // Cancelling or replacing the draft while the picker is open
                // must not import the old choice into the new action.
                if this
                    .custom_actions_page
                    .editing
                    .as_ref()
                    .is_some_and(|draft| draft.icon_input.entity_id() == input)
                {
                    this.imported_svg_picked(path, window, cx);
                }
            });
        }) {
            eprintln!("[shotori] SVG picker window unavailable: {error}");
        }
    })
    .detach();
}

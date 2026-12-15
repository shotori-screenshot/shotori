//! Custom toolbar actions manager card inside the Capture & Toolbar settings
//! page: list inline (`settings.toml`) and drop-in (`~/.config/shotori/actions/`)
//! actions, toggle toolbar placement, import custom SVG icons, and create/edit
//! inline actions with live validation.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::base::slider::{SliderEvent, SliderState, SliderValue};
use gpui_kit::base::{Button, IndexPath};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_kit::component::select::{Select, SelectEvent, SelectState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme, Icon};
use gpui_kit::*;

use crate::model::settings::{
    BUILTIN_ICON_IDS, CustomAction, CustomActionInput, CustomActionOrigin, CustomActionOutput,
    CustomActionSource, DEFAULT_TIMEOUT_SECS, MAX_TIMEOUT_SECS, MIN_TIMEOUT_SECS, ToolbarItem,
    actions_dir, icons_dir, is_valid_custom_action_id, slugify_custom_action_id,
};
use crate::ui::{theme, toolbar};

use super::{SettingsWindow, card_row, help_tooltip, layout, open_external, palette};
mod editor;
mod icons;
mod row;
use editor::build_editor;
use icons::pick_svg_file;

#[derive(Clone)]
struct CustomInputItem(CustomActionInput);

impl SearchableListItem for CustomInputItem {
    type Value = CustomActionInput;

    fn title(&self) -> SharedString {
        self.0.label().into_owned().into()
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone)]
struct CustomSourceItem(CustomActionSource);

impl SearchableListItem for CustomSourceItem {
    type Value = CustomActionSource;

    fn title(&self) -> SharedString {
        self.0.label().into_owned().into()
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Clone)]
struct CustomOutputItem(CustomActionOutput);

impl SearchableListItem for CustomOutputItem {
    type Value = CustomActionOutput;

    fn title(&self) -> SharedString {
        self.0.label().into_owned().into()
    }

    fn value(&self) -> &Self::Value {
        &self.0
    }
}

#[derive(Default)]
pub(super) struct CustomActionsPageState {
    pub(super) editing: Option<EditingAction>,
    reload_flash: bool,
}

pub(super) struct EditingAction {
    /// `None` when creating a new action, `Some(old_id)` when editing an existing one.
    original_id: Option<String>,
    /// While creating, auto-sync `id_input` from `name_input` until the user edits `id_input`.
    id_touched: bool,
    pub(super) name_input: Entity<InputState>,
    pub(super) id_input: Entity<InputState>,
    pub(super) icon_input: Entity<InputState>,
    pub(super) command_input: Entity<InputState>,
    pub(super) working_dir_input: Entity<InputState>,
    pub(super) shortcut_input: Entity<InputState>,
    input_select: Entity<SelectState<SearchableVec<CustomInputItem>>>,
    source_select: Entity<SelectState<SearchableVec<CustomSourceItem>>>,
    output_select: Entity<SelectState<SearchableVec<CustomOutputItem>>>,
    timeout_slider: Entity<SliderState>,
    input_val: CustomActionInput,
    source_val: CustomActionSource,
    output_val: CustomActionOutput,
    close_overlay: bool,
    timeout_secs: u16,
    add_to_toolbar: bool,
    form_error: Option<String>,
    pending_canvas_key: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsWindow {
    /// Resolve the active config directory (derived from `self.path` so tests
    /// using a tempdir stay completely isolated from the host `$HOME`).
    pub(super) fn effective_config_dir(&self) -> Option<PathBuf> {
        self.path
            .as_deref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(crate::model::settings::config_dir)
    }

    pub(super) fn custom_actions_card(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let s = super::palette::surfaces(cx);
        let pill_hover = s.pill_hover;
        let entity = cx.entity();
        let config_dir = self.effective_config_dir();

        let new_label = crate::i18n::t!("settings.custom_actions.new").to_string();
        let new_btn = Button::new("custom-action-new")
            .accessibility_label(new_label.clone())
            .flex()
            .items_center()
            .gap_1p5()
            .px_3p5()
            .h_8()
            .flex_shrink_0()
            .rounded_full()
            .border_1()
            .border_color(cx.theme().primary.opacity(0.65))
            .bg(s.selected_card_bg)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(cx.theme().foreground)
            .hover(move |st| st.bg(pill_hover))
            .focus_visible(|st| st.border_color(cx.theme().ring))
            .on_click({
                let entity = entity.clone();
                move |_, window, cx| {
                    entity.update(cx, |this, cx| this.begin_new_custom_action(window, cx));
                }
            })
            .child(Icon::new(IconName::Plus).size_3p5())
            .child(new_label);

        let folder_label = crate::i18n::t!("settings.custom_actions.open_folder").to_string();
        let folder_btn =
            super::layout::action_button(cx, "custom-actions-open-folder", folder_label, {
                let entity = entity.clone();
                move |_, _, cx| {
                    entity.update(cx, |this, _| this.open_actions_folder());
                }
            });

        let reload_label = if self.custom_actions_page.reload_flash {
            crate::i18n::t!("settings.custom_actions.reloaded").to_string()
        } else {
            crate::i18n::t!("settings.custom_actions.rescan").to_string()
        };
        let rescan_btn = super::layout::action_button(cx, "custom-actions-rescan", reload_label, {
            let entity = entity.clone();
            move |_, _, cx| {
                entity.update(cx, |this, cx| this.rescan_drop_in_actions(cx));
            }
        });

        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(crate::i18n::t!("settings.custom_actions.title").to_string())
                    .child(super::help_tooltip("settings.custom_actions.hint", cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1p5()
                    .child(folder_btn)
                    .child(rescan_btn)
                    .child(new_btn),
            );

        let mut list = div().flex().flex_col().gap_2();
        if self.settings.custom_actions().is_empty() && self.custom_actions_page.editing.is_none() {
            list = list.child(
                div()
                    .p_3p5()
                    .rounded(px(11.))
                    .border_1()
                    .border_color(s.hairline)
                    .bg(s.well_bg)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(crate::i18n::t!("settings.custom_actions.empty").to_string()),
            );
        } else {
            for action in self.settings.custom_actions() {
                list = list.child(self.custom_action_row(action, config_dir.as_deref(), cx));
            }
        }

        let mut card = div()
            .flex()
            .flex_col()
            .gap_4()
            .p(px(18.))
            .w_full()
            .min_w_0()
            .border_1()
            .border_color(s.hairline)
            .rounded(px(16.))
            .bg(s.card_bg)
            .shadow(s.card_shadow)
            .child(header)
            .child(list);

        if let Some(editor) = &self.custom_actions_page.editing {
            card = card.child(self.custom_action_editor_panel(
                editor,
                config_dir.as_deref(),
                window,
                cx,
            ));
        }

        card
    }

    pub(super) fn begin_new_custom_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let seed = CustomAction {
            id: String::new(),
            name: String::new(),
            icon: "cloud-upload".into(),
            command: String::new(),
            working_dir: None,
            input: CustomActionInput::File,
            source: CustomActionSource::Annotated,
            output: CustomActionOutput::CopyText,
            close_overlay: true,
            timeout_secs: DEFAULT_TIMEOUT_SECS,
            shortcut: None,
            origin: CustomActionOrigin::Settings,
        };
        self.custom_actions_page.editing = Some(build_editor(None, &seed, window, cx));
        cx.notify();
    }

    fn begin_edit_custom_action(
        &mut self,
        action: &CustomAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.custom_actions_page.editing =
            Some(build_editor(Some(action.id.clone()), action, window, cx));
        cx.notify();
    }

    pub(super) fn save_editing_custom_action(&mut self, cx: &mut Context<Self>) {
        let Some(ed) = &mut self.custom_actions_page.editing else {
            return;
        };
        let pending = ed.pending_canvas_key.take();
        let original_id = ed.original_id.clone();
        let name_raw = ed.name_input.read(cx).value().trim().to_owned();
        let id_entered = ed.id_input.read(cx).value().trim().to_ascii_lowercase();
        let id_raw = if id_entered.is_empty() && original_id.is_none() && !name_raw.is_empty() {
            slugify_custom_action_id(&name_raw, self.settings.custom_actions())
        } else {
            id_entered
        };
        let icon_raw = ed.icon_input.read(cx).value().trim().to_owned();
        let command = ed.command_input.read(cx).value().trim().to_owned();
        let working_dir_raw = ed.working_dir_input.read(cx).value().trim().to_owned();
        let shortcut_raw = ed.shortcut_input.read(cx).value().trim().to_owned();
        let input = ed.input_val;
        let source = ed.source_val;
        let output = ed.output_val;
        let close_overlay = ed.close_overlay;
        let timeout_secs = ed.timeout_secs.clamp(MIN_TIMEOUT_SECS, MAX_TIMEOUT_SECS);
        let add_to_toolbar = ed.add_to_toolbar;

        if !is_valid_custom_action_id(&id_raw) {
            if let Some(ed) = &mut self.custom_actions_page.editing {
                ed.form_error =
                    Some(crate::i18n::t!("settings.custom_actions.error.invalid_id").to_string());
            }
            cx.notify();
            return;
        }
        if command.is_empty() {
            if let Some(ed) = &mut self.custom_actions_page.editing {
                ed.form_error = Some(
                    crate::i18n::t!("settings.custom_actions.error.empty_command").to_string(),
                );
            }
            cx.notify();
            return;
        }
        let id_clash = self.settings.custom_actions().iter().any(|existing| {
            existing.id == id_raw && original_id.as_deref() != Some(existing.id.as_str())
        });
        if id_clash {
            if let Some(ed) = &mut self.custom_actions_page.editing {
                ed.form_error = Some(
                    crate::i18n::t!("settings.custom_actions.error.duplicate_id", id = id_raw)
                        .to_string(),
                );
            }
            cx.notify();
            return;
        }

        let shortcut = if shortcut_raw.is_empty() {
            None
        } else {
            let Some(shortcut_raw) = crate::actions::normalized_chord(&shortcut_raw) else {
                if let Some(ed) = &mut self.custom_actions_page.editing {
                    ed.form_error = Some(
                        crate::i18n::t!("settings.custom_actions.error.invalid_shortcut")
                            .to_string(),
                    );
                }
                cx.notify();
                return;
            };
            if crate::actions::RESERVED_KEYS.contains(&shortcut_raw.as_str()) {
                if let Some(ed) = &mut self.custom_actions_page.editing {
                    ed.form_error =
                        Some(crate::i18n::t!("settings.keys_page.reserved").to_string());
                }
                cx.notify();
                return;
            }
            let conflict_builtin = self
                .settings
                .keys()
                .iter()
                .find(|(_, k)| k.as_str() == shortcut_raw)
                .map(|(k, _)| super::keys::key_label(k));
            let conflict_custom = self
                .settings
                .custom_actions()
                .iter()
                .find(|a| {
                    original_id.as_deref() != Some(a.id.as_str())
                        && a.id != id_raw
                        && a.shortcut.as_deref() == Some(shortcut_raw.as_str())
                })
                .map(|a| a.name.clone());
            if let Some(other) = conflict_builtin.or(conflict_custom) {
                if let Some(ed) = &mut self.custom_actions_page.editing {
                    ed.form_error = Some(
                        crate::i18n::t!("settings.keys_page.conflict", action = other).to_string(),
                    );
                }
                cx.notify();
                return;
            }
            if crate::actions::shadows_canvas_key(&shortcut_raw)
                && pending.as_ref() != Some(&shortcut_raw)
            {
                if let Some(ed) = &mut self.custom_actions_page.editing {
                    ed.form_error = Some(
                        crate::i18n::t!(
                            "settings.keys_page.canvas_save",
                            keys = crate::actions::pretty_keystroke(&shortcut_raw)
                        )
                        .to_string(),
                    );
                    ed.pending_canvas_key = Some(shortcut_raw);
                }
                cx.notify();
                return;
            }
            Some(shortcut_raw)
        };

        let action = CustomAction {
            id: id_raw.clone(),
            name: if name_raw.is_empty() {
                id_raw.clone()
            } else {
                name_raw
            },
            icon: if icon_raw.is_empty() {
                "sparkles".into()
            } else {
                icon_raw
            },
            command,
            working_dir: (!working_dir_raw.is_empty()).then(|| PathBuf::from(working_dir_raw)),
            input,
            source,
            output,
            close_overlay,
            timeout_secs,
            shortcut,
            origin: CustomActionOrigin::Settings,
        };

        let is_new = original_id.is_none();
        self.settings
            .upsert_custom_action(original_id.as_deref(), action);
        if is_new && add_to_toolbar {
            let item = ToolbarItem::Custom(id_raw);
            if !self.settings.row().contains(&item) {
                let mut row = self.settings.row().to_vec();
                row.push(item);
                self.settings.set_row(row);
            }
        }
        self.custom_actions_page.editing = None;
        self.persist(cx);
    }

    fn delete_custom_action(&mut self, id: &str, cx: &mut Context<Self>) {
        if self
            .custom_actions_page
            .editing
            .as_ref()
            .and_then(|ed| ed.original_id.as_deref())
            == Some(id)
        {
            self.custom_actions_page.editing = None;
        }
        self.settings.remove_custom_action(id);
        self.persist(cx);
    }

    fn toggle_custom_action_on_bar(&mut self, id: &str, cx: &mut Context<Self>) {
        let item = ToolbarItem::Custom(id.to_owned());
        let mut row = self.settings.row().to_vec();
        if let Some(pos) = row.iter().position(|it| it == &item) {
            row.remove(pos);
        } else {
            row.push(item);
        }
        self.commit(row, cx);
    }

    fn open_actions_folder(&self) {
        let Some(cfg) = self.effective_config_dir() else {
            crate::notify::send(
                crate::i18n::t!("settings.general.open_failed.title").as_ref(),
                crate::i18n::t!("settings.no_config_dir").as_ref(),
            );
            return;
        };
        let dir = actions_dir(&cfg);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            crate::notify::send(
                crate::i18n::t!("settings.general.open_failed.title").as_ref(),
                crate::i18n::t!("settings.general.open_failed.body", error = format!("{e}"))
                    .as_ref(),
            );
            return;
        }
        open_external(dir.display().to_string());
    }

    fn rescan_drop_in_actions(&mut self, cx: &mut Context<Self>) {
        let Some(cfg) = self.effective_config_dir() else {
            return;
        };
        let warnings = self.settings.reload_drop_in_actions(&cfg);
        self.error = super::settings_warning(&warnings);
        self.custom_actions_page.reload_flash = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1600))
                .await;
            let Some(this) = this.upgrade() else {
                return;
            };
            this.update(cx, |view, cx| {
                view.custom_actions_page.reload_flash = false;
                cx.notify();
            });
        })
        .detach();
    }
}

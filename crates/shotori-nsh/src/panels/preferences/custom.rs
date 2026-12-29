//! Inline actions share the same validation, ordering and persistence as the CLI.
use super::*;
use settings::{
    CustomAction, CustomActionInput, CustomActionOutput, CustomActionSource, ToolbarItem,
};

fn seed() -> CustomAction {
    CustomAction {
        id: String::new(),
        name: String::new(),
        command: String::new(),
        icon: "cloud-upload".into(),
        working_dir: None,
        input: CustomActionInput::File,
        source: CustomActionSource::Annotated,
        output: CustomActionOutput::CopyText,
        timeout_secs: settings::DEFAULT_TIMEOUT_SECS,
        close_overlay: true,
        shortcut: None,
        origin: Default::default(),
    }
}

fn save(cfg: &mut Settings, old: Option<&str>, mut action: CustomAction, add: bool) -> Result<()> {
    if action.id.is_empty() {
        action.id = settings::slugify_custom_action_id(&action.name, cfg.custom_actions());
    }
    ensure!(
        settings::is_valid_custom_action_id(&action.id),
        "{}",
        tr("settings.custom_actions.error.invalid_id")
    );
    ensure!(
        !action.command.is_empty(),
        "{}",
        tr("settings.custom_actions.error.empty_command")
    );
    ensure!(
        old == Some(&action.id) || cfg.custom_action(&action.id).is_none(),
        "{}",
        i18n::t!(
            "settings.custom_actions.error.duplicate_id",
            id = action.id.clone()
        )
    );
    if let Some(key) = &action.shortcut {
        let normalized = actions::normalized_chord(key)
            .context(tr("settings.custom_actions.error.invalid_shortcut"))?;
        ensure!(
            !actions::RESERVED_KEYS.contains(&normalized.as_str()),
            "{}",
            tr("settings.keys_page.reserved")
        );
        action.shortcut = Some(normalized.clone());
        let conflict = |s: &str| s == normalized;
        if let Some(other) = cfg
            .custom_actions()
            .iter()
            .find(|a| Some(a.id.as_str()) != old && a.shortcut.as_deref().is_some_and(conflict))
        {
            anyhow::bail!(
                "{}",
                i18n::t!("settings.keys_page.conflict", action = other.name.clone())
            );
        }
        if let Some((id, _)) = cfg.keys().iter().find(|(_, v)| conflict(v)) {
            anyhow::bail!(
                "{}",
                i18n::t!("settings.keys_page.conflict", action = id.to_string())
            );
        }
    }
    if action.name.is_empty() {
        action.name = action.id.clone();
    }
    if action.icon.is_empty() {
        action.icon = "sparkles".into();
    }
    let item = ToolbarItem::Custom(action.id.clone());
    cfg.upsert_custom_action(old, action);
    if old.is_none() && add && !cfg.row().contains(&item) {
        let mut row = cfg.row().to_vec();
        row.push(item);
        cfg.set_row(row);
    }
    Ok(())
}

#[derive(PartialEq)]
struct IconDraft {
    name: String,
    bytes: Vec<u8>,
}

impl IconDraft {
    fn read(path: &Path) -> Result<Self> {
        let bytes = ui::toolbar::read_svg(path)?.context("invalid action SVG")?;
        let name = path
            .file_name()
            .context("invalid icon path")?
            .to_string_lossy()
            .into_owned();
        Ok(Self { name, bytes })
    }

    // Only Save touches the icons directory. Keep the bytes in the draft on
    // failure so retrying never requires reopening the original file.
    fn stage(&self, config: &Path, action: &mut CustomAction) -> Result<tempfile::TempPath> {
        use std::io::Write;
        let icons = settings::icons_dir(config);
        std::fs::create_dir_all(&icons)?;
        let mut tmp = tempfile::Builder::new()
            .prefix("custom-")
            .suffix(".svg")
            .tempfile_in(icons)?;
        tmp.write_all(&self.bytes)?;
        tmp.as_file().sync_all()?;
        action.icon = tmp
            .path()
            .file_name()
            .context("invalid icon path")?
            .to_string_lossy()
            .into_owned();
        Ok(tmp.into_temp_path())
    }
}

fn keep_icon(icon: tempfile::TempPath) {
    if let Err(mut error) = icon.keep() {
        // The committed settings already reference this path. On Windows
        // clearing its temporary attribute can fail even though it exists.
        error.path.disable_cleanup(true);
        eprintln!("shotori: retaining imported icon: {error}");
    }
}

fn form(
    e: Editor,
    p: &SettingsSurfaces,
    editing: Signal<Option<CustomAction>>,
    a: CustomAction,
) -> AnyElement {
    let old = (!a.id.is_empty()).then(|| a.id.clone());
    let draft = signal(a.clone());
    let icon = signal(None::<Rc<IconDraft>>);
    let add = signal(true);
    let timeout = signal(a.timeout_secs.to_string());
    let mut fields = view().gap_2().child(
        text(tr(if old.is_some() {
            "settings.custom_actions.form.edit_title"
        } else {
            "settings.custom_actions.form.new_title"
        }))
        .text_color(p.sidebar_text),
    );
    let row = |key: &str| {
        view()
            .flex_row()
            .gap_2()
            .items_center()
            .child(text(tr(key)).w(px(156.)).text_sm().text_color(p.muted))
    };
    let field = |key: &str, raw: String| {
        input()
            .default_value(raw)
            .label(tr(key))
            .placeholder(tr(key))
            .flex_1()
            .p_2()
            .rounded(px(8.))
            .bg(p.pill_bg)
            .text_color(p.sidebar_text)
    };
    for (key, value) in [
        ("settings.custom_actions.form.name", a.name),
        ("settings.custom_actions.form.id", a.id),
        ("settings.custom_actions.form.command", a.command),
        (
            "settings.custom_actions.form.working_dir",
            a.working_dir
                .map(|v| v.display().to_string())
                .unwrap_or_default(),
        ),
        (
            "settings.custom_actions.form.shortcut",
            a.shortcut.unwrap_or_default(),
        ),
    ] {
        fields = fields.child(row(key).child(field(key, value).on_change(move |s: &str| {
            draft.update(|d| {
                let v = s.trim().to_owned();
                match key {
                    "settings.custom_actions.form.name" => d.name = v,
                    "settings.custom_actions.form.id" => d.id = v,
                    "settings.custom_actions.form.command" => d.command = v,

                    "settings.custom_actions.form.shortcut" => {
                        d.shortcut = (!v.is_empty()).then_some(v)
                    }
                    _ => d.working_dir = (!v.is_empty()).then(|| v.into()),
                }
            })
        })));
    }
    let key = "settings.custom_actions.form.icon";
    let status = e.status;
    fields = fields.child(
        row(key)
            .child(
                input()
                    .label(tr(key))
                    .value(move || draft.get().icon)
                    .on_change(move |v: &str| {
                        icon.set(None);
                        draft.update(|a| a.icon = v.trim().to_owned());
                    })
                    .flex_1()
                    .p_2()
                    .rounded(px(8.))
                    .bg(p.pill_bg)
                    .text_color(p.sidebar_text),
            )
            .child(button(
                tr("settings.custom_actions.form.import_svg"),
                move || {
                    let selection = nsh_core::element::file_dialog().open_file();
                    spawn(async move {
                        match selection.await {
                            Ok(Some(path)) => match IconDraft::read(&path) {
                                Ok(imported) => {
                                    draft.update(|a| a.icon.clone_from(&imported.name));
                                    icon.set(Some(Rc::new(imported)));
                                }
                                Err(err) => status.set(feedback(
                                    &err,
                                    "settings.custom_actions.error.invalid_svg",
                                )),
                            },
                            Ok(None) => {}
                            Err(err) => {
                                status.set(feedback(&anyhow::Error::msg(err), "save.picker_failed"))
                            }
                        }
                    });
                },
            )),
    );
    macro_rules! choice {
        ($ty:ident,$member:ident,$key:literal) => {
            fields = fields.child(
                row($key).child(selection(
                    p,
                    tr($key),
                    $ty::ALL
                        .into_iter()
                        .map(|v| SelectItem::new(v.id(), v.label().to_string()))
                        .collect(),
                    a.$member.id().to_owned(),
                    move |v| {
                        if let Some(value) = $ty::from_id(&v) {
                            draft.update(|d| d.$member = value);
                            true
                        } else {
                            false
                        }
                    },
                )),
            );
        };
    }
    choice!(
        CustomActionInput,
        input,
        "settings.custom_actions.form.input"
    );
    choice!(
        CustomActionSource,
        source,
        "settings.custom_actions.form.source"
    );
    choice!(
        CustomActionOutput,
        output,
        "settings.custom_actions.form.output"
    );
    let key = "settings.custom_actions.form.timeout";
    fields = fields.child(
        row(key)
            .child(field(key, timeout.get()).on_change(move |s: &str| timeout.set(s.to_owned()))),
    );
    for (key, initial) in [
        (
            "settings.custom_actions.form.close_overlay",
            a.close_overlay,
        ),
        ("settings.custom_actions.form.add_to_bar", true),
    ] {
        let bar = key == "settings.custom_actions.form.add_to_bar";
        if bar && old.is_some() {
            continue;
        }
        let active = signal(initial);
        fields = fields.child(row(key).child(
            settings_switch(p, tr(key), move || active.get(), panel_motion()).on_change(
                move |v: &bool| {
                    active.set(*v);
                    if bar {
                        add.set(*v)
                    } else {
                        draft.update(|d| d.close_overlay = *v)
                    }
                },
            ),
        ));
    }
    fields
        .when(panel_motion(), |v| {
            v.bind_motion(&motion().entering(capsule::enter()))
        })
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(button(
                    tr("settings.custom_actions.form.cancel"),
                    move || editing.set(None),
                ))
                .child(button(tr("settings.custom_actions.form.save"), move || {
                    let mut action = draft.get();
                    let mut staged = None;
                    let config = e.doc.borrow().path.parent().map(Path::to_owned);
                    e.modify(|cfg| {
                        if let Some(imported) = icon.get() {
                            staged = Some(imported.stage(
                                config.as_deref().context("invalid settings path")?,
                                &mut action,
                            )?);
                        }
                        action.timeout_secs = timeout
                            .get()
                            .trim()
                            .parse::<u16>()?
                            .clamp(settings::MIN_TIMEOUT_SECS, settings::MAX_TIMEOUT_SECS);
                        save(cfg, old.as_deref(), action, add.get())
                            .map_err(|err| UserMessage(err.to_string()).into())
                    });
                    if e.status.get().is_empty() {
                        if let Some(file) = staged {
                            keep_icon(file);
                        }
                        editing.set(None);
                    }
                })),
        )
        .into_element()
}

pub(super) fn card(e: &Editor, doc: &Document, p: &SettingsSurfaces) -> Result<AnyElement> {
    let cfg = doc.settings()?;
    let editing = signal(None::<CustomAction>);
    let dir = settings::actions_dir(doc.path.parent().context("invalid settings path")?);
    let editor = e.clone();
    let revision = e.revision;
    let mut list = view()
        .gap_4()
        .p(px(18.))
        .rounded(px(16.))
        .border_1()
        .border_color(p.hairline)
        .bg(p.card_bg)
        .shadow(p.card_shadow.clone())
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(
                    text(tr("settings.custom_actions.title"))
                        .text_color(p.sidebar_text)
                        .flex_1(),
                )
                .child(button(tr("settings.custom_actions.new"), move || {
                    editing.set(Some(seed()))
                }))
                .child(button(tr("settings.custom_actions.rescan"), move || {
                    revision.update(|v| *v += 1)
                }))
                .child(button(
                    tr("settings.custom_actions.open_folder"),
                    move || match std::fs::create_dir_all(&dir) {
                        Ok(()) => open_path(dir.clone()),
                        Err(err) => editor
                            .status
                            .set(feedback(&err.into(), "common.open_target_failed")),
                    },
                )),
        );
    if cfg.custom_actions().is_empty() {
        list = list.child(
            text(tr("settings.custom_actions.empty"))
                .text_sm()
                .text_color(p.muted),
        );
    }
    for a in cfg.custom_actions() {
        let editor = e.clone();
        let slot = ToolbarItem::Custom(a.id.clone());
        let on = cfg.row().contains(&slot);
        let mut row = view()
            .flex_row()
            .gap_2()
            .items_center()
            .child(text(a.name.clone()).text_color(p.sidebar_text).flex_1())
            .child(button(
                tr(if on {
                    "settings.custom_actions.on_bar"
                } else {
                    "settings.custom_actions.add_to_bar"
                }),
                move || {
                    editor.modify(|cfg| {
                        let mut row = cfg.row().to_vec();
                        if row.contains(&slot) {
                            row.retain(|i| i != &slot)
                        } else {
                            row.push(slot.clone());
                        }
                        cfg.set_row(row);
                        Ok(())
                    })
                },
            ));
        if let Some(path) = a.origin.manifest_path() {
            let path = path.to_owned();
            row = row.child(button(
                tr("settings.custom_actions.open_manifest"),
                move || open_path(path.clone()),
            ));
        } else {
            let editor = e.clone();
            let action = a.clone();
            let id = a.id.clone();
            row = row
                .child(button(tr("settings.custom_actions.edit"), move || {
                    editing.set(Some(action.clone()))
                }))
                .child(button(tr("settings.custom_actions.delete"), move || {
                    editor.modify(|cfg| {
                        cfg.remove_custom_action(&id);
                        Ok(())
                    })
                }));
        }
        list = list.child(row);
    }
    let editor = e.clone();
    let palette = p.clone();
    Ok(list
        .child(dynamic(move || {
            editing
                .get()
                .map(|a| form(editor.clone(), &palette, editing, a))
        }))
        .into_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_replaced_or_failed_icon_drafts_never_overwrite_a_saved_icon() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let icons = settings::icons_dir(dir.path());
        std::fs::create_dir(&icons)?;
        let path = icons.join("sample.svg");
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><path d="M0 0"/></svg>"#;
        std::fs::write(&path, svg)?;
        let count = || std::fs::read_dir(&icons).unwrap().count();
        drop(IconDraft::read(&path)?);
        let imported = IconDraft::read(&path)?;
        assert_eq!(count(), 1);
        let mut action = seed();
        let staged = imported.stage(dir.path(), &mut action)?;
        assert_eq!(count(), 2);
        assert!(save(&mut Settings::default(), None, action.clone(), true).is_err());
        drop(staged);
        assert_eq!(count(), 1);
        let retry = imported.stage(dir.path(), &mut action)?;
        assert_ne!(action.icon, "sample.svg");
        keep_icon(retry);
        assert_eq!(std::fs::read_to_string(icons.join(action.icon))?, svg);
        assert_eq!(std::fs::read_to_string(&path)?, svg);
        assert_eq!(count(), 2);
        Ok(())
    }

    #[test]
    fn extensions_follow_action_identity_through_edits_and_removal() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let theme = dir.path().join("theme.toml");
        std::fs::write(
            &path,
            r#"
[[custom_actions]]
id = "first"
command = "true"
future_field = "keep"
shortcut = "ctrl-u"
working_dir = "/tmp"
[custom_actions.future]
nested = 7
[[custom_actions]]
id = "second"
command = "true"
future_field = "other"
[future]
enabled = true
"#,
        )?;
        let read =
            || -> Result<toml::Table> { Ok(toml::from_str(&std::fs::read_to_string(&path)?)?) };
        let mut doc = Document::open(path.clone(), theme.clone())?;
        doc.set_value(PAGE_GENERAL, "language", "zh-CN".into())?;
        doc.save()?;
        assert_eq!(
            read()?["custom_actions"][0]["future_field"].as_str(),
            Some("keep")
        );
        let mut doc = Document::open(path.clone(), theme)?;
        doc.modify(|cfg| {
            let mut a = cfg.custom_action("first").unwrap().clone();
            a.id = "renamed".into();
            a.working_dir = None;
            a.shortcut = None;
            a.command = "echo".into();
            save(cfg, Some("first"), a, false)
        })?;
        doc.save()?;
        let table = read()?;
        let entries = table["custom_actions"].as_array().unwrap();
        let renamed = entries
            .iter()
            .find(|v| v["id"].as_str() == Some("renamed"))
            .unwrap();
        assert_eq!(renamed["future_field"].as_str(), Some("keep"));
        assert_eq!(renamed["future"]["nested"].as_integer(), Some(7));
        assert!(renamed.get("working_dir").is_none() && renamed.get("shortcut").is_none());
        assert_eq!(renamed["command"].as_str(), Some("echo"));
        doc.modify(|cfg| {
            cfg.remove_custom_action("renamed");
            Ok(())
        })?;
        doc.save()?;
        let table = read()?;
        assert_eq!(table["future"]["enabled"].as_bool(), Some(true));
        assert_eq!(table["custom_actions"].as_array().unwrap().len(), 1);
        assert_eq!(
            table["custom_actions"][0]["future_field"].as_str(),
            Some("other")
        );
        Ok(())
    }

    #[test]
    fn rename_persists_the_toolbar_slot_and_delete_removes_it() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "[extension]\nflag = true\n")?;
        let mut doc = Document::open(path.clone(), dir.path().join("theme.toml"))?;
        let mut action = seed();
        action.name = "Example".into();
        action.id = "example".into();
        action.command = "example".into();
        doc.modify(|cfg| save(cfg, None, action.clone(), true))?;
        doc.save()?;
        action.id = "renamed".into();
        doc.modify(|cfg| save(cfg, Some("example"), action, false))?;
        doc.save()?;
        let (cfg, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "{errors:?}");
        assert!(cfg.custom_action("example").is_none());
        let item = ToolbarItem::Custom("renamed".into());
        assert!(cfg.row().contains(&item));
        doc.modify(|cfg| {
            cfg.remove_custom_action("renamed");
            Ok(())
        })?;
        doc.save()?;
        let (cfg, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "{errors:?}");
        assert!(!cfg.row().contains(&item));
        assert!(cfg.custom_actions().is_empty());
        assert!(std::fs::read_to_string(path)?.contains("flag = true"));
        Ok(())
    }
    #[test]
    fn invalid_commands_and_conflicts_leave_settings_untouched() {
        let mut cfg = Settings::default();
        let mut action = seed();
        action.name = "Action".into();
        assert!(save(&mut cfg, None, action.clone(), true).is_err());
        action.command = "example".into();
        for key in ["escape", "ctrl-c", "enter"] {
            action.shortcut = Some(key.into());
            assert!(save(&mut cfg, None, action.clone(), true).is_err());
        }
        assert!(cfg.custom_actions().is_empty());
        for icon in settings::BUILTIN_ICON_IDS {
            assert!(!ui::toolbar::glyph(icon).is_empty(), "{icon}");
        }
    }
}

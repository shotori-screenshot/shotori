//! Controls with their own focus, file picker or download lifetime.
use super::*;
use nsh_core::{KeyCapture, KeyEvent, element::file_dialog};
use std::sync::{Arc, atomic::Ordering};
use ui::labels::OcrLabels;

fn chord(event: &KeyEvent, global: bool) -> Option<String> {
    let m = event.modifiers;
    let key = match event.key.as_ref() {
        "Control" | "Shift" | "Alt" | "Meta" | "AltGraph" => return None,
        " " => "space",
        "ArrowUp" => "up",
        "ArrowDown" => "down",
        "ArrowLeft" => "left",
        "ArrowRight" => "right",
        other => other,
    };
    // Option and Shift can turn the physical shortcut into a symbol.
    let key = if global {
        event
            .code
            .strip_prefix("Key")
            .or_else(|| event.code.strip_prefix("Digit"))
            .unwrap_or(key)
    } else {
        key
    };
    let value = actions::canonical_chord(&actions::Keystroke {
        key: key.to_lowercase(),
        modifiers: actions::Modifiers {
            control: m.ctrl || m.cmd,
            shift: m.shift,
            alt: m.alt,
            ..Default::default()
        },
    });
    actions::normalized_chord(&value)
}

fn shortcut_label(value: &str) -> String {
    if value.is_empty() {
        tr("settings.keys_page.disabled")
    } else {
        actions::pretty_keystroke(value)
    }
}

pub(super) fn shortcut(
    e: Editor,
    path: &'static str,
    initial: &str,
    p: &SettingsSurfaces,
) -> impl IntoElement {
    let record = signal(false);
    let pending = signal(None::<String>);
    let label = signal(shortcut_label(initial));
    let focus = element_ref();
    let primary = p.primary;
    let bg = p.pill_bg;
    let reset = e.clone();
    let global = path.starts_with("tray_keys.");
    let initial_empty = initial.is_empty();
    let key = path.split_once('.').map_or(path, |(_, id)| id);
    view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            view()
                .focusable(true)
                .element_ref(&focus)
                .capture_keys(move || {
                    if record.get() {
                        KeyCapture::All
                    } else {
                        KeyCapture::None
                    }
                })
                .on_press(move |_: &()| {
                    focus.focus();
                    record.set(true);
                    pending.set(None);
                })
                .on_key_down(move |event: &KeyEvent| {
                    if !record.get() || event.repeat {
                        return;
                    }
                    if event.key.as_ref() == "Escape" {
                        record.set(false);
                        e.status.set(String::new());
                        if global {
                            e.tray_draft.set(None);
                        }
                        return;
                    }
                    let m = event.modifiers;
                    if global
                        && (m.alt_graph
                            || (if cfg!(target_os = "macos") {
                                m.ctrl
                            } else {
                                m.cmd
                            }))
                    {
                        e.status.set(tr("settings.keys_page.tray_invalid"));
                        return;
                    }
                    let Some(value) = chord(event, global) else {
                        return;
                    };
                    if global && value == "backspace" {
                        if initial_empty {
                            e.tray_draft.set(None);
                        } else {
                            e.set(path, "");
                        }
                        return;
                    }
                    if global && actions::tray_chord(&value).is_none() {
                        e.status.set(tr("settings.keys_page.tray_invalid"));
                        return;
                    }
                    if actions::RESERVED_KEYS.contains(&value.as_str()) {
                        e.status.set(tr("settings.keys_page.reserved"));
                        return;
                    }
                    let table =
                        match toml::from_str::<toml::Table>(&e.doc.borrow().sections[PAGE_KEYS]) {
                            Ok(t) => t,
                            Err(err) => {
                                e.status.set(err.to_string());
                                return;
                            }
                        };
                    if let Some((_, k, _)) = GROUPS
                        .iter()
                        .filter(|g| g.page == PAGE_KEYS)
                        .flat_map(|g| g.rows)
                        .find(|(other, _, _)| {
                            *other != path
                                && field(&table, other)
                                    .and_then(toml::Value::as_str)
                                    .and_then(actions::normalized_chord)
                                    .as_ref()
                                    == Some(&value)
                        })
                    {
                        e.status.set(
                            i18n::t!("settings.keys_page.conflict", action = tr(k)).into_owned(),
                        );
                        return;
                    }
                    if !global
                        && actions::shadows_canvas_key(&value)
                        && pending.get().as_ref() != Some(&value)
                    {
                        e.status.set(
                            i18n::t!(
                                "settings.keys_page.canvas_override",
                                keys = actions::pretty_keystroke(&value)
                            )
                            .into_owned(),
                        );
                        pending.set(Some(value));
                        return;
                    }
                    e.set(path, value.clone());
                    if e.status.get().is_empty() {
                        label.set(actions::pretty_keystroke(&value));
                        record.set(false);
                    }
                })
                .py_2()
                .px_3()
                .rounded(px(8.))
                .bg(move || {
                    if record.get() {
                        primary.opacity(0.22)
                    } else {
                        bg
                    }
                })
                .child(
                    text(move || {
                        if record.get() {
                            tr("settings.keys_page.record")
                        } else {
                            label.get()
                        }
                    })
                    .text_sm()
                    .text_color(p.sidebar_text),
                ),
        )
        .child(
            nsh_base::button()
                .child(icon(if global { "trash" } else { "rotate-ccw" }, 16.))
                .accessibility_label(tr(if global {
                    "settings.keys_page.remove_global"
                } else {
                    "settings.keys_page.reset_single"
                }))
                .on_press(move || {
                    if global {
                        if initial_empty {
                            reset.tray_draft.set(None);
                        } else {
                            reset.set(path, "");
                        }
                    } else if let Some(value) = actions::default_keys().get(key) {
                        reset.set(path, value.clone());
                        if reset.status.get().is_empty() {
                            record.set(false);
                            label.set(shortcut_label(value));
                        }
                    }
                }),
        )
}

pub(super) fn directory(e: &Editor, table: &toml::Table, p: &SettingsSurfaces) -> impl IntoElement {
    let path = field(table, "export.save_dir")
        .and_then(toml::Value::as_str)
        .unwrap_or(settings::DEFAULT_SAVE_DIR_DISPLAY);
    let editor = e.clone();
    view()
        .flex_row()
        .items_center()
        .gap_3()
        .p_4()
        .rounded(px(16.))
        .bg(p.card_bg)
        .child(
            text(tr("settings.export.save_dir.title"))
                .text_sm()
                .text_color(p.sidebar_text),
        )
        .child(text(path.to_owned()).text_color(p.muted).text_sm().flex_1())
        .child(button(tr("settings.export.save_dir.browse"), move || {
            let selection = file_dialog()
                .title(tr("settings.export.save_dir.pick_title"))
                .open_folder();
            let ed = editor.clone();
            spawn(async move {
                match selection.await {
                    Ok(Some(path)) => {
                        ed.commit(
                            |d| {
                                let mut t: toml::Table = toml::from_str(&d.sections[PAGE_EXPORT])?;
                                let export = t
                                    .get_mut("export")
                                    .and_then(toml::Value::as_table_mut)
                                    .context("missing export settings")?;
                                export.insert("save_dir".into(), path.display().to_string().into());
                                d.sections[PAGE_EXPORT] = toml::to_string_pretty(&t)?;
                                Ok(())
                            },
                            true,
                        );
                    }
                    Ok(None) => {}
                    Err(err) => ed.status.set(err),
                }
            });
        }))
}

pub(super) fn models(e: &Editor, table: &toml::Table, p: &SettingsSurfaces) -> impl IntoElement {
    let upright = field(table, "ocr.assume_upright")
        .and_then(toml::Value::as_bool)
        .unwrap_or(false);
    let current = signal(
        field(table, "ocr.model")
            .and_then(toml::Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    );
    let mut list = view().gap_2().child(
        text(tr("settings.ocr_page.group.models"))
            .text_xs()
            .text_color(p.muted),
    );
    let runtime = signal(ocr_service::runtime_present());
    list = list.child(
        text(tr("settings.ocr_page.install_hint"))
            .text_sm()
            .text_color(p.muted),
    );
    for model in std::iter::once(None).chain(settings::OcrModel::ALL.map(Some)) {
        let id = model.map_or("runtime", |m| m.id());
        let editor = e.clone();
        let cached = signal(model.is_none_or(|m| ocr_service::models_cached(m, upright)));
        let ready = move || cached.get() && runtime.get();
        let job = Rc::new(RefCell::new(None::<Arc<ocr_service::DownloadProgress>>));
        let polling = job.clone();
        let running = signal(false);
        let fraction = signal(0_f32);
        let status = e.status;
        nsh_core::element::set_interval(std::time::Duration::from_millis(180), move || {
            let mut job = polling.borrow_mut();
            let Some(progress) = job.as_ref() else { return };
            if progress.is_running() {
                let total = progress.total.load(Ordering::Relaxed).max(1);
                fraction
                    .set((progress.bytes.load(Ordering::Relaxed) as f32 / total as f32).min(1.));
            } else {
                if progress.finished_ok() {
                    runtime.set(true);
                    cached.set(true);
                } else {
                    status.set(progress.error().to_string());
                }
                running.set(false);
                job.take();
            }
        });
        let accent = p.primary;
        let base = p.card_bg;
        let selected = p.selected_card_bg;
        let border = p.hairline;
        let mut row = view()
            .p_3()
            .gap_2()
            .rounded(px(14.))
            .border_1()
            .bg(move || if current.get() == id { selected } else { base })
            .border_color(move || if current.get() == id { accent } else { border });
        row = row.child(
            view()
                .flex_row()
                .gap_2()
                .items_center()
                .child(if let Some(model) = model {
                    nsh_base::button()
                        .flex_1()
                        .on_press(move || {
                            editor.set("ocr.model", id);
                            if editor.status.get().is_empty() {
                                current.set(id.to_owned())
                            }
                        })
                        .child(text(model.label()).text_sm().text_color(p.sidebar_text))
                        .child(
                            text(format!("{} · {}", model.languages(), model.tier()))
                                .text_xs()
                                .text_color(p.muted),
                        )
                        .into_element()
                } else {
                    text(tr("settings.ocr_page.runtime"))
                        .flex_1()
                        .text_sm()
                        .text_color(p.sidebar_text)
                        .into_element()
                })
                .child(
                    nsh_base::button()
                        .px_3()
                        .py_2()
                        .rounded(px(8.))
                        .bg(p.pill_bg)
                        .disabled(ready)
                        .child(
                            text(move || {
                                tr(if ready() {
                                    "settings.ocr_page.ready"
                                } else if running.get() {
                                    "settings.ocr_page.cancel_download"
                                } else {
                                    "settings.ocr_page.download_btn"
                                })
                            })
                            .text_sm()
                            .text_color(p.sidebar_text),
                        )
                        .on_press(move || {
                            if let Some(j) = job.borrow().as_ref() {
                                j.cancel.store(true, Ordering::Relaxed);
                                return;
                            }
                            let progress = Arc::new(ocr_service::DownloadProgress::default());
                            status.set(String::new());
                            if let Some(model) = model {
                                ocr_service::spawn_download_for(model, upright, progress.clone());
                            } else {
                                ocr_service::spawn_runtime_download(progress.clone());
                            }
                            job.replace(Some(progress));
                            running.set(true);
                        }),
                ),
        );
        list = list.child(row.child(dynamic(move || {
            running.get().then(|| {
                nsh_base::progress()
                    .value(move || fraction.get())
                    .track_style(move |s| s.h(px(4.)).bg(border))
                    .indicator_style(move |s| s.bg(accent))
            })
        })));
    }
    list
}

pub(super) fn filename(
    e: &Editor,
    export: settings::ExportSettings,
    p: &SettingsSurfaces,
) -> impl IntoElement {
    let draft = signal(export.filename_template.clone());
    let editor = e.clone();
    let mut tokens = view().flex_row().flex_wrap().gap_2();
    for (label, token) in [
        ("settings.export.token.date", "%Y-%m-%d"),
        ("settings.export.token.time", "%H-%M-%S"),
        ("settings.export.token.ms", "%3f"),
        ("settings.export.token.size", "{w}x{h}"),
    ] {
        tokens = tokens.child(button(tr(label), move || {
            draft.update(|s| s.push_str(token))
        }));
    }
    let tokens = tokens.child(button(tr("settings.export.token.reset"), move || {
        draft.set(settings::ExportSettings::default().filename_template)
    }));
    view()
        .gap_3()
        .p_4()
        .rounded(px(16.))
        .bg(p.card_bg)
        .child(text(tr("settings.export.filename_template.title")).text_color(p.sidebar_text))
        .child(
            view()
                .flex_row()
                .gap_2()
                .child(
                    input()
                        .flex_1()
                        .value(move || draft.get())
                        .on_change(move |s: &str| draft.set(s.into()))
                        .p_2()
                        .rounded(px(8.))
                        .bg(p.pill_bg)
                        .text_color(p.sidebar_text),
                )
                .child(button(tr("common.save"), move || {
                    editor.modify(|cfg| {
                        cfg.export_mut()
                            .set_filename_template(&draft.get())
                            .map_err(anyhow::Error::msg)
                    })
                })),
        )
        .child(
            text(move || {
                let mut value = export.clone();
                if let Err(reason) = value.set_filename_template(&draft.get()) {
                    return i18n::t!("settings.export.filename_template.invalid", reason = reason)
                        .into_owned();
                }
                let name =
                    model::export::suggested_filename_for(&value, chrono::Local::now(), 1920, 1080);
                i18n::t!("settings.export.filename_template.preview", name = name).into_owned()
            })
            .text_sm()
            .text_color(p.muted),
        )
        .child(tokens)
}

fn choose_config(e: Editor, new: bool) {
    let selection = if new {
        file_dialog()
            .file_name("shotori-custom-ocr.toml")
            .save_file()
    } else {
        file_dialog().open_file()
    };
    spawn(async move {
        match selection.await {
            Ok(Some(path)) => e.modify(|cfg| {
                if new {
                    let template = ocr_service::template_config_toml(cfg.ocr_model())?;
                    std::fs::write(&path, template)?;
                }
                cfg.set_ocr_custom_config(Some(path.display().to_string()));
                Ok(())
            }),
            Ok(None) => {}
            Err(err) => e.status.set(err),
        }
    });
}

pub(super) fn ocr_config(e: &Editor, cfg: &Settings, p: &SettingsSurfaces) -> impl IntoElement {
    let raw = cfg.ocr_custom_config();
    let status = match ocr_service::custom_config_status(raw, cfg.ocr_assume_upright()) {
        None => tr("settings.ocr_page.custom.off"),
        Some(Ok(path)) => path.display().to_string(),
        Some(Err(reason)) => {
            i18n::t!("settings.ocr_page.custom.broken", reason = reason).into_owned()
        }
    };
    let browse = e.clone();
    let create = e.clone();
    let mut actions = view()
        .flex_row()
        .flex_wrap()
        .gap_2()
        .child(button(
            tr(if raw.is_some() {
                "settings.ocr_page.custom.replace"
            } else {
                "settings.ocr_page.custom.browse"
            }),
            move || choose_config(browse.clone(), false),
        ))
        .child(button(tr("settings.ocr_page.custom.new"), move || {
            choose_config(create.clone(), true)
        }));
    if let Some(path) = ocr_service::custom_config_from(raw) {
        let clear = e.clone();
        actions = actions
            .child(button(tr("settings.ocr_page.custom.open"), move || {
                open_path(path.clone())
            }))
            .child(button(tr("settings.ocr_page.custom.clear"), move || {
                clear.modify(|cfg| {
                    cfg.set_ocr_custom_config(None);
                    Ok(())
                })
            }));
    }
    let editor = e.clone();
    let revision = e.revision;
    let errors = e.status;
    let cache = view()
        .flex_row()
        .gap_2()
        .items_center()
        .child(
            text(tr("settings.ocr_page.cache_row"))
                .flex_1()
                .text_color(p.sidebar_text),
        )
        .child(button(
            tr("settings.general.file.open"),
            move || match ocr_service::open_model_dir() {
                Ok(dir) => open_path(dir),
                Err(err) => editor.status.set(err.to_string()),
            },
        ))
        .child(button(tr("settings.ocr_page.clear_cache"), move || {
            confirm_action(
                tr("settings.ocr_page.cache_row"),
                tr("common.clear_cache_confirm"),
                tr("settings.ocr_page.clear_cache"),
                move || match ocr_service::clear_model_cache() {
                    Ok(_) => revision.update(|v| *v += 1),
                    Err(err) => errors.set(err.to_string()),
                },
            );
        }));
    view()
        .gap_3()
        .p_4()
        .rounded(px(16.))
        .bg(p.card_bg)
        .child(text(tr("settings.ocr_page.custom.title")).text_color(p.sidebar_text))
        .child(text(status).text_sm().text_color(p.muted))
        .child(actions)
        .child(cache)
}

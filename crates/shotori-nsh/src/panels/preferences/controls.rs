//! Controls with their own focus, file picker or download lifetime.
use super::*;
use nsh_core::{KeyCapture, KeyEvent, element::file_dialog};
use std::sync::{Arc, atomic::Ordering};
use ui::labels::OcrLabels;

fn recording_value(path: &str, input: &str) -> Option<i32> {
    let (min, max) = range(path);
    input
        .trim()
        .parse()
        .ok()
        .filter(|n| (min..=max).contains(n))
}

// A short slider cannot select exact frame rates or a limit up to 24 hours.
// Keep a correction next to its draft even after the toast lifetime expires.
pub(super) fn record_number(
    editor: Editor,
    path: &'static str,
    label: String,
    value: i64,
    p: &SettingsSurfaces,
    animate: bool,
) -> (impl IntoElement, impl IntoElement) {
    let draft = signal(value.to_string());
    let invalid = signal(false);
    let (ink, primary) = (p.sidebar_text, p.primary);
    let field = view()
        .flex_row()
        .items_center()
        .gap_2()
        .child(
            input()
                .default_value(value.to_string())
                .label(label.clone())
                .placeholder(label)
                .w(px(90.))
                .p_2()
                .bg(p.pill_bg)
                .rounded(px(capsule::CONTROL_RADIUS))
                .text_color(ink)
                .border_1()
                .border_color(move || {
                    if invalid.get() {
                        primary
                    } else {
                        primary.opacity(0.)
                    }
                })
                .when(animate, |v| {
                    v.transition_colors().duration(capsule::HOVER_MS).ease_out()
                })
                .on_change(move |v: &str| {
                    draft.set(v.to_owned());
                    if invalid.get() && recording_value(path, v).is_some() {
                        invalid.set(false);
                    }
                }),
        )
        .child(button(tr("common.save"), move || {
            if let Some(value) = recording_value(path, &draft.get()) {
                invalid.set(false);
                editor.set(path, i64::from(value));
            } else {
                invalid.set(true);
            }
        }));
    let error = when(
        move || invalid.get(),
        move || {
            let (min, max) = range(path);
            view()
                .pb_2()
                .items_end()
                .when(animate, |v| {
                    v.bind_motion(&motion().entering(capsule::enter()))
                })
                .child(
                    text(i18n::t!("settings.record.invalid", min = min, max = max).into_owned())
                        .text_color(ink)
                        .text_sm(),
                )
        },
    );
    (field, error)
}

fn chord(event: &KeyEvent, global: bool) -> Option<String> {
    let m = event.modifiers;
    let key = event.key.as_ref();
    if matches!(key, "Control" | "Shift" | "Alt" | "Meta" | "AltGraph") {
        return None;
    }
    // AppKit reports the character typed with Option (e.g. π for ⌥P)
    // to NSH, but the overlay matches the unmodified key. Use the tray's
    // physical fallback for symbols only, keeping ordinary layout letters.
    let option_symbol = cfg!(target_os = "macos") && m.alt && !key.is_ascii();
    let key = if global || option_symbol {
        event
            .code
            .strip_prefix("Key")
            .or_else(|| event.code.strip_prefix("Digit"))
            .unwrap_or(key)
    } else {
        key
    };
    let value = actions::canonical_chord(&actions::Keystroke::from_event(
        key,
        actions::Modifiers {
            control: m.ctrl || (cfg!(target_os = "macos") && m.cmd),
            shift: m.shift,
            alt: m.alt,
            platform: !cfg!(target_os = "macos") && m.cmd,
            ..Default::default()
        },
    ));
    actions::normalized_chord(&value)
}

/// The recorder guidance names the modifier keys; macOS calls them
/// Command (⌘) and Option instead of Ctrl and Alt.
fn tray_invalid() -> String {
    tr(if cfg!(target_os = "macos") {
        "settings.keys_page.tray_invalid_mac"
    } else {
        "settings.keys_page.tray_invalid"
    })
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
    let hover = p.pill_hover;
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
                .focus_visible(move |s| s.outline(px(2.)).outline_color(primary))
                .when(panel_motion(), |v| {
                    v.transition_colors().duration(capsule::HOVER_MS).ease_out()
                })
                .hover(move |s| {
                    s.bg(move || {
                        if record.get() {
                            primary.opacity(0.22)
                        } else {
                            hover
                        }
                    })
                })
                .active(|s| s.opacity(0.72))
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
                    if event.key.as_ref() == "Escape"
                        && !event.modifiers.ctrl
                        && !event.modifiers.alt
                        && !event.modifiers.cmd
                        && !event.modifiers.shift
                    {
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
                        e.status.set(tray_invalid());
                        return;
                    }
                    let Some(value) = chord(event, global) else {
                        if !matches!(
                            event.key.as_ref(),
                            "Control" | "Shift" | "Alt" | "Meta" | "AltGraph"
                        ) {
                            e.status.set(tr("native_shell.invalid_shortcuts"));
                        }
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
                        e.status.set(tray_invalid());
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
                                e.status
                                    .set(feedback(&err.into(), "native_shell.invalid_settings"));
                                return;
                            }
                        };
                    if let Some((_, k, _)) = GROUPS
                        .iter()
                        .filter(|g| g.page == PAGE_KEYS)
                        .flat_map(|g| g.rows)
                        .find(|(other, _, _)| {
                            *other != path
                                && other.starts_with("tray_keys.") == global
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
            icon_button(
                if global { "trash" } else { "rotate-ccw" },
                tr(if global {
                    "settings.keys_page.remove_global"
                } else {
                    "settings.keys_page.reset_single"
                }),
            )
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
                    Err(err) => ed
                        .status
                        .set(feedback(&anyhow::Error::msg(err), "save.picker_failed")),
                }
            });
        }))
}

pub(super) fn models(
    e: &Editor,
    cfg: &Settings,
    upright: Signal<bool>,
    p: &SettingsSurfaces,
) -> impl IntoElement {
    let refresh = e.ocr_refresh;
    let current = signal(cfg.ocr_model().id().to_owned());
    let custom = cfg.ocr_custom_config().is_some();
    let mut list = view().gap_2().child(
        text(tr("settings.ocr_page.group.models"))
            .text_xs()
            .text_color(p.muted),
    );
    let runtime = nsh_core::element::computed(move || {
        refresh.get();
        ocr_service::runtime_present()
    });
    list = list.child(
        text(tr("settings.ocr_page.install_hint"))
            .text_sm()
            .text_color(p.muted),
    );
    for model in std::iter::once(None).chain(settings::OcrModel::ALL.map(Some)) {
        let id = model.map_or("runtime", |m| m.id());
        let editor = e.clone();
        let cached = nsh_core::element::computed(move || {
            refresh.get();
            model.is_none_or(|m| ocr_service::models_cached(m, upright.get()))
        });
        let ready = move || cached.get() && runtime.get();
        let job = Rc::new(RefCell::new(None::<Arc<ocr_service::DownloadProgress>>));
        let polling = job.clone();
        let running = signal(false);
        let percent = signal(None);
        let status = e.status;
        nsh_core::element::set_interval(std::time::Duration::from_millis(180), move || {
            let mut job = polling.borrow_mut();
            let Some(progress) = job.as_ref() else { return };
            if progress.is_running() {
                let total = progress.total.load(Ordering::Relaxed);
                percent.set(download_percent(
                    progress.bytes.load(Ordering::Relaxed),
                    total,
                ));
            } else {
                if !progress.finished_ok() && !progress.cancel.load(Ordering::Relaxed) {
                    status.set(download_error(progress));
                }
                refresh.set(refresh.get_untracked().wrapping_add(1));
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
            .when(panel_motion(), |v| {
                v.transition_colors().duration(capsule::HOVER_MS).ease_out()
            })
            .bg(move || if current.get() == id { selected } else { base })
            .border_color(move || if current.get() == id { accent } else { border });
        row = row.child(
            view()
                .flex_row()
                .gap_2()
                .items_center()
                .child(if let Some(model) = model {
                    nsh_base::button()
                        .selected(move || current.get() == id)
                        .disabled(custom)
                        .group()
                        .active(|s| s.opacity(0.72))
                        .rounded(px(capsule::CONTROL_RADIUS))
                        .hover(move |s| s.bg(accent.opacity(0.08)))
                        .focus_visible(move |s| s.outline(px(2.)).outline_color(accent))
                        .when(panel_motion(), |b| {
                            b.transition_colors().duration(capsule::HOVER_MS).ease_out()
                        })
                        .flex_1()
                        .on_press(move || {
                            editor.set("ocr.model", id);
                            if editor.status.get().is_empty() {
                                current.set(id.to_owned())
                            }
                        })
                        .child(
                            view()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .child(text(model.label()).text_sm().text_color(p.sidebar_text))
                                .child(
                                    view()
                                        .when(panel_motion(), capsule::press_child)
                                        .when(panel_motion(), |v| {
                                            v.transition_opacity()
                                                .duration(capsule::HOVER_MS)
                                                .ease_out()
                                        })
                                        .opacity(
                                            move || if current.get() == id { 1_f32 } else { 0. },
                                        )
                                        .child(icon("check", 14.)),
                                ),
                        )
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
                    pill(
                        text(move || {
                            tr(if running.get() {
                                "settings.ocr_page.cancel_download"
                            } else if ready() {
                                "settings.ocr_page.ready"
                            } else {
                                "settings.ocr_page.download_btn"
                            })
                        })
                        .text_sm()
                        .text_color(p.sidebar_text),
                    )
                    .busy(running)
                    .disabled(move || !running.get() && ready())
                    .on_press(move || {
                        if let Some(j) = job.borrow().as_ref() {
                            j.cancel.store(true, Ordering::Relaxed);
                            return;
                        }
                        let progress = Arc::new(ocr_service::DownloadProgress::default());
                        status.set(String::new());
                        if let Some(model) = model {
                            ocr_service::spawn_download_for(model, upright.get(), progress.clone());
                        } else {
                            ocr_service::spawn_runtime_download(progress.clone());
                        }
                        job.replace(Some(progress));
                        percent.set(None);
                        running.set(true);
                    }),
                ),
        );
        list = list.child(row.child(dynamic(move || {
            running.get().then(|| {
                download_track(
                    percent,
                    4.,
                    model.map_or_else(|| tr("settings.ocr_page.runtime"), Label::label),
                )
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
                        .label(tr("settings.export.filename_template.title"))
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
            Err(err) => e
                .status
                .set(feedback(&anyhow::Error::msg(err), "save.picker_failed")),
        }
    });
}

fn custom_status(path: Option<&std::path::Path>, upright: bool) -> String {
    use ocr_service::CustomConfigIssue;
    let Some(path) = path else {
        return tr("settings.ocr_page.custom.off");
    };
    match ocr_service::check_custom_config(path, upright) {
        Ok(()) => path.display().to_string(),
        Err(CustomConfigIssue::Config(err)) => {
            eprintln!("shotori: custom OCR: {err:#}");
            i18n::t!(
                "settings.ocr_page.custom.broken",
                path = path.display().to_string()
            )
            .into_owned()
        }
        Err(CustomConfigIssue::Asset(asset)) => i18n::t!(
            "settings.ocr_page.custom.missing",
            path = asset.display().to_string()
        )
        .into_owned(),
    }
}

pub(super) fn ocr_config(
    e: &Editor,
    cfg: &Settings,
    upright: Signal<bool>,
    p: &SettingsSurfaces,
) -> impl IntoElement {
    let raw = cfg.ocr_custom_config();
    let config = ocr_service::custom_config_from(raw);
    let refresh = e.ocr_refresh;
    let status = nsh_core::element::computed(move || {
        refresh.get();
        custom_status(config.as_deref(), upright.get())
    });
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
                Err(err) => editor
                    .status
                    .set(feedback(&err, "common.open_target_failed")),
            },
        ))
        .child(button(tr("settings.ocr_page.clear_cache"), move || {
            confirm_action(
                tr("settings.ocr_page.cache_row"),
                tr("common.clear_cache_confirm"),
                tr("settings.ocr_page.clear_cache"),
                move || match ocr_service::clear_model_cache() {
                    Ok(_) => revision.update(|v| *v += 1),
                    Err(err) => errors.set(feedback(&err, "native_shell.cache_failed")),
                },
            );
        }));
    view()
        .gap_3()
        .p_4()
        .rounded(px(16.))
        .bg(p.card_bg)
        .child(text(tr("settings.ocr_page.custom.title")).text_color(p.sidebar_text))
        .child(text(move || status.get()).text_sm().text_color(p.muted))
        .child(actions)
        .child(cache)
}

#[cfg(test)]
mod tests {
    use super::{KeyEvent, chord, recording_value};

    #[test]
    fn option_chords_record_the_base_letter_on_macos() {
        let mut event = KeyEvent::default();
        event.modifiers.alt = true;
        for (code, symbol, expected) in [
            ("KeyP", "π", "alt-p"),
            ("KeyO", "ø", "alt-o"),
            ("KeyQ", "œ", "alt-q"),
            ("KeyL", "¬", "alt-l"),
            ("Digit1", "¡", "alt-1"),
        ] {
            event.code = code.into();
            event.key = symbol.into();
            assert_eq!(chord(&event, true).as_deref(), Some(expected));
            if cfg!(target_os = "macos") {
                assert_eq!(chord(&event, false).as_deref(), Some(expected));
            } else {
                assert_eq!(chord(&event, false), Some(format!("alt-{symbol}")));
            }
        }
    }

    #[test]
    fn local_shortcuts_keep_layout_letters_and_named_keys() {
        let mut event = KeyEvent::default();
        event.key = "q".into();
        event.code = "KeyA".into();
        event.modifiers.alt = true;
        assert_eq!(chord(&event, false).as_deref(), Some("alt-q"));
        assert_eq!(chord(&event, true).as_deref(), Some("alt-a"));
        event.key = "ArrowLeft".into();
        event.code = "ArrowLeft".into();
        assert_eq!(chord(&event, false).as_deref(), Some("alt-left"));
        event.modifiers.alt = false;
        event.key = "π".into();
        event.code = "KeyP".into();
        assert_eq!(chord(&event, false).as_deref(), Some("π"));
    }

    #[test]
    fn recording_drafts_keep_zero_duration_but_reject_zero_fps_and_bad_numbers() {
        for (key, lo, hi) in [
            ("record.fps", 1, 240),
            ("record.max_duration_secs", 0, 86400),
        ] {
            assert_eq!(recording_value(key, &format!(" {lo} ")), Some(lo));
            assert_eq!(recording_value(key, &hi.to_string()), Some(hi));
            assert_eq!(recording_value(key, &(lo - 1).to_string()), None);
            assert_eq!(recording_value(key, &(hi + 1).to_string()), None);
            for invalid in ["", "60.0", "99999999999999999", "1s"] {
                assert_eq!(recording_value(key, invalid), None);
            }
        }
    }
}

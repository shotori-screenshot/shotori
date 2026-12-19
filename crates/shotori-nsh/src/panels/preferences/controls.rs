//! Controls with their own focus, file picker or download lifetime.
use super::*;
use nsh_core::{KeyCapture, KeyEvent};
use std::sync::{Arc, atomic::Ordering};
use ui::labels::OcrLabels;

fn chord(event: &KeyEvent) -> Option<String> {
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

pub(super) fn shortcut(
    e: Editor,
    path: &'static str,
    initial: &str,
    p: &SettingsSurfaces,
) -> impl IntoElement {
    let record = signal(false);
    let pending = signal(None::<String>);
    let label = signal(actions::pretty_keystroke(initial));
    let focus = element_ref();
    let primary = p.primary;
    let bg = p.pill_bg;
    let reset = e.clone();
    let key = path.trim_start_matches("keys.");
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
                        return;
                    }
                    let Some(value) = chord(event) else { return };
                    if actions::RESERVED_KEYS.contains(&value.as_str()) {
                        e.status.set(tr("settings.keys_page.reserved"));
                        return;
                    }
                    let table = match toml::from_str::<toml::Table>(&e.doc.borrow().sections[5]) {
                        Ok(t) => t,
                        Err(err) => {
                            e.status.set(err.to_string());
                            return;
                        }
                    };
                    if let Some((_, k, _)) = GROUPS
                        .iter()
                        .filter(|g| g.page == 5)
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
                    if actions::shadows_canvas_key(&value) && pending.get().as_ref() != Some(&value)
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
                .child(icon("rotate-ccw", 16.))
                .accessibility_label(tr("settings.keys_page.reset_single"))
                .on_press(move || {
                    if let Some(value) = actions::default_keys().get(key) {
                        reset.set(path, value.clone());
                        if reset.status.get().is_empty() {
                            record.set(false);
                            label.set(actions::pretty_keystroke(value));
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
            let selection = nsh_core::element::pick_paths(
                nsh_core::file_dialog::OpenDialog::folders()
                    .title(tr("settings.export.save_dir.pick_title")),
            );
            let ed = editor.clone();
            spawn(async move {
                match selection.await {
                    Ok(Some(paths)) => {
                        if let Some(path) = paths.first() {
                            ed.commit(
                                |d| {
                                    let mut t: toml::Table = toml::from_str(&d.sections[3])?;
                                    let export = t
                                        .get_mut("export")
                                        .and_then(toml::Value::as_table_mut)
                                        .context("missing export settings")?;
                                    export.insert(
                                        "save_dir".into(),
                                        path.display().to_string().into(),
                                    );
                                    d.sections[3] = toml::to_string_pretty(&t)?;
                                    Ok(())
                                },
                                true,
                            );
                        }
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
    for model in settings::OcrModel::ALL {
        let id = model.id();
        let editor = e.clone();
        let ready = signal(ocr_service::set_ready(model, upright));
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
                    ready.set(true)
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
                .child(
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
                        ),
                )
                .child(
                    nsh_base::button()
                        .px_3()
                        .py_2()
                        .rounded(px(8.))
                        .bg(p.pill_bg)
                        .disabled(move || ready.get())
                        .child(
                            text(move || {
                                tr(if ready.get() {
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
                            let progress =
                                Arc::new(ocr_service::DownloadProgress::for_model(id, upright));
                            ocr_service::spawn_download_for(model, upright, progress.clone());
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

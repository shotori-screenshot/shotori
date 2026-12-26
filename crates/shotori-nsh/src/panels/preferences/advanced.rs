//! The same diagnostic snapshot serves Advanced and About.
use super::*;
use ::desktop::diagnostics;

impl Document {
    fn reset(&mut self) -> Result<()> {
        // Run the usual merge against a scratch file so a future client's
        // unrecognized settings survive a reset as well as a regular save.
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        if let Some(body) = &self.before {
            std::fs::write(&path, body)?;
        }
        Settings::default()
            .save(&path)
            .map_err(anyhow::Error::msg)?;
        let defaults = Self::open(path, dir.path().join("theme.toml"))?;
        self.sections = defaults.sections;
        self.palette = defaults.palette;
        Ok(())
    }
}
pub(super) fn restore_environment(doc: &Document) -> Result<()> {
    let t: load::ThemeFile = toml::from_str(&doc.palette)?;
    let table: toml::Table = toml::from_str(&doc.sections[PAGE_GENERAL])?;
    let errors = theme::reinstall(&t);
    ensure!(errors.is_empty(), "{}", errors.join("\n"));
    if let Some(l) = field(&table, "language")
        .and_then(toml::Value::as_str)
        .and_then(i18n::Language::from_id)
    {
        i18n::set(l)
    }
    Ok(())
}
pub(super) fn copy_diagnostics(e: &Editor) -> impl Fn() + use<> {
    let status = e.status;
    let notice = e.notice;
    let doc = e.doc.clone();
    move || {
        let doc = doc.borrow();
        let diagnostics::Session {
            protocol,
            display,
            desktop,
            snap_backend,
        } = diagnostics::session();
        let model = match toml::from_str::<toml::Table>(&doc.sections[PAGE_OCR]) {
            Ok(t) => field(&t, "ocr.model")
                .and_then(toml::Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            Err(err) => {
                status.set(err.to_string());
                return;
            }
        };
        let report = format!(
            "Shotori v{} ({}/{})\n{protocol}: {display}\nDesktop: {desktop}\nWindow-snap IPC: {}\nConfig: {}\nOCR model: {model}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            snap_backend.unwrap_or("none"),
            doc.path.display()
        );
        copy_text(status, notice, report);
    }
}

fn copy_text(status: Signal<String>, notice: Signal<Option<String>>, report: String) {
    let finish = move |result: Result<(), String>| match result {
        Ok(()) => notice.set(Some(tr("settings.advanced.diag.copied"))),
        Err(error) => {
            notice.set(None);
            status.set(error);
        }
    };
    // A Wayland offer needs our clipboard child to survive the panel.
    if cfg!(target_os = "linux") {
        finish(clipboard::copy_text(report).map_err(|e| e.to_string()));
    } else {
        let result = nsh_core::element::set_clipboard_text(report);
        spawn(async move {
            finish(
                if matches!(result.await, nsh_core::element::ClipboardWrite::Failed) {
                    Err(tr("common.copy_failed"))
                } else {
                    Ok(())
                },
            );
        });
    }
}

fn card(p: &SettingsSurfaces) -> nsh_core::element::View {
    view().rounded(px(16.)).px_4().bg(p.card_bg)
}

fn row() -> nsh_core::element::View {
    view().flex_row().items_center().gap_3().py_3()
}

fn divider(p: &SettingsSurfaces) -> impl IntoElement {
    view().h(px(1.)).bg(p.divider)
}

fn action(
    p: &SettingsSurfaces,
    label: &str,
    enabled: bool,
    run: impl Fn() + 'static,
) -> impl IntoElement {
    pill(text(tr(label)).text_sm().text_color(p.sidebar_text))
        .accessibility_label(tr(label))
        .disabled(!enabled)
        .on_press(run)
}

fn files(e: &Editor, doc: &Document, p: &SettingsSurfaces) -> impl IntoElement {
    let editor = e.clone();
    let reload = action(
        p,
        "settings.advanced.reload",
        true,
        move || match Document::load().and_then(|d| {
            restore_environment(&d)?;
            Ok(d)
        }) {
            Ok(d) => {
                editor.doc.replace(d);
                editor.revision.update(|n| *n += 1);
                editor.status.set(String::new());
                editor.notice.set(Some(tr("settings.advanced.reloaded")));
            }
            Err(err) => editor.status.set(err.to_string()),
        },
    );
    let mut group = card(p);
    for (index, (name, glyph, path)) in [
        ("settings.advanced.preferences", "settings", &doc.path),
        ("settings.advanced.palette", "palette", &doc.theme_path),
    ]
    .into_iter()
    .enumerate()
    {
        let path = path.clone();
        let short = std::env::home_dir()
            .and_then(|home| {
                path.strip_prefix(home)
                    .ok()
                    .map(|tail| Path::new("~").join(tail))
            })
            .unwrap_or_else(|| path.clone());
        let full = path.display().to_string();
        let status = e.status;
        let notice = e.notice;
        if index > 0 {
            group = group.child(divider(p));
        }
        group = group.child(
            row()
                .child(icon(glyph, 19.))
                .child(
                    view()
                        .flex_1()
                        .gap_1()
                        .items_start()
                        .child(text(tr(name)).text_sm().text_color(p.sidebar_text))
                        .child(
                            nsh_base::button()
                                .group()
                                .active(|s| s.opacity(0.72))
                                .rounded(px(capsule::CONTROL_RADIUS))
                                .hover({
                                    let hover = p.pill_hover;
                                    move |s| s.bg(hover)
                                })
                                .when(panel_motion(), |b| {
                                    b.transition_colors().duration(capsule::HOVER_MS).ease_out()
                                })
                                .w_full()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .accessibility_label(tr("settings.advanced.copy_path"))
                                .child(
                                    text(short.display().to_string())
                                        .font_family("monospace")
                                        .text_xs()
                                        .truncate()
                                        .flex_shrink(1_f32)
                                        .text_color(p.muted),
                                )
                                .child(
                                    view()
                                        .when(panel_motion(), capsule::press_child)
                                        .child(icon("copy", 12.)),
                                )
                                .on_press(move || copy_text(status, notice, full.clone())),
                        ),
                )
                .child(action(p, "settings.advanced.open", true, move || {
                    open_path(path.clone())
                })),
        );
    }
    view()
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .child(
                    text(tr("settings.advanced.files"))
                        .text_sm()
                        .text_color(p.muted)
                        .flex_1(),
                )
                .child(reload),
        )
        .child(group)
}

fn capacity(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1048576 {
        format!("{:.1} KiB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MiB", bytes as f64 / 1048576.)
    }
}

fn storage(e: &Editor, p: &SettingsSurfaces) -> impl IntoElement {
    let temp = notification::cache_stats();
    let models = ocr_service::cache_stats();
    let total = temp.1.saturating_add(models.1);
    // A fixed blue segment disappears into palettes such as Nord.
    let secondary = Hsla {
        h: (p.primary.h + 0.5).fract(),
        s: p.primary.s.clamp(0.45, 0.75),
        l: if theme::c().is_dark() { 0.7 } else { 0.4 },
        a: 1.,
    };
    let mut bar = view()
        .flex_row()
        .h(px(6.))
        .rounded(px(3.))
        .overflow_hidden()
        .bg(p.well_bg);
    let mut list = view();
    for (ocr, title, (count, size), color) in [
        (
            false,
            "settings.advanced.notify_cache.title",
            temp,
            p.primary,
        ),
        (true, "settings.advanced.ocr_cache.title", models, secondary),
    ] {
        if size > 0 {
            bar = bar.child(view().flex_grow(size as f32 / total as f32).bg(color));
        }
        let status = e.status;
        let revision = e.revision;
        let stats = if count == 0 {
            tr("settings.advanced.cache_empty")
        } else if count == 1 {
            i18n::t!("settings.advanced.cache_single", size = capacity(size)).into_owned()
        } else {
            i18n::t!(
                "settings.advanced.cache_stats",
                size = capacity(size),
                count = count
            )
            .into_owned()
        };
        list = list
            .child(
                row()
                    .child(view().size(px(8.)).rounded(px(4.)).bg(color))
                    .child(
                        text(tr(title))
                            .text_sm()
                            .text_color(p.sidebar_text)
                            .flex_1(),
                    )
                    .child(text(stats).text_color(p.muted).text_xs())
                    .child(action(
                        p,
                        "settings.advanced.clear_cache",
                        count > 0,
                        move || {
                            confirm_action(
                                tr(title),
                                tr(if ocr {
                                    "common.clear_cache_confirm"
                                } else {
                                    "common.clear_notify_confirm"
                                }),
                                tr("settings.advanced.clear_cache"),
                                move || {
                                    if ocr {
                                        if let Err(e) = ocr_service::clear_model_cache() {
                                            status.set(e.to_string());
                                            return;
                                        }
                                    } else {
                                        notification::clear_cache();
                                    }
                                    revision.update(|v| *v += 1);
                                },
                            );
                        },
                    )),
            )
            .child(divider(p));
    }
    let revision = e.revision;
    let last = settings::read_last_save_dir();
    list = list.child(
        row()
            .child(icon("folder", 16.))
            .child(
                text(tr("settings.advanced.last_dir.title"))
                    .text_color(p.sidebar_text)
                    .text_sm(),
            )
            .child(
                text(
                    last.as_ref()
                        .map(|v| v.display().to_string())
                        .unwrap_or_else(|| tr("settings.advanced.last_dir.none")),
                )
                .flex_1()
                .truncate()
                .text_right()
                .text_color(p.muted)
                .text_xs(),
            )
            .child(action(
                p,
                "settings.advanced.last_dir.clear",
                last.is_some(),
                move || {
                    settings::clear_last_save_dir();
                    revision.update(|v| *v += 1);
                },
            )),
    );
    view()
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .child(
                    text(tr("settings.advanced.group.storage"))
                        .text_sm()
                        .text_color(p.muted)
                        .flex_1(),
                )
                .child(text(capacity(total)).text_sm().text_color(p.sidebar_text)),
        )
        .child(card(p).pt_4().child(bar).child(list))
}

fn diagnostics_panel(e: &Editor, p: &SettingsSurfaces, animate: bool) -> impl IntoElement {
    let session = diagnostics::session();
    let os = match std::env::consts::OS {
        "linux" => tr("settings.advanced.diag.linux"),
        "macos" => tr("settings.advanced.diag.macos"),
        "windows" => tr("settings.advanced.diag.windows"),
        other => other.to_owned(),
    };
    let summary = [os.as_str(), session.protocol, &session.desktop]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let mut info = view().child(divider(p)).py_2().gap_3();
    for (title, value) in [
        (
            i18n::t!(
                "settings.advanced.diag.display",
                protocol = session.protocol
            )
            .into_owned(),
            session.display,
        ),
        (tr("settings.advanced.diag.desktop"), session.desktop),
        (
            tr("settings.advanced.diag.snap_backend"),
            session
                .snap_backend
                .map(str::to_owned)
                .unwrap_or_else(|| tr("settings.advanced.diag.snap_unavailable")),
        ),
    ] {
        info = info.child(
            view()
                .flex_row()
                .gap_3()
                .child(text(title).text_color(p.muted).text_sm().flex_1())
                .child(
                    text(if value.is_empty() {
                        tr("settings.advanced.diag.unset")
                    } else {
                        value
                    })
                    .text_color(p.sidebar_text)
                    .text_sm()
                    .text_right()
                    .flex_1(),
                ),
        );
    }
    let open = signal(false);
    let toggle = nsh_base::button()
        .expanded(move || Some(open.get()))
        .group()
        .active(|s| s.opacity(0.72))
        .rounded(px(capsule::CONTROL_RADIUS))
        .hover({
            let hover = p.pill_hover;
            move |s| s.bg(hover)
        })
        .when(animate, |b| {
            b.transition_colors().duration(capsule::HOVER_MS).ease_out()
        })
        .flex_1()
        .flex_row()
        .items_center()
        .gap_3()
        .on_press(move || open.update(|v| *v = !*v))
        .child(
            view()
                .when(animate, |v| {
                    v.transition_transform()
                        .duration(capsule::ENTER_MS)
                        .ease_out()
                })
                .rotate(move || {
                    Radians(if open.get() {
                        std::f32::consts::FRAC_PI_2
                    } else {
                        0.
                    })
                })
                .child(
                    view()
                        .when(animate, capsule::press_child)
                        .child(icon("chevron-right", 16.)),
                ),
        )
        .child(
            view()
                .flex_1()
                .gap_1()
                .child(
                    text(tr("settings.advanced.group.diagnostics"))
                        .text_sm()
                        .text_color(p.sidebar_text),
                )
                .child(text(summary).text_xs().text_color(p.muted)),
        );
    card(p).child(
        nsh_base::collapsible()
            .open(open)
            .reveal(animate)
            .reveal_spring(Some(nsh_core::element::Spring::new(capsule::ENTER_MS)))
            .content(info)
            .child(row().child(toggle).child(action(
                p,
                "settings.advanced.diag.copy",
                true,
                copy_diagnostics(e),
            ))),
    )
}

fn reset_panel(e: &Editor, p: &SettingsSurfaces) -> impl IntoElement {
    let editor = e.clone();
    let red: Hsla = rgba(if theme::c().is_dark() {
        0xff929aff
    } else {
        0xb42335ff
    })
    .into();
    card(p).child(
        row()
            .child(
                view()
                    .gap_1()
                    .flex_1()
                    .child(
                        text(tr("settings.advanced.factory_reset.title"))
                            .text_sm()
                            .text_color(p.sidebar_text),
                    )
                    .child(
                        text(tr("settings.advanced.factory_reset.desc"))
                            .text_xs()
                            .text_color(p.muted),
                    ),
            )
            .child(
                pill(
                    text(tr("settings.advanced.factory_reset.arm"))
                        .text_sm()
                        .text_color(red),
                )
                .accessibility_label(tr("settings.advanced.factory_reset.arm"))
                .bg(red.opacity(0.10))
                .hover(move |s| s.bg(red.opacity(0.17)))
                .on_press(move || {
                    let ed = editor.clone();
                    confirm_action(
                        tr("settings.advanced.factory_reset.title"),
                        tr("settings.advanced.factory_reset.desc"),
                        tr("settings.advanced.factory_reset.confirm"),
                        move || {
                            ed.commit(Document::reset, false);
                            if ed.status.get().is_empty() {
                                if let Err(err) = restore_environment(&ed.doc.borrow()) {
                                    ed.status.set(err.to_string())
                                }
                                ed.revision.update(|v| *v += 1);
                            }
                        },
                    );
                }),
            ),
    )
}

pub(super) fn system(
    e: &Editor,
    doc: &Document,
    p: &SettingsSurfaces,
    animate: bool,
) -> impl IntoElement {
    view()
        .gap_5()
        .child(files(e, doc, p))
        .child(storage(e, p))
        .child(diagnostics_panel(e, p, animate))
        .child(reset_panel(e, p))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn capacity_uses_binary_units_and_displays_empty_storage() {
        assert_eq!(capacity(0), "0 B");
        assert_eq!(capacity(1024), "1.0 KiB");
        assert_eq!(capacity(1_572_864), "1.5 MiB");
    }

    #[test]
    fn reset_keeps_unknown_sections_and_waits_for_save() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let theme = dir.path().join("theme.toml");
        let original = "language = 'zh-CN'\n[future]\nvalue = 7\n";
        std::fs::write(&path, original)?;
        std::fs::write(&theme, "base = 'nord'")?;
        let mut doc = Document::open(path.clone(), theme.clone())?;
        doc.reset()?;
        assert_eq!(std::fs::read_to_string(&path)?, original);
        doc.save()?;
        let saved: toml::Table = toml::from_str(&std::fs::read_to_string(path)?)?;
        assert_eq!(
            field(&saved, "future.value").and_then(toml::Value::as_integer),
            Some(7)
        );
        assert_eq!(
            field(&saved, "language").and_then(toml::Value::as_str),
            Some("auto")
        );
        assert_eq!(
            load::load_file(&theme)
                .map_err(anyhow::Error::msg)?
                .base
                .as_deref(),
            (!cfg!(target_os = "macos")).then_some("shotori-dark")
        );
        Ok(())
    }
}

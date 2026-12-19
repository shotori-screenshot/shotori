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
    let table: toml::Table = toml::from_str(&doc.sections[0])?;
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
fn diagnostic_button(e: &Editor, key: &str) -> impl IntoElement {
    let status = e.status;
    let doc = e.doc.clone();
    button(tr(key), move || {
        let doc = doc.borrow();
        let diagnostics::Session {
            protocol,
            display,
            desktop,
            snap_backend,
        } = diagnostics::session();
        let model = match toml::from_str::<toml::Table>(&doc.sections[6]) {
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
        // A Wayland offer needs our clipboard child to survive the panel.
        if cfg!(target_os = "linux") {
            status.set(match clipboard::copy_text(report) {
                Ok(()) => tr("settings.advanced.diag.copied"),
                Err(e) => e.to_string(),
            });
        } else {
            let result = nsh_core::element::set_clipboard_text(report);
            spawn(async move {
                status.set(
                    if matches!(result.await, nsh_core::element::ClipboardWrite::Failed) {
                        tr("common.copy_failed")
                    } else {
                        tr("settings.advanced.diag.copied")
                    },
                );
            });
        }
    })
}
pub(super) fn system(e: &Editor, p: &SettingsSurfaces) -> impl IntoElement {
    let mut panel = view().gap_3();
    let mut storage = view().gap_3().p_4().rounded(px(16.)).bg(p.card_bg);
    for (ocr, title, (count, size)) in [
        (
            false,
            "settings.advanced.notify_cache.title",
            notification::cache_stats(),
        ),
        (
            true,
            "settings.advanced.ocr_cache.title",
            ocr_service::cache_stats(),
        ),
    ] {
        let status = e.status;
        let revision = e.revision;
        let stats = if count == 0 {
            tr("settings.advanced.cache_empty")
        } else {
            i18n::t!(
                "settings.advanced.cache_stats",
                size = format!("{:.1} MiB", size as f64 / 1048576.),
                count = count
            )
            .into_owned()
        };
        storage = storage.child(
            view()
                .items_center()
                .flex_row()
                .gap_3()
                .child(
                    text(tr(title))
                        .text_sm()
                        .text_color(p.sidebar_text)
                        .flex_1(),
                )
                .child(text(stats).text_color(p.muted).text_sm())
                .child(button(tr("settings.advanced.clear_cache"), move || {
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
                })),
        );
    }
    let revision = e.revision;
    storage = storage.child(
        view()
            .items_center()
            .flex_row()
            .gap_3()
            .child(
                text(tr("settings.advanced.last_dir.title"))
                    .text_sm()
                    .text_color(p.sidebar_text)
                    .flex_1(),
            )
            .child(
                text(
                    settings::read_last_save_dir()
                        .map(|dir| dir.display().to_string())
                        .unwrap_or_else(|| tr("settings.advanced.last_dir.none")),
                )
                .text_sm()
                .text_color(p.muted),
            )
            .child(button(tr("settings.advanced.last_dir.clear"), move || {
                settings::clear_last_save_dir();
                revision.update(|v| *v += 1);
            })),
    );
    panel = panel
        .child(
            text(tr("settings.advanced.group.storage"))
                .text_xs()
                .text_color(p.muted),
        )
        .child(storage);
    let session = diagnostics::session();
    let mut info = view().gap_3().p_4().rounded(px(16.)).bg(p.card_bg);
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
                .child(text(title).text_color(p.sidebar_text).text_sm().flex_1())
                .child(
                    text(if value.is_empty() {
                        tr("settings.advanced.diag.unset")
                    } else {
                        value
                    })
                    .text_sm()
                    .text_color(p.muted),
                ),
        );
    }
    let editor = e.clone();
    panel
        .child(
            text(tr("settings.advanced.group.diagnostics"))
                .text_xs()
                .text_color(p.muted),
        )
        .child(info.child(diagnostic_button(e, "settings.advanced.diag.copy")))
        .child(text(tr("settings.advanced.factory_reset.title")).text_color(p.sidebar_text))
        .child(
            text(tr("settings.advanced.factory_reset.desc"))
                .text_sm()
                .text_color(p.muted),
        )
        .child(button(
            tr("settings.advanced.factory_reset.arm"),
            move || {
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
            },
        ))
}
pub(super) fn links(e: &Editor) -> impl IntoElement {
    let repo = env!("CARGO_PKG_REPOSITORY");
    let (site, docs) = about_links(env!("CARGO_PKG_HOMEPAGE"), &rust_i18n::locale());
    let mut row = view().flex_row().flex_wrap().gap_2();
    for (key, url) in [
        ("settings.about.website", site),
        ("settings.about.docs", docs),
        ("settings.about.repository", repo.to_owned()),
        ("settings.about.issues", format!("{repo}/issues")),
    ] {
        row = row.child(button(tr(key), move || {
            let result = nsh_core::element::open_url(url.clone());
            let url = url.clone();
            spawn(async move {
                if !result.await {
                    open_error(url);
                }
            });
        }));
    }
    row.child(diagnostic_button(e, "settings.about.copy_info"))
}
fn about_links(homepage: &str, locale: &str) -> (String, String) {
    let base = homepage.trim_end_matches('/');
    if locale.to_ascii_lowercase().starts_with("zh") {
        (
            format!("{base}/zh-cn/"),
            format!("{base}/zh-cn/getting-started/installation/"),
        )
    } else {
        (
            base.to_string(),
            format!("{base}/getting-started/installation/"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
            Some("shotori-dark")
        );
        Ok(())
    }
}

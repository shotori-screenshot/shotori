//! Standalone NSH windows share the application's settings codecs and pin store.
use anyhow::{Context, Result, ensure};
use cli::SettingsPage;
use model::{
    pin_history::PinHistoryStore,
    settings::{self, Settings},
};
use nsh_core::element::input;
use nsh_core::prelude::*;
#[cfg(target_os = "linux")]
use nsh_platform_linux as host;
#[cfg(target_os = "macos")]
use nsh_platform_macos as host;
#[cfg(windows)]
use nsh_platform_windows as host;
use std::{
    cell::RefCell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::OnceLock,
};
use ui::theme::{self, load};

fn launch(root: host::Root, title: String) -> i32 {
    let code = host::run_app(
        host::AppSource::Rust(root),
        host::AppOptions {
            title,
            app_id: format!("top.mengh04.{}.panels", platform::APP_ID),
            size: (960, 680),
            ..Default::default()
        },
    );
    i32::from(std::process::Termination::report(code) != std::process::ExitCode::SUCCESS)
}

static INITIAL: OnceLock<SettingsPage> = OnceLock::new();
pub fn run_preferences(page: Option<SettingsPage>) -> i32 {
    INITIAL.get_or_init(|| page.unwrap_or(SettingsPage::Appearance));
    launch(
        host::Root::of::<Preferences>(),
        i18n::t!("settings.title").into_owned(),
    )
}
pub fn run_history() -> i32 {
    launch(
        host::Root::of::<History>(),
        i18n::t!("pin.history.title").into_owned(),
    )
}

fn button(label: String, action: impl Fn() + 'static) -> impl IntoElement {
    let c = theme::c();
    view()
        .px_3()
        .py_2()
        .rounded(px(7.))
        .bg(rgba(c.toolbar_hover))
        .items_center()
        .child(text(label).text_sm().text_color(rgba(c.toolbar_text)))
        .on_press(move |_: &()| action())
}

fn read(path: &Path) -> Result<Option<String>> {
    match fs::config_text(path) {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.into()),
    }
}

struct Document {
    path: PathBuf,
    before: Option<String>,
    sections: Vec<String>,
    theme_path: PathBuf,
    theme_before: Option<String>,
    palette: String,
}

fn page(key: &str) -> usize {
    match key {
        "language" | "sidebar_collapsed" => 0,
        "capture" | "toolbar" | "scroll" | "smart_region" | "custom_actions" => 1,
        "annotation" | "annotation_auto_select" => 2,
        "export" => 3,
        "notify" | "pin" => 4,
        "keys" => 5,
        "ocr" => 6,
        _ => 7,
    }
}

fn field<'a>(table: &'a toml::Table, key: &str) -> Option<&'a toml::Value> {
    match key.split_once('.') {
        Some((group, name)) => table.get(group)?.get(name),
        None => table.get(key),
    }
}

fn quick_settings(index: usize) -> &'static [(&'static str, &'static str)] {
    match index {
        1 => &[
            ("smart_region", "settings.general.smart_region.title"),
            ("capture.crosshair", "settings.capture.crosshair.title"),
            (
                "capture.double_click_copy",
                "settings.capture.double_click_copy.title",
            ),
            ("capture.window_snap", "settings.capture.window_snap.title"),
            (
                "capture.disable_transparency",
                "settings.capture.disable_transparency.title",
            ),
            (
                "capture.keep_open_after_copy",
                "settings.capture.keep_open_after_copy.title",
            ),
            (
                "capture.keep_open_after_save",
                "settings.capture.keep_open_after_save.title",
            ),
            (
                "capture.right_click_cancel",
                "settings.capture.right_click_cancel.title",
            ),
        ],
        2 => &[
            (
                "annotation_auto_select",
                "settings.general.annotation_auto_select.title",
            ),
            (
                "annotation.smooth_pencil",
                "settings.annotation.smooth_pencil.title",
            ),
            (
                "annotation.renumber_on_delete",
                "settings.general.renumber_on_delete.title",
            ),
            (
                "annotation.number_fill",
                "settings.annotation.number_fill.title",
            ),
        ],
        3 => &[
            ("export.auto_save", "settings.export.auto_save.title"),
            (
                "export.remember_last_dir",
                "settings.export.remember_last_dir.title",
            ),
            ("export.copy_on_save", "settings.export.copy_on_save.title"),
            ("export.save_on_copy", "settings.export.save_on_copy.title"),
            (
                "export.clipboard_file_uri",
                "settings.export.clipboard_file_uri.title",
            ),
        ],
        4 => &[
            ("notify.enabled", "settings.notify.enabled.title"),
            (
                "notify.show_thumbnail",
                "settings.notify.show_thumbnail.title",
            ),
        ],
        6 => &[
            ("ocr.assume_upright", "settings.ocr_page.upright.title"),
            ("ocr.join_lines", "settings.ocr_page.join_lines.title"),
        ],
        _ => &[],
    }
}

impl Document {
    fn set_flag(&mut self, index: usize, key: &str, enabled: bool) -> Result<()> {
        let mut table = toml::from_str::<toml::Table>(&self.sections[index])?;
        let slot = match key.split_once('.') {
            Some((group, name)) => table.get_mut(group).and_then(|t| t.get_mut(name)),
            None => table.get_mut(key),
        }
        .context("missing setting")?;
        ensure!(slot.is_bool(), "expected a flag");
        *slot = toml::Value::Boolean(enabled);
        self.sections[index] = toml::to_string_pretty(&table)?;
        Ok(())
    }

    fn load() -> Result<Self> {
        let path = settings::config_path().context("settings directory unavailable")?;
        let theme_path = load::config_path().context("theme directory unavailable")?;
        Self::open(path, theme_path)
    }

    fn open(path: PathBuf, theme_path: PathBuf) -> Result<Self> {
        let before = read(&path)?;
        let theme_before = read(&theme_path)?;
        // Expand defaults in a private scratch file. Opening preferences must
        // leave both the user's settings and any unknown sections untouched.
        let dir = tempfile::tempdir()?;
        let tmp = dir.path().join("settings.toml");
        if let Some(raw) = &before {
            std::fs::write(&tmp, raw)?;
        }
        let (config, errors) = Settings::load(Some(&path));
        ensure!(errors.is_empty(), "{}", errors.join("\n"));
        config.save(&tmp).map_err(anyhow::Error::msg)?;
        let table: toml::Table = toml::from_str(&fs::config_text(&tmp)?)?;
        let mut parts = vec![toml::Table::new(); 8];
        for (k, v) in table {
            parts[page(&k)].insert(k, v);
        }
        let sections = parts
            .iter()
            .map(toml::to_string_pretty)
            .collect::<Result<Vec<_>, _>>()?;
        let palette = theme_before
            .clone()
            .unwrap_or_else(|| "base = \"shotori-dark\"\n".into());
        Ok(Self {
            path,
            before,
            sections,
            theme_path,
            theme_before,
            palette,
        })
    }

    fn save(&mut self) -> Result<()> {
        let mut all = toml::Table::new();
        for values in &self.sections {
            let section: toml::Table = toml::from_str(values)?;
            for (k, v) in section {
                ensure!(all.insert(k.clone(), v).is_none(), "duplicate setting {k}");
            }
        }
        let dir = tempfile::tempdir()?;
        let tmp = dir.path().join("settings.toml");
        std::fs::write(&tmp, toml::to_string(&all)?)?;
        let (_, errors) = Settings::load(Some(&tmp));
        ensure!(errors.is_empty(), "{}", errors.join("\n"));
        let palette: load::ThemeFile = toml::from_str(&self.palette)?;
        let (_, _, errors) = palette.pair();
        ensure!(errors.is_empty(), "{}", errors.join("\n"));
        ensure!(
            read(&self.path)? == self.before && read(&self.theme_path)? == self.theme_before,
            "{}",
            i18n::t!("native_shell.changed")
        );
        let parent = self.path.parent().context("invalid settings path")?;
        std::fs::create_dir_all(parent)?;
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        use std::io::Write;
        let body = toml::to_string_pretty(&all)?;
        file.write_all(body.as_bytes())?;
        file.persist(&self.path)?;
        self.before = Some(body);
        if self
            .theme_before
            .as_deref()
            .unwrap_or("base = \"shotori-dark\"\n")
            != self.palette
        {
            load::save(&self.theme_path, &palette).map_err(anyhow::Error::msg)?;
            self.theme_before = read(&self.theme_path)?;
        }
        Ok(())
    }
}

#[component]
fn Preferences() -> impl IntoElement {
    nsh_core::element::desktop::window()
        .id("main")
        .title(i18n::t!("settings.title").into_owned())
        .default_size(nsh_core::Size::new(px(960.), px(680.)))
        .content(preferences_body)
}
fn preferences_body() -> impl IntoElement {
    let c = theme::c();
    let base = view()
        .flex_1()
        .flex_row()
        .bg(rgba(c.toolbar_bg))
        .p_4()
        .gap_4();
    let doc = match Document::load() {
        Ok(v) => Rc::new(RefCell::new(v)),
        Err(err) => return base.child(text(err.to_string()).text_color(rgba(c.toolbar_text))),
    };
    let sections = [
        ("settings.preferences.appearance", SettingsPage::Appearance),
        ("settings.preferences.capture", SettingsPage::Capture),
        ("settings.preferences.annotation", SettingsPage::Annotation),
        ("settings.preferences.export", SettingsPage::Export),
        ("settings.preferences.desktop", SettingsPage::Desktop),
        ("native_shell.keys", SettingsPage::Keys),
        ("native_shell.ocr", SettingsPage::Ocr),
        ("settings.preferences.advanced", SettingsPage::Advanced),
        ("settings.about.nav", SettingsPage::About),
    ];
    let current = signal(
        sections
            .iter()
            .position(|(_, v)| Some(v) == INITIAL.get())
            .unwrap_or(0),
    );
    let status = signal(String::new());
    let mut nav = view().w(px(215.)).gap_2().child(
        text(i18n::t!("settings.title").into_owned())
            .text_xl()
            .text_color(rgba(c.toolbar_text)),
    );
    for (i, (key, _)) in sections.iter().enumerate() {
        nav = nav.child(
            view()
                .p_3()
                .rounded(px(8.))
                .bg(move || {
                    rgba(if current.get() == i {
                        c.toolbar_selected
                    } else {
                        c.toolbar_bg
                    })
                })
                .child(text(i18n::t!(*key).into_owned()).text_color(rgba(c.toolbar_text)))
                .on_press(move |_: &()| current.set(i)),
        );
    }
    let advanced = signal(false);
    let edit = doc.clone();
    let page = dynamic(move || {
        let index = current.get();
        let mut panel = view().flex_1().gap_3().child(
            text(i18n::t!(sections[index].0).into_owned())
                .text_xl()
                .text_color(rgba(c.toolbar_text)),
        );
        if index == 8 {
            return panel.child(
                text(format!(
                    "Shotori {}\n{}",
                    env!("CARGO_PKG_VERSION"),
                    i18n::t!("settings.about.tagline")
                ))
                .text_color(rgba(c.toolbar_text)),
            );
        }
        let basic = quick_settings(index);
        if !basic.is_empty() {
            let raw = advanced.get();
            panel = panel.child(button(
                if raw {
                    i18n::t!("native_shell.controls")
                } else {
                    i18n::t!("native_shell.source")
                }
                .into_owned(),
                move || advanced.set(!raw),
            ));
            if !raw {
                let source = edit.borrow().sections[index].clone();
                let table = match toml::from_str::<toml::Table>(&source) {
                    Ok(v) => v,
                    Err(e) => {
                        return panel.child(text(e.to_string()).text_color(rgba(c.toolbar_text)));
                    }
                };
                let mut list = view().gap_2();
                for &(path, key) in basic {
                    let Some(value) = field(&table, path).and_then(toml::Value::as_bool) else {
                        continue;
                    };
                    let active = signal(value);
                    let doc = edit.clone();
                    list = list.child(
                        view()
                            .flex_row()
                            .items_center()
                            .gap_3()
                            .p_3()
                            .rounded(px(8.))
                            .bg(rgba(c.toolbar_hover))
                            .child(
                                text(i18n::t!(key).into_owned())
                                    .flex_1()
                                    .text_color(rgba(c.toolbar_text)),
                            )
                            .child(
                                view()
                                    .w(px(42.))
                                    .h(px(24.))
                                    .rounded(px(12.))
                                    .bg(move || {
                                        rgba(if active.get() { c.accent } else { c.toolbar_bg })
                                    })
                                    .child(
                                        view()
                                            .absolute()
                                            .left(move || px(if active.get() { 21. } else { 3. }))
                                            .top(px(3.))
                                            .w(px(18.))
                                            .h(px(18.))
                                            .rounded(px(9.))
                                            .bg(rgba(c.toolbar_text)),
                                    ),
                            )
                            .on_press(move |_: &()| {
                                let enabled = !active.get();
                                match doc.borrow_mut().set_flag(index, path, enabled) {
                                    Ok(()) => {
                                        active.set(enabled);
                                        status.set(String::new());
                                    }
                                    Err(err) => status.set(err.to_string()),
                                }
                            }),
                    );
                }
                return panel.child(scroll().flex_1().child(list));
            }
        }
        let draft = edit.clone();
        panel = panel
            .child(
                text(i18n::t!("native_shell.editing").into_owned())
                    .text_sm()
                    .text_color(rgba(c.toolbar_text)),
            )
            .child(
                input()
                    .multiline(true)
                    .flex_1()
                    .p_3()
                    .rounded(px(8.))
                    .bg(rgba(c.toolbar_hover))
                    .text_color(rgba(c.toolbar_text))
                    .default_value(edit.borrow().sections[index].clone())
                    .on_change(move |value: &str| {
                        draft.borrow_mut().sections[index] = value.to_owned()
                    }),
            );
        if index == 0 {
            let draft = edit.clone();
            panel = panel
                .child(
                    text(i18n::t!("native_shell.theme").into_owned())
                        .text_color(rgba(c.toolbar_text)),
                )
                .child(
                    input()
                        .multiline(true)
                        .flex_1()
                        .p_3()
                        .rounded(px(8.))
                        .bg(rgba(c.toolbar_hover))
                        .text_color(rgba(c.toolbar_text))
                        .default_value(edit.borrow().palette.clone())
                        .on_change(move |value: &str| {
                            draft.borrow_mut().palette = value.to_owned()
                        }),
                );
        }
        panel
    });
    base.child(nav).child(
        view()
            .flex_1()
            .gap_3()
            .child(page)
            .child(text(move || status.get()).text_color(rgba(c.toolbar_text)))
            .child(button(i18n::t!("common.save").into_owned(), move || {
                status.set(match doc.borrow_mut().save() {
                    Ok(()) => i18n::t!("native_shell.saved").into_owned(),
                    Err(e) => e.to_string(),
                });
            })),
    )
}

#[component]
fn History() -> impl IntoElement {
    nsh_core::element::desktop::window()
        .id("main")
        .title(i18n::t!("pin.history.title").into_owned())
        .default_size(nsh_core::Size::new(px(960.), px(680.)))
        .content(history_body)
}
fn history_body() -> impl IntoElement {
    let c = theme::c();
    let reload = signal(0usize);
    let error = signal(String::new());
    let body = dynamic(move || {
        let _revision = reload.get();
        let mut list = view().gap_2();
        let store = match PinHistoryStore::default_store() {
            Ok(s) => Rc::new(s),
            Err(e) => return list.child(text(e.to_string()).text_color(rgba(c.toolbar_text))),
        };
        let entries = store.entries();
        if entries.is_empty() {
            return list.child(
                text(i18n::t!("pin.history.empty_body").into_owned())
                    .text_color(rgba(c.toolbar_text)),
            );
        }
        for item in entries {
            let id = item.id.clone();
            let store = store.clone();
            list = list.child(
                view()
                    .flex_row()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .rounded(px(8.))
                    .bg(rgba(c.toolbar_hover))
                    .child(
                        text(format!(
                            "{}   {} × {}   {}",
                            item.formatted_timestamp(),
                            item.width,
                            item.height,
                            item.label.unwrap_or_default()
                        ))
                        .flex_1()
                        .text_color(rgba(c.toolbar_text)),
                    )
                    .child(button(i18n::t!("common.pin").into_owned(), move || {
                        launcher::launch_detached_args(&["pin", "--restore-id", &id])
                    }))
                    .child(button(
                        i18n::t!("native_shell.remove").into_owned(),
                        move || match store.remove(&item.id) {
                            Ok(_) => reload.update(|n| *n += 1),
                            Err(e) => error.set(e.to_string()),
                        },
                    )),
            );
        }
        list
    });
    view()
        .flex_1()
        .p_4()
        .gap_3()
        .bg(rgba(c.toolbar_bg))
        .child(
            view()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    text(i18n::t!("pin.history.title").into_owned())
                        .flex_1()
                        .text_xl()
                        .text_color(rgba(c.toolbar_text)),
                )
                .child(button(
                    i18n::t!("pin.history.pin_clipboard").into_owned(),
                    || launcher::launch_detached_args(&["pin", "--clipboard"]),
                ))
                .child(button(
                    i18n::t!("pin.history.refresh").into_owned(),
                    move || reload.update(|n| *n += 1),
                )),
        )
        .child(text(move || error.get()).text_color(rgba(c.toolbar_text)))
        .child(scroll().flex_1().child(body))
}

pub fn setup_ocr() -> Result<bool> {
    ensure!(
        launch(
            host::Root::of::<Setup>(),
            i18n::t!("ocr.setup.title").into_owned()
        ) == 0,
        "OCR window failed"
    );
    Ok(!ocr_service::models_missing())
}

#[component]
fn Setup() -> impl IntoElement {
    use nsh_core::element::desktop;
    use std::sync::{Arc, atomic::Ordering};
    use ui::labels::Label;
    desktop::window()
        .id("main")
        .title(i18n::t!("ocr.setup.title").into_owned())
        .default_size(nsh_core::Size::new(px(540.), px(280.)))
        .content(|| {
            let c = theme::c();
            let status = signal(String::new());
            let job = Rc::new(RefCell::new(None::<Arc<ocr_service::DownloadProgress>>));
            let cancel = job.clone();
            let poll = job.clone();
            nsh_core::element::set_interval(std::time::Duration::from_millis(120), move || {
                let mut current = poll.borrow_mut();
                let Some(progress) = current.as_ref() else {
                    return;
                };
                if progress.is_running() {
                    status.set(
                        i18n::t!(
                            "ocr.setup.overall",
                            idx = progress.file_idx.load(Ordering::Relaxed),
                            count = progress.file_count
                        )
                        .into_owned(),
                    );
                } else if progress.finished_ok() {
                    desktop::quit();
                } else {
                    status.set(progress.error().to_string());
                    current.take();
                }
            });
            view()
                .flex_1()
                .p_4()
                .gap_3()
                .bg(rgba(c.toolbar_bg))
                .child(
                    text(
                        i18n::t!(
                            "ocr.setup.confirm",
                            model = settings::current().ocr_model().label()
                        )
                        .into_owned(),
                    )
                    .text_color(rgba(c.toolbar_text)),
                )
                .child(
                    text(
                        i18n::t!(
                            "ocr.setup.stored_at",
                            dir = ocr_service::model_dir_display()
                        )
                        .into_owned(),
                    )
                    .text_color(rgba(c.toolbar_text)),
                )
                .child(text(move || status.get()).text_color(rgba(c.toolbar_text)))
                .child(
                    view()
                        .flex_row()
                        .gap_2()
                        .child(button(
                            i18n::t!("ocr.setup.cancel").into_owned(),
                            move || {
                                if let Some(job) = cancel.borrow().as_ref() {
                                    job.cancel.store(true, Ordering::Relaxed);
                                }
                                desktop::quit();
                            },
                        ))
                        .child(button(
                            i18n::t!("ocr.setup.download").into_owned(),
                            move || {
                                if job.borrow().is_none() {
                                    let progress = Arc::new(ocr_service::download_progress());
                                    ocr_service::spawn_download(progress.clone());
                                    job.replace(Some(progress));
                                    status.set(i18n::t!("ocr.setup.downloading").into_owned());
                                }
                            },
                        )),
                )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn defaults_round_trip_and_stale_writes_fail() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let theme = dir.path().join("theme.toml");
        let mut doc = Document::open(path.clone(), theme.clone())?;
        assert!(!path.exists());
        for i in [1, 2, 3, 4, 6] {
            for &(path, label) in quick_settings(i) {
                assert_ne!(i18n::t!(label).as_ref(), label);
                doc.set_flag(i, path, false)?;
            }
        }
        doc.sections[7].push_str("\n[unknown]\nvalue = 42\n");
        doc.save()?;
        assert!(!theme.exists());
        let mut next = Document::open(path.clone(), theme)?;
        assert!(next.sections[7].contains("value = 42"));
        let original = read(&path)?;
        next.sections[2].push_str("[invalid");
        assert!(next.save().is_err());
        assert_eq!(read(&path)?, original);
        std::fs::write(&path, "smart_region = false")?;
        assert!(doc.save().is_err());
        assert_eq!(std::fs::read_to_string(path)?, "smart_region = false");
        Ok(())
    }
}

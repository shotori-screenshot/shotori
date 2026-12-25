//! Standalone NSH windows share the application's settings codecs and pin store.
use anyhow::{Context, Result, ensure};
use cli::{HistoryTab, SettingsPage};
use model::{
    pin_history::PinHistoryStore,
    screenshot_history::ScreenshotHistoryStore,
    settings::{self, Settings},
};
use nsh_core::desktop::{TitleBarControls, TitleBarOptions, TitleBarStyle, WindowAttributes};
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

mod palette;
mod preferences;
fn panel_appearance() -> nsh_core::platform::Appearance {
    use nsh_core::platform::Appearance;
    #[cfg(target_os = "macos")]
    if theme::uses_native() {
        return Appearance::System;
    }
    if theme::c().is_dark() {
        Appearance::Dark
    } else {
        Appearance::Light
    }
}

fn launch(root: host::Root, title: String, size: (i32, i32)) -> i32 {
    #[cfg(target_os = "macos")]
    crate::macos::refresh_appearance();
    #[cfg(target_os = "linux")]
    crate::linux::prepare_panel_text();
    #[cfg(target_os = "linux")]
    let root = root.tokens(crate::linux::menu_tokens(theme::c()));
    let code = host::run_app(
        host::AppSource::Rust(root.appearance(panel_appearance())),
        host::AppOptions {
            title,
            app_id: format!("top.mengh04.{}.panels", platform::APP_ID),
            size,
            // Shotori is a menu-bar app: its standalone panels (settings,
            // pin history, OCR setup) must not add a Dock tile. They still
            // activate and take focus like a regular window, and closing the
            // window ends the process.
            #[cfg(target_os = "macos")]
            activation_policy: host::ActivationPolicy::Accessory,
            ..Default::default()
        },
    );
    i32::from(std::process::Termination::report(code) != std::process::ExitCode::SUCCESS)
}

static INITIAL: OnceLock<SettingsPage> = OnceLock::new();
pub fn run_preferences(page: Option<SettingsPage>) -> i32 {
    INITIAL.get_or_init(|| page.unwrap_or(SettingsPage::General));
    launch(
        host::Root::of::<Preferences>(),
        i18n::t!("settings.title").into_owned(),
        (1120, 780),
    )
}
static INITIAL_HISTORY: OnceLock<HistoryTab> = OnceLock::new();
pub fn run_history(tab: HistoryTab) -> i32 {
    INITIAL_HISTORY.get_or_init(|| tab);
    launch(
        host::Root::of::<History>(),
        i18n::t!("history.title").into_owned(),
        (960, 660),
    )
}

fn confirm_action(title: String, detail: String, action: String, accept: impl FnOnce() + 'static) {
    let answer = nsh_base::alert_dialog()
        .title(title)
        .description(detail)
        .cancel("cancel", i18n::t!("common.cancel").into_owned())
        .destructive("accept", action)
        .close_on_escape(true)
        .show();
    spawn(async move {
        match answer.await {
            Ok(reply) if reply.action.as_deref() == Some("accept") => accept(),
            Ok(_) => {}
            Err(error) => eprintln!("[shotori] confirmation: {error}"),
        }
    });
}

fn open_path(path: impl Into<PathBuf>) {
    let result = nsh_core::element::open_path(path);
    spawn(async move {
        if let Err(err) = result.await {
            open_error(err);
        }
    });
}
fn open_error(detail: String) {
    drop(
        nsh_base::alert_dialog()
            .title(i18n::t!("common.open_target_failed").into_owned())
            .description(detail)
            .action("close", i18n::t!("common.close").into_owned())
            .show(),
    );
}

fn button(label: String, action: impl Fn() + 'static) -> impl IntoElement {
    let c = theme::c();
    nsh_base::button()
        .px_3()
        .py_2()
        .rounded(px(7.))
        .bg(rgba(c.toolbar_hover))
        .items_center()
        .child(text(label).text_sm().text_color(rgba(c.toolbar_text)))
        .on_press(action)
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

const PAGE_GENERAL: usize = SettingsPage::General as usize;
const PAGE_APPEARANCE: usize = SettingsPage::Appearance as usize;
const PAGE_CAPTURE: usize = SettingsPage::Capture as usize;
const PAGE_ANNOTATION: usize = SettingsPage::Annotation as usize;
const PAGE_EXPORT: usize = SettingsPage::Export as usize;
const PAGE_PIN: usize = SettingsPage::Pin as usize;
const PAGE_NOTIFY: usize = SettingsPage::Notifications as usize;
const PAGE_KEYS: usize = SettingsPage::Keys as usize;
const PAGE_OCR: usize = SettingsPage::Ocr as usize;
const PAGE_VIDEO: usize = SettingsPage::Video as usize;
const PAGE_ADVANCED: usize = SettingsPage::Advanced as usize;
const PAGE_ABOUT: usize = SettingsPage::About as usize;
const SECTION_COUNT: usize = PAGE_ABOUT;
const TAB_COUNT: usize = PAGE_ABOUT + 1;

fn page(key: &str) -> usize {
    match key {
        "language" | "sidebar_collapsed" | "launch_at_login" => PAGE_GENERAL,
        "capture" | "toolbar" | "scroll" | "smart_region" | "custom_actions" => PAGE_CAPTURE,
        "annotation" | "annotation_auto_select" => PAGE_ANNOTATION,
        "export" | "history" => PAGE_EXPORT,
        "pin" => PAGE_PIN,
        "notify" => PAGE_NOTIFY,
        "keys" | "tray_keys" => PAGE_KEYS,
        "ocr" => PAGE_OCR,
        "record" => PAGE_VIDEO,
        _ => PAGE_ADVANCED,
    }
}

fn field<'a>(table: &'a toml::Table, key: &str) -> Option<&'a toml::Value> {
    match key.split_once('.') {
        Some((group, name)) => table.get(group)?.get(name),
        None => table.get(key),
    }
}

mod schema;
const DEFAULT_PALETTE: &str = if cfg!(target_os = "macos") {
    ""
} else {
    "base = \"shotori-dark\"\n"
};

impl Document {
    fn set_value(&mut self, index: usize, key: &str, value: toml::Value) -> Result<()> {
        let mut table = toml::from_str::<toml::Table>(&self.sections[index])?;
        let slot = match key.split_once('.') {
            Some((group, name)) => table.get_mut(group).and_then(|t| t.get_mut(name)),
            None => table.get_mut(key),
        }
        .context("missing setting")?;
        ensure!(slot.type_str() == value.type_str(), "setting type mismatch");
        *slot = value;
        self.sections[index] = toml::to_string_pretty(&table)?;
        Ok(())
    }

    fn load() -> Result<Self> {
        let path = settings::config_path().context("settings directory unavailable")?;
        let theme_path = load::config_path().context("theme directory unavailable")?;
        Self::open(path, theme_path)
    }

    fn sections(path: &Path) -> Result<Vec<String>> {
        let table: toml::Table = toml::from_str(&fs::config_text(path)?)?;
        let mut parts = vec![toml::Table::new(); SECTION_COUNT];
        for (k, v) in table {
            parts[page(&k)].insert(k, v);
        }
        Ok(parts
            .iter()
            .map(toml::to_string_pretty)
            .collect::<Result<Vec<_>, _>>()?)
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
        let sections = Self::sections(&tmp)?;
        let palette = theme_before
            .clone()
            .unwrap_or_else(|| DEFAULT_PALETTE.into());
        Ok(Self {
            path,
            before,
            sections,
            theme_path,
            theme_before,
            palette,
        })
    }

    // Use the same typed setters and TOML codec as startup. Seed the
    // scratch file to preserve extension tables and let save check staleness.
    fn modify(&mut self, edit: impl FnOnce(&mut Settings) -> Result<()>) -> Result<()> {
        let (mut cfg, errors) = Settings::load(Some(&self.path));
        ensure!(errors.is_empty(), "{}", errors.join("\n"));
        edit(&mut cfg)?;
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        if let Some(raw) = &self.before {
            std::fs::write(&path, raw)?;
        }
        cfg.save(&path).map_err(anyhow::Error::msg)?;
        self.sections = Self::sections(&path)?;
        Ok(())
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
        if self.theme_before.as_deref().unwrap_or(DEFAULT_PALETTE) != self.palette {
            load::save(&self.theme_path, &palette).map_err(anyhow::Error::msg)?;
            self.theme_before = read(&self.theme_path)?;
        }
        Ok(())
    }
}

// Only the standalone panel process owns an AppKit application menu.
// NSH supplies the standard App, Edit and Window roles around these commands.
const SETTINGS_SHORTCUT: &str = "mod+,";
fn install_menus(history: bool) {
    if !cfg!(target_os = "macos") {
        return;
    }
    use nsh_core::element::desktop::{self, MenuItem};
    let commands = || {
        let mut entries = vec![
            MenuItem::new(i18n::t!("tray.screenshot").into_owned())
                .on_select(|| launcher::launch_detached("capture")),
            MenuItem::new(i18n::t!("tray.pin_clipboard").into_owned())
                .on_select(|| launcher::launch_detached_args(&["pin", "--clipboard"])),
            MenuItem::new(i18n::t!("tray.restore_pin").into_owned())
                .on_select(|| launcher::launch_detached_args(&["pin", "--restore"])),
            MenuItem::separator(),
        ];
        entries.push(if history {
            MenuItem::new(i18n::t!("tray.settings").into_owned())
                .shortcut(SETTINGS_SHORTCUT)
                .on_select(|| launcher::launch_detached("settings"))
        } else {
            MenuItem::new(i18n::t!("tray.pin_history").into_owned())
                .on_select(|| launcher::launch_detached_args(&["pin", "--history"]))
        });
        entries
    };
    desktop::set_application_menu(vec![MenuItem::submenu(
        i18n::t!("common.capture_menu").into_owned(),
        commands(),
    )]);
    desktop::set_dock_menu(commands());
}

const HEADER_HEIGHT: f32 = 56.;

fn panel_window() -> nsh_core::element::desktop::Window {
    // Each standalone panel is a one-window process. Explicit NSH windows
    // follow the platform default (macOS keeps a windowless process alive),
    // which would leave `shotori settings` hidden after its close button and
    // let Launch Services reuse it instead of starting a new tray.
    nsh_core::element::desktop::set_quit_mode(nsh_core::desktop::QuitMode::LastWindowClosed);
    let mut bar = TitleBarOptions::default();
    bar.style = TitleBarStyle::Hidden;
    bar.controls = TitleBarControls::System;
    bar.height = Some(px(HEADER_HEIGHT));
    let mut attributes = WindowAttributes::default();
    attributes.title_bar = Some(bar);
    nsh_core::element::desktop::window()
        .id("main")
        .attributes(attributes)
}

fn header(content: impl IntoElement) -> impl IntoElement {
    nsh_base::title_bar().h(px(HEADER_HEIGHT)).child(content)
}

#[component]
fn Preferences() -> impl IntoElement {
    panel_window()
        .title(i18n::t!("settings.title").into_owned())
        .default_size(nsh_core::Size::new(px(1120.), px(780.)))
        .content(preferences::body)
}
#[component]
fn History() -> impl IntoElement {
    install_menus(true);
    let initial = INITIAL_HISTORY.get().copied().unwrap_or_default();
    panel_window()
        .title(i18n::t!("history.title").into_owned())
        .default_size(nsh_core::Size::new(px(960.), px(660.)))
        .content(move || history::body(initial))
}
mod history;
pub const OCR_SETUP_ARG: &str = "--ocr-setup";

static SETUP_FINISHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn setup_ocr() -> Result<bool> {
    SETUP_FINISHED.store(false, std::sync::atomic::Ordering::Relaxed);
    ensure!(
        launch(
            host::Root::of::<Setup>(),
            i18n::t!("ocr.setup.title").into_owned(),
            (540, 280)
        ) == 0,
        "OCR window failed"
    );
    Ok(SETUP_FINISHED.load(std::sync::atomic::Ordering::Relaxed))
}

#[component]
fn Setup() -> impl IntoElement {
    use nsh_core::element::desktop;
    use std::sync::{Arc, atomic::Ordering};
    use ui::labels::Label;
    panel_window()
        .title(i18n::t!("ocr.setup.title").into_owned())
        .default_size(nsh_core::Size::new(px(540.), px(280.)))
        .content(|| {
            let c = theme::c();
            let status = signal(String::new());
            let fraction = signal(0_f32);
            let running = signal(false);
            let model = settings::current().ocr_model().label();
            let prompt = if !ocr_service::models_missing() {
                i18n::t!("ocr.setup.engine").into_owned()
            } else if ocr_service::runtime_present() {
                i18n::t!("ocr.setup.models", model = model).into_owned()
            } else {
                i18n::t!("ocr.setup.both", model = model).into_owned()
            };
            let job = Rc::new(RefCell::new(None::<Arc<ocr_service::DownloadProgress>>));
            let cancel = job.clone();
            let poll = job.clone();
            nsh_core::element::set_interval(std::time::Duration::from_millis(120), move || {
                let mut current = poll.borrow_mut();
                let Some(progress) = current.as_ref() else {
                    return;
                };
                if progress.is_running() {
                    let idx = progress.file_idx.load(Ordering::Relaxed);
                    if idx == 0 {
                        return;
                    }
                    let bytes = progress.bytes.load(Ordering::Relaxed);
                    let total = progress.total.load(Ordering::Relaxed);
                    fraction.set(if total == 0 {
                        0.
                    } else {
                        (bytes as f32 / total as f32).min(1.)
                    });
                    status.set(
                        i18n::t!(
                            "ocr.setup.overall",
                            idx = idx,
                            name = progress.component_name(idx),
                            mb = format!("{:.1}", bytes as f64 / 1_000_000.),
                            count = progress.file_count()
                        )
                        .into_owned(),
                    );
                } else if progress.finished_ok() {
                    SETUP_FINISHED.store(true, Ordering::Relaxed);
                    desktop::quit();
                } else {
                    running.set(false);
                    status.set(progress.error());
                    current.take();
                }
            });
            view()
                .flex_1()
                .px_4()
                .pb_4()
                .gap_3()
                .bg(rgba(c.toolbar_bg))
                .child(header(
                    text(i18n::t!("ocr.setup.title").into_owned())
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgba(c.toolbar_text)),
                ))
                .child(text(prompt).text_color(rgba(c.toolbar_text)))
                .child(
                    text(i18n::t!("ocr.setup.privacy").into_owned())
                        .text_sm()
                        .text_color(rgba(c.toolbar_text)),
                )
                .child(dynamic(move || {
                    running.get().then(|| {
                        nsh_base::progress()
                            .value(move || fraction.get())
                            .track_style(move |s| s.h(px(5.)).bg(rgba(c.toolbar_border)))
                            .indicator_style(move |s| s.bg(rgba(c.accent)))
                    })
                }))
                .child(
                    scroll().flex_1().child(
                        text(move || status.get())
                            .text_sm()
                            .text_color(rgba(c.toolbar_text)),
                    ),
                )
                .child(
                    view()
                        .flex_row()
                        .justify_end()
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
                        .child(
                            nsh_base::button()
                                .px_3()
                                .py_2()
                                .rounded(px(7.))
                                .bg(rgba(c.toolbar_selected))
                                .disabled(move || running.get())
                                .child(
                                    text(i18n::t!("ocr.setup.download").into_owned())
                                        .text_sm()
                                        .text_color(rgba(c.toolbar_text)),
                                )
                                .on_press(move || {
                                    if job.borrow().is_none() {
                                        let progress =
                                            Arc::new(ocr_service::DownloadProgress::default());
                                        running.set(true);
                                        fraction.set(0.);
                                        ocr_service::spawn_download(progress.clone());
                                        job.replace(Some(progress));
                                        status.set(i18n::t!("ocr.setup.downloading").into_owned());
                                    }
                                }),
                        ),
                )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_shortcut_is_valid_for_the_appkit_menu() {
        assert!(nsh_core::desktop::Shortcut::parse(SETTINGS_SHORTCUT, true).is_ok());
    }
    #[test]
    fn navigation_matches_cli_order_and_separates_general_from_theme() {
        let locales = || {
            i18n::Language::ALL
                .into_iter()
                .filter(|l| *l != i18n::Language::Auto)
                .map(i18n::Language::id)
        };
        for (index, &(page, label, _)) in schema::TABS.iter().enumerate() {
            assert_eq!(index, page as usize);
            for locale in locales() {
                assert_ne!(i18n::t!(label, locale = locale), label);
            }
        }
        for group in schema::GROUPS
            .iter()
            .filter(|g| matches!(g.page, PAGE_GENERAL | PAGE_APPEARANCE))
        {
            for locale in locales() {
                assert_ne!(i18n::t!(group.heading, locale = locale), group.heading);
                for &(_, title, hint) in group.rows {
                    for key in [title, hint].into_iter().filter(|k| !k.is_empty()) {
                        assert_ne!(i18n::t!(key, locale = locale), key);
                    }
                }
            }
        }
        for (path, expected) in [
            ("language", PAGE_GENERAL),
            ("launch_at_login", PAGE_GENERAL),
            ("capture.reduce_motion", PAGE_GENERAL),
            ("follow_system", PAGE_APPEARANCE),
        ] {
            let pages: Vec<_> = schema::GROUPS
                .iter()
                .filter(|g| g.rows.iter().any(|row| row.0 == path))
                .map(|g| g.page)
                .collect();
            assert_eq!(pages, [expected], "{path}");
        }
        assert_eq!(page("sidebar_collapsed"), PAGE_GENERAL);
        assert_eq!(page("capture"), PAGE_CAPTURE);
    }

    #[test]
    #[cfg(any(windows, target_os = "macos"))]
    fn tray_commands_are_opt_in_and_editable_on_the_keys_page() -> Result<()> {
        let commands: Vec<_> = schema::GROUPS
            .iter()
            .filter(|g| g.page == PAGE_KEYS)
            .flat_map(|g| g.rows)
            .filter_map(|(path, _, _)| path.strip_prefix("tray_keys."))
            .collect();
        assert_eq!(commands, actions::TRAY_KEYS);
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let mut doc = Document::open(path.clone(), dir.path().join("theme.toml"))?;
        for chord in ["ctrl-alt-s", ""] {
            doc.set_value(PAGE_KEYS, "tray_keys.capture", chord.into())?;
            doc.save()?;
            let (settings, errors) = Settings::load(Some(&path));
            assert!(errors.is_empty());
            assert_eq!(settings.tray_keys()["capture"], chord);
        }
        Ok(())
    }

    #[test]
    fn defaults_round_trip_and_stale_writes_fail() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let theme = dir.path().join("theme.toml");
        let mut doc = Document::open(path.clone(), theme.clone())?;
        assert!(!path.exists());
        for group in schema::GROUPS {
            for &(path, label, _) in group.rows {
                assert_ne!(i18n::t!(label).as_ref(), label);
                // Both live in theme.toml, separate from the settings tables.
                if matches!(path, "follow_system" | "dim_opacity") {
                    continue;
                }
                let i = page(path.split('.').next().unwrap());
                let t: toml::Table = toml::from_str(&doc.sections[i])?;
                let value = field(&t, path).unwrap_or_else(|| panic!("{path}"));
                doc.set_value(i, path, value.clone())?;
            }
        }
        assert_ne!(page("record"), page("capture"));
        assert_ne!(page("pin"), page("notify"));
        doc.set_value(page("record"), "record.draggable", false.into())?;
        doc.sections[PAGE_ADVANCED].push_str("\n[unknown]\nvalue = 42\n");
        doc.save()?;
        assert!(!theme.exists());
        let mut palette: load::ThemeFile = toml::from_str(&doc.palette)?;
        palette.dim_opacity = Some(0.65);
        doc.palette = toml::to_string(&palette)?;
        doc.save()?;
        let saved: load::ThemeFile = toml::from_str(&std::fs::read_to_string(&theme)?)?;
        assert_eq!(saved.dim_opacity, Some(0.65));
        assert_eq!(saved.base.is_none(), cfg!(target_os = "macos"));
        let mut next = Document::open(path.clone(), theme)?;
        assert!(!Settings::load(Some(&path)).0.record().draggable);
        assert!(next.sections[PAGE_ADVANCED].contains("value = 42"));
        let original = read(&path)?;
        next.sections[PAGE_ANNOTATION].push_str("[invalid");
        assert!(next.save().is_err());
        assert_eq!(read(&path)?, original);
        std::fs::write(&path, "smart_region = false")?;
        assert!(doc.save().is_err());
        assert_eq!(std::fs::read_to_string(path)?, "smart_region = false");
        Ok(())
    }
}

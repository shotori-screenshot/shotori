//! Standalone NSH windows share the application's settings codecs and pin store.
use crate::capsule;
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
use crate::appearance::scheme as panel_appearance;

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

fn download_error(progress: &ocr_service::DownloadProgress) -> String {
    eprintln!("shotori: OCR download: {}", progress.error());
    i18n::t!("ocr.setup.download_failed").into_owned()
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
    let path = path.into();
    let result = nsh_core::element::open_path(path.clone());
    spawn(async move {
        if let Err(err) = result.await {
            eprintln!("[shotori] open: {err}");
            open_error(path.display().to_string());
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

// The settings draft can differ from the process snapshot. Scope the
// policy to the same owner as the controls, including dynamic subforms.
#[derive(Clone, Copy)]
struct PanelMotion(bool);

fn panel_motion() -> bool {
    nsh_core::element::use_context::<PanelMotion>().map_or_else(capsule::enabled, |policy| policy.0)
}

fn command(content: impl IntoElement) -> nsh_base::ButtonElement {
    let p = palette::surfaces();
    capsule::pressable(panel_motion(), content)
        .rounded(px(capsule::CONTROL_RADIUS))
        .hover(move |s| s.bg(p.pill_hover))
        .focus_visible(move |s| s.outline(px(2.)).outline_color(p.primary))
}

fn pill(content: impl IntoElement) -> nsh_base::ButtonElement {
    command(content)
        .px_3()
        .py_2()
        .bg(palette::surfaces().pill_bg)
}

fn button(label: String, action: impl Fn() + 'static) -> nsh_base::ButtonElement {
    pill(
        text(label.clone())
            .text_sm()
            .text_color(palette::surfaces().sidebar_text),
    )
    .accessibility_label(label)
    .on_press(action)
}

fn icon_button(glyph: &str, label: String) -> nsh_base::ButtonElement {
    command(preferences::icon(glyph, 16.))
        .size(px(30.))
        .accessibility_label(label.clone())
        .tooltip(capsule::hint(label))
}

fn page_transition(from: usize, to: usize, animate: bool) -> Option<MotionSpec> {
    if !animate || from == to {
        return None;
    }
    let offset = if to > from { 8. } else { -8. };
    Some(
        MotionSpec::new(KeyframeTiming::new(capsule::SLIDE_MS))
            .track(
                MotionChannel::TranslateY,
                [Keyframe::new(offset), Keyframe::new(0.)],
            )
            .track(
                MotionChannel::Opacity,
                [Keyframe::new(0.65), Keyframe::new(1.)],
            ),
    )
}

fn page_frame(from: usize, to: usize, animate: bool) -> nsh_core::element::View {
    match page_transition(from, to, animate) {
        Some(spec) => view().bind_motion(&motion().entering(spec)),
        None => view(),
    }
}

// NSH Progress expects percentages. No Content-Length means that no
// percentage is known, even when the worker already received some bytes.
fn download_percent(bytes: u64, total: u64) -> Option<f32> {
    (total != 0).then(|| 100. * (bytes.min(total) as f32 / total as f32))
}

fn download_track(percent: Signal<Option<f32>>, height: f32, label: String) -> impl IntoElement {
    let p = palette::surfaces();
    let animate = panel_motion();
    let width = signal(0_f32);
    let radius = px(height / 2.);
    view()
        .when(animate, |v| {
            v.bind_motion(&motion().entering(capsule::enter()))
        })
        .on_layout(move |bounds: &Bounds<Points>| width.set(bounds.size.width.0))
        .child(
            nsh_base::progress()
                .accessibility_label(label)
                .value(move || percent.get().unwrap_or_default())
                .indeterminate(move || percent.get().is_none())
                .track_style(move |s| s.h(px(height)).rounded(radius).bg(p.divider))
                .indicator_style(move |s| {
                    s.h_full().rounded(radius).bg(move || {
                        if percent.get().is_some() {
                            p.primary
                        } else {
                            p.primary.opacity(0.)
                        }
                    })
                }),
        )
        .child(when(
            move || percent.get().is_none(),
            move || {
                dynamic(move || {
                    let w = width.get();
                    let segment = view()
                        .absolute()
                        .top_0()
                        .left_0()
                        .pointer_events(PointerEvents::None)
                        .h(px(height))
                        .rounded(radius)
                        .bg(p.primary);
                    capsule::pending_segment(segment, w, animate)
                })
            },
        ))
}

mod document;
use document::{Document, UserMessage, feedback};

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
        "keys" | "tray_keys" | "macos_shortcuts_migrated" => PAGE_KEYS,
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
    panel_window_with(TitleBarOptions::default())
}

fn panel_window_with(mut bar: TitleBarOptions) -> nsh_core::element::desktop::Window {
    // Each standalone panel is a one-window process. Explicit NSH windows
    // follow the platform default (macOS keeps a windowless process alive),
    // which would leave `shotori settings` hidden after its close button and
    // let Launch Services reuse it instead of starting a new tray.
    nsh_core::element::desktop::set_quit_mode(nsh_core::desktop::QuitMode::LastWindowClosed);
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
    #[cfg(target_os = "macos")]
    let bar = {
        let (x, y) = preferences::controls_offset();
        let mut bar = TitleBarOptions::default();
        bar.controls_offset = Some(point(px(x), px(y)));
        bar
    };
    #[cfg(not(target_os = "macos"))]
    let bar = TitleBarOptions::default();
    panel_window_with(bar)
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
            crate::appearance::current();
            let p = palette::surfaces();
            let status = signal(String::new());
            let percent = signal(None);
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
                    percent.set(download_percent(bytes, total));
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
                    status.set(download_error(progress));
                    current.take();
                }
            });
            view()
                .flex_1()
                .px_4()
                .pb_4()
                .gap_3()
                .bg(p.canvas_bg)
                .child(header(
                    text(i18n::t!("ocr.setup.title").into_owned())
                        .text_xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.sidebar_text),
                ))
                .child(text(prompt).text_color(p.sidebar_text))
                .child(
                    text(i18n::t!("ocr.setup.privacy").into_owned())
                        .text_sm()
                        .text_color(p.muted),
                )
                .child(dynamic(move || {
                    running.get().then(|| {
                        download_track(percent, 5., i18n::t!("ocr.setup.downloading").into_owned())
                    })
                }))
                .child(
                    scroll().flex_1().child(
                        text(move || status.get())
                            .text_sm()
                            .text_color(p.sidebar_text),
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
                            capsule::button(
                                i18n::t!("ocr.setup.download").into_owned(),
                                capsule::ButtonStyle::Solid { selected: false },
                                text(i18n::t!("ocr.setup.download").into_owned())
                                    .text_sm()
                                    .text_color(rgba(theme::c().capsule_on_accent())),
                            )
                            .px_3()
                            .py_2()
                            .busy(running)
                            .disabled(running)
                            .on_press(move || {
                                if job.borrow().is_none() {
                                    let progress =
                                        Arc::new(ocr_service::DownloadProgress::default());
                                    running.set(true);
                                    percent.set(None);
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
    fn page_motion_only_follows_a_change_of_destination() {
        for (from, to, y) in [(0, 1, 8.), (1, 0, -8.)] {
            let spec = page_transition(from, to, true).unwrap();
            let mut starts = spec.start_values();
            assert!(starts.any(|pair| pair == (MotionChannel::TranslateY, y)));
            assert!(
                spec.start_values()
                    .any(|pair| pair == (MotionChannel::Opacity, 0.65))
            );
            assert!(page_transition(from, to, false).is_none());
            assert!(page_transition(to, to, true).is_none());
        }
    }

    #[test]
    fn ocr_progress_uses_percentages_and_unknown_totals_stay_unknown() {
        assert_eq!(download_percent(0, 0), None);
        assert_eq!(download_percent(20, 0), None);
        assert_eq!(download_percent(0, 400), Some(0.));
        assert_eq!(download_percent(128, 512), Some(25.));
        assert_eq!(download_percent(u64::MAX, 512), Some(100.));
    }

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
    #[cfg(target_os = "macos")]
    fn legacy_shortcuts_upgrade_without_stealing_or_rewriting_an_edit() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let open = || Document::open(path.clone(), dir.path().join("theme.toml"));
        let old = r#"
future = 42
[keys]
copy = "ctrl-c"
save = "ctrl-s"
pin = "ctrl-p"
ocr = "ctrl-o"
qr = "ctrl-q"
scroll = "ctrl-l"
select_screen = "ctrl-a"
settings = "ctrl-,"
[[custom_actions]]
id = "existing"
command = "echo"
shortcut = "Option-O"
"#;
        std::fs::write(&path, old)?;
        let mut doc = open()?;
        let cfg = doc.settings()?;
        assert_eq!(cfg.keys()["pin"], "alt-p");
        assert_eq!(cfg.keys()["ocr"], "ctrl-o");
        assert_eq!(
            cfg.custom_action("existing").unwrap().shortcut.as_deref(),
            Some("alt-o")
        );
        assert_eq!(std::fs::read_to_string(&path)?, old);
        doc.set_value(PAGE_KEYS, "keys.pin", "ctrl-p".into())?;
        assert_eq!(doc.settings()?.keys()["pin"], "ctrl-p");
        doc.save()?;
        let reopened = open()?;
        assert_eq!(reopened.table()?["future"].as_integer(), Some(42));
        let mut cfg = reopened.settings()?;
        assert_eq!(cfg.keys()["pin"], "ctrl-p");
        assert_eq!(cfg.keys()["ocr"], "ctrl-o");
        assert_eq!(cfg.keys()["qr"], "alt-q");
        cfg.reset_key("pin");
        assert_eq!(cfg.keys()["pin"], "alt-p");
        Ok(())
    }

    #[test]
    fn confirmed_canvas_override_survives_reopen_and_typed_edits() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let open = || Document::open(path.clone(), dir.path().join("theme.toml"));
        let mut doc = open()?;
        doc.set_value(PAGE_KEYS, "keys.save", "ctrl-d".into())?;
        doc.save()?;
        let mut next = open()?;
        next.modify(|cfg| {
            assert_eq!(cfg.keys()["save"], "ctrl-d");
            Ok(())
        })?;
        next.save()?;
        let (settings, diagnostics) = Settings::load(Some(&path));
        assert_eq!(settings.keys()["save"], "ctrl-d");
        assert_eq!(diagnostics.len(), 1);
        Ok(())
    }

    #[test]
    fn draft_uses_live_action_directory_and_leaves_conflicts_untouched() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let open = || Document::open(path.clone(), dir.path().join("theme.toml"));
        let mut doc = open()?;
        doc.set_value(PAGE_KEYS, "keys.save", "ctrl-u".into())?;
        let actions = dir.path().join("actions");
        std::fs::create_dir(&actions)?;
        let task = actions.join("task.toml");
        let manifest = "command='true'\nshortcut='ctrl-u'\n";
        std::fs::write(&task, manifest)?;
        assert!(doc.save().is_err());
        assert!(!path.exists());
        let renamed = actions.join("renamed.toml");
        std::fs::rename(&task, &renamed)?;
        assert!(doc.save().is_err());
        assert_eq!(std::fs::read_to_string(&renamed)?, manifest);
        std::fs::write(&renamed, "command='true'\nshortcut='ctrl-shift-u'\n")?;
        doc.save()?;
        let (cfg, errors) = Settings::load(Some(&path));
        assert!(errors.is_empty(), "{errors:?}");
        assert_eq!(cfg.keys()["save"], "ctrl-u");
        assert_eq!(
            cfg.custom_action("renamed").unwrap().shortcut.as_deref(),
            Some("ctrl-shift-u")
        );
        assert!(!std::fs::read_to_string(&path)?.contains("renamed"));
        let mut next = open()?;
        let snapshot = std::fs::read_to_string(&path)?;
        std::fs::write(&renamed, manifest)?;
        assert!(next.save().is_err());
        assert_eq!(std::fs::read_to_string(&path)?, snapshot);
        let mut repair = open()?;
        repair.set_value(PAGE_KEYS, "keys.save", "ctrl-s".into())?;
        repair.save()?;
        assert!(Settings::load(Some(&path)).1.is_empty());
        Ok(())
    }

    #[test]
    fn invalid_key_can_be_corrected_but_malformed_toml_is_never_replaced() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        let open = || Document::open(path.clone(), dir.path().join("theme.toml"));
        std::fs::write(&path, "[keys]\nsave='escape'\n")?;
        let mut doc = open()?;
        assert!(doc.save().is_err());
        doc.modify(|cfg| {
            cfg.set_swatch_color(0, 0x080808ff);
            Ok(())
        })?;
        assert!(doc.save().is_err());
        assert_eq!(doc.table()?["keys"]["save"].as_str(), Some("escape"));
        doc.set_value(PAGE_KEYS, "keys.save", "ctrl-u".into())?;
        doc.save()?;
        assert_eq!(Settings::load(Some(&path)).0.keys()["save"], "ctrl-u");
        std::fs::write(&path, "[keys\n")?;
        assert!(open().is_err());
        assert_eq!(std::fs::read_to_string(&path)?, "[keys\n");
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
        let original = fs::config_text(&path)?;
        next.sections[PAGE_ANNOTATION].push_str("[invalid");
        assert!(next.save().is_err());
        assert_eq!(fs::config_text(&path)?, original);
        std::fs::write(&path, "smart_region = false")?;
        assert!(doc.save().is_err());
        assert_eq!(std::fs::read_to_string(path)?, "smart_region = false");
        Ok(())
    }
}

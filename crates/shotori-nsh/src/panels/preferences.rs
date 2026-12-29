mod about;
mod advanced;
mod appearance;
mod controls;
mod custom;
mod pages;
mod sidebar;
mod tools;
use super::palette::*;
use super::schema::{GROUPS, TABS};
use super::*;
use nsh_base::{MenuButtonItem, SelectItem, SliderValue};
use nsh_core::element::ImageSrc;
use ui::labels::Label;
type Doc = Rc<RefCell<Document>>;
fn tr(k: &str) -> String {
    i18n::t!(k).into_owned()
}
/// macOS moves the native traffic lights into the floating sidebar card.
#[cfg(target_os = "macos")]
pub(super) fn controls_offset() -> (f32, f32) {
    sidebar::controls_offset()
}
pub(super) fn icon(name: &str, size: f32) -> impl IntoElement {
    image(ImageSrc::svg_markup(&ui::toolbar::glyph(name).replace(
        "currentColor",
        &format!("#{:06x}", theme::c().toolbar_text >> 8),
    )))
    .size(px(size))
}
#[derive(Clone)]
struct Editor {
    doc: Doc,
    status: Signal<String>,
    login: Signal<desktop::login::State>,
    notice: Signal<Option<String>>,
    revision: Signal<u32>,
    ocr_refresh: Signal<u32>,
    tray_draft: Signal<Option<String>>,
    #[cfg(target_os = "linux")]
    bus: Signal<Option<desktop::a11y::A11yBusStatus>>,
    palette_hover: Signal<bool>,
}
impl Editor {
    fn motion_enabled(&self) -> bool {
        toml::from_str(&self.doc.borrow().sections[page("capture")])
            .is_ok_and(|table| motion_enabled(&table))
    }

    fn modify(&self, edit: impl FnOnce(&mut Settings) -> Result<()>) {
        self.commit(|d| d.modify(edit), true)
    }
    fn commit(&self, change: impl FnOnce(&mut Document) -> Result<()>, refresh: bool) {
        let mut d = self.doc.borrow_mut();
        let previous = d.clone();
        let result = change(&mut d).and_then(|()| d.save());
        if let Err(e) = result {
            *d = previous;
            let partial = e.is::<fs::RollbackFailed>();
            if partial {
                match Document::open(d.path.clone(), d.theme_path.clone()) {
                    Ok(current) => *d = current,
                    Err(error) => eprintln!("shotori: reloading after partial save: {error:#}"),
                }
            }
            drop(d);
            if partial {
                self.revision.update(|n| *n += 1);
            }
            self.status.set(feedback(
                &e,
                if partial {
                    "native_shell.partial_save"
                } else {
                    "native_shell.save_failed"
                },
            ));
            return;
        }
        drop(d);
        self.status.set(String::new());
        if refresh {
            self.revision.update(|n| *n += 1);
        }
    }
    fn set(&self, path: &str, value: impl Into<toml::Value>) {
        let v = value.into();
        let lang = if path == "language" {
            v.as_str().and_then(i18n::Language::from_id)
        } else {
            None
        };
        self.commit(
            |d| d.set_value(page(path.split('.').next().unwrap_or(path)), path, v),
            false,
        );
        if self.status.get().is_empty() {
            if let Some(l) = lang {
                i18n::set(l)
            }
            if path.starts_with("tray_keys.") {
                self.tray_draft.set(None);
            }
            if path == "ocr.assume_upright" {
                self.ocr_refresh.update(|n| *n = n.wrapping_add(1));
            }
            if lang.is_some() || path.starts_with("tray_keys.") || path == "capture.reduce_motion" {
                self.revision.update(|n| *n += 1);
            }
        }
    }
    fn theme(&self, f: impl FnOnce(&mut load::ThemeFile)) {
        self.commit(
            |d| {
                let mut t = toml::from_str(&d.palette)?;
                f(&mut t);
                d.palette = toml::to_string(&t)?;
                Ok(())
            },
            false,
        );
        if self.status.get().is_empty()
            && let Ok(t) = toml::from_str(&self.doc.borrow().palette)
        {
            let errors = theme::reinstall(&t);
            if !errors.is_empty() {
                self.status.set(feedback(
                    &anyhow::Error::msg(errors.join("\n")),
                    "native_shell.invalid_settings",
                ));
            }
            self.revision.update(|n| *n += 1);
        }
    }
}
fn choices(path: &str) -> Vec<SelectItem> {
    use settings::*;
    macro_rules! options {
        ($ty:ident) => {
            $ty::ALL
                .into_iter()
                .map(|v| SelectItem::new(v.id(), v.label().to_string()))
                .collect()
        };
    }
    match path {
        "language" => options!(Language),
        "capture.size_label" => options!(SizeLabelMode),
        "capture.loupe_size" => options!(LoupeSize),
        "scroll.default_axis" => options!(ScrollAxisSetting),
        "scroll.transparency_mode" => options!(ScrollTransparencyMode),
        "pin.double_click" => options!(PinDoubleClick),
        "pin.zoom_modifier" => options!(PinZoomModifier),
        "pin.opacity_modifier" => options!(PinOpacityModifier),
        "export.format" => options!(ExportFormat),
        "export.png_compression" => options!(PngCompression),

        "annotation.arrow_style" => ARROW_STYLES
            .into_iter()
            .map(|v| {
                SelectItem::new(
                    arrow_style_id(v),
                    ui::labels::arrow_style_label(v).into_owned(),
                )
            })
            .collect(),
        "annotation.number_format" => NUMBER_FORMATS
            .into_iter()
            .map(|v| {
                SelectItem::new(
                    number_format_id(v),
                    ui::labels::number_format_label(v).into_owned(),
                )
            })
            .collect(),
        "annotation.highlighter_blend" => HIGHLIGHT_BLENDS
            .into_iter()
            .map(|v| {
                SelectItem::new(
                    highlight_blend_id(v),
                    ui::labels::highlight_blend_label(v).into_owned(),
                )
            })
            .collect(),
        "annotation.text_wrap" => [
            ("word", "toolbar.wrap_word"),
            ("character", "toolbar.wrap_character"),
            ("none", "toolbar.wrap_none"),
        ]
        .map(|(v, k)| SelectItem::new(v, tr(k)))
        .to_vec(),
        _ => vec![],
    }
}
fn range(path: &str) -> (i32, i32) {
    match path {
        "capture.loupe_zoom" => (
            i32::from(model::settings::LOUPE_ZOOM_MIN),
            i32::from(model::settings::LOUPE_ZOOM_MAX),
        ),
        "scroll.max_length" => (2000, 100000),
        "record.fps" => (1, 240),
        "record.max_duration_secs" => (0, 86400),
        "annotation.stroke_width" => (1, 20),
        "annotation.geometry_radius" => (0, 48),
        "annotation.highlighter_width" => (8, 60),
        "annotation.text_size" => (12, 72),
        "annotation.number_size" => (16, 64),
        "annotation.mosaic_strength" => (4, 48),
        "annotation.eraser_size" => (8, 96),
        "annotation.magnifier_zoom" => (1, 8),
        "export.jpeg_quality" => (1, 100),
        "history.max_entries" => (
            i32::from(model::settings::HISTORY_MAX_ENTRIES_MIN),
            i32::from(model::settings::HISTORY_MAX_ENTRIES_MAX),
        ),
        "notify.timeout_secs" => (2, 30),
        "pin.opacity" => (20, 100),
        "pin.zoom_step" => (5, 50),
        "pin.max_history" => (0, 200),
        _ => (0, 100),
    }
}
fn motion_enabled(all: &toml::Table) -> bool {
    crate::capsule::enabled_for(
        field(all, "capture.reduce_motion")
            .and_then(toml::Value::as_bool)
            .unwrap_or(false),
    )
}

fn settings_switch(
    p: &SettingsSurfaces,
    label: String,
    checked: impl Fn() -> bool + Copy + 'static,
    animate: bool,
) -> nsh_base::SwitchElement {
    let (primary, fg) = (p.primary, p.sidebar_text);
    let native = theme::uses_native();
    let thumb = if native { rgba(0xffffffff).into() } else { fg };
    let track = if native {
        rgba(theme::c().accent).into()
    } else {
        primary
    };
    nsh_base::switch()
        .accessibility_label(label)
        .checked(checked)
        .hover(|s| s.opacity(0.90))
        .active(|s| s.opacity(0.72))
        .focus_visible(move |s| s.outline(px(2.)).outline_color(primary))
        .track_style(move |s| {
            let s = if animate {
                s.transition_colors()
                    .duration(crate::capsule::HOVER_MS)
                    .ease_out()
            } else {
                s
            };
            s.w(px(36.))
                .h(px(20.))
                .p(px(2.))
                .rounded(px(10.))
                .bg(move || if checked() { track } else { fg.opacity(0.18) })
        })
        .thumb_style(move |s| {
            let s = if animate {
                s.transition_transform()
                    .duration(crate::capsule::RESPONSE_MS)
                    .ease_out()
            } else {
                s
            };
            let s = if native { s.shadow_sm() } else { s };
            s.size(px(16.))
                .rounded(px(8.))
                .bg(thumb)
                .translate_x(move || px(if checked() { 16. } else { 0. }))
        })
}

fn control(
    e: Editor,
    path: &'static str,
    label: String,
    v: &toml::Value,
    p: &SettingsSurfaces,
    animate: bool,
) -> AnyElement {
    let fg = p.sidebar_text;
    let muted = p.muted;
    let primary = p.primary;
    let bg = p.pill_bg;
    if let Some(b) = v.as_bool() {
        let active = signal(b);
        let login = e.login;
        let checked = move || {
            if path == "launch_at_login" {
                login.get().registered()
            } else {
                active.get()
            }
        };
        let animate = animate && path != "capture.reduce_motion";
        return settings_switch(p, label, checked, animate)
            .on_change(move |v: &bool| {
                if path == "follow_system" {
                    e.theme(|t| t.follow_system = *v)
                } else if path == "launch_at_login" {
                    let result = desktop::login::set_enabled(*v, || {
                        e.set(path, *v);
                        let error = e.status.get();
                        ensure!(error.is_empty(), "{error}");
                        Ok(())
                    });
                    match result {
                        Ok(state) => login.set(state),
                        Err(error) => {
                            e.status.set(feedback(&error, "native_shell.login_failed"));
                            match desktop::login::state() {
                                Ok(state) => login.set(state),
                                Err(read) => eprintln!("[shotori] login item: {read}"),
                            }
                        }
                    }
                } else {
                    e.set(path, *v);
                    if e.status.get().is_empty() {
                        active.set(*v);
                    }
                }
            })
            .into_element();
    }
    if let Some(n) = v.as_integer() {
        let (min, max) = range(path);
        let val = signal(n);
        return view()
            .flex_row()
            .items_center()
            .gap_3()
            .child(
                nsh_base::slider()
                    .min(min as f64)
                    .max(max as f64)
                    .step(if path == "dim_opacity" { 5. } else { 1. })
                    .default_value(SliderValue::Single(n as f64))
                    .accessibility_label(label)
                    .track_style(|s| s.w(px(156.)).h(px(24.)).justify_center())
                    .indicator_style(move |s| s.h(px(4.)).rounded(px(2.)).bg(muted.opacity(0.25)))
                    .range_style(move |s| s.bg(primary).rounded(px(2.)))
                    .thumb_style(move |s| s.size(px(14.)).rounded(px(7.)).bg(primary))
                    .on_change(move |v: &SliderValue| val.set(v.start() as i64))
                    .on_change_end(move |v: &SliderValue| {
                        if path == "dim_opacity" {
                            e.theme(|t| t.dim_opacity = Some(v.start() as f32 / 100.))
                        } else {
                            e.set(path, v.start() as i64)
                        }
                    }),
            )
            .child(
                text(move || val.get().to_string())
                    .w(px(44.))
                    .text_color(fg),
            )
            .into_element();
    }
    let raw = v.as_str().unwrap_or_default().to_owned();
    let items = choices(path);
    if !items.is_empty() {
        return selection(p, label, items, raw, move |id| {
            e.set(path, id);
            e.status.get().is_empty()
        });
    }
    let draft = signal(raw.clone());
    view()
        .flex_row()
        .gap_2()
        .child(
            input()
                .default_value(raw)
                .label(label)
                .w(px(230.))
                .p_2()
                .bg(bg)
                .rounded(px(8.))
                .text_color(fg)
                .on_change(move |v: &str| draft.set(v.to_owned())),
        )
        .child(button(tr("common.save"), move || e.set(path, draft.get())))
        .into_element()
}
// NSH emits #RRGGBB for opaque colors. The settings serializer can also
// emit #RRGGBBFF. Interpreting the shorter form as packed RGBA shifts RGB.
fn swatch_color(raw: &toml::Value) -> Result<u32> {
    let digits = raw
        .as_str()
        .and_then(|s| s.strip_prefix('#'))
        .context("invalid toolbar color")?;
    settings::color::opaque_hex(digits).map_err(anyhow::Error::msg)
}

fn color_button(value: u32, change: impl Fn(String) + 'static) -> impl IntoElement {
    use nsh_base::{
        ColorChannel, ColorPickerEvent, ColorSpace, color_area, color_field, color_picker,
        color_slider, popover,
    };
    let t = theme::c();
    color_picker()
        .default_value(Hsla::from(rgba(value)))
        .on_change_end(move |event: &ColorPickerEvent| {
            if let ColorPickerEvent::ChangeEnd(_, s) = event {
                change(s.to_string());
            }
        })
        .child(
            popover()
                .trigger(
                    view()
                        .pointer_events(PointerEvents::BoxOnly)
                        .group()
                        .active(|s| s.opacity(0.72))
                        .child(
                            nsh_base::color_swatch()
                                .when(panel_motion(), capsule::press_child)
                                .size(px(26.))
                                .border_1()
                                .border_color(rgba(t.toolbar_border))
                                .rounded(px(13.)),
                        ),
                )
                .popup_style(move |s| s.p_3().bg(rgba(t.toolbar_bg)).rounded(px(12.)))
                .child(color_area().w(px(220.)).h(px(130.)).thumb_style(|s| {
                    s.size(px(12.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(0xffffff))
                }))
                .child(
                    color_slider()
                        .channel(ColorChannel::Hue)
                        .color_space(ColorSpace::Hsb)
                        .w(px(220.))
                        .h(px(26.))
                        .justify_center()
                        .track_style(|s| s.h(px(12.)))
                        .thumb_style(|s| {
                            s.size(px(14.))
                                .rounded(px(7.))
                                .border_1()
                                .border_color(rgb(0xffffff))
                        }),
                )
                .child(dynamic(move || {
                    nsh_core::element::can_pick_screen_color().then(|| {
                        let label = tr("common.pick_screen_color");
                        nsh_base::color_eye_dropper()
                            .accessibility_label(label.clone())
                            .py_1()
                            .child(text(label).text_sm().text_color(rgba(t.toolbar_text)))
                            .into_element()
                    })
                }))
                .child(color_field().text_color(rgba(t.toolbar_text)).h(px(30.))),
        )
}
pub(super) fn body() -> impl IntoElement {
    crate::appearance::current();
    let doc = match Document::load() {
        Ok(d) => Rc::new(RefCell::new(d)),
        Err(e) => {
            let p = surfaces();
            return view()
                .flex_1()
                .bg(p.canvas_bg)
                .px_4()
                .child(header(
                    text(tr("settings.title"))
                        .text_xl()
                        .text_color(p.sidebar_text),
                ))
                .child(text(feedback(&e, "native_shell.open_failed")).text_color(p.sidebar_text));
        }
    };
    let current = signal(INITIAL.get().copied().unwrap_or(SettingsPage::General) as usize);
    let (login, error) = match desktop::login::state() {
        Ok(state) => (state, String::new()),
        Err(error) => (
            desktop::login::State::Off,
            feedback(&error, "native_shell.login_failed"),
        ),
    };
    let status = signal(doc.borrow().problem.map(tr).unwrap_or(error));
    let login = signal(login);
    // Returning from System Settings can change consent without a file edit.
    let focused = nsh_core::element::computed(|| {
        nsh_core::element::desktop::window_state().is_some_and(|w| w.focused)
    });
    // Refresh file status without replacing the download buttons and
    // their cancellation handles when returning from an external editor.
    let ocr_refresh = signal(0_u32);
    effect(move || {
        if focused.get() {
            ocr_refresh.set(ocr_refresh.get_untracked().wrapping_add(1));
            match desktop::login::state() {
                Ok(state) => login.set(state),
                Err(error) => status.set(feedback(&error, "native_shell.login_failed")),
            }
        }
    });
    // Identical consecutive confirmations must restart the timeout.
    let notice = signal_with(None, SignalEquals::Never);
    let revision = signal(0u32);
    if cfg!(target_os = "macos") {
        let language = nsh_core::element::computed(move || {
            revision.get();
            rust_i18n::locale().to_string()
        });
        effect(move || {
            language.get();
            install_menus(false);
        });
    }
    let query = signal(String::new());
    #[cfg(target_os = "linux")]
    let bus = {
        let status = signal(None);
        let (tx, rx) = async_channel::bounded(1);
        if let Err(err) = std::thread::Builder::new()
            .name("shotori-bus-status".into())
            .spawn(move || {
                // The settings window may close while the bus is answering.
                match tx.send_blocking(desktop::a11y::query_bus_status()) {
                    Ok(()) | Err(async_channel::SendError(_)) => {}
                }
            })
        {
            eprintln!("[shotori] AT-SPI status unavailable: {err}");
        }
        spawn(async move {
            status.set(Some(rx.recv().await.unwrap_or_default()));
        });
        status
    };
    let e = Editor {
        #[cfg(target_os = "linux")]
        bus,
        doc,
        login,
        status,
        notice,
        revision,
        ocr_refresh,
        palette_hover: signal(false),
        tray_draft: signal(None),
    };
    #[cfg(target_os = "macos")]
    effect(move || {
        // Subscribe to NSH environment changes without tracking our own revision.
        let _environment = (dark(), accent_color());
        crate::macos::refresh_appearance();
        revision.set(revision.get_untracked().wrapping_add(1));
    });
    #[cfg(not(target_os = "macos"))]
    {
        // A sibling can install the new palette first. Track the half
        // rendered by this window separately from the process-wide cache.
        let previous_half = std::cell::Cell::new(theme::current_appearance());
        effect(move || {
            revision.get();
            crate::appearance::current();
            let half = theme::current_appearance();
            if previous_half.replace(half) != half && theme::follows_system() {
                revision.set(revision.get_untracked().wrapping_add(1));
            }
        });
    }
    // Native caption buttons need the same contrast as the live preview.
    effect(move || {
        revision.get();
        set_color_scheme(panel_appearance());
        #[cfg(target_os = "linux")]
        nsh_core::element::set_tokens(crate::linux::menu_tokens(theme::c()));
    });
    let previous = std::cell::Cell::new(current.get_untracked());
    let page_editor = e.clone();
    let notice_editor = e.clone();
    let nav = sidebar::navigation(e, current, query);
    let palette = nsh_core::element::computed(move || {
        revision.get();
        let p = surfaces();
        (p.canvas_bg, p.sidebar_text)
    });
    view()
        .flex_row()
        .flex_1()
        .bg(move || palette.get().0)
        .child(nav)
        .child(
            view()
                .flex_1()
                .child(
                    view().window_drag(true).px(px(32.)).items_center().child(
                        view().w_full().max_w(px(840.)).child(header(
                            text(move || {
                                revision.get();
                                tr(TABS[current.get()].1)
                            })
                            .text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(move || palette.get().1),
                        )),
                    ),
                )
                .child(dynamic(move || {
                    // Only navigation starts a fresh scroll position. Even a
                    // full palette or document refresh replaces just the body.
                    let i = current.get();
                    let editor = page_editor.clone();
                    let from = previous.replace(i);
                    editor.palette_hover.set(false);
                    let height = signal(0_f32);
                    page_frame(from, i, editor.motion_enabled())
                        .flex_1()
                        .when(i == PAGE_ABOUT, |v| {
                            v.on_layout(move |frame: &Bounds<Points>| {
                                height.set(frame.size.height.0)
                            })
                        })
                        .child(
                            scroll()
                                .flex_1()
                                .child(view().items_center().px(px(32.)).child(dynamic(
                                    move || {
                                        revision.get();
                                        nsh_core::element::provide_context(PanelMotion(
                                            editor.motion_enabled(),
                                        ));
                                        let p = surfaces();
                                        if i == PAGE_ABOUT {
                                            return about::page(&editor, &p, height).into_element();
                                        }
                                        pages::page_view(&editor, i, &p).unwrap_or_else(|err| {
                                            text(feedback(&err, "native_shell.invalid_settings"))
                                                .text_color(p.sidebar_text)
                                                .into_element()
                                        })
                                    },
                                ))),
                        )
                }))
                .child(text(move || status.get()).text_color(move || palette.get().1))
                .child(dynamic(move || {
                    let message = notice.get()?;
                    // The timer belongs to this toast. Replacing it on a repeat
                    // click cancels the old timeout, even across page changes.
                    set_timeout(std::time::Duration::from_secs(2), move || notice.set(None));
                    let p = surfaces();
                    Some(
                        view()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom(px(24.))
                            .items_center()
                            .when(notice_editor.motion_enabled(), |v| {
                                let spec = MotionSpec::new(KeyframeTiming::new(capsule::NOTICE_MS))
                                    .track(
                                        MotionChannel::Scale,
                                        [Keyframe::new(0.97), Keyframe::new(1.)],
                                    );
                                v.bind_motion(&motion().entering(spec))
                            })
                            .child(
                                nsh_base::toast()
                                    .transition_status(nsh_base::ToastTransitionStatus::Present)
                                    .accessibility_label(message.clone())
                                    .on_dismiss_request(move || notice.set(None))
                                    .rounded_xl()
                                    .px_4()
                                    .py_2()
                                    .bg(p.sidebar_text)
                                    .shadow_lg()
                                    .child(text(message).text_sm().text_color(p.canvas_bg)),
                            ),
                    )
                })),
        )
}

fn selection(
    p: &SettingsSurfaces,
    label: String,
    items: Vec<SelectItem>,
    raw: String,
    change: impl Fn(String) -> bool + 'static,
) -> AnyElement {
    let (fg, bg, hover) = (p.sidebar_text, p.pill_bg, p.pill_hover);
    let selected = signal(raw);
    let options = Rc::new(items);
    let labels = options.clone();
    let menu = options.clone();
    nsh_base::menu_button()
        .items(move || {
            let current = selected.get();
            menu.iter()
                .map(|it| {
                    MenuButtonItem::new(it.value.clone(), it.title.clone())
                        .checked(it.value.as_ref() == current)
                        .disabled(it.disabled)
                })
                .collect::<Vec<_>>()
        })
        .accessibility_label(label)
        .w(px(224.))
        .h(px(32.))
        .rounded(px(8.))
        .bg(bg)
        .group()
        .when(panel_motion(), |v| {
            v.transition_colors().duration(capsule::HOVER_MS).ease_out()
        })
        .active(|s| s.opacity(0.72))
        .focus_visible({
            let primary = p.primary;
            move |s| s.outline(px(2.)).outline_color(primary)
        })
        .hover(move |s| s.bg(hover))
        .px_3()
        .flex_row()
        .items_center()
        .child(
            text(move || {
                let id = selected.get();
                labels
                    .iter()
                    .find(|it| it.value.as_ref() == id)
                    .map_or(id, |it| it.title.to_string())
            })
            .text_sm()
            .text_color(fg)
            .flex_1(),
        )
        .child(
            view()
                .when(panel_motion(), capsule::press_child)
                .child(icon("chevron-down", 14.)),
        )
        .on_select(move |id: &SharedString| {
            if options.iter().any(|it| it.value == *id && !it.disabled) && change(id.to_string()) {
                selected.set(id.to_string());
            }
        })
        .into_element()
}

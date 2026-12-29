mod about;
mod advanced;
mod controls;
mod custom;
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
        let previous = (d.sections.clone(), d.palette.clone());
        let result = change(&mut d).and_then(|()| d.save());
        if let Err(e) = result {
            (d.sections, d.palette) = previous;
            drop(d);
            self.status.set(e.to_string());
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
            self.status.set(errors.join("\n"));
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
                            e.status.set(error.to_string());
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
fn gallery(e: &Editor, t: &load::ThemeFile, p: &SettingsSurfaces) -> impl IntoElement {
    let animate = e.motion_enabled();
    let mut list = view().gap(px(10.));
    let halves: &[Option<load::Half>] = if t.follow_system {
        &[Some(load::Half::Light), Some(load::Half::Dark)]
    } else {
        &[None]
    };
    for &half in halves {
        let selected = if let Some(h) = half {
            let key = match h {
                load::Half::Light => "settings.appearance.light_appearance",
                load::Half::Dark => "settings.appearance.dark_appearance",
            };
            list = list.child(text(tr(key)).text_sm().text_color(p.sidebar_text));
            t.half_base(h)
        } else {
            t.base.as_deref().unwrap_or("shotori-dark")
        };
        #[cfg(target_os = "macos")]
        let selected = if theme::native::unnamed(t, half) {
            "system"
        } else {
            selected
        };
        let selected = match selected {
            "shotori" | "auto" => "shotori-dark",
            v => v,
        };
        let mut choices = vec![
            ("shotori-light", tr("settings.appearance.shotori_light")),
            ("shotori-dark", tr("settings.appearance.shotori_dark")),
        ];
        #[cfg(target_os = "macos")]
        choices.insert(0, ("system", tr("settings.appearance.system_palette")));
        choices.extend(
            load::BUILT_INS
                .iter()
                .map(|it| (it.name, it.display.to_owned())),
        );
        // Cap at three columns inside the 840 pt page and wrap before
        // long palette names collide with the check mark.
        let mut row = view().flex_row().flex_wrap().gap(px(10.));
        for (name, display) in choices {
            let palette = match name {
                #[cfg(target_os = "macos")]
                "system" => Ok(theme::native::preview()),
                _ => load::built_in(name),
            };
            let Ok(t) = palette else {
                continue;
            };
            let active = name == selected;
            let editor = e.clone();
            let hover = p.pill_hover;
            let over = signal(false);
            let mut card = nsh_base::button()
                .accessibility_label(display.clone())
                .selected(active)
                .focus_visible({
                    let primary = p.primary;
                    move |s| s.outline(px(2.)).outline_color(primary)
                })
                .active(|s| s.opacity(0.72))
                .group()
                .flex_1()
                .flex_row()
                .items_center()
                .gap(px(12.))
                .h(px(58.))
                .px_3()
                .rounded(px(14.))
                .border_1()
                .border_color(if active { p.primary } else { p.hairline })
                .bg(if active {
                    p.selected_card_bg
                } else {
                    p.card_bg
                })
                .hover(move |s| s.bg(hover))
                .when(animate, |b| {
                    b.transition_colors()
                        .duration(crate::capsule::HOVER_MS)
                        .ease_out()
                })
                .on_press(move || {
                    editor.theme(|file| {
                        let base = (name != "system").then(|| name.into());
                        if let Some(h) = half {
                            file.set_half_base(h, base)
                        } else {
                            file.base = base
                        }
                    })
                })
                .child(
                    view()
                        .when(animate, capsule::press_child)
                        .child(theme_preview(&t, p, over, animate)),
                )
                .child(text(display).text_color(p.sidebar_text).text_sm().flex_1());
            if active {
                card = card.child(
                    view()
                        .size(px(20.))
                        .bg(p.primary)
                        .rounded(px(10.))
                        .items_center()
                        .justify_center()
                        .child(icon("check", 14.)),
                )
            }
            row = row.child(
                view()
                    .flex_1()
                    .min_w(px(208.))
                    .on_mouse_enter(move |_: &MouseEvent| over.set(true))
                    .on_mouse_leave(move |_: &MouseEvent| over.set(false))
                    .child(card),
            );
        }
        list = list.child(row);
    }
    let mut custom = view().gap_3().p_4().rounded(px(16.)).bg(p.card_bg);
    for key in theme::ColorKey::ALL {
        let editor = e.clone();
        let reset = e.clone();
        custom = custom.child(
            view()
                .flex_row()
                .items_center()
                .gap_3()
                .child(
                    text(key.label().into_owned())
                        .text_color(p.sidebar_text)
                        .text_sm()
                        .flex_1(),
                )
                .child(color_button(key.get(&theme::c()), move |s| {
                    editor.theme(|t| t.set_color(key, Some(s)))
                }))
                .child(
                    icon_button(
                        "rotate-ccw",
                        format!(
                            "{} · {}",
                            tr("settings.appearance.reset_colors"),
                            key.label()
                        ),
                    )
                    .on_press(move || reset.theme(|t| t.set_color(key, None))),
                ),
        );
    }
    let editor = e.clone();
    list.child(
        view()
            .flex_row()
            .items_center()
            .child(
                text(tr("settings.preferences.custom_colors"))
                    .text_color(p.muted)
                    .flex_1(),
            )
            .child(button(tr("settings.appearance.reset_colors"), move || {
                editor.theme(|t| {
                    for key in theme::ColorKey::ALL {
                        t.set_color(key, None)
                    }
                })
            })),
    )
    .child(custom)
}
fn theme_preview(
    t: &theme::Theme,
    p: &SettingsSurfaces,
    over: Signal<bool>,
    animate: bool,
) -> impl IntoElement {
    let line = |width, height, color| {
        view()
            .w(px(width))
            .h(px(height))
            .rounded(px(2.))
            .bg(rgba(color))
    };
    view()
        .w(px(48.))
        .h(px(36.))
        .rounded(px(7.))
        .overflow_hidden()
        .when(animate, |v| {
            v.transition_transform()
                .duration(crate::capsule::RESPONSE_MS)
                .ease_out()
                .scale(move || if over.get() { 1.07_f32 } else { 1_f32 })
        })
        .border_1()
        .border_color(p.hairline)
        .bg(rgba(t.toolbar_bg | 255))
        .flex_row()
        .child(
            view()
                .w(px(12.))
                .h_full()
                .bg(rgba(t.chip_bg | 255))
                .items_center()
                .justify_center()
                .gap(px(4.))
                .child(line(6., 3., t.accent))
                .child(line(6., 2., theme::alpha(t.toolbar_text, 100)))
                .child(line(6., 2., theme::alpha(t.toolbar_text, 100))),
        )
        .child(
            view()
                .flex_1()
                .pl(px(5.))
                .justify_center()
                .gap(px(4.))
                .child(line(16., 2.5, t.toolbar_text))
                .child(line(23., 2., theme::alpha(t.toolbar_text, 110)))
                .child(line(13., 5., t.accent)),
        )
}

fn page_view(e: &Editor, index: usize, p: &SettingsSurfaces) -> Result<AnyElement> {
    let mut body = view()
        .w_full()
        .max_w(px(840.))
        .gap(px(20.))
        .pt(px(12.))
        .pb(px(40.));
    if let Some(key) = match index {
        PAGE_CAPTURE => Some("settings.capture.reset"),
        PAGE_ANNOTATION => Some("settings.annotation.reset"),
        PAGE_EXPORT => Some("settings.export.reset"),
        PAGE_PIN => Some("settings.pin.reset"),
        PAGE_NOTIFY => Some("settings.notify.reset"),
        PAGE_KEYS => Some("settings.keys_page.reset"),
        PAGE_OCR => Some("settings.ocr_page.reset"),
        PAGE_VIDEO => Some("settings.record.reset"),
        _ => None,
    } {
        let editor = e.clone();
        body = body.child(view().flex_row().child(button(tr(key), move || {
            editor.modify(move |cfg| {
                match index {
                    PAGE_CAPTURE => cfg.reset_capture_defaults(),
                    PAGE_ANNOTATION => cfg.reset_annotation_defaults(),
                    PAGE_EXPORT => *cfg.export_mut() = Default::default(),
                    PAGE_PIN => *cfg.pin_mut() = Default::default(),
                    PAGE_NOTIFY => *cfg.notify_mut() = Default::default(),
                    PAGE_KEYS => cfg.reset_keys(),
                    PAGE_OCR => cfg.reset_ocr_defaults(),
                    PAGE_VIDEO => *cfg.record_mut() = Default::default(),
                    _ => {}
                }
                Ok(())
            });
            if index == PAGE_CAPTURE && editor.status.get().is_empty() {
                editor.theme(|t| t.dim_opacity = None);
            }
            if index == PAGE_KEYS {
                editor.tray_draft.set(None);
            }
        })));
    }
    let doc = e.doc.borrow();
    let t: load::ThemeFile = toml::from_str(&doc.palette)?;
    let mut all = toml::Table::new();
    for part in &doc.sections {
        all.extend(toml::from_str::<toml::Table>(part)?);
    }
    let animate = motion_enabled(&all);
    if index == PAGE_CAPTURE {
        body = body
            .child(tools::layout(e, &all, p)?)
            .child(custom::card(e, &doc, p)?);
    }
    if index == PAGE_ANNOTATION {
        body = body.child(tools::swatches(e, &all, p)?);
    }
    if index == PAGE_EXPORT {
        body = body.child(controls::directory(e, &all, p));
    }
    if index == PAGE_OCR {
        let (cfg, errors) = Settings::load(Some(&doc.path));
        ensure!(errors.is_empty(), "{}", errors.join("\n"));
        body = body
            .child(controls::ocr_config(e, &cfg, p))
            .child(controls::models(e, &all, p));
    }
    for group in GROUPS
        .iter()
        .filter(|g| g.page == index && g.heading != "settings.ocr_page.group.models")
    {
        if group.heading == "settings.export.group.naming" {
            let (cfg, errors) = Settings::load(Some(&doc.path));
            ensure!(errors.is_empty(), "{}", errors.join("\n"));
            body = body.child(controls::filename(e, cfg.export().clone(), p));
            continue;
        }
        let native = theme::uses_native();
        let mut card = view()
            .rounded(px(if native { 12. } else { 16. }))
            .bg(p.card_bg)
            .shadow(p.card_shadow.clone())
            .px(px(18.))
            .border_1()
            .border_color(p.hairline);
        let tray = group.heading == "settings.keys_page.tray";
        let unassigned = |path: &str| field(&all, path).and_then(toml::Value::as_str) == Some("");
        if tray {
            let available: Vec<_> = group
                .rows
                .iter()
                .filter(|(path, _, _)| unassigned(path))
                .map(|&(path, key, _)| SelectItem::new(path, tr(key)))
                .collect();
            if !available.is_empty() {
                let draft = e.tray_draft;
                let add = tr("settings.keys_page.add_global");
                card = card.child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap_2()
                        .py_2()
                        .child(
                            text(tr("settings.keys_page.tray_hint"))
                                .text_sm()
                                .text_color(p.muted)
                                .flex_1(),
                        )
                        .child(selection(p, add.clone(), available, add, move |path| {
                            draft.set(Some(path));
                            false
                        })),
                );
            }
        }
        for (i, &(path, key, hint)) in group.rows.iter().enumerate() {
            if tray && unassigned(path) && e.tray_draft.get().as_deref() != Some(path) {
                continue;
            }
            #[cfg(target_os = "macos")]
            let key = if path == "follow_system" {
                "settings.appearance.separate_palettes"
            } else {
                key
            };
            // Snap-to-pins documents the bypass modifier as Alt; macOS names
            // that key Option.
            #[cfg(target_os = "macos")]
            let hint = if hint == "settings.pin.snap_to_pins.body" {
                "settings.pin.snap_to_pins.body_mac"
            } else {
                hint
            };
            let label = tr(key);
            let mut row = view()
                .h(px(if native { 48. } else { 55. }))
                .flex_row()
                .items_center()
                .gap_2()
                .flex_shrink_0();
            if i != 0 || tray {
                row = row.border_t_1().border_color(p.divider);
            }
            row = row.child(text(label.clone()).text_sm().text_color(p.sidebar_text));
            if !hint.is_empty() {
                row = row.child(
                    view().child(icon("info", 14.)).tooltip(
                        view()
                            .max_w(px(340.))
                            .bg(p.well_bg)
                            .rounded(px(8.))
                            .p_2()
                            .child(text(tr(hint)).text_sm().text_color(p.sidebar_text)),
                    ),
                );
            }
            let follow = toml::Value::Boolean(t.follow_system);
            let opacity = toml::Value::Integer((theme::c().dim_opacity * 100.).round() as i64);
            let value = if path == "dim_opacity" {
                &opacity
            } else if path == "follow_system" {
                &follow
            } else {
                field(&all, path).context(path)?
            };
            #[cfg(target_os = "linux")]
            if path == "capture.a11y_region" {
                let bus = e.bus;
                row = row.child(
                    text(move || {
                        use desktop::a11y::A11yBusStatus::*;
                        match bus.get() {
                            Some(Enabled) => tr("settings.capture.a11y_region.enabled"),
                            Some(Disabled) => tr("settings.capture.a11y_region.disabled"),
                            Some(Unavailable) => tr("settings.capture.a11y_region.unavailable"),
                            None => String::new(),
                        }
                    })
                    .text_sm()
                    .text_color(p.sidebar_text),
                );
            }
            row = row.child(view().flex_1());
            #[cfg(target_os = "macos")]
            if path == "launch_at_login" {
                let login = e.login;
                row = row.child(when(
                    move || login.get() == desktop::login::State::RequiresApproval,
                    || {
                        button(
                            tr("settings.general.launch_at_login.approval"),
                            desktop::login::open_settings,
                        )
                    },
                ));
            }
            if path.starts_with("record.")
                && let Some(number) = value.as_integer()
            {
                let (field, error) =
                    controls::record_number(e.clone(), path, label, number, p, animate);
                card = card.child(row.child(field)).child(error);
                continue;
            }
            if index == PAGE_KEYS {
                row = row.child(controls::shortcut(
                    e.clone(),
                    path,
                    value.as_str().unwrap_or_default(),
                    p,
                ));
            } else if path.ends_with("_color_index") {
                let selected = signal(value.as_integer());
                let mut colors = view().flex_row().gap_2();
                if let Some(values) = field(&all, "toolbar.colors").and_then(toml::Value::as_array)
                {
                    for (n, c) in values.iter().enumerate() {
                        let color = Hsla::from(rgba(swatch_color(c)?));
                        let editor = e.clone();
                        let index = n as i64;
                        let checked = move || selected.get() == Some(index);
                        let check = image(ImageSrc::svg_markup(
                            &ui::toolbar::glyph("check")
                                .replace("currentColor", &color.readable_text().to_hex()),
                        ))
                        .size(px(16.))
                        .when(animate, |v| {
                            v.transition_opacity()
                                .duration(capsule::HOVER_MS)
                                .ease_out()
                        })
                        .opacity(move || if checked() { 1_f32 } else { 0. });
                        let swatch = view()
                            .size(px(26.))
                            .rounded(px(13.))
                            .border_1()
                            .border_color(p.hairline)
                            .bg(color)
                            .items_center()
                            .justify_center()
                            .child(check);
                        let primary = p.primary;
                        colors = colors.child(
                            capsule::pressable(animate, swatch)
                                .accessibility_label(format!(
                                    "{} {} · {}",
                                    label,
                                    n + 1,
                                    color.to_hex()
                                ))
                                .selected(checked)
                                .focus_visible(move |s| s.outline(px(2.)).outline_color(primary))
                                .hover(move |s| s.outline(px(1.)).outline_color(primary))
                                .size(px(26.))
                                .rounded(px(13.))
                                .on_press(move || {
                                    editor.set(path, index);
                                    if editor.status.get().is_empty() {
                                        selected.set(Some(index));
                                    }
                                }),
                        );
                    }
                }
                row = row.child(colors);
            } else {
                row = row.child(control(e.clone(), path, label, value, p, animate));
            }
            card = card.child(row);
        }
        body = body.child(
            view()
                .gap_2()
                .child(text(tr(group.heading)).text_xs().text_color(p.muted))
                .child(card),
        );
    }
    match index {
        PAGE_APPEARANCE => {
            body = body
                .child(
                    text(tr("settings.appearance.base_palette"))
                        .text_color(p.muted)
                        .text_xs(),
                )
                .child(gallery(e, &t, p))
        }
        PAGE_PIN => {
            body = body.child(
                view()
                    .flex_row()
                    .child(button(tr("settings.pin.open_history_btn"), || {
                        launcher::launch_detached_args(&["pin", "--history"])
                    })),
            );
        }
        PAGE_NOTIFY => {
            let secs = field(&all, "notify.timeout_secs")
                .and_then(toml::Value::as_integer)
                .unwrap_or(10) as u8;
            body = body.child(view().flex_row().child(button(
                tr("settings.notify.test_btn"),
                move || {
                    notification::send_test(
                        &tr("settings.notify.test_title"),
                        &i18n::t!("settings.notify.test_body", secs = secs),
                        secs,
                    )
                },
            )));
        }
        PAGE_ADVANCED => body = body.child(advanced::system(e, &doc, p, animate)),
        _ => {}
    }
    Ok(body.into_element())
}
pub(super) fn body() -> impl IntoElement {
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
                .child(text(e.to_string()).text_color(p.sidebar_text));
        }
    };
    let current = signal(INITIAL.get().copied().unwrap_or(SettingsPage::General) as usize);
    let (login, error) = match desktop::login::state() {
        Ok(state) => (state, String::new()),
        Err(error) => (desktop::login::State::Off, error.to_string()),
    };
    let status = signal(error);
    let login = signal(login);
    // Returning from System Settings can change consent without a file edit.
    let focused = nsh_core::element::computed(|| {
        nsh_core::element::desktop::window_state().is_some_and(|w| w.focused)
    });
    effect(move || {
        if focused.get() {
            match desktop::login::state() {
                Ok(state) => login.set(state),
                Err(error) => status.set(error.to_string()),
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
                                        page_view(&editor, i, &p).unwrap_or_else(|err| {
                                            text(err.to_string())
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

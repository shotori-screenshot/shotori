use super::*;

pub(super) fn page_view(e: &Editor, index: usize, p: &SettingsSurfaces) -> Result<AnyElement> {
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
            editor.commit(
                |doc| {
                    doc.modify_page(Some(index), move |cfg| {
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
                    })?;
                    if index == PAGE_CAPTURE {
                        let mut theme: load::ThemeFile = toml::from_str(&doc.palette)?;
                        theme.dim_opacity = None;
                        doc.palette = toml::to_string(&theme)?;
                    }
                    Ok(())
                },
                true,
            );
            if index == PAGE_CAPTURE
                && editor.status.get().is_empty()
                && let Err(err) = advanced::restore_environment(&editor.doc.borrow())
            {
                editor
                    .status
                    .set(feedback(&err, "native_shell.invalid_settings"));
            }
            if index == PAGE_KEYS {
                editor.tray_draft.set(None);
            }
        })));
    }
    let doc = e.doc.borrow();
    let t: load::ThemeFile = toml::from_str(&doc.palette)?;
    let all = doc.table()?;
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
        let cfg = doc.settings()?;
        let upright = signal(cfg.ocr_assume_upright());
        let editor = e.clone();
        effect(move || {
            editor.ocr_refresh.get();
            match editor.doc.borrow().settings() {
                Ok(cfg) => upright.set(cfg.ocr_assume_upright()),
                Err(err) => editor
                    .status
                    .set(feedback(&err, "native_shell.invalid_settings")),
            }
        });
        body = body
            .child(controls::ocr_config(e, &cfg, upright, p))
            .child(controls::models(e, &cfg, upright, p));
    }
    for group in GROUPS
        .iter()
        .filter(|g| g.page == index && g.heading != "settings.ocr_page.group.models")
    {
        if group.heading == "settings.export.group.naming" {
            let cfg = doc.settings()?;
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
                .child(appearance::gallery(e, &t, p))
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

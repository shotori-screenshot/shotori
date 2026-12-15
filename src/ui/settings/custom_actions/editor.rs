//! Form controls and subscriptions for a single action draft.

use super::*;

impl SettingsWindow {
    pub(super) fn custom_action_editor_panel(
        &self,
        editor: &EditingAction,
        config_dir: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let s = super::palette::surfaces(cx);
        let pill_hover = s.pill_hover;
        let entity = cx.entity();

        let draft_icon = editor.icon_input.read(cx).value().to_string();
        let preview_action = CustomAction {
            id: editor.id_input.read(cx).value().to_string(),
            name: editor.name_input.read(cx).value().to_string(),
            icon: draft_icon.clone(),
            command: String::new(),
            working_dir: None,
            input: editor.input_val,
            source: editor.source_val,
            output: editor.output_val,
            close_overlay: editor.close_overlay,
            timeout_secs: editor.timeout_secs,
            shortcut: None,
            origin: CustomActionOrigin::Settings,
        };

        let live_preview = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(36.))
            .flex_shrink_0()
            .rounded(px(10.))
            .bg(rgba(theme::c().capsule_surface()))
            .border_1()
            .border_color(rgba(theme::c().capsule_border()))
            .child(toolbar::custom_action_svg(
                &preview_action,
                config_dir,
                theme::c().toolbar_text,
            ));

        let mut icon_pills = div().flex().flex_wrap().items_center().gap_1();
        for &builtin_id in BUILTIN_ICON_IDS {
            let selected = draft_icon.trim() == builtin_id;
            let Some(icon_name) = toolbar::custom_builtin_icon(builtin_id) else {
                continue;
            };
            let entity_pick = entity.clone();
            icon_pills = icon_pills.child(
                Button::new(SharedString::from(format!("ca-icon-pick-{builtin_id}")))
                    .accessibility_label(builtin_id.to_owned())
                    .size_7()
                    .rounded(px(7.))
                    .border_1()
                    .border_color(if selected {
                        cx.theme().primary
                    } else {
                        s.hairline
                    })
                    .bg(if selected {
                        s.selected_card_bg
                    } else {
                        s.pill_bg
                    })
                    .text_color(cx.theme().foreground)
                    .hover(move |st| st.bg(pill_hover))
                    .tooltip(move |_, cx| cx.new(|_| Tooltip::new(builtin_id.to_owned())).into())
                    .child(
                        svg()
                            .path(icon_name.path())
                            .size(px(15.))
                            .text_color(cx.theme().foreground),
                    )
                    .on_click(move |_, window, cx| {
                        entity_pick.update(cx, |this, cx| {
                            if let Some(ed) = &this.custom_actions_page.editing {
                                ed.icon_input
                                    .update(cx, |inp, cx| inp.set_value(builtin_id, window, cx));
                            }
                            cx.notify();
                        });
                    }),
            );
        }

        let import_svg_btn = super::layout::action_button(
            cx,
            "ca-import-svg",
            crate::i18n::t!("settings.custom_actions.form.import_svg").to_string(),
            {
                let entity = entity.clone();
                move |_, window, cx| {
                    pick_svg_file(entity.clone(), window, cx);
                }
            },
        );

        let close_overlay_switch = super::layout::settings_switch(
            self.settings.capture().reduce_motion,
            "ca-close-overlay",
            editor.close_overlay,
            crate::i18n::t!("settings.custom_actions.form.close_overlay").to_string(),
            window,
            cx,
        )
        .on_change({
            let entity = entity.clone();
            move |checked, _, _, cx| {
                entity.update(cx, |this, cx| {
                    if let Some(ed) = &mut this.custom_actions_page.editing {
                        ed.close_overlay = checked;
                    }
                    cx.notify();
                });
            }
        });

        let add_to_bar_row = editor.original_id.is_none().then(|| {
            let sw = super::layout::settings_switch(
                self.settings.capture().reduce_motion,
                "ca-add-to-bar",
                editor.add_to_toolbar,
                crate::i18n::t!("settings.custom_actions.form.add_to_bar").to_string(),
                window,
                cx,
            )
            .on_change({
                let entity = entity.clone();
                move |checked, _, _, cx| {
                    entity.update(cx, |this, cx| {
                        if let Some(ed) = &mut this.custom_actions_page.editing {
                            ed.add_to_toolbar = checked;
                        }
                        cx.notify();
                    });
                }
            });
            super::layout::compact_row(
                cx,
                crate::i18n::t!("settings.custom_actions.form.add_to_bar").to_string(),
                None,
                None,
                sw,
            )
        });

        let field =
            |label_key: &'static str, hint_key: Option<&'static str>, control: AnyElement| {
                let mut title = div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(cx.theme().foreground)
                    .child(crate::i18n::t!(label_key).to_string());
                if let Some(hk) = hint_key {
                    title = title.child(super::help_tooltip(hk, cx));
                }
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .w_full()
                    .min_w_0()
                    .child(title)
                    .child(control)
            };

        let save_label = crate::i18n::t!("settings.custom_actions.form.save").to_string();
        let save_btn = Button::new("ca-form-save")
            .accessibility_label(save_label.clone())
            .flex()
            .items_center()
            .gap_1p5()
            .px_4()
            .h_8()
            .rounded_full()
            .border_1()
            .border_color(cx.theme().primary)
            .bg(cx.theme().primary)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(cx.theme().primary_foreground)
            .hover(|st| st.opacity(0.9))
            .focus_visible(|st| st.border_color(cx.theme().ring))
            .on_click({
                let entity = entity.clone();
                move |_, _, cx| {
                    entity.update(cx, |this, cx| this.save_editing_custom_action(cx));
                }
            })
            .child(save_label);

        let cancel_btn = super::layout::action_button(
            cx,
            "ca-form-cancel",
            crate::i18n::t!("settings.custom_actions.form.cancel").to_string(),
            {
                let entity = entity.clone();
                move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.custom_actions_page.editing = None;
                        cx.notify();
                    });
                }
            },
        );

        let form_title = if editor.original_id.is_some() {
            crate::i18n::t!("settings.custom_actions.form.edit_title").to_string()
        } else {
            crate::i18n::t!("settings.custom_actions.form.new_title").to_string()
        };

        let error_banner = editor.form_error.as_ref().map(|msg| {
            div()
                .px_3()
                .py_2()
                .rounded(px(9.))
                .border_1()
                .border_color(cx.theme().danger.opacity(0.6))
                .bg(cx.theme().danger.opacity(0.1))
                .text_xs()
                .text_color(cx.theme().danger)
                .child(msg.clone())
        });

        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded(px(12.))
            .border_1()
            .border_color(cx.theme().primary.opacity(0.45))
            .bg(s.well_bg)
            .child(
                div().flex().items_center().justify_between().gap_3().child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2p5()
                        .child(live_preview)
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(cx.theme().foreground)
                                .child(form_title),
                        ),
                ),
            )
            .children(error_banner)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(div().flex_1().min_w(px(180.)).child(field(
                        "settings.custom_actions.form.name",
                        None,
                        Input::new(&editor.name_input).w_full().into_any_element(),
                    )))
                    .child(div().flex_1().min_w(px(180.)).child(field(
                        "settings.custom_actions.form.id",
                        Some("settings.custom_actions.form.id_hint"),
                        Input::new(&editor.id_input).w_full().into_any_element(),
                    ))),
            )
            .child(field(
                "settings.custom_actions.form.icon",
                Some("settings.custom_actions.form.icon_hint"),
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Input::new(&editor.icon_input).w_full()),
                            )
                            .child(import_svg_btn),
                    )
                    .child(icon_pills)
                    .into_any_element(),
            ))
            .child(field(
                "settings.custom_actions.form.command",
                Some("settings.custom_actions.form.command_hint"),
                Input::new(&editor.command_input)
                    .w_full()
                    .into_any_element(),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(card_row(
                        cx,
                        crate::i18n::t!("settings.custom_actions.form.input").to_string(),
                        Some("settings.custom_actions.form.input_hint"),
                        None,
                        Select::new(&editor.input_select).w_full(),
                    ))
                    .child(card_row(
                        cx,
                        crate::i18n::t!("settings.custom_actions.form.source").to_string(),
                        None,
                        None,
                        Select::new(&editor.source_select).w_full(),
                    ))
                    .child(card_row(
                        cx,
                        crate::i18n::t!("settings.custom_actions.form.output").to_string(),
                        Some("settings.custom_actions.form.output_hint"),
                        None,
                        Select::new(&editor.output_select).w_full(),
                    ))
                    .child(super::layout::compact_row(
                        cx,
                        crate::i18n::t!("settings.custom_actions.form.close_overlay").to_string(),
                        Some("settings.custom_actions.form.close_overlay_hint"),
                        None,
                        close_overlay_switch,
                    ))
                    .child(card_row(
                        cx,
                        crate::i18n::t!("settings.custom_actions.form.timeout").to_string(),
                        None,
                        None,
                        super::layout::slider_control(
                            &editor.timeout_slider,
                            format!("{} s", editor.timeout_secs),
                            cx,
                        ),
                    ))
                    .children(add_to_bar_row),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        div().flex_1().min_w(px(180.)).child(field(
                            "settings.custom_actions.form.shortcut",
                            Some("settings.custom_actions.form.shortcut_hint"),
                            Input::new(&editor.shortcut_input)
                                .w_full()
                                .into_any_element(),
                        )),
                    )
                    .child(
                        div().flex_1().min_w(px(180.)).child(field(
                            "settings.custom_actions.form.working_dir",
                            None,
                            Input::new(&editor.working_dir_input)
                                .w_full()
                                .into_any_element(),
                        )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .pt_2()
                    .child(cancel_btn)
                    .child(save_btn),
            )
    }
}
pub(super) fn build_editor(
    original_id: Option<String>,
    seed: &CustomAction,
    window: &mut Window,
    cx: &mut Context<SettingsWindow>,
) -> EditingAction {
    let mut subs = Vec::new();
    let is_new = original_id.is_none();

    let name_input = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(seed.name.clone())
            .placeholder(
                crate::i18n::t!("settings.custom_actions.form.name_placeholder").to_string(),
            )
    });
    let id_input = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(seed.id.clone())
            .placeholder("upload-r2")
    });
    let icon_input = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(seed.icon.clone())
            .placeholder("cloud-upload / my-icon.svg")
    });
    let command_input = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(seed.command.clone())
            .placeholder(
                crate::i18n::t!("settings.custom_actions.form.command_placeholder").to_string(),
            )
    });
    let working_dir_input = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(
                seed.working_dir
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
            )
            .placeholder(
                crate::i18n::t!("settings.custom_actions.form.optional_placeholder").to_string(),
            )
    });
    let shortcut_input = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(seed.shortcut.clone().unwrap_or_default())
            .placeholder("ctrl-u")
    });

    if is_new {
        subs.push(
            cx.subscribe_in(&name_input, window, |this, inp, event, window, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(ed) = &this.custom_actions_page.editing
                    && !ed.id_touched
                {
                    let name = inp.read(cx).value().to_string();
                    let slug = slugify_custom_action_id(&name, this.settings.custom_actions());
                    let id_input = ed.id_input.clone();
                    // `InputState::set_value` does not emit `InputEvent::Change`,
                    // so programmatic slug updates never mark `id_touched`.
                    id_input.update(cx, |s, cx| s.set_value(slug, window, cx));
                }
            }),
        );
        subs.push(cx.subscribe(&id_input, |this, _, event, _| {
            if matches!(event, InputEvent::Change)
                && let Some(ed) = &mut this.custom_actions_page.editing
            {
                ed.id_touched = true;
            }
        }));
    }

    subs.push(cx.subscribe(&icon_input, |_, _, event, cx| {
        if matches!(event, InputEvent::Change) {
            cx.notify();
        }
    }));

    let input_select = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(CustomActionInput::ALL.map(CustomInputItem).to_vec()),
            CustomActionInput::ALL
                .iter()
                .position(|v| *v == seed.input)
                .map(IndexPath::new),
            window,
            cx,
        )
    });
    subs.push(cx.subscribe(&input_select, |this, _, event, cx| {
        if let SelectEvent::Confirm(Some(v)) = event
            && let Some(ed) = &mut this.custom_actions_page.editing
        {
            ed.input_val = *v;
            cx.notify();
        }
    }));

    let source_select = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(CustomActionSource::ALL.map(CustomSourceItem).to_vec()),
            CustomActionSource::ALL
                .iter()
                .position(|v| *v == seed.source)
                .map(IndexPath::new),
            window,
            cx,
        )
    });
    subs.push(cx.subscribe(&source_select, |this, _, event, cx| {
        if let SelectEvent::Confirm(Some(v)) = event
            && let Some(ed) = &mut this.custom_actions_page.editing
        {
            ed.source_val = *v;
            cx.notify();
        }
    }));

    let output_select = cx.new(|cx| {
        SelectState::new(
            SearchableVec::new(CustomActionOutput::ALL.map(CustomOutputItem).to_vec()),
            CustomActionOutput::ALL
                .iter()
                .position(|v| *v == seed.output)
                .map(IndexPath::new),
            window,
            cx,
        )
    });
    subs.push(cx.subscribe(&output_select, |this, _, event, cx| {
        if let SelectEvent::Confirm(Some(v)) = event
            && let Some(ed) = &mut this.custom_actions_page.editing
        {
            ed.output_val = *v;
            cx.notify();
        }
    }));

    let timeout_slider = cx.new(|_| {
        SliderState::new()
            .min(f32::from(MIN_TIMEOUT_SECS))
            .max(f32::from(MAX_TIMEOUT_SECS))
            .step(1.)
            .default_value(f32::from(seed.timeout_secs))
    });
    subs.push(cx.subscribe(&timeout_slider, |this, _, event, cx| {
        if let SliderEvent::Change(SliderValue::Single(v)) = event
            && let Some(ed) = &mut this.custom_actions_page.editing
        {
            ed.timeout_secs = v
                .round()
                .clamp(f32::from(MIN_TIMEOUT_SECS), f32::from(MAX_TIMEOUT_SECS))
                as u16;
            cx.notify();
        }
    }));

    EditingAction {
        original_id,
        id_touched: !is_new,
        name_input,
        id_input,
        icon_input,
        command_input,
        working_dir_input,
        shortcut_input,
        input_select,
        source_select,
        output_select,
        timeout_slider,
        input_val: seed.input,
        source_val: seed.source,
        output_val: seed.output,
        close_overlay: seed.close_overlay,
        timeout_secs: seed.timeout_secs,
        add_to_toolbar: is_new,
        form_error: None,
        pending_canvas_key: None,
        _subscriptions: subs,
    }
}

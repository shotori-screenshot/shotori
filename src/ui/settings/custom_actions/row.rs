//! Installed action summary, toolbar placement and row controls.

use super::*;

impl SettingsWindow {
    pub(super) fn custom_action_row(
        &self,
        action: &CustomAction,
        config_dir: Option<&Path>,
        cx: &Context<Self>,
    ) -> Div {
        let s = super::palette::surfaces(cx);
        let pill_hover = s.pill_hover;
        let entity = cx.entity();
        let on_bar = self
            .settings
            .row()
            .contains(&ToolbarItem::Custom(action.id.clone()));
        let is_drop_in = action.origin.is_drop_in();

        let icon_tile = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(34.))
            .flex_shrink_0()
            .rounded(px(9.))
            .bg(rgba(theme::c().capsule_surface()))
            .border_1()
            .border_color(rgba(theme::c().capsule_border()))
            .child(toolbar::custom_action_svg(
                action,
                config_dir,
                theme::c().toolbar_text,
            ));

        let origin_badge = div()
            .px_2()
            .py(px(1.))
            .rounded_full()
            .border_1()
            .border_color(s.hairline)
            .bg(s.pill_bg)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(if is_drop_in {
                crate::i18n::t!("settings.custom_actions.origin.drop_in").to_string()
            } else {
                crate::i18n::t!("settings.custom_actions.origin.inline").to_string()
            });

        let shortcut_badge = action.shortcut.as_deref().map(|chord| {
            div()
                .px_2()
                .py(px(1.))
                .rounded(px(6.))
                .border_1()
                .border_color(s.hairline)
                .bg(s.pill_bg)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(cx.theme().foreground)
                .child(crate::actions::pretty_keystroke(chord))
        });

        let summary = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap(px(2.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().foreground)
                            .truncate()
                            .child(action.name.clone()),
                    )
                    .child(origin_badge)
                    .children(shortcut_badge),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(format!("{} · {}", action.toolbar_id(), action.command)),
            );

        let bar_toggle_label = if on_bar {
            crate::i18n::t!("settings.custom_actions.on_bar").to_string()
        } else {
            crate::i18n::t!("settings.custom_actions.add_to_bar").to_string()
        };
        let id_for_toggle = action.id.clone();
        let bar_toggle = Button::new(SharedString::from(format!("ca-bar-toggle-{}", action.id)))
            .accessibility_label(bar_toggle_label.clone())
            .flex()
            .items_center()
            .gap_1()
            .px_3()
            .h_7()
            .flex_shrink_0()
            .rounded_full()
            .border_1()
            .border_color(if on_bar {
                cx.theme().primary.opacity(0.65)
            } else {
                s.hairline
            })
            .bg(if on_bar {
                s.selected_card_bg
            } else {
                s.pill_bg
            })
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(cx.theme().foreground)
            .hover(move |st| st.bg(pill_hover))
            .focus_visible(|st| st.border_color(cx.theme().ring))
            .on_click({
                let entity = entity.clone();
                move |_, _, cx| {
                    entity.update(cx, |this, cx| {
                        this.toggle_custom_action_on_bar(&id_for_toggle, cx);
                    });
                }
            })
            .child(bar_toggle_label);

        let mut controls = div()
            .flex()
            .items_center()
            .gap_1p5()
            .flex_shrink_0()
            .child(bar_toggle);

        if let Some(manifest_path) = action.origin.manifest_path() {
            let open_path = manifest_path.display().to_string();
            let open_label = crate::i18n::t!("settings.custom_actions.open_manifest").to_string();
            controls = controls.child(super::layout::action_button(
                cx,
                SharedString::from(format!("ca-open-{}", action.id)),
                open_label,
                move |_, _, _| open_external(open_path.clone()),
            ));
        } else {
            let edit_action = action.clone();
            let edit_label = crate::i18n::t!("settings.custom_actions.edit").to_string();
            controls = controls.child(super::layout::action_button(
                cx,
                SharedString::from(format!("ca-edit-{}", action.id)),
                edit_label,
                {
                    let entity = entity.clone();
                    move |_, window, cx| {
                        entity.update(cx, |this, cx| {
                            this.begin_edit_custom_action(&edit_action, window, cx);
                        });
                    }
                },
            ));

            let del_id = action.id.clone();
            let del_tip = crate::i18n::t!("settings.custom_actions.delete").to_string();
            let danger_fg = cx.theme().danger;
            controls = controls.child(
                Button::new(SharedString::from(format!("ca-del-{}", action.id)))
                    .accessibility_label(del_tip.clone())
                    .size_7()
                    .flex_shrink_0()
                    .rounded_full()
                    .text_color(cx.theme().muted_foreground)
                    .hover(move |st| st.bg(pill_hover).text_color(danger_fg))
                    .focus_visible(|st| st.border_1().border_color(cx.theme().ring))
                    .tooltip(move |_, cx| cx.new(|_| Tooltip::new(del_tip.clone())).into())
                    .child(Icon::new(IconName::Trash).size_3p5())
                    .on_click({
                        let entity = entity.clone();
                        move |_, _, cx| {
                            entity.update(cx, |this, cx| this.delete_custom_action(&del_id, cx));
                        }
                    }),
            );
        }

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .p_3()
            .w_full()
            .min_w_0()
            .rounded(px(12.))
            .border_1()
            .border_color(s.hairline)
            .bg(s.well_bg)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .flex_1()
                    .min_w_0()
                    .child(icon_tile)
                    .child(summary),
            )
            .child(controls)
    }
}

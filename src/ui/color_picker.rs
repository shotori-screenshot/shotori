//! Shared compact color picker for settings and annotation tools.
//! The stock picker changes a swatch's actual color on hover (lighten/darken),
//! which clips differently for pale and dark colors. A neutral outer ring
//! keeps the sampled color honest and gives every tile the same feedback.
use gpui_kit::base::slider::SliderState;
use gpui_kit::base::{Button, ColorPicker as PickerRoot, ColorPickerState, ColorSwatch};
use gpui_kit::component::input::Input;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::slider::Slider;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{ActiveTheme, Sizable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

#[derive(IntoElement)]
pub(super) struct ColorPicker {
    state: Entity<ColorPickerState>,
    label: SharedString,
    selected: bool,
    opacity: bool,
}

impl ColorPicker {
    pub(super) fn new(state: &Entity<ColorPickerState>, label: String) -> Self {
        Self {
            state: state.clone(),
            label: label.into(),
            selected: false,
            opacity: true,
        }
    }

    pub(super) fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Palette slots are opaque; text backgrounds and outlines retain alpha.
    pub(super) fn opaque(mut self) -> Self {
        self.opacity = false;
        self
    }

    fn swatch(&self, id: impl Into<ElementId>, color: Hsla, cx: &App) -> ColorSwatch {
        let selected = self.state.read(cx).value() == Some(color);
        let state = self.state.clone();
        let hover = cx.theme().foreground;
        let ring = if selected {
            cx.theme().primary
        } else {
            cx.theme().transparent
        };
        let inner_border = rgba(if cx.theme().is_dark() {
            0xFFFF_FF22
        } else {
            0x0000_0024
        });
        ColorSwatch::new(id, color)
            .selected(selected)
            .size_6()
            .flex_shrink_0()
            .border_2()
            .border_color(ring)
            .hover(move |style| style.border_color(if selected { ring } else { hover }))
            .active(|style| style.border_color(cx.theme().primary))
            .focus_visible(|style| style.border_color(cx.theme().ring))
            .child(
                div()
                    .size_full()
                    .rounded(px(2.))
                    .bg(color)
                    .border_1()
                    .border_color(inner_border),
            )
            .on_click(move |color, _, window, cx| {
                state.update(cx, |state, cx| state.select_color(color, window, cx));
            })
    }

    fn palette(&self, cx: &App) -> Div {
        use gpui_kit::component::theme as colors;
        // Match the featured row to the eleven shade columns below it.
        let scales: [fn(usize) -> Hsla; 9] = [
            colors::stone,
            colors::red,
            colors::orange,
            colors::yellow,
            colors::green,
            colors::cyan,
            colors::blue,
            colors::purple,
            colors::pink,
        ];
        let shades = [950, 900, 800, 700, 600, 500, 400, 300, 200, 100, 50];
        let t = cx.theme();
        let featured = [
            t.red,
            t.red_light,
            t.blue,
            t.blue_light,
            t.green,
            t.green_light,
            t.yellow,
            t.yellow_light,
            t.cyan,
            t.cyan_light,
            t.magenta,
        ];
        let favorites =
            div()
                .flex()
                .children(featured.into_iter().enumerate().map(|(index, color)| {
                    self.swatch(("featured", index), color, cx)
                        .debug_selector(move || format!("featured-{index}"))
                }));
        let mut panel = div()
            .flex()
            .flex_col()
            .child(favorites)
            .child(div().my_3().border_t_1().border_color(t.border));
        for (row, scale) in scales.into_iter().enumerate() {
            let line =
                div()
                    .flex()
                    .children(shades.into_iter().enumerate().map(|(column, shade)| {
                        self.swatch(
                            ("palette-cell", row * shades.len() + column),
                            scale(shade),
                            cx,
                        )
                        .debug_selector(move || format!("palette-{row}-{column}"))
                    }));
            panel = panel.child(line);
        }
        panel
    }

    fn channel(
        &self,
        label: String,
        state: &Entity<SliderState>,
        colors: Vec<Hsla>,
        value: f32,
        cx: &App,
    ) -> Div {
        div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .w_16()
                    .flex_shrink_0()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .h_8()
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .h_1p5()
                            .rounded_full()
                            .overflow_hidden()
                            .flex()
                            .children(
                                colors
                                    .into_iter()
                                    .map(|color| div().flex_1().h_full().bg(color)),
                            ),
                    )
                    .child(
                        Slider::new(state)
                            .w_full()
                            .bg(cx.theme().transparent)
                            .text_color(cx.theme().slider_thumb),
                    ),
            )
            .child(
                div()
                    .w_8()
                    .text_right()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{value:.0}")),
            )
    }

    fn channels(&self, cx: &App) -> Div {
        let state = self.state.read(cx);
        let color = state.displayed_color().unwrap_or(hsla(0., 0., 0., 1.));
        let sliders = state.sliders();
        let samples = |f: &dyn Fn(f32) -> Hsla| (0..64).map(|i| f(i as f32 / 63.)).collect();
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.channel(
                crate::i18n::t!("settings.picker.hue").to_string(),
                sliders.hue(),
                samples(&|h| hsla(h, 1., 0.5, 1.)),
                color.h * 360.,
                cx,
            ))
            .child(self.channel(
                crate::i18n::t!("settings.picker.saturation").to_string(),
                sliders.saturation(),
                samples(&|s| hsla(color.h, s, color.l, 1.)),
                color.s * 100.,
                cx,
            ))
            .child(self.channel(
                crate::i18n::t!("settings.picker.lightness").to_string(),
                sliders.lightness(),
                samples(&|l| hsla(color.h, color.s, l, 1.)),
                color.l * 100.,
                cx,
            ))
            .when(self.opacity, |this| {
                this.child(self.channel(
                    crate::i18n::t!("settings.picker.alpha").to_string(),
                    sliders.alpha(),
                    samples(&|a| cx.theme().popover.blend(hsla(color.h, color.s, color.l, a))),
                    color.a * 100.,
                    cx,
                ))
            })
    }

    fn content(&self, window: &mut Window, cx: &mut App) -> Div {
        self.state
            .update(cx, |state, cx| state.sync_pending_value(window, cx));
        let state = self.state.read(cx);
        let active_tab = state.active_tab();
        let hex = state.hex_input().clone();
        let color = state.displayed_color().unwrap_or(cx.theme().background);
        let tabs = self.state.clone();
        div()
            // A palette click may close the popup before the window-level
            // canvas sees its release. Keep that gesture on the picker surface.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .flex()
            .flex_col()
            .gap_3()
            .w(rems(16.75))
            .p_0p5()
            .child(
                TabBar::new("picker-mode")
                    .segmented()
                    .selected_index(active_tab)
                    .on_click(move |tab: &usize, _, cx| {
                        tabs.update(cx, |state, cx| state.set_active_tab(*tab, cx))
                    })
                    .child(
                        Tab::new()
                            .flex_1()
                            .label(crate::i18n::t!("settings.picker.palette").to_string()),
                    )
                    .child(
                        Tab::new().flex_1().label(
                            if self.opacity {
                                crate::i18n::t!("settings.picker.hsla")
                            } else {
                                crate::i18n::t!("settings.picker.hsl")
                            }
                            .to_string(),
                        ),
                    ),
            )
            .child(if active_tab == 0 {
                self.palette(cx)
            } else {
                self.channels(cx)
            })
            .child(
                div()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .pt_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .size_5()
                            .flex_shrink_0()
                            .rounded(cx.theme().radius)
                            .bg(color)
                            .border_1()
                            .border_color(cx.theme().border),
                    )
                    .child(Input::new(&hex).small()),
            )
    }
}

impl RenderOnce for ColorPicker {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = self.state.read(cx);
        let open = state.is_open();
        let color = state.value().unwrap_or(cx.theme().background);
        let focus = self.state.focus_handle(cx);
        let focused = focus.is_focused(window);
        let root_state = self.state.clone();
        let popup_state = self.state.clone();
        let id: ElementId = ("color-picker", self.state.entity_id()).into();
        PickerRoot::new(id)
            .open(open)
            .track_focus(&focus)
            .accessibility_label(self.label.clone())
            .on_open_change(move |open, _, cx| {
                root_state.update(cx, |state, cx| state.set_open(open, cx))
            })
            .child(
                Popover::new("panel")
                    .open(open)
                    .on_open_change(move |open: &bool, _, cx| {
                        popup_state.update(cx, |state, cx| state.set_open(*open, cx))
                    })
                    .trigger({
                        let t = crate::ui::theme::c();
                        let active = self.selected || open || focused;
                        Button::new("swatch-trigger")
                            .debug_selector(|| "color-picker-trigger".into())
                            .focusable(false)
                            .size(px(28.))
                            .rounded_full()
                            .border_2()
                            .border_color(if active {
                                rgba(t.accent)
                            } else {
                                rgba(0x00000000)
                            })
                            .hover(move |s| {
                                s.border_color(if active {
                                    rgba(t.accent)
                                } else {
                                    rgba(crate::ui::theme::alpha(t.toolbar_text, 0x66))
                                })
                            })
                            .focus_visible(move |s| s.border_color(rgba(t.accent)))
                            .child(
                                div()
                                    .size(px(18.))
                                    .rounded_full()
                                    .bg(color)
                                    .border_1()
                                    .border_color(rgba(t.swatch_border)),
                            )
                    })
                    .children(open.then(|| self.content(window, cx))),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::ColorPicker;
    use gpui_kit::base::ColorPickerState;
    use gpui_kit::component::{ActiveTheme, Root, theme};
    use gpui_kit::{
        AppContext, Context, Entity, Focusable, IntoElement, Modifiers, Render, RenderOnce,
        TestAppContext, Window, hsla,
    };

    struct PickerFixture {
        state: Entity<ColorPickerState>,
        palette_only: bool,
    }

    impl Render for PickerFixture {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let picker = ColorPicker::new(&self.state, "Accent".into());
            if self.palette_only {
                picker.palette(cx).into_any_element()
            } else {
                picker.render(window, cx).into_any_element()
            }
        }
    }

    #[gpui_kit::test]
    fn popup_palette_commits_the_clicked_color(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_kit::component::init(cx);
        });
        let (view, cx) = cx.add_window_view(|window, cx| PickerFixture {
            state: cx
                .new(|cx| ColorPickerState::new(window, cx).default_value(hsla(0., 0., 1., 1.))),
            palette_only: false,
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.focus(&view.read(cx).state.focus_handle(cx), cx);
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| window.draw(cx).clear(cx));
        let red = cx.debug_bounds("palette-1-5").expect("palette is open");
        cx.simulate_click(red.center(), Default::default());
        cx.run_until_parked();
        cx.update(|window, cx| {
            assert_eq!(view.read(cx).state.read(cx).value(), Some(theme::red(500)));
            assert!(!view.read(cx).state.read(cx).is_open());
            window.draw(cx).clear(cx);
        });
        assert!(cx.debug_bounds("palette-1-5").is_none());
    }

    #[gpui_kit::test]
    fn hovering_dark_and_light_tiles_preserves_color_and_tile_geometry(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_kit::component::init(cx);
        });
        let (view, cx) = cx.add_window_view(|window, cx| PickerFixture {
            state: cx
                .new(|cx| ColorPickerState::new(window, cx).default_value(hsla(0.4, 0.5, 0.5, 1.))),
            palette_only: true,
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
        });
        for (featured_selector, shade_selectors) in [
            ("featured-0", ["palette-0-0", "palette-4-0", "palette-8-0"]),
            ("featured-5", ["palette-0-5", "palette-4-5", "palette-8-5"]),
            (
                "featured-10",
                ["palette-0-10", "palette-4-10", "palette-8-10"],
            ),
        ] {
            let featured = cx
                .debug_bounds(featured_selector)
                .expect("featured tile should render");
            assert_eq!(featured.size.width, featured.size.height);
            for selector in shade_selectors {
                let shade = cx.debug_bounds(selector).expect("shade tile should render");
                assert_eq!(shade.size, featured.size);
                assert_eq!(shade.origin.x, featured.origin.x);
            }
        }
        assert!(cx.debug_bounds("featured-11").is_none());
        let before = cx.update(|_, cx| view.read(cx).state.read(cx).value());
        for selector in ["palette-0-0", "palette-0-10", "palette-1-5"] {
            let bounds = cx
                .debug_bounds(selector)
                .expect("palette tile should render");
            cx.simulate_mouse_move(bounds.center(), None, Modifiers::default());
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                assert_eq!(view.read(cx).state.read(cx).value(), before);
            });
            assert_eq!(cx.debug_bounds(selector), Some(bounds));
        }
        let red = cx
            .debug_bounds("palette-1-5")
            .expect("red tile should render");
        cx.simulate_click(red.center(), Modifiers::default());
        cx.update(|_, cx| assert_eq!(view.read(cx).state.read(cx).value(), Some(theme::red(500))));
    }

    #[gpui_kit::test]
    fn picker_keeps_standard_keyboard_open_and_escape_dismissal(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_kit::component::init(cx);
        });
        let mut state_handle = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let state = cx.new(|cx| ColorPickerState::new(window, cx));
            state_handle = Some(state.clone());
            let view = cx.new(|_| PickerFixture {
                state,
                palette_only: false,
            });
            Root::new(view, window, cx)
        });
        let state = state_handle.expect("picker state should exist");
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            window.focus(&state.focus_handle(cx), cx);
        });
        cx.simulate_keystrokes("enter");
        cx.update(|window, cx| {
            assert!(state.read(cx).is_open());
            window.draw(cx).clear(cx);
        });
        cx.simulate_keystrokes("escape");
        cx.update(|_, cx| assert!(!state.read(cx).is_open()));
    }

    #[gpui_kit::test]
    fn light_theme_palette_renders_pale_swatches_with_hairline_and_keeps_selection_on_hover(
        cx: &mut TestAppContext,
    ) {
        cx.update(|cx| {
            gpui_kit::base::init(cx);
            gpui_kit::component::init(cx);
            gpui_kit::component::theme::Theme::change(
                gpui_kit::component::theme::ThemeMode::Light,
                None,
                cx,
            );
        });
        let (view, cx) = cx.add_window_view(|window, cx| PickerFixture {
            state: cx.new(|cx| ColorPickerState::new(window, cx)),
            palette_only: true,
        });
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert!(!cx.theme().is_dark());
        });

        let pale = cx
            .debug_bounds("palette-0-10")
            .expect("lightest pale tile (stone 50) should render");
        cx.simulate_click(pale.center(), Modifiers::default());
        cx.simulate_mouse_move(pale.center(), None, Modifiers::default());
        cx.update(|window, cx| {
            window.draw(cx).clear(cx);
            assert_eq!(view.read(cx).state.read(cx).value(), Some(theme::stone(50)));
        });
    }
}

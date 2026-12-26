//! Reuse the settings model's drop policy. NSH owns the pointer grab.
use super::*;
use nsh_core::element::{computed, effect, element_ref, set_interval, watch_measure, watch_scroll};
use nsh_core::geometry::Point;
use settings::{ToolbarButton, ToolbarItem};
const PITCH: f32 = 32.;
const PAD: f32 = 4.;

#[derive(Clone, Copy, Default, PartialEq)]
struct Viewport {
    left: f32,
    top: f32,
    width: f32,
    scroll: f32,
    max_scroll: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct Drag {
    // Palette items temporarily occupy an extra slot after the row.
    from: usize,
    x: f32,
    y: f32,
}

#[derive(Clone, Copy, Default, PartialEq)]
struct Palette {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
}

impl Palette {
    fn contains(self, d: Drag) -> bool {
        (0.0..self.width).contains(&(d.x - self.left))
            && (0.0..self.height).contains(&(d.y - self.top))
    }
}

impl Drag {
    fn offset(self, target: Option<Reorder>, i: usize) -> f32 {
        // Keep the responder mounted at its press location even while the
        // other tiles close the gap behind an icon dragged out of the strip.
        match target {
            Some(order) => order.offset(i),
            None if i > self.from => -PITCH,
            None => 0.,
        }
    }
}

impl Viewport {
    fn local_x(self, drag: Drag) -> Option<f32> {
        let x = drag.x - self.left;
        ((0.0..self.width).contains(&x) && (0.0..PITCH + 2. * PAD).contains(&(drag.y - self.top)))
            .then_some(x)
    }

    fn target(self, drag: Drag, len: usize) -> Option<Reorder> {
        let x = self.local_x(drag)? + self.scroll - PAD;
        // New items go between buttons. Existing items swap at tile edges.
        let to = if drag.from == len {
            ((x / PITCH).round() as usize).min(len)
        } else {
            ((x / PITCH) as usize).min(len.saturating_sub(1))
        };
        Some(Reorder {
            from: drag.from,
            to,
        })
    }

    fn step(self, drag: Drag) -> f32 {
        let Some(x) = self.local_x(drag) else {
            return 0.;
        };
        let edge = PITCH.min(self.width / 2.);
        if x < edge && self.scroll > 0. {
            -6.
        } else if x >= self.width - edge && self.scroll < self.max_scroll {
            6.
        } else {
            0.
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Reorder {
    from: usize,
    to: usize,
}
impl Reorder {
    fn offset(self, i: usize) -> f32 {
        if i == self.from {
            (self.to as f32 - self.from as f32) * PITCH
        } else if i > self.from && i <= self.to {
            -PITCH
        } else if i >= self.to && i < self.from {
            PITCH
        } else {
            0.
        }
    }
}

fn save(editor: &Editor, items: &[ToolbarItem]) {
    let values = items
        .iter()
        .map(|i| toml::Value::String(i.id().into_owned()))
        .collect();
    editor.set("toolbar.items", toml::Value::Array(values));
    if editor.status.get().is_empty() {
        editor.revision.update(|n| *n += 1);
    }
}
fn label(item: &ToolbarItem) -> String {
    match item {
        ToolbarItem::Button(b) => ui::toolbar::meta_for(*b)
            .map(|m| m.label().into_owned())
            .unwrap_or_else(|| b.id().to_owned()),
        ToolbarItem::Separator => tr("settings.toolbar_page.separator"),
        ToolbarItem::Custom(id) => id.clone(),
    }
}

fn tile(item: &ToolbarItem, p: &SettingsSurfaces) -> impl IntoElement {
    let v = view()
        .size(px(PITCH))
        .flex_shrink_0()
        .justify_center()
        .items_center();
    match item {
        ToolbarItem::Button(b) => {
            let svg = ui::toolbar::icon(*b).replace(
                "currentColor",
                &format!("#{:06x}", theme::c().toolbar_text >> 8),
            );
            v.child(image(ImageSrc::svg_markup(&svg)).size(px(18.)))
        }
        ToolbarItem::Separator => v.child(view().h(px(16.)).w(px(1.)).bg(p.muted)),
        ToolbarItem::Custom(_) => v.child(icon("settings", 16.)),
    }
}

pub(super) fn layout(e: &Editor, all: &toml::Table, p: &SettingsSurfaces) -> Result<AnyElement> {
    let items = field(all, "toolbar.items")
        .and_then(toml::Value::as_array)
        .context("toolbar.items")?
        .iter()
        .filter_map(|v| ToolbarItem::from_id(v.as_str()?))
        .collect::<Vec<_>>();
    let mut strip = nsh_base::toolbar()
        .flex_row()
        .items_center()
        .p(px(PAD))
        .rounded(px(12.))
        .bg(p.well_bg);
    let scroller = element_ref();
    let viewport = signal(Viewport::default());
    watch_measure(
        move || scroller.node(),
        move |m, _| {
            viewport.update(|v| {
                v.left = m.page.x.0;
                v.top = m.page.y.0;
                v.width = m.frame.size.width.0;
            })
        },
    );
    watch_scroll(
        move || scroller.node(),
        move |e| {
            viewport.update(|v| {
                v.scroll = e.offset.x.0;
                v.max_scroll = (e.content_size.width.0 - e.size.width.0).max(0.);
            })
        },
    );
    let count = items.len();
    let drag = signal(None::<Drag>);
    let held = signal(None::<ToolbarItem>);
    let grab = signal((0_f32, 0_f32));
    let preview = computed(move || drag.get().and_then(|d| viewport.get().target(d, count)));
    // Only run the timer while an edge can scroll. Observed offsets also
    // update the preview when the pointer is stationary.
    let step = computed(move || drag.get().map_or(0., |d| viewport.get().step(d)));
    effect(move || {
        let dx = step.get();
        if dx != 0. {
            let timer = set_interval(std::time::Duration::from_millis(16), move || {
                let v = viewport.get_untracked();
                let x = (v.scroll + dx).clamp(0., v.max_scroll);
                scroller.scroll_to(Point::new(px(x), px(0.)), false);
            });
            nsh_core::element::cleanup(move || timer.cancel());
        }
    });
    let highlight = p.selected_card_bg;
    let animate = motion_enabled(all);
    let palette_ref = element_ref();
    let area = signal(Palette::default());
    watch_measure(
        move || palette_ref.node(),
        move |m, _| {
            area.set(Palette {
                left: m.page.x.0,
                top: m.page.y.0,
                width: m.frame.size.width.0,
                height: m.frame.size.height.0,
            });
        },
    );
    // Saving rebuilds the page under a stationary pointer. NSH may not
    // deliver another enter event until the pointer leaves the palette.
    let hover = e.palette_hover;
    let over = computed(move || match drag.get() {
        Some(d) => area.get().contains(d),
        None => hover.get(),
    });
    let progress = signal(if hover.get_untracked() { 1_f32 } else { 0. });
    effect(move || {
        let end = if over.get() { 1. } else { 0. };
        let start = progress.get_untracked();
        if !animate || start == end {
            progress.set(end);
            return;
        }
        let task = spawn(async move {
            let begin = next_frame().await;
            loop {
                let now = next_frame().await;
                let t = (now.saturating_duration_since(begin).as_secs_f32() * 1000.
                    / capsule::ENTER_MS)
                    .min(1.);
                progress.set(end + (start - end) * (1. - t).powi(3));
                if t >= 1. {
                    break;
                }
            }
        });
        nsh_core::element::cleanup(move || task.cancel());
    });
    let clear = move || {
        drag.set(None);
        held.set(None);
    };
    let source = |item: &ToolbarItem, from: Option<usize>| {
        let editor = e.clone();
        let row = items.clone();
        let insert = item.clone();
        let icon = item.clone();
        let sample = move |event: &ResponderEvent| Drag {
            from: from.unwrap_or(count),
            x: event.page.x.0,
            y: event.page.y.0,
        };
        view()
            .h(px(PITCH))
            .group()
            .when(animate, |v| {
                v.transition_colors().duration(capsule::HOVER_MS).ease_out()
            })
            .active(|s| s.opacity(0.72))
            .label(label(item))
            .flex_row()
            .items_center()
            .rounded(px(8.))
            .hover({
                let color = p.pill_hover;
                move |s| s.bg(color)
            })
            .cursor_pointer()
            .flex_shrink_0()
            .pointer_events(PointerEvents::BoxOnly)
            .claim_touches(TouchClaim::on_move().ask(move |r: &ClaimRequest| {
                let delta = r.event.gesture.delta;
                if delta.x.0.abs().max(delta.y.0.abs()) >= 4. {
                    // The grant resets gesture.delta. Preserve the press point
                    // before then so an off-center grab never snaps to center.
                    grab.set((
                        (r.event.location.x.0 - delta.x.0).min(PITCH),
                        r.event.location.y.0 - delta.y.0,
                    ));
                    r.claim();
                }
            }))
            .keep_touches(true)
            .on_responder_grant(move |event: &ResponderEvent| {
                held.set(Some(icon.clone()));
                drag.set(Some(sample(event)));
            })
            .on_responder_move(move |event: &ResponderEvent| drag.set(Some(sample(event))))
            .on_responder_terminate(move |_: &ResponderEvent| clear())
            .on_responder_release(move |event: &ResponderEvent| {
                let d = sample(event);
                let target = viewport.get_untracked().target(d, count);
                let in_palette = area.get_untracked().contains(d);
                hover.set(in_palette);
                clear();
                if let Some(drop) = target
                    && from != Some(drop.to)
                {
                    save(
                        &editor,
                        &Settings::apply_drop(insert.clone(), &row, drop.to, from),
                    );
                } else if let Some(index) = from
                    && in_palette
                {
                    let mut after = row.clone();
                    after.remove(index);
                    save(&editor, &after);
                }
            })
    };
    for (i, item) in items.iter().enumerate() {
        let remove = e.clone();
        let mut after = items.clone();
        after.remove(i);
        strip = strip.child(
            source(item, Some(i))
                .w(px(PITCH))
                .tooltip(
                    view()
                        .p_2()
                        .rounded(px(8.))
                        .bg(p.well_bg)
                        .opacity(move || if drag.get().is_some() { 0_f32 } else { 1. })
                        .child(text(label(item)).text_color(p.sidebar_text).text_sm()),
                )
                .on_press(move |_: &()| save(&remove, &after))
                .child(
                    view()
                        .translate_x(move || {
                            px(drag.get().map_or(0., |d| d.offset(preview.get(), i)))
                        })
                        .when(animate, |v| {
                            v.transition_transform()
                                .duration(move || {
                                    if drag.get().is_some_and(|d| d.from != i) {
                                        crate::capsule::REORDER_MS
                                    } else {
                                        0.
                                    }
                                })
                                .ease_out()
                        })
                        .rounded(px(8.))
                        .bg(move || {
                            if preview.get().is_some_and(|d| d.from == i) {
                                highlight
                            } else {
                                highlight.opacity(0.)
                            }
                        })
                        .child(
                            view()
                                .when(animate, capsule::press_child)
                                .opacity(move || {
                                    if drag.get().is_some_and(|d| d.from == i) {
                                        0_f32
                                    } else {
                                        1.
                                    }
                                })
                                .child(tile(item, p)),
                        ),
                ),
        );
    }
    strip = strip.child(
        view()
            .flex_shrink_0()
            .w(move || {
                px(if preview.get().is_some_and(|d| d.from == count) {
                    PITCH
                } else {
                    0.
                })
            })
            .h(px(PITCH))
            .translate_x(move || px(preview.get().map_or(0., |d| d.offset(count))))
            .rounded(px(8.))
            .bg(move || {
                if preview.get().is_some_and(|d| d.from == count) {
                    highlight
                } else {
                    highlight.opacity(0.)
                }
            }),
    );
    // A root overlay escapes both scroll clips. Only the gap tracks slots;
    // this icon follows page coordinates without easing or scroll offsets.
    let colors = p.clone();
    let floating = dynamic(move || {
        let Some(item) = held.get() else {
            return view().into_element();
        };
        let (dx, dy) = grab.get_untracked();
        nsh_core::element::overlay()
            .absolute()
            .left_0()
            .top_0()
            .pointer_events(PointerEvents::None)
            .size(px(PITCH))
            .translate_x(move || px(drag.get().map_or(0., |d| d.x - dx)))
            .translate_y(move || px(drag.get().map_or(0., |d| d.y - dy)))
            .rounded(px(8.))
            .bg(colors.card_bg)
            .shadow(colors.card_shadow.clone())
            .child(tile(&item, &colors))
            .into_element()
    });
    let mut palette = view().flex_row().flex_wrap().gap_1();
    for item in ToolbarButton::ALL
        .into_iter()
        .map(ToolbarItem::Button)
        .chain([ToolbarItem::Separator])
    {
        if item != ToolbarItem::Separator && items.contains(&item) {
            continue;
        }
        let editor = e.clone();
        let mut more = items.clone();
        more.push(item.clone());
        palette = palette.child(
            source(&item, None)
                .child(
                    view()
                        .when(animate, capsule::press_child)
                        .child(tile(&item, p)),
                )
                .child(
                    view()
                        .overflow_hidden()
                        .max_w(move || px(160. * progress.get()))
                        .opacity(move || progress.get())
                        .flex_row()
                        .child(
                            text(label(&item))
                                .text_sm()
                                .text_color(p.sidebar_text)
                                .flex_shrink_0()
                                .pr_2(),
                        ),
                )
                .on_press(move |_: &()| save(&editor, &more)),
        );
    }
    let reset = e.clone();
    Ok(view()
        .gap_2()
        .child(
            view()
                .flex_row()
                .items_center()
                .child(
                    text(tr("settings.toolbar_page.group.current"))
                        .text_xs()
                        .text_color(p.muted)
                        .flex_1(),
                )
                .child(button(tr("settings.toolbar_page.reset"), move || {
                    save(&reset, &settings::DEFAULT_ROW)
                })),
        )
        .child(
            view()
                .bg(p.card_bg)
                .rounded(px(16.))
                .p_3()
                .gap_2()
                .shadow(p.card_shadow.clone())
                .child(scroll().horizontal().element_ref(&scroller).child(strip))
                .child(
                    text(tr("settings.toolbar_page.hint"))
                        .text_xs()
                        .text_color(p.muted),
                )
                .child(
                    view()
                        .element_ref(&palette_ref)
                        .on_mouse_enter(move |_: &MouseEvent| hover.set(true))
                        .on_mouse_move(move |_: &MouseEvent| hover.set(true))
                        .on_mouse_leave(move |_: &MouseEvent| hover.set(false))
                        .gap_2()
                        .p_2()
                        .rounded(px(12.))
                        .bg(move || {
                            if over.get() {
                                highlight
                            } else {
                                highlight.opacity(0.)
                            }
                        })
                        .child(
                            text(tr("settings.toolbar_page.group.palette"))
                                .text_sm()
                                .text_color(p.sidebar_text),
                        )
                        .child(palette),
                ),
        )
        .child(floating)
        .into_element())
}
pub(super) fn swatches(e: &Editor, all: &toml::Table, p: &SettingsSurfaces) -> Result<AnyElement> {
    let colors = field(all, "toolbar.colors")
        .and_then(toml::Value::as_array)
        .context("toolbar.colors")?;
    let mut row = view()
        .flex_row()
        .items_center()
        .gap_2()
        .bg(p.card_bg)
        .rounded(px(16.))
        .p_4()
        .child(
            text(tr("settings.annotation.palette.title"))
                .text_sm()
                .text_color(p.sidebar_text)
                .flex_1(),
        );
    for (i, c) in colors.iter().enumerate() {
        let value = swatch_color(c)?;
        let editor = e.clone();
        row = row.child(color_button(value, move |s| {
            editor.commit(
                |doc| {
                    let t = toml::from_str::<toml::Table>(&doc.sections[PAGE_CAPTURE])?;
                    let mut values = field(&t, "toolbar.colors")
                        .and_then(toml::Value::as_array)
                        .context("toolbar.colors")?
                        .clone();
                    *values.get_mut(i).context("color index")? = toml::Value::String(s);
                    doc.set_value(PAGE_CAPTURE, "toolbar.colors", toml::Value::Array(values))
                },
                true,
            )
        }));
    }
    Ok(row.into_element())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swatch_preview_accepts_picker_and_settings_hex_formats() {
        for raw in ["#45a8ff", "#45A8FFFF"] {
            assert_eq!(swatch_color(&toml::Value::from(raw)).unwrap(), 0x45a8ffff);
        }
        for raw in ["#45a8ff00", "bad"] {
            assert!(swatch_color(&toml::Value::from(raw)).is_err());
        }
    }

    #[test]
    fn leaving_the_strip_closes_only_the_lifted_slot() {
        let drag = Drag {
            from: 1,
            x: 70.,
            y: 90.,
        };
        assert_eq!(drag.offset(None, 0), 0.);
        for i in 2..5 {
            assert_eq!(drag.offset(None, i), -PITCH);
        }
        let back = Some(Reorder { from: 1, to: 1 });
        for i in 0..5 {
            assert_eq!(drag.offset(back, i), 0.);
            assert_eq!(Drag { from: 5, ..drag }.offset(None, i), 0.);
        }
    }

    #[test]
    fn palette_includes_heading_and_wrapped_rows_but_excludes_outer_edges() {
        let area = Palette {
            left: 30.,
            top: 80.,
            width: 210.,
            height: 128.,
        };
        let hit = |x, y| area.contains(Drag { from: 0, x, y });
        assert!(hit(30., 80.));
        assert!(hit(239., 207.));
        assert!(!hit(240., 207.));
        assert!(!hit(40., 208.));
        assert!(!hit(29., 90.));
        assert!(!hit(40., 79.));
    }

    #[test]
    fn palette_inserts_between_buttons_and_at_both_ends() {
        let v = Viewport {
            left: 100.,
            top: 30.,
            width: 200.,
            ..Default::default()
        };
        let row = [
            ToolbarItem::Button(ToolbarButton::Line),
            ToolbarItem::Separator,
        ];
        for (x, slot) in [
            (101., 0),
            (119., 0),
            (121., 1),
            (136., 1),
            (168., 2),
            (299., 2),
        ] {
            let drag = Drag {
                from: row.len(),
                x,
                y: 45.,
            };
            let target = v.target(drag, row.len()).unwrap();
            assert_eq!(target.to, slot);
            let result = Settings::apply_drop(ToolbarItem::Separator, &row, target.to, None);
            assert_eq!(result.len(), 3);
            assert_eq!(result[slot], ToolbarItem::Separator);
            for i in 0..=row.len() {
                let expected = if i == row.len() {
                    slot
                } else {
                    i + usize::from(i >= slot)
                };
                assert_eq!(i as f32 * PITCH + target.offset(i), expected as f32 * PITCH);
            }
        }
        let empty = Drag {
            from: 0,
            x: 120.,
            y: 45.,
        };
        assert_eq!(v.target(empty, 0).unwrap().to, 0);
    }

    #[test]
    fn edge_scroll_retargets_a_stationary_pointer_and_stops_at_bounds() {
        let mut v = Viewport {
            left: 100.,
            top: 20.,
            width: 104.,
            max_scroll: 64.,
            ..Default::default()
        };
        let right = Drag {
            from: 0,
            x: 198.,
            y: 40.,
        };
        let left = Drag { x: 105., ..right };
        assert_eq!(v.step(left), 0.);
        assert!(v.step(right) > 0.);
        assert_eq!(v.target(right, 5).unwrap().to, 2);
        v.scroll = v.max_scroll;
        assert_eq!(v.target(right, 5).unwrap().to, 4);
        assert_eq!(v.step(right), 0.);
        assert!(v.step(left) < 0.);
        assert_eq!(v.step(Drag { x: 150., ..right }), 0.);
        for outside in [Drag { x: 204., ..right }, Drag { y: 61., ..left }] {
            assert_eq!(v.step(outside), 0.);
            assert!(v.target(outside, 5).is_none());
        }
    }

    #[test]
    fn reorder_preview_matches_commit_and_cancels_outside_the_row() {
        let viewport = Viewport {
            width: 160.,
            ..Default::default()
        };
        for from in 0..5 {
            for to in 0..5 {
                let x = PAD + (to as f32 + 0.5) * PITCH;
                let reorder = viewport.target(Drag { from, x, y: 16. }, 5).unwrap();
                let mut order = [0, 1, 2, 3, 4].to_vec();
                let button = order.remove(from);
                order.insert(to, button);
                for (slot, index) in order.into_iter().enumerate() {
                    assert_eq!(
                        index as f32 * PITCH + reorder.offset(index),
                        slot as f32 * PITCH
                    );
                }
            }
        }
        for (x, y) in [(-1., 10.), (160., 10.), (64., -1.), (64., 40.)] {
            assert!(viewport.target(Drag { from: 0, x, y }, 5).is_none());
        }
    }
}

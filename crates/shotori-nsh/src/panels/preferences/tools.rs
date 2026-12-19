//! Reuse the settings model's drop policy. NSH owns the pointer grab.
use super::*;
use settings::{ToolbarButton, ToolbarItem};
const PITCH: f32 = 32.;
#[derive(Clone, Copy, PartialEq)]
struct Reorder {
    from: usize,
    to: usize,
}
impl Reorder {
    fn at(from: usize, len: usize, x: f32, y: f32) -> Option<Self> {
        // The responder stays on its original tile. Only its child moves.
        let column = from as f32 + x / PITCH;
        if !(0.0..len as f32).contains(&column) || !(0.0..PITCH).contains(&y) {
            return None;
        }
        Some(Self {
            from,
            to: column.floor() as usize,
        })
    }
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
fn tile(item: &ToolbarItem, p: &SettingsSurfaces) -> impl IntoElement {
    let mut v = view()
        .size(px(PITCH))
        .justify_center()
        .items_center()
        .rounded(px(8.));
    let hint = match item {
        ToolbarItem::Button(b) => {
            let svg = ui::toolbar::icon(*b).replace(
                "currentColor",
                &format!("#{:06x}", theme::c().toolbar_text >> 8),
            );
            v = v.child(image(ImageSrc::svg_markup(&svg)).size(px(18.)));
            ui::toolbar::meta_for(*b)
                .map(|m| m.label().into_owned())
                .unwrap_or_default()
        }
        ToolbarItem::Separator => {
            v = v.child(view().h(px(16.)).w(px(1.)).bg(p.muted));
            tr("settings.toolbar_page.separator")
        }
        ToolbarItem::Custom(id) => {
            v = v.child(icon("settings", 16.));
            id.clone()
        }
    };
    let hover = p.pill_hover;
    v.hover(move |s| s.bg(hover)).tooltip(
        view()
            .p_2()
            .rounded(px(8.))
            .bg(p.well_bg)
            .child(text(hint).text_color(p.sidebar_text).text_sm()),
    )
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
        .p_1()
        .rounded(px(12.))
        .bg(p.well_bg);
    let preview = signal(None::<Reorder>);
    let count = items.len();
    let highlight = p.selected_card_bg;
    let animate = motion_enabled(all);
    let origin = signal((0_f32, 0_f32));
    for (i, item) in items.iter().enumerate() {
        let editor = e.clone();
        let remove = e.clone();
        let row = items.clone();
        let mut after = items.clone();
        after.remove(i);
        let target = move |event: &ResponderEvent| {
            let (left, top) = origin.get_untracked();
            Reorder::at(i, count, event.page.x.0 - left, event.page.y.0 - top)
        };
        let update = move |event: &ResponderEvent| preview.set(target(event));
        strip = strip.child(
            view()
                .size(px(PITCH))
                .flex_shrink_0()
                .pointer_events(PointerEvents::BoxOnly)
                .claim_touches(TouchClaim::on_move().ask(move |r: &ClaimRequest| {
                    let delta = r.event.gesture.delta;
                    if delta.x.0.abs().max(delta.y.0.abs()) >= 4. {
                        // Child-local coordinates move with the animated icon.
                        // Freeze the hit box before previewing any displacement.
                        origin.set((
                            r.event.page.x.0 - r.event.location.x.0,
                            r.event.page.y.0 - r.event.location.y.0,
                        ));
                        r.claim();
                    }
                }))
                .keep_touches(true)
                .on_responder_grant(update)
                .on_responder_move(update)
                .on_responder_terminate(move |_: &ResponderEvent| preview.set(None))
                .on_responder_release(move |event: &ResponderEvent| {
                    preview.set(None);
                    if let Some(drop) = target(event)
                        && drop.to != i
                    {
                        save(
                            &editor,
                            &Settings::apply_drop(row[i].clone(), &row, drop.to, Some(i)),
                        );
                    }
                })
                .on_press(move |_: &()| save(&remove, &after))
                .child(
                    view()
                        .translate_x(move || px(preview.get().map_or(0., |d| d.offset(i))))
                        .when(animate, |v| {
                            v.transition_transform()
                                .duration(move || {
                                    if preview.get().is_some_and(|d| d.from != i) {
                                        105_f32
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
                        .child(tile(item, p)),
                ),
        );
    }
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
            nsh_base::button()
                .child(tile(&item, p))
                .on_press(move || save(&editor, &more)),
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
                .child(scroll().horizontal().child(strip))
                .child(
                    text(tr("settings.toolbar_page.hint"))
                        .text_xs()
                        .text_color(p.muted),
                )
                .child(
                    text(tr("settings.toolbar_page.group.palette"))
                        .text_sm()
                        .text_color(p.sidebar_text),
                )
                .child(palette),
        )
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
                    let t = toml::from_str::<toml::Table>(&doc.sections[1])?;
                    let mut values = field(&t, "toolbar.colors")
                        .and_then(toml::Value::as_array)
                        .context("toolbar.colors")?
                        .clone();
                    *values.get_mut(i).context("color index")? = toml::Value::String(s);
                    doc.set_value(1, "toolbar.colors", toml::Value::Array(values))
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
    fn reorder_preview_matches_commit_and_cancels_outside_the_row() {
        for from in 0..5 {
            for to in 0..5 {
                let delta = to as f32 - from as f32;
                let reorder = Reorder::at(from, 5, (delta + 0.5) * PITCH, 16.).unwrap();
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
        for (x, y) in [(-1., 10.), (160., 10.), (64., -1.), (64., 32.)] {
            assert!(Reorder::at(0, 5, x, y).is_none());
        }
    }
}

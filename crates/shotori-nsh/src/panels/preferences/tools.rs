//! Reuse the settings model's drop policy. NSH owns the pointer grab.
use super::*;
use settings::{ToolbarButton, ToolbarItem};
const PITCH: f32 = 32.;
fn save(editor: &Editor, items: &[ToolbarItem]) {
    let values = items
        .iter()
        .map(|i| toml::Value::String(i.id().into_owned()))
        .collect();
    editor.set("toolbar.items", toml::Value::Array(values));
    editor.revision.update(|n| *n += 1);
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
    for (i, item) in items.iter().enumerate() {
        let editor = e.clone();
        let remove = e.clone();
        let row = items.clone();
        let mut after = items.clone();
        after.remove(i);
        strip = strip.child(
            view()
                .on_pan_end(move |event: &PanEvent| {
                    if event.cancelled {
                        return;
                    }
                    let slot =
                        i.saturating_add_signed((event.translation.x.0 / PITCH).round() as isize);
                    save(
                        &editor,
                        &Settings::apply_drop(row[i].clone(), &row, slot, Some(i)),
                    );
                })
                .on_press(move |_: &()| save(&remove, &after))
                .child(tile(item, p)),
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
        let value = u32::from_str_radix(c.as_str().context("color")?.trim_start_matches('#'), 16)?;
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

//! Capsule controls on NSH base primitives.
use super::motion as feedback;
use super::*;
use crate::capsule;
use feedback::is_tool;
use nsh_base::{SliderValue, slider, toolbar, toolbar_separator};
use ui::theme;

pub(crate) use capsule::shadow;

pub(super) fn post(sender: &async_channel::Sender<Action>, a: Action) {
    if let Err(e) = sender.try_send(a) {
        eprintln!("[shotori] toolbar closed: {e}");
    }
}

use nsh_core::element::desktop::{MenuItem, popup_menu};

fn font_menu(current: &Option<String>, sender: &async_channel::Sender<Action>) -> Vec<MenuItem> {
    let names = annotation::text::families();
    std::iter::once(None)
        .chain(names.iter().map(Some))
        .map(|name| {
            let label = name
                .cloned()
                .unwrap_or_else(|| i18n::t!("toolbar.text_font_default").into_owned());
            let tx = sender.clone();
            let selected = current.as_ref() == name;
            let font = name.cloned();
            MenuItem::new(label)
                .checked(selected)
                .on_select(move || post(&tx, Action::Edit(options::Edit::Font(font.clone()))))
        })
        .collect()
}

fn menu_entries(items: &[Item], sender: &async_channel::Sender<Action>) -> Vec<MenuItem> {
    let mut entries = Vec::new();
    let mut separate = false;
    for item in items {
        if item.paint == Paint::Separator {
            separate = !entries.is_empty();
            continue;
        }
        if separate {
            entries.push(MenuItem::separator());
            separate = false;
        }
        let label = match &item.paint {
            Paint::Label(s) if item.hint.is_empty() => s,
            _ => &item.hint,
        };
        let mut entry = match &item.action {
            Action::Menu(_) => MenuItem::submenu(label, menu_entries(&item.options, sender)),
            Action::Fonts(current) => MenuItem::submenu(label, font_menu(current, sender)),
            action => {
                let tx = sender.clone();
                let action = action.clone();
                let entry = MenuItem::new(label).on_select(move || post(&tx, action.clone()));
                if item.active || matches!(item.paint, Paint::Label(_)) {
                    entry.checked(item.active)
                } else {
                    entry
                }
            }
        };
        let icon = match &item.paint {
            Paint::Svg(svg) if !svg.is_empty() => Some(*svg),
            Paint::Custom(svg) => Some(svg.as_ref()),
            _ => None,
        };
        if let Some(svg) = icon {
            entry = entry.icon(ImageSrc::svg_markup(svg));
        }
        entries.push(entry);
    }
    entries
}

// A selection can rebuild the toolbar and cancel its task before the OS
// sends the close notification. Always return input to the editor.
struct MenuGuard(async_channel::Sender<Action>);

impl Drop for MenuGuard {
    fn drop(&mut self) {
        if !self.0.is_closed() {
            post(&self.0, Action::NativeMenu(false));
        }
    }
}

fn press(sender: &async_channel::Sender<Action>, action: &Action, options: &[Item]) {
    let menu = match action {
        Action::Fonts(current) => font_menu(current, sender),
        Action::Menu(_) if !options.is_empty() => menu_entries(options, sender),
        _ => return post(sender, action.clone()),
    };
    post(sender, Action::NativeMenu(true));
    let guard = MenuGuard(sender.clone());
    let closed = popup_menu(menu);
    spawn(async move {
        closed.await;
        drop(guard);
    });
}

fn size_control(
    param: Param,
    value: f32,
    min: f32,
    max: f32,
    hint: String,
    sender: async_channel::Sender<Action>,
) -> impl IntoElement {
    const TRACK_W: f32 = 108.;
    const THUMB_SIZE: f32 = 14.;
    let t = crate::appearance::current();
    let thumb_fill = if t.is_dark() { 0xDBDDE4FF } else { 0xFAFBFDFF };
    let thumb_border = if t.is_dark() { 0x0000002E } else { 0x00000020 };
    let display = signal(value);
    let change = sender.clone();
    view()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .child(
            slider()
                .min(min as f64)
                .max(max as f64)
                .step(1.)
                .default_value(SliderValue::Single(value as f64))
                .accessibility_label(hint)
                .track_style(|s| s.w(px(TRACK_W)).h(px(20.)).justify_center())
                .indicator_style(move |s| {
                    s.h(px(4.))
                        .rounded(px(2.))
                        .bg(rgba(theme::alpha(t.toolbar_border, 0x99)))
                })
                .range_style(move |s| s.bg(rgba(t.accent)).rounded(px(2.)))
                .thumb_style(move |s| {
                    s.size(px(THUMB_SIZE))
                        .rounded(px(7.))
                        .bg(rgba(thumb_fill))
                        .border_1()
                        .border_color(rgba(thumb_border))
                        .shadow([shadow(1., 2., 0., 0x0000002B)])
                })
                .on_change(move |v: &SliderValue| {
                    display.set(v.start() as f32);
                    post(&change, Action::Value(param, v.start() as f32, false));
                })
                .on_change_end(move |v: &SliderValue| {
                    post(&sender, Action::Value(param, v.start() as f32, true))
                }),
        )
        .child(
            text(move || format!("{:.0}", display.get()))
                .text_size(px(capsule::LABEL))
                .text_color(rgba(t.toolbar_text)),
        )
}

/// The pointer-transparent backing belongs below both command and tab labels.
pub(super) fn marker() -> nsh_core::element::View {
    let t = crate::appearance::current();
    view()
        .absolute()
        .pointer_events(PointerEvents::None)
        .h(px(BTN_SIZE))
        .rounded(px(capsule::CONTROL_RADIUS))
        .bg(rgba(theme::alpha(
            t.accent,
            if t.is_dark() { 0x3D } else { 0x29 },
        )))
        .items_center()
        .justify_end()
        .pb(px(2.))
        .child(
            view()
                .w(px(12.))
                .h(px(2.))
                .rounded(px(1.))
                .bg(rgba(t.accent)),
        )
}

#[derive(Clone, Copy, PartialEq)]
struct Picker {
    slot: usize,
    color: u32,
    panel: usize,
    size: [f32; 2],
}

impl Content {
    // The picker is always the last panel and owns no toolbar cells. Split
    // before comparing row content so opening it keeps pressure, focus and
    // in-flight marker travel in the toolbar underneath.
    fn take_picker(&mut self) -> Option<Picker> {
        let (slot, color) = self.picker.take()?;
        let size = self.sizes.pop()?;
        Some(Picker {
            slot,
            color,
            panel: self.sizes.len(),
            size,
        })
    }
}

// Each row clamps independently. Move it without rebuilding its controls.
#[derive(Clone, Copy)]
pub(crate) struct Mounted {
    origins: Signal<Vec<[f32; 2]>>,
    content: Signal<Option<Content>>,
    picker: Signal<Option<Picker>>,
}

impl Mounted {
    pub(crate) fn new() -> Self {
        Self {
            origins: signal(Vec::new()),
            content: signal(None),
            picker: signal(None),
        }
    }

    pub(crate) fn update(self, bar: Option<Bar>) {
        let mut content = bar.map(|bar| {
            self.origins.set(bar.origins);
            bar.content
        });
        let picker = content.as_mut().and_then(Content::take_picker);
        self.content.set(content);
        self.picker.set(picker);
    }

    pub(crate) fn view(self) -> impl IntoElement {
        // Content changes remount the row. Compare visible layouts here so
        // slider updates and origin-only drags never replay the entrance.
        let last = std::cell::Cell::new(feedback::Layout::default());
        let rows = dynamic(move || {
            let content = self.content.get();
            let layout = content
                .as_ref()
                .map(feedback::Layout::read)
                .unwrap_or_default();
            let previous = last.replace(layout);
            content.map(|c| c.render(self, previous, layout).into_element())
        });
        let picker = dynamic(move || {
            let Picker {
                slot,
                color,
                panel,
                size: [w, h],
            } = self.picker.get()?;
            let sender = self
                .content
                .with_untracked(|c| c.as_ref()?.sender.clone())?;
            let origin = move || {
                self.origins
                    .with(|rows| rows.get(panel).copied().unwrap_or_default())
            };
            Some(
                view()
                    .absolute()
                    .left(move || px(origin()[0]))
                    .top(move || px(origin()[1]))
                    .when(capsule::enabled(), |v| {
                        v.bind_motion(&motion().entering(capsule::enter()))
                    })
                    .child(picker::view_picker(slot, color, sender, w, h)),
            )
        });
        view().absolute().inset_0().child(rows).child(picker)
    }
}

impl Content {
    fn render(
        &self,
        mounted: Mounted,
        previous: feedback::Layout,
        layout: feedback::Layout,
    ) -> impl IntoElement {
        let animate = capsule::enabled();
        let t = crate::appearance::current();
        let mut root = view().absolute().left_0().top_0().w_full().h_full();
        let Some(sender) = &self.sender else {
            return root;
        };
        for (index, &[w, h]) in self.sizes.iter().enumerate() {
            let entering = animate && layout.enters(previous, index);
            let origin = move || {
                mounted
                    .origins
                    .with(|rows| rows.get(index).copied().unwrap_or_default())
            };
            let panel = capsule::surface(toolbar())
                .when(entering, |v| {
                    v.bind_motion(&motion().entering(capsule::enter()))
                })
                .cursor(Cursor::Default)
                .absolute()
                .left(move || px(origin()[0]))
                .top(move || px(origin()[1]))
                .w(px(w))
                .h(px(h));
            let mut panel = panel.when(cfg!(target_os = "macos"), |s| {
                let native = theme::native_material();
                s.when(native, |v| v.border_color(rgba(0)).shadow_none())
                    .bg(rgba(t.capsule_surface()).opacity(if native { 0.10 } else { 0.72 }))
                    .backdrop_blur(px(14.))
                    .glass_effect(nsh_core::GlassEffect::Regular)
            });
            // A translucent marker keeps every passing glyph readable.
            if index == 0 {
                for (cell, action) in self.cells.iter().zip(&self.actions) {
                    if !is_tool(cell, action) {
                        continue;
                    }
                    let marker = marker()
                        .left(px(cell.x - 1.))
                        .top(px(cell.y - 1.))
                        .w(px(cell.w));
                    let marker = if animate && let Some(dx) = layout.offset(previous) {
                        marker.bind_motion(&motion().entering(capsule::slide(dx)))
                    } else {
                        marker
                    };
                    panel = panel.child(marker);
                }
            }
            let mut swatch_ring = None;
            for (cell, action) in self
                .cells
                .iter()
                .zip(&self.actions)
                .filter(|(c, _)| c.panel == index)
            {
                let outer = view()
                    .absolute()
                    .left(px(cell.x - 1.))
                    .top(px(cell.y - 1.))
                    .w(px(cell.w))
                    .h(px(BTN_SIZE))
                    .items_center()
                    .justify_center();
                let tx = sender.clone();
                let event = action.clone();
                let active = cell.active;
                let marked = is_tool(cell, action);
                let style = if marked {
                    capsule::ButtonStyle::Marked
                } else if active {
                    capsule::ButtonStyle::Solid {
                        selected: !matches!(action, Action::Command(id) if id == "finish_pin"),
                    }
                } else {
                    capsule::ButtonStyle::Plain
                };
                let tint = style.ink();
                let child = match &cell.paint {
                    Paint::Separator => toolbar_separator()
                        .w(px(1.))
                        .h(px(20.))
                        .rounded(px(1.))
                        .bg(rgba(t.capsule_border()))
                        .into_element(),
                    Paint::Grip => view()
                        .cursor(Cursor::Grab)
                        .w(px(3.5))
                        .h(px(16.))
                        .rounded(px(2.))
                        .bg(rgba(theme::alpha(t.toolbar_text, 0x3D)))
                        .into_element(),
                    Paint::Slider(v, _) => {
                        let Action::Slider(p, min, max) = *action else {
                            continue;
                        };
                        size_control(p, *v, min, max, cell.hint.clone(), tx).into_element()
                    }
                    Paint::Label(label) if matches!(action, Action::None) => text(label.clone())
                        .text_size(px(capsule::LABEL))
                        .text_color(rgba(t.toolbar_text))
                        .max_w_full()
                        .truncate()
                        .into_element(),
                    Paint::Color(color) => {
                        if active {
                            // Paint last so the moving ring stays above every sample.
                            let ring = view()
                                .absolute()
                                .pointer_events(PointerEvents::None)
                                .left(px(cell.x - 1. + (cell.w - SWATCH_SIZE) / 2.))
                                .top(px(cell.y - 1. + (BTN_SIZE - SWATCH_SIZE) / 2.))
                                .size(px(SWATCH_SIZE))
                                .rounded(px(SWATCH_SIZE / 2.))
                                .border_2()
                                .border_color(rgba(t.accent));
                            swatch_ring = Some(
                                if animate && let Some(dx) = layout.swatch_offset(previous) {
                                    ring.bind_motion(&motion().entering(capsule::slide(dx)))
                                } else {
                                    ring
                                },
                            );
                        }
                        let sample = view()
                            .size(px(18.))
                            .rounded(px(9.))
                            .bg(rgba(*color))
                            .border_1()
                            .border_color(rgba(t.swatch_border));
                        capsule::pressable(animate, sample)
                            .accessibility_label(cell.hint.clone())
                            .selected(active)
                            .when(active, |v| {
                                v.has_popup(true)
                                    .expanded(move || Some(mounted.picker.get().is_some()))
                            })
                            .on_press(move || post(&tx, event.clone()))
                            .size(px(SWATCH_SIZE))
                            .rounded(px(SWATCH_SIZE / 2.))
                            .border_2()
                            .border_color(rgba(0))
                            .hover(move |s| {
                                s.border_color(rgba(if active {
                                    0
                                } else {
                                    theme::alpha(t.toolbar_text, 0x66)
                                }))
                            })
                            .tooltip(capsule::hint(cell.hint.clone()))
                            .into_element()
                    }
                    paint => {
                        // Inline SVG draws with the row on its first frame.
                        // An image node can clear the previous glyph before
                        // the native image loader has its replacement ready.
                        let svg_icon = |markup: &str| {
                            svg(ImageSrc::svg_markup(markup))
                                .text_color(rgba(tint))
                                .size(px(capsule::GLYPH))
                                .into_element()
                        };
                        let content = match paint {
                            Paint::Svg(svg) => svg_icon(svg),
                            Paint::Custom(svg) => svg_icon(svg),
                            Paint::Label(label) => text(label.clone())
                                .text_size(px(capsule::LABEL))
                                .text_color(rgba(tint))
                                .into_element(),
                            _ => continue,
                        };
                        let options = cell.options.clone();
                        let b = capsule::button(cell.hint.clone(), style, content)
                            .has_popup(matches!(event, Action::Menu(_) | Action::Fonts(_)))
                            .on_press(move || press(&tx, &event, &options))
                            .w_full()
                            .h_full();
                        if cell.hint.is_empty() {
                            b.into_element()
                        } else {
                            b.tooltip(capsule::hint(cell.hint.clone())).into_element()
                        }
                    }
                };
                panel = panel.child(outer.child(child));
            }
            if let Some(ring) = swatch_ring {
                panel = panel.child(ring);
            }
            root = root.child(panel);
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_icons_draw_on_the_first_frame_after_switching_tools() {
        use nsh_core::{ApproxTextEngine, Core, EventKind, EventPayload, MountItem, element::Root};

        #[component]
        fn ToolSwitch() -> impl IntoElement {
            let mounted = Mounted::new();
            let show = move |name| {
                let mut bar = Bar::default();
                bar.content.sender = Some(async_channel::unbounded().0);
                bar.panel(0., 0., 80., ROW_H);
                bar.push(Item::button(name, name.into(), false, Action::None), 8., 6.);
                mounted.update(Some(bar));
            };
            show("check");
            view()
                .flex_1()
                .on_key_down(move |_: &nsh_core::KeyEvent| show("x"))
                .child(mounted.view())
        }

        let mut core = Core::new(ApproxTextEngine, nsh_core::Size::new(px(100.), px(80.)));
        core.mount_root(&Root::new::<ToolSwitch>(|| ()));
        let first = core.commit().unwrap();
        let trigger = first
            .items
            .iter()
            .find_map(|item| match item {
                MountItem::Events { id, events } if events.contains(EventKind::KeyDown) => {
                    Some(*id)
                }
                _ => None,
            })
            .unwrap();
        assert!(core.component_event(
            trigger,
            EventKind::KeyDown,
            &EventPayload::Key(Default::default())
        ));
        let next = core.commit().unwrap();
        let icon = |batch: &nsh_core::MountBatch| {
            batch
                .items
                .iter()
                .find_map(|item| match item {
                    MountItem::Canvas { drawing, .. } if !drawing.ops.is_empty() => {
                        Some(drawing.clone())
                    }
                    _ => None,
                })
                .expect("icon must be drawable without waiting for an image load")
        };
        assert_ne!(icon(&first).ops, icon(&next).ops);
    }

    #[test]
    fn picker_is_independent_of_the_rendered_rows_and_their_markers() {
        let mut bar = Bar::default();
        bar.panel(10., 20., 300., ROW_H);
        bar.panel(20., 72., 280., ROW_H);
        let mut sample = Item::new(
            SWATCH_SIZE,
            Paint::Color(0x123456ff),
            Action::Edit(Edit::Swatch(2)),
        );
        sample.active = true;
        bar.push(sample, 20., 6.);
        let rows = bar.content.clone();
        bar.add_picker(2, 0x123456ff, [600., 500.]);
        let mut open = bar.content.clone();
        let picker = open.take_picker().unwrap();
        assert_eq!(picker.panel, 2);
        assert_eq!(picker.size, [268., 280.]);
        assert!(open == rows);
        assert!(open.take_picker().is_none());
        assert!(open == rows);
        // Splitting the rendered layers never removes the hit region.
        assert!(bar.contains(bar.origins[2][0], bar.origins[2][1]));
    }
}

//! Compact desktop controls and a bounded, pixel-based layout preview.
//! The NSH engine receives small images, never a full desktop or undo stack.
use super::{Action, Finish, Strip};
use crate::{canvas::Native, capsule};
use async_channel::{Receiver, Sender};
use model::collage::{Align, Direction, Layout, MAX_GAP, MAX_ITEMS};
use nsh_core::{
    element::{ImageSrc, NoEvent, Root},
    prelude::*,
};

pub(crate) const MARGIN: i32 = 8;
pub(crate) const ROW: i32 = 34;
pub(crate) const FOOTER: i32 = ROW + 2 * MARGIN + 2;
pub(crate) const DETAIL_GAP: i32 = model::placement::ROW_GAP as i32;
pub(crate) const GRIP_WIDTH: i32 = 18;
const PAGE: usize = 5;
const TILE_HEIGHT: f32 = 40.;
const TILE_GAP: f32 = 4.;

// Responder coordinates stay relative to the original thumbnail even
// after the pointer moves outside it. The arrow controls span page breaks.
fn drop_target(from: usize, count: usize, width: f32, x: f32, y: f32) -> Option<usize> {
    if !(0.0..TILE_HEIGHT).contains(&y) {
        return None;
    }
    let delta = ((x + TILE_GAP / 2.) / (width + TILE_GAP)).floor() as isize;
    let to = from.checked_add_signed(delta)?;
    (to < count && from / PAGE == to / PAGE && to != from).then_some(to)
}

#[derive(Clone, PartialEq)]
pub(crate) struct Frame {
    enter: bool,
    layout: Layout,
    count: usize,
    index: usize,
    confirm: bool,
    undo: bool,
    redo: bool,
    expanded: bool,
    narrow: bool,
    size: Option<(u32, u32)>,
    notice: Option<String>,
    preview: Option<ImageSrc>,
    thumbs: Vec<(usize, ImageSrc)>,
}

impl Frame {
    pub(crate) fn first(mut self, enter: bool) -> Self {
        self.enter = enter;
        self
    }

    // Each ImageSrc::rgba creates a new texture key. On selection alone
    // GTK could present a frame with every thumbnail blank before the
    // replacement uploads arrived, even with reduced motion enabled.
    pub(crate) fn update(&mut self, strip: &Strip, width: i32, action: Action) {
        let index = strip.index();
        if matches!(action, Action::Select(_))
            && self.expanded
            && strip.expanded()
            && self.notice.is_none()
            && self.index / PAGE == index / PAGE
        {
            self.index = index;
            self.enter = false;
        } else {
            *self = Self::new(strip, width);
        }
    }

    pub(crate) fn new(strip: &Strip, width: i32) -> Self {
        let collection = &strip.images;
        let count = collection.items().len();
        let size = collection.plan().ok().map(|plan| (plan.width, plan.height));
        let index = strip.index();
        let expanded = strip.expanded();
        let first = if expanded { index / PAGE * PAGE } else { index };
        let mut thumbs = Vec::new();
        let mut notice = strip.notice.clone();
        let mut image = |r: anyhow::Result<(u32, u32, Vec<u8>)>| match r {
            Ok((w, h, rgba)) => Some(ImageSrc::rgba(w, h, rgba)),
            Err(error) => {
                eprintln!("[shotori] collage preview: {error:#}");
                notice = Some(i18n::t!("collage.export_failed").into_owned());
                None
            }
        };
        for (i, item) in collection
            .items()
            .iter()
            .enumerate()
            .skip(first)
            .take(if expanded { PAGE } else { 1 })
        {
            if let Some(src) = image(item.thumbnail(112, 72)) {
                thumbs.push((i, src));
            }
        }
        let preview = if expanded && size.is_some() {
            image(collection.preview(800, 420))
        } else {
            None
        };
        Self {
            enter: false,
            layout: collection.layout(),
            count,
            index,
            confirm: strip.confirm,
            undo: collection.can_undo(),
            redo: collection.can_redo(),
            expanded,
            narrow: width < 396,
            size,
            notice,
            preview,
            thumbs,
        }
    }
}

#[derive(Default, Clone)]
struct Ports(Option<(Receiver<Frame>, Sender<Action>)>);

impl PartialEq for Ports {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some((a, _)), Some((b, _))) => a.same_channel(b),
            (None, None) => true,
            _ => false,
        }
    }
}

pub(crate) fn root(rx: Receiver<Frame>, tx: Sender<Action>) -> Root {
    Root::new::<Panel>(move || Native(Ports(Some((rx.clone(), tx.clone())))))
}

struct Panel;
impl Component for Panel {
    type Props = Native<Ports>;
    type Event = NoEvent;
    fn view(Native(Ports(ports)): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let Some((rx, tx)) = ports else { return view() };
        let Ok(initial) = rx.try_recv() else {
            return view();
        };
        let enter = initial.enter && capsule::enabled();
        let open = signal(initial.expanded);
        let progress = animated_value(if initial.expanded { 1. } else { 0. });
        let detail = signal(initial.expanded.then(|| initial.clone()));
        let current = signal(initial);
        let travel = progress.interpolate(&[0., 1.], &[capsule::RISE, 0.]);
        let rotation = progress.interpolate(&[0., 1.], &[0., 90.]);
        spawn(async move {
            while let Ok(frame) = rx.recv().await {
                let was_open = open.get_untracked();
                let show = frame.expanded;
                current.set(frame.clone());
                if show {
                    detail.set(Some(frame));
                }
                if was_open == show {
                    continue;
                }
                open.set(show);
                let target = if show { 1. } else { 0. };
                if capsule::enabled() {
                    // A reversal replaces the previous run. A stale completion
                    // must never clear a newly reopened panel.
                    let end = progress.timing(target, capsule::ENTER_MS, Easing::EASE);
                    if !show {
                        spawn(async move {
                            if end.await && !open.get_untracked() {
                                detail.set(None);
                            }
                        });
                    }
                } else {
                    progress.set(target);
                    if !show {
                        detail.set(None);
                    }
                }
            }
        });
        let preview_tx = tx.clone();
        let previous = std::cell::Cell::new(None);
        // The two surfaces outlive content updates. A gap adjustment or
        // thumbnail move must not start the entire strip's entrance again.
        view()
            .flex_1()
            .p(px(MARGIN as f32))
            .when(enter, |v| {
                v.bind_motion(&motion().entering(capsule::enter()))
            })
            .gap(px(DETAIL_GAP as f32))
            .child(
                view()
                    .flex_1()
                    .bind_opacity(&progress)
                    .bind_translate_y(&travel)
                    .accessibility_elements_hidden(move || !open.get())
                    .style_with(move |s| {
                        if open.get() {
                            s
                        } else {
                            s.pointer_events(PointerEvents::None)
                        }
                    })
                    .child(dynamic(move || {
                        let frame = detail.get();
                        let old = previous.replace(frame.as_ref().map(Selection::from));
                        frame.map(|f| {
                            let offset = Selection::from(&f).offset(old);
                            capsule::surface(view())
                                .flex_1()
                                .p(px(MARGIN as f32))
                                .child(preview(&preview_tx, &f, offset))
                                .into_element()
                        })
                    })),
            )
            .child(
                capsule::surface(view())
                    .h(px(FOOTER as f32))
                    .flex_shrink_0()
                    .p(px(MARGIN as f32))
                    .child(dynamic(move || {
                        footer(&tx, current.get(), &rotation).into_element()
                    })),
            )
    }
}

#[derive(Clone, Copy)]
struct Selection {
    count: usize,
    index: usize,
    width: f32,
}

impl From<&Frame> for Selection {
    fn from(f: &Frame) -> Self {
        Self {
            count: f.count,
            index: f.index,
            width: if f.narrow { 36. } else { 56. },
        }
    }
}

impl Selection {
    fn offset(self, previous: Option<Self>) -> Option<f32> {
        let old = previous?;
        (self.count == old.count
            && self.width == old.width
            && self.index / PAGE == old.index / PAGE
            && self.index != old.index)
            .then_some((old.index as f32 - self.index as f32) * (self.width + TILE_GAP))
    }
}

fn post(sender: &Sender<Action>, action: Action) {
    if let Err(error) = sender.try_send(action) {
        eprintln!("[shotori] collage strip: {error}");
    }
}

fn icon(name: &str, color: u32) -> impl IntoElement {
    let path = match name {
        "start" => "M4 3v18 M8 7h12v3H8z M8 14h7v3H8z",
        "center" => "M12 3v3 M12 18v3 M3 7h18v3H3z M7 14h10v3H7z",
        "end" => "M20 3v18 M4 7h12v3H4z M9 14h7v3H9z",
        "undo" => "M9 4L3 10l6 6 M3 10h11q7 0 7 9",
        "redo" => "M15 4l6 6-6 6 M21 10H10q-7 0-7 9",
        "grip" => "M9 6v.1 M15 6v.1 M9 12v.1 M15 12v.1 M9 18v.1 M15 18v.1",
        "stack" => "M4 4h16v6H4z M4 14h16v6H4z",
        "row" => "M4 4h6v16H4z M14 4h6v16h-6z",
        _ => "",
    };
    let svg = if path.is_empty() {
        ui::toolbar::glyph(name).to_owned()
    } else {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></svg>"#
        )
    };
    image(ImageSrc::svg_markup(
        &svg.replace("currentColor", &format!("#{:06x}", color >> 8)),
    ))
    .size(px(capsule::GLYPH))
}

fn tool(
    tx: &Sender<Action>,
    action: Action,
    name: &str,
    label: String,
    enabled: bool,
    active: bool,
) -> impl IntoElement {
    let style = if active {
        capsule::ButtonStyle::Solid {
            selected: !matches!(action, Action::Discard),
        }
    } else {
        capsule::ButtonStyle::Plain
    };
    let tx = tx.clone();
    capsule::button(label.clone(), style, icon(name, style.ink()))
        .size(px(model::placement::BTN_SIZE))
        .disabled(!enabled)
        .tooltip(capsule::hint(label))
        .on_press(move || post(&tx, action))
}

fn footer(
    tx: &Sender<Action>,
    f: Frame,
    rotation: &nsh_core::element::AnimatedNode,
) -> impl IntoElement {
    let c = crate::appearance::current();
    let mut row = view().flex_row().h(px(ROW as f32)).items_center().child(
        view()
            .w(px(GRIP_WIDTH as f32))
            .child(icon("grip", c.hint_text)),
    );
    if f.confirm {
        row = row
            .child(
                text(i18n::t!("collage.confirm").into_owned())
                    .flex_1()
                    .text_size(px(capsule::LABEL))
                    .text_color(rgba(c.toolbar_text)),
            )
            // Keep the previous close target safe on a double click.
            .child(tool(
                tx,
                Action::Discard,
                "trash",
                i18n::t!("collage.discard").into_owned(),
                true,
                true,
            ))
            .child(tool(
                tx,
                Action::Cancel,
                "x",
                i18n::t!("common.cancel").into_owned(),
                true,
                false,
            ));
        return row;
    }
    let toggle = tx.clone();
    let next = tx.clone();
    let add = f.count < MAX_ITEMS;
    let label = i18n::t!("collage.next").into_owned();
    let mut summary = view().flex_row().items_center().gap(px(6.));
    if let Some((_, src)) = f.thumbs.iter().find(|(i, _)| *i == f.index) {
        summary = summary.child(
            image(src.clone())
                .w(px(32.))
                .h(px(24.))
                .object_fit(ResizeMode::Contain),
        );
    }
    let summary = summary
        .child(
            text(f.count.to_string())
                .text_size(px(capsule::LABEL))
                .text_color(rgba(c.toolbar_text)),
        )
        .child(
            view()
                .bind_rotate(rotation)
                .child(icon("chevron-right", c.hint_text)),
        );
    let summary = capsule::button(
        i18n::t!("collage.preview").into_owned(),
        capsule::ButtonStyle::Plain,
        summary,
    )
    .h(px(model::placement::BTN_SIZE))
    .px(px(6.))
    .expanded(Some(f.expanded))
    .on_press(move || post(&toggle, Action::Preview));
    let style = capsule::ButtonStyle::Solid { selected: false };
    let mut content = view()
        .flex_row()
        .items_center()
        .gap(px(5.))
        .child(icon("plus", style.ink()));
    if !f.narrow {
        content = content.child(
            text(label.clone())
                .text_size(px(capsule::LABEL))
                .text_color(rgba(style.ink())),
        );
    }
    let capture = capsule::button(label, style, content)
        .h(px(model::placement::BTN_SIZE))
        .disabled(!add)
        .flex_1()
        .mx(px(6.))
        .on_press(move || post(&next, Action::Next));
    row = row.child(summary).child(capture);
    for (action, name, label) in [
        (Finish::Copy, "copy", i18n::t!("toolbar.copy")),
        (Finish::Save, "save", i18n::t!("toolbar.save")),
        (Finish::Pin, "pin", i18n::t!("toolbar.pin")),
    ] {
        row = row.child(tool(
            tx,
            Action::Finish(action),
            name,
            label.into_owned(),
            f.size.is_some(),
            false,
        ));
    }
    row.child(tool(
        tx,
        Action::Close,
        "x",
        i18n::t!("common.close").into_owned(),
        true,
        false,
    ))
}

fn preview(tx: &Sender<Action>, f: &Frame, offset: Option<f32>) -> impl IntoElement {
    let c = crate::appearance::current();
    let fg = rgba(c.toolbar_text);
    let row = || {
        view()
            .flex_row()
            .items_center()
            .justify_between()
            .h(px(ROW as f32))
    };
    let dimensions = match f.size {
        Some((w, h)) => format!("{w} × {h}"),
        None => String::new(),
    };
    let header = row()
        .child(
            text(i18n::t!("collage.preview").into_owned())
                .text_sm()
                .text_color(fg),
        )
        .child(
            view().flex_1().items_center().child(
                text(dimensions)
                    .text_size(px(capsule::LABEL))
                    .text_color(rgba(c.toolbar_text).opacity(0.86)),
            ),
        )
        .child(tool(
            tx,
            Action::Undo,
            "undo",
            i18n::t!("collage.undo").into_owned(),
            f.undo,
            false,
        ))
        .child(tool(
            tx,
            Action::Redo,
            "redo",
            i18n::t!("collage.redo").into_owned(),
            f.redo,
            false,
        ));
    let mut well = view()
        .flex_1()
        .items_center()
        .justify_center()
        .rounded(px(capsule::CONTROL_RADIUS))
        .bg(rgba(c.capsule_hover()))
        .p(px(8.))
        .overflow_hidden();
    if let Some(message) = f.notice.clone().or_else(|| {
        f.size.is_none().then(|| {
            if f.count == 0 {
                i18n::t!("collage.empty").into_owned()
            } else {
                i18n::t!("collage.too_large").into_owned()
            }
        })
    }) {
        well = well.child(text(message).text_sm().text_color(fg));
    } else if let Some(src) = &f.preview {
        well = well.child(
            image(src.clone())
                .w_full()
                .h_full()
                .object_fit(ResizeMode::Contain),
        );
    }
    let mut thumbnails = row().h(px(52.)).child(tool(
        tx,
        Action::Select(f.index.saturating_sub(1)),
        "chevron-left",
        i18n::t!("collage.previous").into_owned(),
        f.index > 0,
        false,
    ));
    let mut items = view()
        .flex_1()
        .flex_row()
        .justify_center()
        .gap(px(TILE_GAP));
    let drop = signal(None::<(usize, usize)>);
    let width = Selection::from(f).width;
    let count = f.count;
    for (i, src) in &f.thumbs {
        let i = *i;
        let tx = tx.clone();
        let active = i == f.index;
        let target = move |event: &ResponderEvent| {
            drop_target(i, count, width, event.location.x.0, event.location.y.0)
        };
        let drag = move |event: &ResponderEvent| drop.set(target(event).map(|to| (i, to)));
        let reorder = tx.clone();
        items = items.child(
            view()
                .h(px(TILE_HEIGHT))
                .w(px(width))
                .pointer_events(PointerEvents::BoxOnly)
                .claim_touches(TouchClaim::on_move().ask(|request: &ClaimRequest| {
                    let delta = request.event.gesture.delta;
                    if delta.x.0.abs().max(delta.y.0.abs()) >= TILE_GAP {
                        request.claim();
                    }
                }))
                .keep_touches(true)
                .on_responder_grant(drag)
                .on_responder_move(drag)
                .on_responder_terminate(move |_: &ResponderEvent| drop.set(None))
                .on_responder_release(move |event: &ResponderEvent| {
                    drop.set(None);
                    if let Some(to) = target(event) {
                        post(&reorder, Action::Move(i, to));
                    }
                })
                .role(AccessibilityRole::Button)
                .label((i + 1).to_string())
                .rounded(px(6.))
                .border_2()
                .border_color(rgba(c.capsule_border()))
                .when(capsule::enabled(), |v| {
                    v.transition_colors().duration(capsule::HOVER_MS).ease_out()
                })
                .hover(move |s| s.bg(rgba(c.capsule_hover())))
                .p(px(2.))
                .child(
                    image(src.clone())
                        .w_full()
                        .h_full()
                        .object_fit(ResizeMode::Contain),
                )
                .child(
                    view()
                        .absolute()
                        .bottom(px(0.))
                        .left(px(0.))
                        .px(px(3.))
                        .bg(rgba(c.toolbar_bg))
                        .rounded(px(3.))
                        .child(text((i + 1).to_string()).text_size(px(10.)).text_color(fg)),
                )
                .when(active, |v| {
                    v.child(
                        view()
                            .absolute()
                            .left(px(-2.))
                            .top(px(-2.))
                            .w(px(width))
                            .h(px(TILE_HEIGHT))
                            .rounded(px(6.))
                            .border_2()
                            .border_color(rgba(c.accent))
                            .pointer_events(PointerEvents::None)
                            .when(capsule::enabled() && offset.is_some(), |ring| {
                                ring.bind_motion(
                                    &motion().entering(capsule::slide(offset.unwrap_or_default())),
                                )
                            }),
                    )
                })
                .child(dynamic(move || {
                    let (from, to) = drop.get()?;
                    (to == i).then(|| {
                        view()
                            .absolute()
                            .top(px(0.))
                            .h_full()
                            .w(px(2.))
                            .left(px(if from < to { width - 1. } else { -5. }))
                            .bg(rgba(c.accent))
                    })
                }))
                .on_press(move |_: &()| post(&tx, Action::Select(i))),
        );
    }
    thumbnails = thumbnails.child(items).child(tool(
        tx,
        Action::Select(f.index + 1),
        "chevron-right",
        i18n::t!("collage.following").into_owned(),
        f.index + 1 < f.count,
        false,
    ));
    let actions = row()
        .child(tool(
            tx,
            Action::Earlier,
            "arrow-left",
            i18n::t!("collage.earlier").into_owned(),
            f.index > 0,
            false,
        ))
        .child(tool(
            tx,
            Action::Later,
            "arrow-right",
            i18n::t!("collage.later").into_owned(),
            f.index + 1 < f.count,
            false,
        ))
        .child(view().flex_1())
        .child(tool(
            tx,
            Action::Replace,
            "scan",
            i18n::t!("collage.recapture").into_owned(),
            f.count > 0,
            false,
        ))
        .child(tool(
            tx,
            Action::Remove,
            "trash",
            i18n::t!("native_shell.remove").into_owned(),
            f.count > 0,
            false,
        ));
    let layout = f.layout;
    let mut options = row();
    for (dir, icon, label) in [
        (Direction::Vertical, "stack", i18n::t!("collage.vertical")),
        (Direction::Horizontal, "row", i18n::t!("collage.horizontal")),
    ] {
        options = options.child(tool(
            tx,
            Action::Direction(dir),
            icon,
            label.into_owned(),
            true,
            layout.direction == dir,
        ));
    }
    options = options.child(view().w(px(1.)).h(px(16.)).bg(rgba(c.capsule_border())));
    for (align, icon, label) in [
        (Align::Start, "start", i18n::t!("collage.start")),
        (Align::Center, "center", i18n::t!("collage.center")),
        (Align::End, "end", i18n::t!("collage.end")),
    ] {
        options = options.child(tool(
            tx,
            Action::Align(align),
            icon,
            label.into_owned(),
            true,
            layout.align == align,
        ));
    }
    if !f.narrow {
        options = options.child(
            text(i18n::t!("collage.gap").into_owned())
                .text_size(px(capsule::LABEL))
                .text_color(rgba(c.toolbar_text).opacity(0.86)),
        );
    }
    options = options
        .child(tool(
            tx,
            Action::Gap(-1),
            "minus",
            i18n::t!("collage.decrease").into_owned(),
            layout.gap > 0,
            false,
        ))
        .child(
            text(layout.gap.to_string())
                .text_size(px(capsule::LABEL))
                .text_color(fg),
        )
        .child(tool(
            tx,
            Action::Gap(1),
            "plus",
            i18n::t!("collage.increase").into_owned(),
            layout.gap < MAX_GAP,
            false,
        ));
    view()
        .flex_1()
        .child(header)
        .child(well)
        .child(thumbnails)
        .child(actions)
        .child(options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_page_selection_keeps_texture_keys_and_page_change_refreshes_them() -> anyhow::Result<()>
    {
        let mut strip = Strip::default();
        for color in 0..6 {
            strip.images.append(2, 2, vec![color; 16])?;
        }
        strip.apply(Action::Preview);
        strip.apply(Action::Select(1));
        let mut frame = Frame::new(&strip, 432);
        let previous = frame.clone();
        for index in [3, 0] {
            strip.apply(Action::Select(index));
            frame.update(&strip, 432, Action::Select(index));
            assert_eq!(frame.index, index);
            assert_eq!(frame.thumbs, previous.thumbs);
            assert_eq!(frame.preview, previous.preview);
        }
        strip.apply(Action::Select(5));
        frame.update(&strip, 432, Action::Select(5));
        assert_eq!(frame.thumbs.len(), 1);
        assert_eq!(frame.thumbs[0].0, 5);
        Ok(())
    }

    #[test]
    fn thumbnail_ring_moves_only_between_visible_stable_slots() {
        let start = Selection {
            count: 6,
            width: 56.,
            index: 0,
        };
        let last = Selection { index: 4, ..start };
        assert_eq!(last.offset(Some(start)), Some(-240.));
        assert_eq!(start.offset(Some(last)), Some(240.));
        assert_eq!(start.offset(None), None);
        for other in [
            start,
            Selection { index: 5, ..start },
            Selection { count: 5, ..last },
            Selection { width: 36., ..last },
        ] {
            assert_eq!(start.offset(Some(other)), None);
        }
    }

    #[test]
    fn thumbnail_reorder_stays_on_page_and_cancels_outside_the_row() {
        for width in [36., 56.] {
            let pitch = width + TILE_GAP;
            assert_eq!(drop_target(0, 6, width, pitch, 10.), Some(1));
            assert_eq!(drop_target(4, 6, width, 2. - pitch, 10.), Some(3));
            assert_eq!(drop_target(4, 6, width, pitch, 10.), None);
            assert_eq!(drop_target(5, 6, width, -pitch, 10.), None);
            assert_eq!(drop_target(1, 2, width, pitch, 10.), None);
            assert_eq!(drop_target(1, 2, width, -pitch, -1.), None);
        }
    }
}

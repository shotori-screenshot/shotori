//! The focusable view anchors the IME at the text being replaced.
//! Keep it mounted while the selection, text or annotation style changes.
use super::{Event, Kind, Session};
use crate::bar::Action;
use geometry::{Bounds as Rect, Pixels};
use nsh_core::{AccessibilityRole, AccessibilityValue, KeyCapture, KeyEvent, prelude::*};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub(crate) struct Field {
    id: u64,
    tx: async_channel::Sender<Action>,
    badge: Option<(Rect<Pixels>, String)>,
    layout: Layout,
    owner: bool,
}

#[derive(Clone, Default, PartialEq)]
struct Layout {
    revision: u64,
    crop: Rect<Pixels>,
    caret: Rect<Pixels>,
    highlights: Vec<Rect<Pixels>>,
    preedit: Vec<Rect<Pixels>>,
    value: Arc<str>,
    selection: (u32, u32),
    selected_text: Option<String>,
    focus: bool,
}

impl Layout {
    // The native input method can query the position before filtering
    // each key. Anchor the candidates to the start of the active preedit
    // row so the panel doesn't trail the last character by one key.
    fn ime_anchor(&self) -> Rect<Pixels> {
        self.preedit
            .last()
            .or_else(|| self.highlights.first())
            .copied()
            .unwrap_or(self.caret)
    }
}

#[cfg(target_os = "linux")]
impl Field {
    pub(crate) fn ime_target(&self) -> Option<(u64, Rect<Pixels>)> {
        (self.owner && self.badge.is_none() && self.layout.focus)
            .then(|| (self.id, self.layout.ime_anchor()))
    }
}

impl Session {
    pub(crate) fn field(&self, name: &str) -> Option<Field> {
        let edit = self.text.as_ref()?;
        let owner = self.outputs[edit.output].name == name;
        let origin = self.editor.screen_origin(name);
        let mut field = Field {
            id: edit.id,
            tx: self.dispatch.clone(),
            badge: None,
            layout: Layout::default(),
            owner,
        };
        match &edit.kind {
            Kind::Badge { before, value, .. } => {
                if !owner {
                    return None;
                }
                let mut rect = before.bounds;
                rect.origin -= origin;
                field.badge = Some((rect, value.clone()));
            }
            Kind::Text(text) => {
                let local = text.origin - origin;
                let project = |mut b: Rect<Pixels>| {
                    b.origin += local;
                    b
                };
                let editor = &text.editor;
                field.layout = Layout {
                    revision: edit.revision,
                    crop: self.editor.backdrop_bounds(name)?,
                    caret: project(editor.caret()),
                    highlights: editor.highlights().into_iter().map(project).collect(),
                    preedit: editor.underlines().into_iter().map(project).collect(),
                    value: editor.value().into(),
                    selection: editor.selection_utf16(),
                    selected_text: editor.selected_text(),
                    focus: self.controls.picker.is_none() && !self.controls.native_menu,
                };
            }
        }
        Some(field)
    }
}

impl PartialEq for Field {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Mounted {
    field: Signal<Option<Field>>,
    layout: Signal<Layout>,
    displayed: Signal<Layout>,
}

// Keep focus, the IME and clipboard operations on the latest input. The
// visible caret, selection and underline travel with their raster instead.
pub(crate) struct Paint {
    mounted: Mounted,
    id: u64,
    layout: Layout,
}

impl Paint {
    pub fn show(self) {
        if self
            .mounted
            .field
            .with_untracked(|f| f.as_ref().is_some_and(|f| f.id == self.id))
        {
            self.mounted.displayed.set(self.layout);
        }
    }
}

impl Mounted {
    pub fn new() -> Self {
        Self {
            field: signal(None),
            layout: signal(Layout::default()),
            displayed: signal(Layout::default()),
        }
    }

    pub fn set(self, mut field: Option<Field>) -> Option<Paint> {
        let paint = field.as_mut().filter(|f| f.badge.is_none()).map(|f| {
            let layout = std::mem::take(&mut f.layout);
            self.layout.set(layout.clone());
            Paint {
                mounted: self,
                id: f.id,
                layout,
            }
        });
        if paint.is_none() && self.field.with_untracked(Option::is_some) {
            self.layout.set(Layout::default());
            self.displayed.set(Layout::default());
        }
        self.field.set(field);
        paint
    }

    pub fn render(self) -> Option<AnyElement> {
        let field = self.field.get()?;
        let id = field.id;
        let tx = field.tx;
        let send = move |event| {
            if let Err(e) = tx.try_send(Action::Text(id, event)) {
                eprintln!("[shotori] editor closed: {e}");
            }
        };
        let colors = crate::appearance::current();
        if let Some((b, value)) = field.badge {
            let font = f32::from(b.size.width) * 0.55;
            return Some(
                nsh_base::input()
                    .absolute()
                    .left(px(b.left().into()))
                    .top(px(b.top().into()))
                    .w(px(f32::from(b.size.width).max(68.)))
                    .h(px(b.size.height.into()))
                    .default_value(value)
                    .auto_focus(true)
                    .select_text_on_focus(true)
                    .text_size(px(font))
                    .line_height(px(font * 1.35))
                    .caret_color(rgba(colors.accent))
                    .selection_color(rgba(ui::theme::alpha(colors.accent, 80)))
                    .text_color(rgba(colors.toolbar_text))
                    .rounded(px(crate::capsule::CONTROL_RADIUS))
                    .bg(rgba(colors.capsule_sheet_surface()))
                    .outline(px(1.))
                    .outline_color(rgba(colors.accent))
                    .on_change(move |value: &str| send(Event::Badge(value.to_owned())))
                    .into_element(),
            );
        }
        let layout = self.layout;
        let mut layer = view()
            .key(format!("text-{id}"))
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h_full()
            .pointer_events(PointerEvents::BoxNone)
            .child(dynamic(move || decorations(self.displayed.get())));
        if field.owner {
            layer = layer.child(input_anchor(layout, send));
        }
        Some(layer.into_element())
    }
}

fn rect(b: Rect<Pixels>, color: u32) -> impl Styled + IntoElement {
    view()
        .absolute()
        .left(px(b.left().into()))
        .top(px(b.top().into()))
        .w(px(b.size.width.into()))
        .h(px(b.size.height.into()))
        .bg(rgba(color))
}

// NSH rounds a view's two edges independently. Snap the insertion point
// in window coordinates and give the stroke a fixed whole-pixel width,
// or a one-point caret alternates between one and two pixels at 125%.
fn caret_stroke(caret: Rect<Pixels>, crop: Rect<Pixels>, scale: f32) -> Option<Rect<Pixels>> {
    use geometry::{point, px, size};

    let caret = caret.intersect(&crop);
    let physical = |v: Pixels| f32::from(v) * scale;
    let width = scale.round().max(1.);
    let left = physical(crop.left()).ceil();
    let right = physical(crop.right()).floor();
    if caret.size.width <= Pixels::ZERO || right - left < width {
        return None;
    }
    let x = physical(caret.left()).round().clamp(left, right - width);
    let top = physical(caret.top())
        .round()
        .max(physical(crop.top()).ceil());
    let bottom = physical(caret.bottom())
        .round()
        .min(physical(crop.bottom()).floor());
    (bottom > top).then(|| {
        Rect::new(
            point(px(x / scale), px(top / scale)),
            size(px(width / scale), px((bottom - top) / scale)),
        )
    })
}

fn decorations(layout: Layout) -> impl IntoElement {
    let accent = crate::appearance::current().accent;
    let mut layer = view()
        .absolute()
        .top_0()
        .left_0()
        .w_full()
        .h_full()
        .pointer_events(PointerEvents::None);
    for b in layout.highlights {
        layer = layer.child(rect(b, ui::theme::alpha(accent, 80)));
    }
    if layout.selection.0 == layout.selection.1
        && let Some(stroke) = caret_stroke(layout.caret, layout.crop, pixel_ratio())
    {
        let visible = signal(true);
        if crate::capsule::enabled() && layout.preedit.is_empty() {
            set_interval(Duration::from_millis(530), move || {
                visible.update(|v| *v = !*v)
            });
        }
        layer = layer
            .child(rect(stroke, accent).opacity(move || if visible.get() { 1f32 } else { 0. }));
    }
    for mut b in layout.preedit {
        b.origin.y = b.bottom() - geometry::px(2.);
        b.size.height = geometry::px(1.);
        layer = layer.child(rect(b, accent));
    }
    layer
}

fn input_anchor(
    layout: Signal<Layout>,
    send: impl Fn(Event) + Clone + 'static,
) -> impl IntoElement {
    let focus = element_ref();
    let ready = signal(false);
    let wants_focus = computed(move || layout.with(|l| l.focus));
    effect(move || {
        if ready.get() && wants_focus.get() {
            focus.focus_in_place();
        }
    });
    let anchor = view()
        .absolute()
        .left(move || layout.with(|l| px(l.ime_anchor().left().into())))
        .top(move || layout.with(|l| px(f32::from(l.ime_anchor().bottom()) - 1.)))
        .size(px(1.))
        .focusable(true)
        .element_ref(&focus)
        .on_layout(move |_: &Bounds<Points>| ready.set(true))
        .role(AccessibilityRole::Textbox)
        .label(i18n::t!("toolbar.text").into_owned())
        .accessibility_value(move || {
            layout.with(|l| {
                Some(AccessibilityValue {
                    text: Some(l.value.clone()),
                    text_selection: Some(l.selection),
                    ..Default::default()
                })
            })
        });
    // Linux uses the window's GTK input context so it can send the
    // actual line height to Wayland. Never activate two IMEs for one edit.
    #[cfg(not(target_os = "linux"))]
    let anchor = {
        let commit = send.clone();
        let compose = send.clone();
        anchor
            .on_text_input(move |text: &str| {
                if !text.is_empty() {
                    commit(Event::Insert(text.to_owned()));
                }
            })
            .on_composition_change(move |c: &nsh_core::element::Composition| {
                compose(Event::Preedit(if c.composing {
                    c.text.clone()
                } else {
                    String::new()
                }));
            })
    };
    anchor
        .capture_keys(KeyCapture::All)
        .on_key_down(move |e: &KeyEvent| {
            if !e.is_composing {
                edit_key(e, layout, send.clone());
            }
        })
}

fn edit_key(e: &KeyEvent, layout: Signal<Layout>, send: impl Fn(Event) + 'static) {
    let m = e.modifiers;
    let stroke = actions::Keystroke::from_event(
        &e.key,
        actions::Modifiers {
            control: m.ctrl || m.cmd,
            shift: m.shift,
            alt: m.alt,
            ..Default::default()
        },
    );
    let key = stroke.key.as_str();
    match key {
        "c" | "x" if stroke.modifiers.control => {
            let (revision, text) = layout.with_untracked(|l| (l.revision, l.selected_text.clone()));
            if let Some(text) = text {
                let write = set_clipboard_text(text);
                if key == "x" {
                    spawn(async move {
                        if !matches!(write.await, nsh_core::element::ClipboardWrite::Failed) {
                            send(Event::Clipboard {
                                revision,
                                value: String::new(),
                            });
                        }
                    });
                }
            }
        }
        "v" if stroke.modifiers.control => {
            let revision = layout.with_untracked(|l| l.revision);
            spawn(async move {
                let text = clipboard_text().await;
                if !text.is_empty() {
                    send(Event::Clipboard {
                        revision,
                        value: text,
                    });
                }
            });
        }
        _ => {
            if let Some(event) = Event::edit_key(stroke) {
                send(event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::caret_stroke;
    use geometry::{Bounds, point, px, size};

    #[cfg(target_os = "linux")]
    #[test]
    fn only_the_focused_text_owner_anchors_the_ime_on_the_active_row() {
        let row = |x, y| Bounds::new(point(px(x), px(y)), size(px(60.), px(32.)));
        let mut field = super::Field {
            id: 3,
            tx: async_channel::unbounded().0,
            badge: None,
            layout: super::Layout {
                focus: true,
                caret: row(140., 232.),
                highlights: vec![row(120., 200.)],
                preedit: vec![row(120., 200.), row(80., 232.)],
                ..Default::default()
            },
            owner: true,
        };
        assert_eq!(field.ime_target(), Some((3, row(80., 232.))));
        field.layout.preedit.clear();
        assert_eq!(field.ime_target(), Some((3, row(120., 200.))));
        field.layout.highlights.clear();
        assert_eq!(field.ime_target(), Some((3, field.layout.caret)));
        field.layout.focus = false;
        assert_eq!(field.ime_target(), None);
        field.layout.focus = true;
        field.owner = false;
        assert_eq!(field.ime_target(), None);
        field.owner = true;
        field.badge = Some((row(80., 200.), "1".into()));
        assert_eq!(field.ime_target(), None);
    }

    #[test]
    fn typing_keeps_one_pixel_aligned_caret_at_each_output_scale() {
        let crop = Bounds::new(point(px(-5.2), px(3.3)), size(px(110.), px(40.)));
        for (scale, width) in [(1., 1.), (1.25, 1.), (1.5, 2.), (1.75, 2.), (2., 2.)] {
            for i in 0..256 {
                let x = px(20.2 + i as f32 / 16.);
                let caret = Bounds::new(point(x, px(4.1)), size(px(1.), px(32.4)));
                let stroke = caret_stroke(caret, crop, scale).unwrap();
                let left = (f32::from(stroke.left()) * scale).round();
                let right = (f32::from(stroke.right()) * scale).round();
                assert_eq!(left, (f32::from(x) * scale).round());
                assert_eq!(right - left, width, "scale {scale}, position {i}");
            }
        }
    }

    #[test]
    fn caret_stays_inside_the_fractional_crop_and_preserves_clipping() {
        let crop = Bounds::new(point(px(0.2), px(0.3)), size(px(100.), px(40.)));
        for scale in [1., 1.25, 1.5, 2.] {
            for x in [crop.left(), crop.right() - px(1.)] {
                let caret = Bounds::new(point(x, crop.top()), size(px(1.), crop.size.height));
                let stroke = caret_stroke(caret, crop, scale).unwrap();
                assert!(stroke.left() >= crop.left() && stroke.right() <= crop.right());
                assert!(stroke.top() >= crop.top() && stroke.bottom() <= crop.bottom());
                assert_eq!(
                    (f32::from(stroke.size.width) * scale).round(),
                    scale.round()
                );
            }
            let clipped = Bounds::new(crop.origin, size(px(0.), px(32.)));
            assert!(caret_stroke(clipped, crop, scale).is_none());
            let below = Bounds::new(crop.bottom_left(), size(px(1.), px(32.)));
            assert!(caret_stroke(below, crop, scale).is_none());
        }
    }
}

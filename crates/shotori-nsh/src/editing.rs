//! NSH input owns composition, selection and caret. The annotation engine
//! still shapes and paints text so the preview matches the exported pixels.
use super::*;
use nsh_core::prelude::IntoElement;
pub(super) struct Editing {
    pub output: usize,
    pub bounds: Bounds<Pixels>,
    pub value: String,
    pub badge: Option<(usize, annotation::Shape)>,
    pub id: u64,
}
#[derive(Clone)]
pub(super) struct Field {
    id: u64,
    rect: [f32; 4],
    font: f32,
    initial: String,
    badge: bool,
    tx: async_channel::Sender<bar::Action>,
}
// Replacing the input on each character loses composition and selection.
impl PartialEq for Field {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}
impl Field {
    pub fn render(self) -> impl IntoElement {
        use nsh_core::prelude::*;
        let [x, y, w, h] = self.rect;
        let c = crate::appearance::current();
        let id = self.id;
        let sender = self.tx;
        nsh_base::input()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .default_value(self.initial)
            .auto_focus(true)
            .select_text_on_focus(self.badge)
            .multiline(!self.badge)
            .text_size(px(self.font))
            .line_height(px(self.font * 1.35))
            .caret_color(rgba(c.accent))
            .selection_color(rgba(ui::theme::alpha(c.accent, 80)))
            .text_color(rgba(if self.badge { c.toolbar_text } else { 0 }))
            .when(self.badge, |v| {
                // An outline keeps the number's input geometry unchanged.
                v.rounded(px(crate::capsule::CONTROL_RADIUS))
                    .bg(rgba(c.capsule_sheet_surface()))
                    .outline(px(1.))
                    .outline_color(rgba(c.accent))
            })
            .on_change(move |value: &str| {
                if let Err(err) = sender.try_send(bar::Action::Text(id, value.to_owned())) {
                    eprintln!("[shotori] editor closed: {err}")
                }
            })
    }
    fn hit(&self, x: f32, y: f32) -> bool {
        let [l, t, w, h] = self.rect;
        x >= l && x < l + w && y >= t && y < t + h
    }
}
impl Session {
    pub(super) fn forward_key(&self, key: &str, modified: bool) -> bool {
        self.controls.native_menu
            || (self.controls.picker.is_some() && (modified || key != "escape"))
            || (self.text.is_some() && (modified || !matches!(key, "escape" | "enter")))
    }
    pub(super) fn field_hit(&self, index: usize, x: f32, y: f32) -> bool {
        // The input needs the remaining crop for wrapping. Only the shaped
        // lines own pointer input, or blank space swallows canvas clicks.
        if let Some(edit) = &self.text
            && edit.badge.is_none()
        {
            return edit.output == index
                && self.outputs.get(index).is_some_and(|output| {
                    let p = self.editor.to_global(&output.name, point(px(x), px(y)));
                    self.editor
                        .annotations()
                        .editing_text()
                        .is_some_and(|shape| shape.bounds.contains(&p))
                });
        }
        self.outputs
            .get(index)
            .and_then(|o| self.field(&o.name))
            .is_some_and(|f| f.hit(x, y))
    }
    pub(super) fn field(&self, name: &str) -> Option<Field> {
        let edit = self.text.as_ref()?;
        if self.outputs.get(edit.output)?.name != name {
            return None;
        }
        let local = edit.bounds.origin - self.editor.screen_origin(name);
        let badge = edit.badge.is_some();
        let font = if badge {
            f32::from(edit.bounds.size.width) * 0.55
        } else {
            self.editor.annotations().text_size()
        };
        let w = f32::from(edit.bounds.size.width);
        let h = f32::from(edit.bounds.size.height);
        Some(Field {
            id: edit.id,
            rect: [
                local.x.into(),
                local.y.into(),
                if badge { w.max(68.) } else { w },
                h,
            ],
            font,
            badge,
            initial: edit.value.clone(),
            tx: self.dispatch.clone(),
        })
    }
    pub(super) fn change_text(&mut self, id: u64, value: String) {
        let Some(edit) = self.text.as_mut().filter(|e| e.id == id) else {
            return;
        };
        edit.value = value;
        if let Some((ix, _)) = &edit.badge {
            if let Ok(n) = edit.value.trim().parse() {
                self.editor.preview_number_edit(*ix, n)
            }
            return;
        }
        let a = self.editor.annotations();
        let style = a.text_style();
        let inset = style.inset() * 2.;
        let mut b = edit.bounds;
        let font = a.text_size();
        let buf = annotation::text::styled_buffer(
            &edit.value,
            (f32::from(b.size.width) - inset).max(1.),
            (f32::from(b.size.height) - inset).max(1.),
            font,
            style,
        );
        let mut width = 1f32;
        let mut height = font * 1.35;
        for run in buf.layout_runs() {
            width = width.max(run.line_w);
            height = height.max(run.line_top + run.line_height)
        }
        b.size.width = b.size.width.min(px(width.ceil() + inset));
        b.size.height = b.size.height.min(px(height.ceil() + inset));
        self.editor.preview_text(b, edit.value.clone());
    }
    pub(super) fn finish_input(&mut self, commit: bool) {
        let Some(edit) = self.text.take() else { return };
        if let Some((ix, before)) = edit.badge {
            let parsed = edit
                .value
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|n| commit && *n > 0);
            self.editor.set_blocked(false);
            self.editor.edit_annotations(|a| match parsed {
                Some(n) => {
                    a.preview_number(ix, n);
                    a.commit_move(ix, before);
                }
                None => a.preview_number(ix, before.number.unwrap_or(1)),
            });
        } else {
            self.editor.finish_text_edit(commit)
        }
    }
}

//! The editable text stays in desktop coordinates, even when the pointer
//! crosses an output edge. Only the preview enters the annotation stack.
use super::ScreenshotSession;
use ::geometry::{Bounds, Pixels, Point};
use annotation::text::InlineEditor;

pub struct InlineText {
    pub origin: Point<Pixels>,
    pub editor: InlineEditor,
    drag: Option<Point<Pixels>>,
}

impl ScreenshotSession {
    pub fn inline_text(&mut self, bounds: Bounds<Pixels>, initial: &str) -> InlineText {
        self.set_blocked(true);
        let mut editor = InlineEditor::new(
            initial,
            bounds.size,
            self.annotations.text_size(),
            self.annotations.text_style(),
            self.text_scale(),
        );
        let original = self.annotations.unchanged_text_bounds(initial);
        editor.set_fixed_size(original.map(|b| b.size));
        InlineText {
            origin: original.unwrap_or(bounds).origin,
            editor,
            drag: None,
        }
    }

    fn text_scale(&self) -> f32 {
        self.selection_geometry()
            .map(|g| g.preview_scale)
            .filter(|scale| *scale > 0.)
            .unwrap_or(1.)
    }

    pub fn refresh_inline_text(&mut self, text: &mut InlineText) {
        text.editor.restyle(
            self.annotations.text_size(),
            self.annotations.text_style(),
            self.text_scale(),
        );
        let value = text.editor.value();
        let original = self.annotations.unchanged_text_bounds(&value);
        text.editor.set_fixed_size(original.map(|b| b.size));
        let bounds = text.bounds();
        if self
            .annotations
            .editing_text()
            .is_some_and(|shape| shape.bounds == bounds && shape.text.as_deref() == Some(&value))
        {
            return;
        }
        self.preview_text(bounds, value);
    }

    pub fn finish_inline_text(&mut self, mut text: InlineText, commit: bool) {
        // A control can finish editing before the host reports cancellation.
        // Never bake an unconfirmed phonetic spelling into the screenshot.
        if commit && text.editor.composing() {
            text.editor.preedit("");
            self.refresh_inline_text(&mut text);
        }
        self.finish_text_edit(commit);
    }
}

impl InlineText {
    pub fn bounds(&self) -> Bounds<Pixels> {
        Bounds::new(self.origin, self.editor.size())
    }

    pub fn press(&mut self, global: Point<Pixels>, shift: bool, double: bool) {
        self.editor.press(global - self.origin, shift, double);
        self.drag = Some(global);
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn drag_to(&mut self, global: Point<Pixels>, release: bool) -> bool {
        let changed = self.drag.is_some_and(|last| last != global);
        if changed {
            self.editor.drag(global - self.origin);
            self.drag = Some(global);
        }
        if release {
            self.drag = None;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::geometry::{point, px, size};
    use annotation::text::with_test_font;
    use platform::capture::Capture;
    use std::sync::Arc;

    #[test]
    fn reopening_wrapped_text_preserves_its_box_and_undo_history() {
        with_test_font(|| {
            let frame = Capture::for_test((0, 0), 1.25);
            let mut session = ScreenshotSession::new(vec![Arc::new(frame)], Vec::new());
            session.select_all();
            // A narrow label moved away from the right edge has room to expand.
            let bounds = Bounds::new(point(px(20.), px(20.)), size(px(80.), px(105.)));
            let value = "mmmmmmmm";
            session.edit_annotations(|a| a.add_text(bounds, value.into()));
            let original = session.annotations().committed()[0].clone();
            let available = session
                .text_bounds("test-output", bounds.origin, original.size())
                .unwrap();
            assert!(session.begin_text_edit(0));
            let mut edit = session.inline_text(available, value);
            assert_eq!(edit.bounds(), bounds);
            assert!(edit.editor.caret().top() > px(0.));
            session.refresh_inline_text(&mut edit);
            assert_eq!(session.annotations().editing_text(), Some(&original));

            edit.editor.insert("x");
            session.refresh_inline_text(&mut edit);
            assert!(edit.bounds().size.width > bounds.size.width);
            assert_eq!(edit.editor.caret().top(), px(0.));
            edit.editor.key("z", true, false);
            session.refresh_inline_text(&mut edit);
            assert_eq!(edit.bounds(), bounds);
            assert!(edit.editor.caret().top() > px(0.));

            session.edit_annotation_settings(|a| a.apply_size(30.));
            session.refresh_inline_text(&mut edit);
            assert!(edit.bounds().size.width > bounds.size.width);
            session.edit_annotation_settings(|a| a.apply_size(original.size()));
            session.refresh_inline_text(&mut edit);
            assert_eq!(edit.bounds(), bounds);

            session.finish_inline_text(edit, true);
            assert_eq!(session.annotations().committed(), &[original]);
            session.undo();
            assert!(session.annotations().committed().is_empty());
        });
    }
}

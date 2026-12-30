//! The editable text stays in desktop coordinates, even when the pointer
//! crosses an output edge. Only the preview enters the annotation stack.
use super::{ScreenshotSession, annotations::text_area};
use ::geometry::{Bounds, Pixels, Point, point, px};
use annotation::text::InlineEditor;

pub struct InlineText {
    pub origin: Point<Pixels>,
    pub editor: InlineEditor,
    // Only a new label follows the click as its font and padding change.
    anchor: Option<Point<Pixels>>,
    drag: Option<Point<Pixels>>,
}

impl ScreenshotSession {
    /// Start a label at a desktop click, keeping the crop's text margin.
    pub fn new_inline_text(&mut self, click: Point<Pixels>) -> Option<InlineText> {
        let selection = self.selection.bounds()?;
        if self.blocked || !self.selection.is_selected() || !selection.contains(&click) {
            return None;
        }
        let area = text_area(selection)?;
        let scale = self.text_scale();
        let editor = self.annotations.new_text_editor(area.size, scale);
        let line = editor.first_em();
        if area.size.width < line.left() * 2. + px(16.)
            || area.size.height < line.top() * 2. + line.size.height
        {
            return None;
        }
        self.edit_annotations(|a| a.deselect());
        self.set_blocked(true);
        let mut text = InlineText {
            origin: area.origin,
            editor,
            anchor: Some(click),
            drag: None,
        };
        text.place(click, area, scale);
        Some(text)
    }

    pub fn reopen_inline_text(&mut self, bounds: Bounds<Pixels>, initial: &str) -> InlineText {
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
            anchor: None,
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
        let scale = self.text_scale();
        if text.editor.restyle(
            self.annotations.text_size(),
            self.annotations.text_style(),
            scale,
        ) && let Some(click) = text.anchor
            && let Some(area) = self.selection.bounds().and_then(text_area)
        {
            text.place(click, area, scale);
        }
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
    fn place(&mut self, click: Point<Pixels>, area: Bounds<Pixels>, scale: f32) {
        let line = self.editor.first_em();
        // Align the insertion point, leaving room for a full-width glyph
        // and the rounded raster height when the click is near an edge.
        let width = line.left() * 2. + line.size.width.max(px(16.));
        let height = line.top() * 2. + px((f32::from(line.size.height) * scale).ceil() / scale);
        self.origin = point(
            (click.x - line.left())
                .min(area.right() - width)
                .max(area.left()),
            (click.y - line.center().y)
                .min(area.bottom() - height)
                .max(area.top()),
        );
        self.editor
            .set_available(Bounds::from_corners(self.origin, area.bottom_right()).size);
    }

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
    fn new_text_keeps_the_first_insertion_point_at_the_click() {
        with_test_font(|| {
            for scale in [1., 1.25, 1.5, 2.] {
                let frame = Capture::for_test((-800, 10), scale);
                let mut session = ScreenshotSession::new(vec![Arc::new(frame)], Vec::new());
                session.select_all();
                let click = session.to_global("test-output", point(px(200.), px(210.)));
                let mut text = session.new_inline_text(click).unwrap();
                let check = |text: &InlineText| {
                    let caret = text.editor.caret();
                    assert_eq!(text.origin.x + caret.left(), click.x);
                    assert!((f32::from(text.origin.y + caret.center().y - click.y)).abs() < 0.001);
                };
                check(&text);
                session.refresh_inline_text(&mut text);
                session.edit_annotation_settings(|a| {
                    a.apply_size(30.);
                    let mut style = a.text_style().clone();
                    style.background = Some(0x000000ff);
                    style.padding = 5.;
                    style.outline = Some(0xffffffff);
                    a.set_text_style(style);
                });
                session.refresh_inline_text(&mut text);
                check(&text);
                assert!(text.origin.x < click.x);
                let origin = text.origin;
                text.editor.insert("abc\n");
                text.editor.preedit("ni hao");
                session.refresh_inline_text(&mut text);
                assert_eq!(text.origin, origin);
                assert!(text.origin.y + text.editor.caret().top() > click.y);
                session.finish_inline_text(text, true);
                assert_eq!(session.annotations().committed()[0].bounds.origin, origin);
            }
        });
    }

    #[test]
    fn placement_uses_the_tool_preset_and_rejects_a_crop_too_short_for_it() {
        with_test_font(|| {
            let frame = Capture::for_test((0, 0), 1.);
            let mut session = ScreenshotSession::new(vec![Arc::new(frame)], Vec::new());
            session.begin("test-output", point(px(10.), px(10.)));
            session.end("test-output", point(px(310.), px(70.)));
            session.toggle_annotation_tool(annotation::ShapeKind::Text);
            let click = point(px(200.), px(40.));
            session.edit_annotations(|a| {
                a.set_tool_size(16.);
                a.add_text(
                    Bounds::new(point(px(20.), px(20.)), size(px(50.), px(22.))),
                    "old".into(),
                );
                a.select_index(0);
                a.set_tool_size(72.);
            });
            assert_eq!(session.annotations().text_size(), 16.);
            assert!(session.new_inline_text(click).is_none());
            assert!(!session.blocked());
            assert!(session.annotations().selected().is_some());
            session.edit_annotations(|a| a.set_tool_size(24.));
            let mut text = session.new_inline_text(click).unwrap();
            assert_eq!(text.editor.first_em().size.width, px(24.));
            assert!(session.annotations().selected().is_none());
            session.refresh_inline_text(&mut text);
            // A larger style can exceed the crop after editing has started.
            session.edit_annotation_settings(|a| a.apply_size(72.));
            session.refresh_inline_text(&mut text);
            let area = text_area(session.selection().bounds().unwrap()).unwrap();
            assert_eq!(text.bounds().top(), area.top());
            assert_eq!(text.bounds().bottom(), area.bottom());
        });
    }

    #[test]
    fn new_text_fits_at_crop_corners_and_reopens_without_moving() {
        with_test_font(|| {
            let frame = Capture::for_test((0, 0), 1.25);
            let mut session = ScreenshotSession::new(vec![Arc::new(frame)], Vec::new());
            session.select_all();
            session.toggle_annotation_tool(annotation::ShapeKind::Text);
            session.edit_annotations(|a| a.set_tool_size(16.));
            let crop = session.selection().bounds().unwrap();
            let area = text_area(crop).unwrap();
            assert!(session.new_inline_text(crop.bottom_right()).is_none());
            assert!(!session.blocked());
            let text = session.new_inline_text(crop.origin).unwrap();
            assert_eq!(text.origin, area.origin);
            session.finish_inline_text(text, false);

            let click = crop.bottom_right() - point(px(1.), px(1.));
            let mut text = session.new_inline_text(click).unwrap();
            text.editor.insert("a");
            session.refresh_inline_text(&mut text);
            let bounds = text.bounds();
            assert!(bounds.right() <= area.right());
            assert_eq!(bounds.bottom(), area.bottom());
            session.finish_inline_text(text, true);
            let available = session
                .text_bounds("test-output", bounds.origin, 16.)
                .unwrap();
            assert!(session.begin_text_edit(0));
            let reopened = session.reopen_inline_text(available, "a");
            assert_eq!(reopened.bounds(), bounds);
        });
    }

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
            let mut edit = session.reopen_inline_text(available, value);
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

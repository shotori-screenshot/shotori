//! Text annotation editing. Layout is in raster pixels, the public geometry
//! is relative to the top left of the annotation in logical desktop pixels.
use super::{TextStyle, content_width, resize_buffer, text_buffer, with_fonts};
use ::geometry::{Bounds, Pixels, Point, Size, point, px, size};
use cosmic_text::{Action, Affinity, Cursor, Edit, Editor, Motion, Selection};

// Keep layout caches out of history. A restored edit uses the current style.
struct Snapshot {
    text: String,
    cursor: Cursor,
    selection: Selection,
}

/// A single inline editing session, independent of the native input method.
pub struct InlineEditor {
    editor: Editor<'static>,
    available: Size<Pixels>,
    fixed_size: Option<Size<Pixels>>,
    size: Size<Pixels>,
    style: TextStyle,
    font: f32,
    scale: f32,
    composition: Option<(Snapshot, Cursor)>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
}

impl crate::Annotations {
    /// A new label uses the tool preset even while another label is selected.
    pub fn new_text_editor(&self, available: Size<Pixels>, scale: f32) -> InlineEditor {
        InlineEditor::new("", available, self.preset.text, &self.text_style, scale)
    }

    /// A moved label can have more room now than when it first wrapped.
    /// Rotation is temporarily cleared during editing and doesn't affect wrapping.
    pub fn unchanged_text_bounds(&self, value: &str) -> Option<Bounds<Pixels>> {
        let (_, original) = self.text_original.as_ref()?;
        let style = self.text_style();
        (original.text.as_deref() == Some(value)
            && original.size() == self.text_size()
            && original.text_style.attrs() == style.attrs()
            && original.text_style.inset() == style.inset()
            && original.text_style.wrap == style.wrap)
            .then_some(original.bounds)
    }
}

impl InlineEditor {
    pub fn new(
        initial: &str,
        available: Size<Pixels>,
        font: f32,
        style: &TextStyle,
        scale: f32,
    ) -> Self {
        let mut editor = Editor::new(text_buffer(initial, font * scale, style));
        editor.set_cursor(end(&editor));
        let mut this = Self {
            editor,
            available,
            fixed_size: None,
            size: available,
            style: style.clone(),
            font,
            scale,
            composition: None,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        this.layout();
        this
    }

    /// Preserve the original wrapping box until the text or its metrics change.
    pub fn set_fixed_size(&mut self, fixed: Option<Size<Pixels>>) {
        if self.fixed_size != fixed {
            self.fixed_size = fixed;
            self.layout();
        }
    }

    pub fn restyle(&mut self, font: f32, style: &TextStyle, scale: f32) -> bool {
        if (self.font, &self.style, self.scale) == (font, style, scale) {
            return false;
        }
        self.font = font;
        self.style = style.clone();
        self.scale = scale;
        self.restore(&self.snapshot());
        true
    }

    fn inset(&self) -> f32 {
        (self.style.inset() * self.scale).round()
    }

    /// One em at the start of the first line, independent of the current
    /// cursor, soft wraps, and any clipping at the bottom of the crop.
    pub fn first_em(&self) -> Bounds<Pixels> {
        let metrics = self.editor.with_buffer(|b| b.metrics());
        self.rect(0., 0., metrics.font_size, metrics.line_height)
    }

    pub fn set_available(&mut self, available: Size<Pixels>) {
        if self.available != available {
            self.available = available;
            self.layout();
        }
    }

    fn layout(&mut self) {
        let inset = self.inset();
        let scale = self.scale;
        let area = self.fixed_size.unwrap_or(self.available);
        let max_width = f32::from(area.width) * scale;
        let limit = (f32::from(area.height) * scale).round();
        self.size = self.editor.with_buffer_mut(|b| {
            resize_buffer(b, content_width(max_width, inset), limit);
            if self.fixed_size.is_some() {
                return area;
            }
            // Reflow at the measured width too, just as rasterize will do for the sprite.
            let width = b.layout_runs().map(|r| r.line_w).fold(1., f32::max).ceil() + 2. * inset;
            let width = width.min(max_width);
            resize_buffer(b, content_width(width, inset), limit);
            let height = b
                .layout_runs()
                .map(|r| r.line_top + r.line_height)
                .fold(b.metrics().line_height, f32::max)
                .ceil()
                + 2. * inset;
            size(
                px(width / scale),
                px(height / scale).min(self.available.height),
            )
        });
    }

    pub fn size(&self) -> Size<Pixels> {
        self.size
    }

    pub fn value(&self) -> String {
        self.editor.with_buffer(|b| {
            b.lines
                .iter()
                .map(|line| line.text())
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.value(),
            cursor: self.editor.cursor(),
            selection: self.editor.selection(),
        }
    }

    fn restore(&mut self, state: &Snapshot) {
        self.editor = Editor::new(text_buffer(
            &state.text,
            self.font * self.scale,
            &self.style,
        ));
        self.editor.set_cursor(state.cursor);
        self.editor.set_selection(state.selection);
        self.layout();
    }

    pub fn composing(&self) -> bool {
        self.composition.is_some()
    }

    /// Each preedit replaces the entire composition, including any originally
    /// selected text. Cancelling restores both the text and the selection.
    pub fn preedit(&mut self, text: &str) {
        if let Some((state, _)) = self.composition.take() {
            self.restore(&state);
        }
        if !text.is_empty() {
            let before = self.snapshot();
            let (start, _) = self.range();
            self.editor.insert_string(text, None);
            self.composition = Some((before, start));
            self.layout();
        }
    }

    pub fn insert(&mut self, text: &str) {
        self.preedit("");
        self.replace(self.snapshot(), text);
    }

    fn replace(&mut self, before: Snapshot, text: &str) {
        self.editor.insert_string(text, None);
        self.layout();
        if before.text != self.value() {
            self.undo.push(before);
            if self.undo.len() > 100 {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    fn history(&mut self, redo: bool) {
        let next = if redo {
            self.redo.pop()
        } else {
            self.undo.pop()
        };
        if let Some(next) = next {
            let current = self.snapshot();
            if redo {
                self.undo.push(current)
            } else {
                self.redo.push(current)
            }
            self.restore(&next);
        }
    }

    fn range(&self) -> (Cursor, Cursor) {
        let cursor = self.editor.cursor();
        self.editor.selection_bounds().unwrap_or((cursor, cursor))
    }

    pub fn selected_text(&self) -> Option<String> {
        self.editor.copy_selection().filter(|text| !text.is_empty())
    }

    pub fn selection_utf16(&self) -> (u32, u32) {
        let (start, end) = self.range();
        self.editor.with_buffer(|b| {
            let offset = |c: Cursor| {
                let lines: usize = b.lines[..c.line]
                    .iter()
                    .map(|line| line.text().encode_utf16().count() + 1)
                    .sum();
                (lines + b.lines[c.line].text()[..c.index].encode_utf16().count()) as u32
            };
            (offset(start), offset(end))
        })
    }

    fn extend(&mut self, shift: bool) {
        if !shift {
            self.editor.set_selection(Selection::None);
        } else if self.editor.selection() == Selection::None {
            self.editor
                .set_selection(Selection::Normal(self.editor.cursor()));
        }
    }

    fn moved(&mut self, cursor: Cursor, motion: Motion) -> Option<Cursor> {
        with_fonts(|fonts| {
            self.editor
                .with_buffer_mut(|b| b.cursor_motion(fonts, cursor, None, motion))
                .map(|(cursor, _)| cursor)
        })
    }

    pub fn key(&mut self, key: &str, ctrl: bool, shift: bool) {
        if self.composing() {
            return;
        }
        let motion = match key {
            "left" if ctrl => Motion::LeftWord,
            "right" if ctrl => Motion::RightWord,
            "home" if ctrl => Motion::BufferStart,
            "end" if ctrl => Motion::BufferEnd,
            "left" => Motion::Left,
            "right" => Motion::Right,
            "up" => Motion::Up,
            "down" => Motion::Down,
            "home" => Motion::Home,
            "end" => Motion::End,
            "a" if ctrl => {
                self.editor
                    .set_selection(Selection::Normal(Cursor::new(0, 0)));
                self.editor.set_cursor(end(&self.editor));
                return;
            }
            "z" | "y" if ctrl => return self.history(key == "y" || shift),
            "enter" => return self.insert("\n"),
            "backspace" | "delete" => {
                let before = self.snapshot();
                let (start, end) = self.range();
                if (start.line, start.index) == (end.line, end.index) {
                    // Move by a grapheme cluster, not a Unicode scalar.
                    let step = match (key, ctrl) {
                        ("backspace", true) => Motion::PreviousWord,
                        ("backspace", false) => Motion::Previous,
                        (_, true) => Motion::NextWord,
                        (_, false) => Motion::Next,
                    };
                    if let Some(other) = self.moved(self.editor.cursor(), step) {
                        self.editor.set_selection(Selection::Normal(other));
                    }
                }
                return self.replace(before, "");
            }
            _ => return,
        };
        let selected = self.editor.selection_bounds();
        self.extend(shift);
        if !shift
            && !ctrl
            && matches!(key, "left" | "right")
            && let Some((start, end)) = selected
            && (start.line, start.index) != (end.line, end.index)
        {
            self.editor
                .set_cursor(if key == "left" { start } else { end });
        } else {
            with_fonts(|fonts| self.editor.action(fonts, Action::Motion(motion)));
        }
    }

    fn word_at(&mut self, hit: Cursor) -> Option<(Cursor, Cursor)> {
        // hit() gives an insertion boundary. On the trailing half of a
        // grapheme, the character under the pointer precedes that boundary.
        let first = match hit.affinity {
            Affinity::Before => self.moved(hit, Motion::Previous)?,
            Affinity::After => hit,
        };
        let line_len = self.editor.with_buffer(|b| b.lines[hit.line].text().len());
        if first.line != hit.line || first.index >= line_len {
            return None;
        }

        // Unicode word motion skips separators and falls back to the line
        // end. Check both bounds so a gap doesn't select the adjacent words.
        let next = self.moved(first, Motion::NextWord)?;
        let start = self.moved(next, Motion::PreviousWord)?;
        let end = self.moved(start, Motion::NextWord)?;
        if start.index <= first.index && first.index < end.index {
            Some((start, Cursor::new(hit.line, end.index)))
        } else {
            Some((first, self.moved(first, Motion::Next)?))
        }
    }

    pub fn press(&mut self, local: Point<Pixels>, shift: bool, double: bool) {
        self.preedit("");
        let x = f32::from(local.x) * self.scale - self.inset();
        let y = f32::from(local.y) * self.scale - self.inset();
        if let Some(cursor) = self.editor.with_buffer(|b| b.hit(x, y)) {
            if double && let Some((start, end)) = self.word_at(cursor) {
                self.editor.set_selection(Selection::Normal(start));
                self.editor.set_cursor(end);
            } else {
                self.extend(shift);
                self.editor.set_cursor(cursor);
            }
        }
    }

    pub fn drag(&mut self, local: Point<Pixels>) {
        if !self.composing() {
            self.press(local, true, false);
        }
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        let edge = |n| px((n + self.inset()) / self.scale);
        Bounds::new(
            point(edge(x), edge(y)),
            size(px(w / self.scale), px(h / self.scale)),
        )
    }

    pub fn caret(&self) -> Bounds<Pixels> {
        let cursor = self.editor.cursor();
        self.editor.with_buffer(|b| {
            // A paste can extend below the crop. Keep the full value for
            // undo and editing, without scrolling away from the actual preview.
            let mut caret = Bounds::new(point(px(0.), self.size.height), Size::default());
            for run in b.layout_runs() {
                if let Some(x) = run.cursor_position(&cursor) {
                    caret = self.rect(x, run.line_top, self.scale, run.line_height);
                    // Two rows may share a byte offset at a soft wrap.
                    if cursor.affinity == Affinity::Before {
                        break;
                    }
                }
            }
            // An exactly fitting final glyph still needs a visible stroke
            // inside the crop, even when the right edge is fractional.
            if caret.left() <= self.available.width + px(0.5 / self.scale) {
                caret.origin.x = caret.left().min(self.available.width - caret.size.width);
            }
            caret.intersect(&Bounds::new(Point::default(), self.available))
        })
    }

    fn spans(&self, start: Cursor, end: Cursor) -> Vec<Bounds<Pixels>> {
        self.editor.with_buffer(|b| {
            b.layout_runs()
                .filter(|r| (start.line..=end.line).contains(&r.line_i))
                .flat_map(|r| {
                    r.highlight(start, end)
                        .map(move |(x, w)| self.rect(x, r.line_top, w, r.line_height))
                })
                .map(|rect| rect.intersect(&Bounds::new(Point::default(), self.size)))
                .filter(|rect| rect.size.width > px(0.) && rect.size.height > px(0.))
                .collect()
        })
    }

    pub fn highlights(&self) -> Vec<Bounds<Pixels>> {
        self.editor
            .selection_bounds()
            .map_or_else(Vec::new, |(a, b)| self.spans(a, b))
    }

    pub fn underlines(&self) -> Vec<Bounds<Pixels>> {
        self.composition
            .as_ref()
            .map_or_else(Vec::new, |(_, start)| {
                self.spans(*start, self.editor.cursor())
            })
    }
}

fn end(editor: &Editor<'_>) -> Cursor {
    editor.with_buffer(|b| {
        let last = b.lines.len() - 1;
        Cursor::new(last, b.lines[last].text().len())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{TextWrap, styled_buffer, with_test_font};

    fn session(text: &str) -> InlineEditor {
        InlineEditor::new(
            text,
            size(px(900.), px(480.)),
            24.,
            &TextStyle::default(),
            1.25,
        )
    }

    #[test]
    fn double_click_selects_the_hit_word_on_either_side_of_a_glyph() {
        with_test_font(|| {
            for (text, byte, expected) in [
                ("one two", 4, "two"),
                ("one two", 2, "one"),
                ("one a two", 4, "a"),
                ("one é two", 4, "é"),
                ("one e\u{301} two", 4, "e\u{301}"),
                ("one can't two", 7, "can't"),
                ("one two", 3, " "),
                ("one,two", 3, ","),
                ("one ", 3, " "),
            ] {
                let mut input = session(text);
                let glyph = input.editor.with_buffer(|b| {
                    let run = b.layout_runs().next().unwrap();
                    let hit = run.glyphs.iter().find(|g| g.start == byte).unwrap();
                    input.rect(hit.x, run.line_top, hit.w, run.line_height)
                });
                for fraction in [0.25, 0.75] {
                    let x = glyph.left() + glyph.size.width * fraction;
                    input.press(point(x, glyph.center().y), false, true);
                    assert_eq!(
                        input.selected_text().as_deref(),
                        Some(expected),
                        "{text:?} at {byte} ({fraction})"
                    );
                }
            }
        });
    }

    #[test]
    fn repeated_letters_share_the_raster_layout_and_click_target() {
        with_test_font(|| {
            let mut input = session("sdfsd");
            for _ in 0..42 {
                input.insert("f");
            }
            for scale in [1., 1.25, 2.] {
                let style = TextStyle {
                    background: Some(0x112233ff),
                    outline: Some(0xffffffff),
                    ..TextStyle::default()
                };
                input.restyle(24., &style, scale);
                let inset = (style.inset() * scale).round();
                let width = f32::from(input.size().width) * scale;
                let raster = styled_buffer(
                    &input.value(),
                    content_width(width, inset),
                    (f32::from(input.size().height) * scale).round(),
                    24. * scale,
                    &style,
                );
                let run = raster.layout_runs().next().unwrap();
                let last = run.glyphs.last().unwrap();
                let end = (inset + last.x + last.w) / scale;
                let caret = input.caret();
                assert!((f32::from(caret.left()) - end).abs() < 0.01);
                assert_eq!(caret.top(), px(inset / scale));
                input.press(point(px(0.), caret.center().y), false, false);
                input.drag(point(px(end), caret.center().y));
                assert_eq!(input.selected_text(), Some(input.value()));
                assert!((f32::from(input.highlights()[0].right()) - end).abs() < 0.01);
                input.key("right", false, false);
            }
            input.insert("x");
            assert_eq!(input.value(), format!("sdfsd{}x", "f".repeat(42)));
        });
    }

    #[test]
    fn caret_remains_visible_at_the_right_crop_edge() {
        with_test_font(|| {
            let style = TextStyle::default();
            let mut input = session("last");
            for scale in [1., 1.25, 2.] {
                input.restyle(24., &style, scale);
                let area = input.size();
                let exact = InlineEditor::new("last", area, 24., &style, scale);
                assert_eq!(exact.caret().right(), area.width);
                assert_eq!(exact.caret().size.width, px(1.));
            }
        });
    }

    #[test]
    fn composition_cancel_and_commit_restore_selection_and_history() {
        with_test_font(|| {
            let mut input = session("🦀\nold");
            input.key("home", false, true);
            assert_eq!(input.selection_utf16(), (3, 6));
            input.preedit("n");
            input.preedit("ni");
            assert_eq!(input.value(), "🦀\nni");
            assert_eq!(input.underlines().len(), 1);
            input.preedit("");
            assert_eq!(input.selected_text().as_deref(), Some("old"));
            input.preedit("ni");
            input.insert("你");
            assert_eq!(input.value(), "🦀\n你");
            assert_eq!(input.selection_utf16(), (4, 4));
            assert!(!input.composing());
            assert!(input.underlines().is_empty());
            input.restyle(30., &TextStyle::default(), 2.);
            input.key("z", true, false);
            assert_eq!(input.selected_text().as_deref(), Some("old"));
            input.key("z", true, true);
            assert_eq!(input.value(), "🦀\n你");
            assert_eq!(input.caret().size.height, px(40.5));
        });
    }

    #[test]
    fn empty_lines_and_grapheme_deletion_preserve_the_cursor() {
        with_test_font(|| {
            let mut input = session("");
            input.insert("e\u{301}");
            input.key("backspace", false, false);
            assert_eq!(input.value(), "");
            input.key("z", true, false);
            assert_eq!(input.selection_utf16(), (2, 2));
            input.key("enter", false, true);
            input.key("enter", false, true);
            assert_eq!(input.value(), "e\u{301}\n\n");
            assert_eq!(input.caret().left(), px(0.));
            assert!((f32::from(input.caret().top()) - 64.8).abs() < 0.01);
            input.key("up", false, false);
            assert_eq!(input.selection_utf16(), (3, 3));
            input.key("delete", false, false);
            assert_eq!(input.value(), "e\u{301}\n");
            input.key("a", true, false);
            input.insert("");
            assert_eq!(input.value(), "");
        });
    }

    #[test]
    fn overflow_keeps_the_text_without_scrolling_the_preview() {
        with_test_font(|| {
            let limit = size(px(100.), px(36.));
            let mut input = InlineEditor::new("", limit, 24., &TextStyle::default(), 1.);
            input.insert("first\r\nsecond\nthird");
            assert_eq!(input.value(), "first\nsecond\nthird");
            assert_eq!(input.size().height, limit.height);
            assert_eq!(input.caret().size.height, px(0.));
            input.key("home", true, false);
            assert_eq!(input.caret().top(), px(0.));
            input.key("a", true, false);
            assert!(
                input
                    .highlights()
                    .iter()
                    .all(|r| r.bottom() <= limit.height)
            );
            input.insert("short");
            assert_eq!(input.value(), "short");
            assert!(input.caret().size.height > px(0.));
        });
    }

    #[test]
    fn wrapped_line_starts_and_ends_respect_click_affinity() {
        with_test_font(|| {
            let style = TextStyle {
                wrap: TextWrap::Character,
                ..TextStyle::default()
            };
            let mut input =
                InlineEditor::new("mmmmmmmm", size(px(80.), px(300.)), 24., &style, 1.25);
            let row = input.caret().size.height;
            input.press(point(px(0.), row * 1.5), false, false);
            assert_eq!(input.caret().top(), row);
            let start = input.selection_utf16();
            input.press(point(input.size().width, row * 0.5), false, false);
            assert_eq!(input.selection_utf16(), start);
            assert_eq!(input.caret().top(), px(0.));
            input.key("a", true, false);
            assert!(input.highlights().len() >= 2);
        });
    }
}

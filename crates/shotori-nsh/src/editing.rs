//! The native host handles input method events. The annotation editor owns
//! the document, its layout and all hit testing, including during preedit.
use super::*;
use geometry::Point;
use model::session::InlineText;

mod field;
pub(super) use field::{Field, Mounted, Paint};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Event {
    Badge(String),
    Insert(String),
    Clipboard { revision: u64, value: String },
    Preedit(String),
    Key(actions::Keystroke),
}

impl Event {
    pub(super) fn edit_key(stroke: actions::Keystroke) -> Option<Self> {
        match stroke.key.as_str() {
            "a" | "z" | "y" if stroke.modifiers.control => Some(Self::Key(stroke)),
            "left" | "right" | "up" | "down" | "home" | "end" | "backspace" | "delete"
            | "enter" | "escape" => Some(Self::Key(stroke)),
            _ => None,
        }
    }
}

pub(super) struct Editing {
    output: usize,
    pub id: u64,
    revision: u64,
    kind: Kind,
}

enum Kind {
    Text(Box<InlineText>),
    Badge {
        index: usize,
        before: Box<annotation::Shape>,
        value: String,
    },
}

impl Editing {
    pub fn badge(output: usize, id: u64, index: usize, before: annotation::Shape) -> Self {
        Self {
            output,
            id,
            revision: 0,
            kind: Kind::Badge {
                index,
                value: before.number.unwrap_or(1).to_string(),
                before: Box::new(before),
            },
        }
    }

    pub fn inline_mut(&mut self) -> Option<&mut InlineText> {
        match &mut self.kind {
            Kind::Text(text) => Some(text),
            Kind::Badge { .. } => None,
        }
    }
}

impl Session {
    pub(super) fn inline(&self) -> Option<&InlineText> {
        match &self.text.as_ref()?.kind {
            Kind::Text(text) => Some(text),
            Kind::Badge { .. } => None,
        }
    }

    pub(super) fn start_text(
        &mut self,
        output: usize,
        mut text: InlineText,
        click: Option<Point<Pixels>>,
    ) {
        if let Some(click) = click {
            text.press(click, false, false);
        }
        self.last_press = None;
        self.edit_id += 1;
        self.text = Some(Editing {
            output,
            id: self.edit_id,
            revision: 0,
            kind: Kind::Text(Box::new(text)),
        });
    }

    pub(super) fn forward_key(&self, key: &str, modified: bool) -> bool {
        // Even Escape and Return must reach the IME first. Some IMEs keep
        // their entire preedit in a candidate window, with no local text.
        self.controls.native_menu
            || if self.controls.picker.is_some() {
                modified || key != "escape"
            } else {
                self.text.is_some()
                    && (self.inline().is_some() || modified || !matches!(key, "escape" | "enter"))
            }
    }

    pub(super) fn field_hit(&self, index: usize, x: f32, y: f32) -> bool {
        let Some(edit) = &self.text else { return false };
        let Some(output) = self.outputs.get(index) else {
            return false;
        };
        let p = self.editor.to_global(&output.name, point(px(x), px(y)));
        match &edit.kind {
            Kind::Text(text) => text.bounds().contains(&p),
            Kind::Badge { before, .. } => {
                let mut b = before.bounds;
                b.size.width = b.size.width.max(px(68.));
                edit.output == index && b.contains(&p)
            }
        }
    }

    pub(super) fn text_pointer(
        &mut self,
        index: usize,
        event: Input,
        x: f32,
        y: f32,
    ) -> Result<bool> {
        let Some(Editing {
            kind: Kind::Text(text),
            id,
            revision,
            ..
        }) = &mut self.text
        else {
            return Ok(false);
        };
        if self.editor.toolbar_drag_active() || self.controls.native_menu {
            return Ok(false);
        }
        let name = &self.outputs.get(index).context("unknown text window")?.name;
        let global = self.editor.to_global(name, point(px(x), px(y)));
        let press = matches!(event, Input::Press)
            && self.controls.picker.is_none()
            && self.controls.menu.is_none()
            && text.bounds().contains(&global);
        if !press && !(text.dragging() && matches!(event, Input::Motion | Input::Release)) {
            return Ok(false);
        }
        let double = press && double_press(&mut self.last_press, global);
        if press && text.editor.composing() {
            // Replacing the native focus target resets its input context.
            // Late commits from the old target must not land at the click.
            self.edit_id += 1;
            *id = self.edit_id;
        }
        if press {
            text.press(global, self.shift, double);
        } else if !text.drag_to(global, matches!(event, Input::Release)) {
            return Ok(true);
        }
        *revision += 1;
        self.publish(false)?;
        Ok(true)
    }

    pub(super) fn text_event(&mut self, id: u64, event: Event) -> Result<()> {
        let Some(edit) = self.text.as_mut().filter(|edit| edit.id == id) else {
            return Ok(());
        };
        match (&mut edit.kind, event) {
            (Kind::Badge { index, value, .. }, Event::Badge(next)) => {
                *value = next;
                if let Ok(n) = value.trim().parse() {
                    self.editor.preview_number_edit(*index, n);
                }
            }
            (Kind::Text(t), Event::Insert(value)) => t.editor.insert(&value),
            (Kind::Text(t), Event::Clipboard { revision, value })
                if revision == edit.revision && !t.editor.composing() =>
            {
                t.editor.insert(&value);
            }
            (Kind::Text(t), Event::Preedit(value)) => t.editor.preedit(&value),
            (Kind::Text(t), Event::Key(stroke)) => {
                let key = stroke.key.as_str();
                let m = stroke.modifiers;
                if !m.control && !m.shift && !m.alt && matches!(key, "escape" | "enter") {
                    self.finish_input(key == "enter");
                    self.editor.finish_or_exit_annotation();
                    return self.paint();
                }
                t.editor.key(key, m.control, m.shift);
            }
            _ => return Ok(()),
        }
        edit.revision += 1;
        self.publish(false)
    }

    pub(super) fn finish_input(&mut self, commit: bool) {
        let Some(edit) = self.text.take() else { return };
        match edit.kind {
            Kind::Text(text) => self.editor.finish_inline_text(*text, commit),
            Kind::Badge {
                index,
                before,
                value,
            } => {
                let parsed = value
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|n| commit && *n > 0);
                self.editor.set_blocked(false);
                self.editor.edit_annotations(|a| match parsed {
                    Some(n) => {
                        a.preview_number(index, n);
                        a.commit_move(index, *before);
                    }
                    None => a.preview_number(index, before.number.unwrap_or(1)),
                });
            }
        }
    }
}

pub(super) fn double_press(
    last_press: &mut Option<(std::time::Instant, Point<Pixels>)>,
    global: Point<Pixels>,
) -> bool {
    let now = std::time::Instant::now();
    let double = last_press
        .replace((now, global))
        .is_some_and(|(then, last)| {
            now.duration_since(then) < std::time::Duration::from_millis(400)
                && f32::from(global.x - last.x).hypot(f32::from(global.y - last.y)) <= 4.
        });
    if double {
        *last_press = None;
    }
    double
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::selected_session;

    #[test]
    fn moving_during_preedit_rejects_late_commits_and_only_saves_confirmed_text() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        s.act("text")?;
        s.input(0, Input::Press, 150., 130.)?;
        s.input(0, Input::Release, 150., 130.)?;
        let id = s.edit_id;
        s.text_event(id, Event::Insert("abcde".into()))?;
        s.text_event(id, Event::Preedit("ni hao".into()))?;
        assert!(s.inline().unwrap().editor.composing());
        s.input(0, Input::Press, 151., 130.)?;
        s.input(0, Input::Release, 151., 130.)?;
        assert_ne!(s.edit_id, id);
        s.text_event(id, Event::Insert("你好".into()))?;
        assert_eq!(s.inline().unwrap().editor.value(), "abcde");
        s.text_event(s.edit_id, Event::Insert("你".into()))?;
        s.text_event(s.edit_id, Event::Preedit("hao".into()))?;
        s.execute(bar::Action::Command("rectangle".into()))?;
        assert_eq!(
            s.editor.annotations().shape(0).unwrap().text.as_deref(),
            Some("你abcde")
        );
        Ok(())
    }

    #[test]
    fn delayed_clipboard_actions_cannot_overwrite_a_new_selection() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        s.act("text")?;
        s.input(0, Input::Press, 150., 130.)?;
        let id = s.edit_id;
        s.text_event(id, Event::Insert("abc".into()))?;
        let revision = s.text.as_ref().unwrap().revision;
        s.text_event(id, Event::Key(actions::parse_keystroke("ctrl-a").unwrap()))?;
        s.text_event(
            id,
            Event::Clipboard {
                revision,
                value: "stale".into(),
            },
        )?;
        assert_eq!(
            s.inline().unwrap().editor.selected_text().as_deref(),
            Some("abc")
        );
        let revision = s.text.as_ref().unwrap().revision;
        s.text_event(
            id,
            Event::Clipboard {
                revision,
                value: String::new(),
            },
        )?;
        assert!(s.inline().unwrap().editor.value().is_empty());
        Ok(())
    }
}

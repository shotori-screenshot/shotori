//! NSH 0.11.1 sends a 0 × 0 rectangle for custom text views. Smithay
//! discards that rectangle and may reuse the previous application's
//! cursor. Give GTK the real line geometry before the first keystroke.
use super::{Cell, Rc, Session, gdk, glib, gtk};
use crate::{bar::Action, editing::Event};
use geometry::{Bounds, Pixels};
use gtk::prelude::*;

pub(crate) struct InputMethod {
    window: glib::WeakRef<gtk::Window>,
    keys: gtk::EventControllerKey,
    context: gtk::IMMulticontext,
    dispatch: async_channel::Sender<Action>,
    target: Cell<Option<(u64, Bounds<Pixels>)>>,
    active: Cell<Option<u64>>,
    composing: Cell<bool>,
}

impl Session {
    pub(super) fn attach_ime(&mut self, index: usize, win: &gtk::Window) {
        // Register text-input-v3 before the exclusive layer takes keyboard
        // focus. Some compositors only send enter at that transition.
        let context = gtk::IMMulticontext::new();
        if context.context_id() == "wayland" {
            context.set_client_widget(Some(win));
            context.set_client_widget(None::<&gtk::Widget>);
        }
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let ime = Rc::new(InputMethod {
            window: win.downgrade(),
            keys,
            context,
            dispatch: self.dispatch.clone(),
            target: Cell::default(),
            active: Cell::default(),
            composing: Cell::default(),
        });
        let weak = Rc::downgrade(&ime);
        let send = move |event| {
            if let Some(ime) = weak.upgrade() {
                ime.send(event);
            }
        };
        let commit = send.clone();
        ime.context.connect_commit(move |_, text| {
            if !text.is_empty() {
                commit(Event::Insert(text.to_owned()));
            }
        });
        let preedit = send.clone();
        ime.context.connect_preedit_changed(move |context| {
            preedit(Event::Preedit(context.preedit_string().0.to_string()));
        });
        ime.context
            .connect_preedit_end(move |_| send(Event::Preedit(String::new())));
        // Queue navigation alongside commits. A round trip through NSH
        // would let a following character overtake a cursor move.
        let weak = Rc::downgrade(&ime);
        ime.keys.connect_key_pressed(move |_, key, _, mods| {
            use gdk::ModifierType as M;
            let Some(ime) = weak.upgrade().filter(|ime| ime.active.get().is_some()) else {
                return glib::Propagation::Proceed;
            };
            if mods.intersects(M::SUPER_MASK | M::META_MASK) {
                return glib::Propagation::Proceed;
            }
            let stroke = actions::Keystroke::from_event(
                &super::editor_key(key),
                actions::Modifiers {
                    control: mods.contains(M::CONTROL_MASK),
                    shift: mods.contains(M::SHIFT_MASK),
                    alt: mods.contains(M::ALT_MASK),
                    ..Default::default()
                },
            );
            if let Some(event) = Event::edit_key(stroke) {
                if !ime.composing.get() {
                    ime.send(event);
                }
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        let weak = Rc::downgrade(&ime);
        win.connect_is_active_notify(move |win| {
            if let Some(ime) = weak.upgrade() {
                ime.sync(win);
            }
        });
        self.outputs[index].ime = Some(ime);
    }
}

impl InputMethod {
    fn send(&self, event: Event) {
        let Some(id) = self.active.get() else { return };
        match &event {
            // Some IMs report both an empty preedit and a preedit-end.
            Event::Preedit(value) => {
                if !self.composing.replace(!value.is_empty()) && value.is_empty() {
                    return;
                }
            }
            Event::Insert(_) => self.composing.set(false),
            _ => {}
        }
        let _ = self.dispatch.try_send(Action::Text(id, event));
    }

    pub(crate) fn update(&self, target: Option<(u64, Bounds<Pixels>)>) {
        if self.target.replace(target) != target
            && let Some(win) = self.window.upgrade()
        {
            self.sync(&win);
        }
    }

    fn sync(&self, win: &gtk::Window) {
        let target = self.target.get().filter(|_| win.is_active());
        // GTK resets the old context synchronously on detachment. Ignore
        // those callbacks, but reuse the context to keep the selected IM.
        if self.active.get() != target.map(|(id, _)| id) && self.active.get().is_some() {
            self.send(Event::Preedit(String::new()));
            self.active.set(None);
            self.keys.set_im_context(None::<&gtk::IMContext>);
            self.context.focus_out();
        }
        let Some((id, line)) = target else { return };
        if self.keys.widget().is_none() {
            // Install after NSH mounts its key capture. GTK runs the newest
            // controller first, so the IM can consume Enter and Escape.
            win.add_controller(self.keys.clone());
            self.context.set_client_widget(Some(win));
        }
        self.context.set_cursor_location(&cursor_rect(line));
        if self.active.get().is_none() {
            self.active.set(Some(id));
            self.keys.set_im_context(Some(&self.context));
            self.context.focus_in();
        }
    }
}

impl Drop for InputMethod {
    fn drop(&mut self) {
        self.context.set_client_widget(None::<&gtk::Widget>);
    }
}

// The field is already in window-local logical coordinates. GTK applies
// the output scale. Use one insertion column, even for a long preedit.
fn cursor_rect(line: Bounds<Pixels>) -> gdk::Rectangle {
    let round = |v: Pixels| f32::from(v).round() as i32;
    let top = round(line.top());
    gdk::Rectangle::new(
        round(line.left()),
        top,
        1,
        (round(line.bottom()) - top).max(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use geometry::{point, px, size};

    #[test]
    fn wayland_candidate_uses_one_logical_column_and_the_full_line_height() {
        let line = Bounds::new(point(px(655.2), px(537.4)), size(px(87.), px(32.4)));
        let rect = cursor_rect(line);
        assert_eq!((rect.x(), rect.y()), (655, 537));
        assert_eq!((rect.width(), rect.height()), (1, 33));
        // A completely clipped caret must still supersede the previous
        // application's rectangle in Smithay.
        let clipped = cursor_rect(Bounds::new(line.origin, Default::default()));
        assert_eq!((clipped.width(), clipped.height()), (1, 1));
    }
}

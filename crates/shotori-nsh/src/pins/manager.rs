//! Keep transient ownership separate from the lifetime of the image windows.
use super::*;
use std::rc::Weak;

type Notice = Option<String>;
type Mailbox = RefCell<Option<async_channel::Sender<Notice>>>;

#[derive(Default)]
struct OutputGroup {
    active: RefCell<Weak<Mailbox>>,
}

#[derive(Default)]
pub(super) struct Membership {
    group: Rc<OutputGroup>,
    mailbox: Rc<Mailbox>,
}

impl Membership {
    pub fn subscribe(&self) -> async_channel::Receiver<Notice> {
        let (tx, rx) = async_channel::bounded(1);
        self.mailbox.replace(Some(tx));
        rx
    }

    pub fn notify(&self, label: Notice) {
        // Moving an inactive pin must not dismiss the active pin's feedback.
        let mut active = self.group.active.borrow_mut();
        if let Some(previous) = active.upgrade()
            && !Rc::ptr_eq(&previous, &self.mailbox)
        {
            if label.is_none() {
                return;
            }
            send(&previous, None);
        }
        *active = if label.is_some() {
            Rc::downgrade(&self.mailbox)
        } else {
            Weak::new()
        };
        send(&self.mailbox, label);
    }
}

fn send(mailbox: &Mailbox, label: Notice) {
    if let Some(tx) = mailbox.borrow().as_ref()
        && let Err(err) = tx.force_send(label)
    {
        eprintln!("[shotori] pin HUD: {err}");
    }
}

pub(super) struct PinManager {
    layout: Vec<DisplayGeometry>,
    groups: std::collections::HashMap<String, Rc<OutputGroup>>,
}
impl PinManager {
    pub fn new(layout: Vec<DisplayGeometry>) -> Self {
        Self {
            layout,
            groups: Default::default(),
        }
    }
    pub fn open(&mut self, spec: &mut PinSpec) -> Result<Pin> {
        let mut pin = Pin::new(spec, &self.layout)?;
        let group = self
            .groups
            .entry(pin.target.output_name.clone())
            .or_default();
        pin.member = group.join();
        Ok(pin)
    }
}

impl OutputGroup {
    fn join(self: &Rc<Self>) -> Membership {
        Membership {
            group: self.clone(),
            mailbox: Default::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_current_pin_owns_feedback_on_each_output() {
        let group = Rc::new(OutputGroup::default());
        let a = group.join();
        let b = group.join();
        let other = Rc::new(OutputGroup::default()).join();
        let (x, y, z) = (a.subscribe(), b.subscribe(), other.subscribe());
        other.notify(Some("50%".into()));
        a.notify(Some("89%".into()));
        b.notify(Some("90%".into()));
        a.notify(None);
        assert_eq!(x.try_recv(), Ok(None));
        assert_eq!(y.try_recv(), Ok(Some("90%".into())));
        assert_eq!(z.try_recv(), Ok(Some("50%".into())));
        drop(a);
        b.notify(None);
        assert!(group.active.borrow().upgrade().is_none());
    }
}

//! The strip owns only marked crops. Every trip to the editor or an exit
//! closes the native surface and drains its input queue first.
use anyhow::Result;
use model::{
    collage::{Align, Collection, Direction, MAX_ITEMS},
    session::RasterSelection,
};

mod shortcut;
mod view;
pub use shortcut::forward_capture;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finish {
    Copy,
    Save,
    Pin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    Capture(Option<usize>),
    Finish(Finish),
    Discard,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Action {
    Remap,
    Preview,
    Close,
    Cancel,
    Discard,
    Next,
    Replace,
    Select(usize),
    Move(usize, usize),
    Earlier,
    Later,
    Remove,
    Undo,
    Redo,
    Direction(Direction),
    Align(Align),
    Gap(i32),
    Finish(Finish),
}

#[derive(Default)]
pub struct Strip {
    shortcut: Option<shortcut::Shortcut>,
    images: Collection,
    active: Option<u64>,
    output: String,
    expanded: bool,
    confirm: bool,
    notice: Option<String>,
    pub(super) position: Option<(i32, i32)>,
}

impl Strip {
    pub fn images(&self) -> &Collection {
        &self.images
    }

    pub fn output(&self) -> &str {
        &self.output
    }

    pub(super) fn expanded(&self) -> bool {
        self.expanded && !self.confirm
    }

    pub fn show(&mut self) -> Result<Request> {
        if self.shortcut.is_none() {
            match shortcut::Shortcut::start() {
                Ok(shortcut) => self.shortcut = shortcut,
                Err(error) => eprintln!("[shotori] collage shortcut unavailable: {error:#}"),
            }
        }
        super::linux::collage::show(self)
    }

    pub(super) fn arm_shortcut(&self, target: async_channel::WeakSender<Action>) {
        if let Some(shortcut) = &self.shortcut {
            shortcut.arm(target);
        }
    }

    pub fn warn(&mut self, message: String) {
        self.notice = Some(message);
        self.expanded = true;
    }

    pub fn commit(
        &mut self,
        output: String,
        crop: RasterSelection,
        replace: Option<usize>,
        finish: Option<Finish>,
    ) -> Option<Finish> {
        let result = match replace {
            Some(index) => self
                .images
                .replace(index, crop.width, crop.height, crop.rgba),
            None => self.images.append(crop.width, crop.height, crop.rgba),
        };
        if let Err(error) = result {
            eprintln!("[shotori] collage crop: {error:#}");
            self.warn(i18n::t!("collage.limit").into_owned());
            return None;
        }
        if self.output != output {
            self.position = None;
            self.output = output;
        }
        self.active = replace
            .and_then(|index| self.images.items().get(index))
            .or_else(|| self.images.items().last())
            .map(|item| item.id);
        if self.images.plan().is_err() {
            self.expanded = true;
            return None;
        }
        finish
    }

    fn index(&self) -> usize {
        self.images
            .items()
            .iter()
            .position(|image| Some(image.id) == self.active)
            .unwrap_or_else(|| self.images.items().len().saturating_sub(1))
    }

    pub(super) fn apply(&mut self, action: Action) -> Option<Request> {
        use Action::*;
        // A queued click from the previous row cannot confirm a discard.
        if self.confirm {
            if matches!(action, Discard) {
                return Some(Request::Discard);
            }
            if matches!(action, Cancel | Close) {
                self.confirm = false;
            }
            return None;
        }
        self.notice = None;
        let index = self.index();
        let mut layout = self.images.layout();
        let n = self.images.items().len();
        match action {
            Close if n == 0 && !self.images.can_undo() && !self.images.can_redo() => {
                return Some(Request::Discard);
            }
            Close => self.confirm = true,
            Preview => self.expanded = !self.expanded,
            Next if n < MAX_ITEMS => return Some(Request::Capture(None)),
            Replace if n > 0 => return Some(Request::Capture(Some(index))),
            Finish(action) if self.images.plan().is_ok() => return Some(Request::Finish(action)),
            Select(i) if i < n => self.active = Some(self.images.items()[i].id),
            Move(from, to) if from < n && to < n => {
                self.active = Some(self.images.items()[from].id);
                self.images.move_item(from, to);
            }
            Earlier if index > 0 => self.images.move_item(index, index - 1),
            Later => self.images.move_item(index, index + 1),
            Remove => {
                self.images.remove(index);
                self.active = self
                    .images
                    .items()
                    .get(index)
                    .or_else(|| self.images.items().last())
                    .map(|item| item.id);
            }
            Undo => self.images.undo(),
            Redo => self.images.redo(),
            Direction(d) => layout.direction = d,
            Align(a) => layout.align = a,
            Gap(step) => layout.gap = layout.gap.saturating_add_signed(step),
            _ => {}
        }
        if matches!(action, Direction(_) | Align(_) | Gap(_)) {
            self.images.set_layout(layout);
        }
        self.active = self.images.items().get(self.index()).map(|item| item.id);
        None
    }
}

pub(super) use view::{DETAIL_GAP, FOOTER, Frame, GRIP_WIDTH, MARGIN, ROW, root};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_blocks_stale_commands_and_empty_drafts_can_recover() -> Result<()> {
        let mut strip = Strip::default();
        strip.images.append(1, 1, vec![1; 4])?;
        strip.apply(Action::Close);
        assert_eq!(strip.apply(Action::Finish(Finish::Copy)), None);
        assert_eq!(strip.apply(Action::Next), None);
        strip.apply(Action::Cancel);
        strip.apply(Action::Remove);
        assert_eq!(strip.apply(Action::Finish(Finish::Save)), None);
        assert_eq!(strip.apply(Action::Replace), None);
        assert_eq!(strip.apply(Action::Next), Some(Request::Capture(None)));
        strip.apply(Action::Undo);
        assert_eq!(
            strip.apply(Action::Finish(Finish::Save)),
            Some(Request::Finish(Finish::Save))
        );
        strip.apply(Action::Close);
        assert_eq!(strip.apply(Action::Discard), Some(Request::Discard));
        Ok(())
    }

    #[test]
    fn moving_and_undoing_keep_the_recapture_target() -> Result<()> {
        let mut strip = Strip::default();
        for r in 0..3 {
            strip.images.append(1, 1, vec![r; 4])?;
        }
        strip.apply(Action::Select(1));
        strip.apply(Action::Earlier);
        assert_eq!(
            strip.apply(Action::Replace),
            Some(Request::Capture(Some(0)))
        );
        strip.apply(Action::Undo);
        assert_eq!(
            strip.apply(Action::Replace),
            Some(Request::Capture(Some(1)))
        );
        strip.apply(Action::Redo);
        assert_eq!(strip.images.items()[strip.index()].rgba[0], 1);
        strip.apply(Action::Gap(-10));
        strip.apply(Action::Undo);
        assert_eq!(strip.images.layout().gap, 8);
        Ok(())
    }
}

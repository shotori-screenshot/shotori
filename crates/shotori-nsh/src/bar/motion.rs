//! Presentation only. Keep control rectangles fixed during feedback.
use super::{Action, Content, kind};

pub(super) fn is_tool(cell: &super::Cell, action: &Action) -> bool {
    cell.panel == 0 && cell.active && matches!(action, Action::Command(id) if kind(id).is_some())
}

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) struct Layout {
    rows: usize,
    picker: bool,
    tool: Option<f32>,
    width: f32,
}

impl Layout {
    pub fn read(content: &Content) -> Self {
        let picker = content.picker.is_some();
        let tool = content
            .cells
            .iter()
            .zip(&content.actions)
            .find_map(|(cell, action)| is_tool(cell, action).then_some(cell.x));
        Self {
            rows: content.sizes.len() - usize::from(picker),
            picker,
            tool,
            width: content.sizes.first().map_or(0., |s| s[0]),
        }
    }

    pub fn offset(self, previous: Self) -> Option<f32> {
        let delta = previous.tool? - self.tool?;
        (self.width == previous.width && delta != 0.).then_some(delta)
    }

    pub fn enters(self, previous: Self, index: usize) -> bool {
        if index == self.rows {
            !previous.picker
        } else {
            index >= previous.rows
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Layout;

    #[test]
    fn only_new_rows_enter_even_when_a_picker_replaces_a_popup() {
        let main = Layout {
            rows: 1,
            ..Default::default()
        };
        let options = Layout { rows: 2, ..main };
        let popup = Layout { rows: 3, ..main };
        let picker = Layout {
            picker: true,
            ..options
        };
        assert!(main.enters(Layout::default(), 0));
        assert!(!options.enters(main, 0));
        assert!(options.enters(main, 1));
        assert!(!options.enters(options, 1));
        assert!(picker.enters(popup, 2));
        assert!(!picker.enters(picker, 2));
        assert!(popup.enters(picker, 2));
    }

    #[test]
    fn highlight_moves_between_visible_tools_on_the_same_row_only() {
        let first = Layout {
            tool: Some(12.5),
            width: 410.,
            ..Default::default()
        };
        let next = Layout {
            tool: Some(48.),
            ..first
        };
        assert_eq!(next.offset(first), Some(-35.5));
        assert_eq!(first.offset(next), Some(35.5));
        assert_eq!(first.offset(first), None);
        assert_eq!(
            first.offset(Layout {
                width: 370.,
                ..next
            }),
            None
        );
        assert_eq!(first.offset(Layout { tool: None, ..next }), None);
    }
}

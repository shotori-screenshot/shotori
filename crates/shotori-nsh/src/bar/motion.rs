//! Presentation only. Keep control rectangles fixed during feedback.
use super::{Action, Content, Paint, kind};

pub(super) fn is_tool(cell: &super::Cell, action: &Action) -> bool {
    cell.panel == 0 && cell.active && matches!(action, Action::Command(id) if kind(id).is_some())
}

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) struct Layout {
    rows: usize,
    picker: bool,
    tool: Option<f32>,
    width: f32,
    swatch: Option<Swatch>,
}

#[derive(Clone, Copy, PartialEq)]
struct Swatch {
    panel: usize,
    width: f32,
    x: f32,
    y: f32,
}

impl Layout {
    pub fn read(content: &Content) -> Self {
        let picker = content.picker.is_some();
        let tool = content
            .cells
            .iter()
            .zip(&content.actions)
            .find_map(|(cell, action)| is_tool(cell, action).then_some(cell.x));
        let swatch = content
            .cells
            .iter()
            .find(|c| c.active && matches!(c.paint, Paint::Color(_)))
            .map(|c| Swatch {
                panel: c.panel,
                width: content.sizes[c.panel][0],
                x: c.x + c.w / 2.,
                y: c.y,
            });
        Self {
            swatch,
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

    // Overflow can move colors to a different panel or wrap them onto a
    // second line. Never sweep the ring across unrelated controls.
    pub fn swatch_offset(self, previous: Self) -> Option<f32> {
        let from = previous.swatch?;
        let to = self.swatch?;
        (self.tool == previous.tool
            && from.panel == to.panel
            && from.width == to.width
            && from.y == to.y
            && from.x != to.x)
            .then_some(from.x - to.x)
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
    use super::{Layout, Swatch};

    #[test]
    fn ring_follows_only_visible_swatches_on_a_stable_line() {
        let start = Swatch {
            panel: 1,
            width: 400.,
            x: 70.25,
            y: 6.,
        };
        let layout = |s| Layout {
            swatch: Some(s),
            ..Default::default()
        };
        let end = Swatch { x: 225.75, ..start };
        assert_eq!(layout(end).swatch_offset(layout(start)), Some(-155.5));
        assert_eq!(layout(start).swatch_offset(layout(end)), Some(155.5));
        assert_eq!(layout(end).swatch_offset(Layout::default()), None);
        assert_eq!(
            layout(end).swatch_offset(Layout {
                tool: Some(1.),
                ..layout(start)
            }),
            None
        );
        for other in [
            end,
            Swatch { panel: 2, ..start },
            Swatch { y: 41., ..start },
            Swatch {
                width: 360.,
                ..start
            },
        ] {
            assert_eq!(layout(end).swatch_offset(layout(other)), None);
        }
    }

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

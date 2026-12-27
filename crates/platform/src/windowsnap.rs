//! Window discovery in signed logical desktop coordinates.

/// A visible toplevel in global logical coordinates, ready for
/// hit-testing. Built by whichever backend found its compositor.
#[derive(Clone, Debug, PartialEq)]
pub struct SnapRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub app_id: String,
    pub pid: Option<u32>,
    pub title: String,
    /// Original placement before clipping partially visible scrolling tiles.
    pub unclipped_bounds: geometry::Bounds<geometry::Pixels>,
    pub focused: bool,
    // A focused tile can remain below a floating window on Umbriel.
    focus_raises: bool,
    /// Stacking / focus-recency tiebreaker (millisecond focus timestamp on
    /// niri, layer + MRU focus rank on Sway, Hyprland and Umbriel, 0 when absent).
    pub recency: u64,
}

impl SnapRect {
    fn rect(x: f32, y: f32, w: f32, h: f32) -> geometry::Bounds<geometry::Pixels> {
        use geometry::*;
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }
    pub fn bounds(&self) -> geometry::Bounds<geometry::Pixels> {
        Self::rect(self.x, self.y, self.width, self.height)
    }
    pub fn with_unclipped_bounds(mut self, x: f32, y: f32, w: f32, h: f32) -> Self {
        self.unclipped_bounds = Self::rect(x, y, w, h);
        self
    }
    pub fn with_identity(mut self, pid: Option<u32>, title: String) -> Self {
        self.pid = pid;
        self.title = title;
        self
    }

    /// Shared tail of every backend's assembly: wrap an output-global
    /// logical rect plus metadata. Callers keep their own unit math
    /// (sources differ: f64 JSON numbers, f32 IPC sums); this only
    /// centralizes the field plumbing.
    pub fn from_xywh(
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        app_id: String,
        focused: bool,
        recency: u64,
    ) -> Self {
        Self {
            x,
            y,
            width: w,
            height: h,
            app_id,
            pid: None,
            title: String::new(),
            unclipped_bounds: Self::rect(x, y, w, h),
            focused,
            focus_raises: true,
            recency,
        }
    }

    /// Use the compositor's layer and recency order independently of
    /// keyboard focus. The latter still identifies the `--window` target.
    pub fn with_independent_stacking(mut self) -> Self {
        self.focus_raises = false;
        self
    }

    pub fn z_rank(&self) -> (bool, u64) {
        (self.focus_raises && self.focused, self.recency)
    }
}

/// Visible windows + focused-output hint from one compositor IPC round.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompositorSnapshot {
    pub rects: Vec<SnapRect>,
    pub focused_output: Option<String>,
}

impl CompositorSnapshot {
    /// Bounds of the focused visible window, if the compositor reported one.
    pub fn focused_window(&self) -> Option<&SnapRect> {
        self.rects.iter().filter(|r| r.focused).max_by(|a, b| {
            a.recency.cmp(&b.recency).then_with(|| {
                area(b)
                    .partial_cmp(&area(a))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        })
    }
}

/// Which window (if any) contains a point. Stacking rank wins, then
/// the smallest area — for overlapping floating
/// windows the innermost rect is almost always the intended target.
pub fn hit_test(rects: &[SnapRect], (px, py): (f32, f32)) -> Option<usize> {
    rects
        .iter()
        .enumerate()
        .filter(|(_, r)| px >= r.x && px <= r.x + r.width && py >= r.y && py <= r.y + r.height)
        .max_by(|(_, a), (_, b)| {
            a.z_rank().cmp(&b.z_rank()).then_with(|| {
                area(b)
                    .partial_cmp(&area(a))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
        })
        .map(|(i, _)| i)
}

fn area(r: &SnapRect) -> f32 {
    r.width * r.height
}

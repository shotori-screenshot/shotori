//! Smart regions for hover, click and wheel selection.
//!
//! Analyze the frozen RGBA capture once on a worker. Native outlines give
//! controls and panes their visible boundaries. Aligned foreground runs
//! supply borderless groups and wheel-only parts. Both are resolved before
//! publication, so pointer events never touch the screenshot.
//!
//! Oversized frames and pathological contour counts fall back to the
//! resolution-limited directional detector ported from mark-shot. Its
//! independent proposal sources preserve faint lines and split panes while
//! limiting the size of the intermediate edge fields. Both paths share
//! the same ranking, window stacking and semantic candidate injection.

// ── Geometry ─────────────────────────────────────────────────────────

/// Half-open pixel rect `[left, right) × [top, bottom)` — the pipeline's
/// native space (analysis and full-resolution pixels alike). Unlike a
/// width/height rect it cannot express a negative size, and edge tests
/// are unambiguous when mapping between resolutions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IntRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl IntRect {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }
    fn width(self) -> i32 {
        self.right - self.left
    }
    fn height(self) -> i32 {
        self.bottom - self.top
    }
    fn area(self) -> i64 {
        i64::from(self.width()) * i64::from(self.height())
    }
    /// Point containment, half-open on right/bottom (±1 px against Qt's
    /// inclusive QRect — immaterial for hit-tests).
    fn contains_point(self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    /// Full containment (borders may touch).
    fn contains_rect(self, other: IntRect) -> bool {
        self.left <= other.left
            && self.top <= other.top
            && self.right >= other.right
            && self.bottom >= other.bottom
    }
}

/// Where a candidate came from. Detection sources merge (a rect proposed
/// by both contours and lines is more trustworthy); `WINDOW` marks
/// compositor-rect injection and changes hover priority.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sources(u16);

impl Sources {
    pub const CONTOUR: Self = Self(1 << 0);
    const COMPONENT: Self = Self(1 << 1);
    const BACKGROUND: Self = Self(1 << 2);
    const LINES: Self = Self(1 << 3);
    pub const WINDOW: Self = Self(1 << 4);
    const SPLIT: Self = Self(1 << 5);
    const A11Y_CONTAINER: Self = Self(1 << 6);

    // GROUP is inferred from several runs. PART also marks contours
    // that are useful only when stepping into their visual parent.
    const GROUP: Self = Self(1 << 7);
    const PART: Self = Self(1 << 8);

    const A11Y_CONTROL_TIER: Self = Self(1 << 9);
    const A11Y: Self = Self::A11Y_CONTAINER.union(Self::A11Y_CONTROL_TIER);

    const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    fn has(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }
    fn has_pixel(self) -> bool {
        self.0 & !(Self::WINDOW.0 | Self::A11Y.0) != 0
    }
}

/// A selection candidate: the rect plus why we believe in it. Quality
/// distinguishes solid frames from hypothesis-grade pairings; sources
/// mark provenance (window injection changes hover priority).
#[derive(Clone, Debug)]
pub struct RegionCandidate {
    pub rect: IntRect,
    quality: f32,
    sources: Sources,
    z_rank: (bool, u64),
}

impl RegionCandidate {
    fn new(rect: IntRect, quality: f32, sources: Sources) -> Self {
        Self {
            rect,
            quality,
            sources,
            z_rank: (false, 0),
        }
    }

    // A real control or window merged into a visual part remains eligible
    // for default hover, subject to the normal occlusion check.
    fn wheel_only(&self) -> bool {
        self.sources.has(Sources::PART) && !self.sources.has(Sources::A11Y.union(Sources::WINDOW))
    }

    /// Hand-built candidate for integration tests in other modules.
    #[cfg(any(test, feature = "test-support"))]
    pub fn synthetic(rect: IntRect, quality: f32, sources: Sources) -> Self {
        Self::new(rect, quality, sources)
    }
}

mod contours;
mod edges;
#[cfg(test)]
mod evaluation;
mod image;
mod layout;
mod proposals;

use edges::build_edge_field;
use image::{GrayImage, RgbaView, close_linf1, dilate_linf1, downscale};
use proposals::{
    border_sides, component_proposals, contour_proposals, inset_support, interior_density,
    is_valid_compact_control, line_proposals, merge_candidate, quad_proposals, refine_rect,
    scale_rect, split_pane_proposals,
};
// ── Pipeline ─────────────────────────────────────────────────────────

/// Analysis resolution: the long edge capped at 1280 px (never below
/// 3 px, or Canny's 3×3 kernels would degenerate).
fn analysis_size(width: i32, height: i32) -> (i32, i32) {
    const MAX_DIMENSION: i32 = 1280;
    let longest = width.max(height);
    if longest <= MAX_DIMENSION {
        return (width, height);
    }
    let scale = f64::from(MAX_DIMENSION) / f64::from(longest);
    let w = ((f64::from(width) * scale).round() as i32).max(3);
    let h = ((f64::from(height) * scale).round() as i32).max(3);
    (w, h)
}

/// Budgets: proposals can explode to tens of thousands on busy screens;
/// candidates are what survives scoring.
const MAX_PROPOSALS: usize = 4096;
const MAX_REFINED: usize = 512;
const MAX_CANDIDATES: usize = 512;

/// Both paths return half-open rectangles in original capture pixels.
fn detect_regions(view: RgbaView<'_>) -> Vec<RegionCandidate> {
    contours::detect(view).unwrap_or_else(|| directional_regions(view))
}

fn directional_regions(view: RgbaView<'_>) -> Vec<RegionCandidate> {
    let (width, height) = (view.width, view.height);
    if width < 3 || height < 3 {
        return Vec::new();
    }

    let (analysis_w, analysis_h) = analysis_size(width, height);
    // No proposal can survive the minimum size on a very thin output.
    // Use each rounded dimension for its own physical pixel threshold.
    let scale_x = width as f32 / analysis_w as f32;
    let scale_y = height as f32 / analysis_h as f32;
    let min_width = ((12.0 / scale_x).ceil() as i32).max(5);
    let min_height = ((12.0 / scale_y).ceil() as i32).max(5);
    if analysis_w < min_width || analysis_h < min_height {
        return Vec::new();
    }
    let scale = width.max(height) as f32 / analysis_w.max(analysis_h) as f32;
    // Conditional borrow: at native resolution the pipeline reads the
    // caller's buffer directly; only a real downscale allocates.
    let downscaled;
    let analysis = if analysis_w != width || analysis_h != height {
        downscaled = downscale(&view, analysis_w, analysis_h);
        downscaled.view()
    } else {
        view
    };

    let field = build_edge_field(analysis);
    let closed = close_linf1(&field.combined);
    let mut proposals = contour_proposals(&closed);
    proposals.extend(component_proposals(&closed, false));
    proposals.extend(line_proposals(&field));
    proposals.extend(quad_proposals(&field));
    proposals.extend(split_pane_proposals(&field));

    // Background regions: everything NOT behind a dilated edge — panels
    // and split layouts bounded by edges nominate their interiors.
    let barriers = dilate_linf1(&field.combined);
    let mut background = GrayImage::new(analysis_w, analysis_h);
    for y in 0..analysis_h {
        for x in 0..analysis_w {
            background.set(x, y, if barriers.at(x, y) == 0 { 255 } else { 0 });
        }
    }
    proposals.extend(component_proposals(&background, true));

    let full_area = i64::from(analysis_w) * i64::from(analysis_h);
    proposals.retain(|proposal| {
        proposal.rect.width() >= min_width
            && proposal.rect.height() >= min_height
            && proposal.rect.area() < full_area * 995 / 1000
    });

    // Keep both ends of the size spectrum: dropping only the middle
    // preserves small controls AND large panels within the budget.
    proposals.sort_by_key(|p| p.rect.area());
    if proposals.len() > MAX_PROPOSALS {
        let keep = MAX_PROPOSALS / 2;
        let mut trimmed = Vec::with_capacity(MAX_PROPOSALS);
        let split = proposals.len() - keep;
        trimmed.extend_from_slice(&proposals[..keep]);
        trimmed.extend_from_slice(&proposals[split..]);
        proposals = trimmed;
    }

    let mut candidates: Vec<RegionCandidate> = Vec::new();
    let merge_tolerance = (scale.ceil() as i32) + 1;
    let radius = ((scale.ceil() as i32) * 3).clamp(6, 16);
    for proposal in proposals {
        let rect = proposal.rect;
        let sides = border_sides(&field, rect);
        let on_boundary = [
            rect.left <= 1 || rect.left + 2 >= analysis_w,
            rect.top <= 1 || rect.top + 2 >= analysis_h,
            (rect.right - 1) <= 1 || (rect.right - 1) + 2 >= analysis_w,
            (rect.bottom - 1) <= 1 || (rect.bottom - 1) + 2 >= analysis_h,
        ];
        let boundary_sides = on_boundary.into_iter().filter(|&b| b).count();
        if boundary_sides == 4 {
            continue;
        }
        let min_interior_side = sides
            .into_iter()
            .zip(on_boundary)
            .filter_map(|(s, is_bound)| (!is_bound).then_some(s))
            .fold(1.0f32, f32::min);
        let mut sorted = sides;
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let support = (sides[0] + sides[1] + sides[2] + sides[3]) / 4.;
        // A real region has SOME edge on every side (sorted[0]) and a
        // decent majority on at least three (sorted[1]).
        if sorted[1] < 0.48 || sorted[0] < 0.18 || support < 0.58 {
            continue;
        }
        // Boundary-score dilution guard: `side_support` grants capture
        // boundaries a free 0.85 so screen-flush bars and tiled panes do
        // not lose points for edges outside the screenshot. When 2 or 3
        // sides sit on capture boundaries, those free 0.85 scores inflate
        // both `sorted[1]` and the 4-side mean (e.g. `[0.85, 0.85, 0.85,
        // 0.20]` yields `support = 0.69`), which would let a short floating
        // rule near the middle of the screen hallucinate a half-screen box.
        // Require every *interior* side to show continuous directional
        // support (>= 0.80), and enforce the same bar on divider/boundary
        // split-pane cells regardless of boundary count.
        if (boundary_sides >= 2 || proposal.source.has(Sources::SPLIT)) && min_interior_side < 0.80
        {
            continue;
        }
        // Line-pairing proposals are hypothesis-grade: demand more.
        if proposal.source.has(Sources::LINES) && (sorted[0] < 0.70 || support < 0.85) {
            continue;
        }
        let density = interior_density(&field.combined, rect);
        let inset = inset_support(&field, rect);
        let width_px = rect.width() as f32 * scale_x;
        let height_px = rect.height() as f32 * scale_y;
        let min_dim_px = width_px.min(height_px);
        let max_dim_px = width_px.max(height_px);
        // Screen- and pane-spanning bars (e.g. a 28..30 px Waybar or IDE
        // statusbar/activity rail) fall under `min_dim_px < 32` yet often
        // contain 4px-padded workspace pills whose borders land right on
        // `inset_support`'s 4px sample ring. Once `Sources::SPLIT` has
        // proven >= 0.80 continuous dividers end-to-end, score elongated
        // structural bars as panels rather than compact text words.
        let structural_bar = proposal.source.has(Sources::SPLIT)
            && min_dim_px >= 18.0
            && max_dim_px >= 180.0
            && max_dim_px >= min_dim_px * 5.0;
        let compact = min_dim_px < 32.0 && !structural_bar;
        let scaled_rect = scale_rect(rect, analysis_w, analysis_h, width, height);
        // Distinguish an unbordered text/icon blob from a crisp 4-sided UI
        // control (e.g. a 24..30 px `[ Save ]` button or text input whose
        // label glyphs raise interior edge density without hugging all four
        // outer walls like a tight-cropped word). When downscaling shrinks a
        // 20..30 px control below 12 analysis px, `inset_support` short-circuits
        // to `0.0`; snap and verify on original 1:1 pixels before granting
        // `crisp_control` so downscaled CJK text phrases cannot flood the
        // refinement budget while 4K compact buttons off by 2..3 physical px
        // before refinement are not dropped.
        let inset_measured = rect.width() >= 12 && rect.height() >= 12;
        let crisp_control = min_dim_px >= 20.0
            && support >= 0.80
            && sorted[0] >= 0.65
            && inset < 0.55
            && (inset_measured
                || is_valid_compact_control(
                    &view,
                    refine_rect(&view, scaled_rect, radius, field.threshold),
                    field.threshold,
                ));
        if compact {
            let text_blob = if crisp_control {
                density > 0.55
            } else {
                density > 0.30 || (density > 0.12 && inset > 0.60)
            };
            if text_blob {
                continue;
            }
        } else if support < 0.78 && (density > 0.28 || (density > 0.16 && inset > 0.45)) {
            // Multi-line prose paragraphs and unbordered icon grids exceed
            // `compact` (`>= 32 px`), yet lack a solid 4-sided frame while
            // staying textured both across the interior and 4 px inside.
            continue;
        }
        let texture_penalty = if compact {
            if crisp_control {
                density * 0.10 + inset * 0.05
            } else {
                density * 0.30 + inset * 0.18
            }
        } else {
            density * 0.08
        };
        merge_candidate(
            &mut candidates,
            RegionCandidate {
                rect: scaled_rect,
                quality: (support * 0.65 + sorted[0] * 0.25 + 0.10 - texture_penalty).clamp(0., 1.),
                sources: proposal.source,
                z_rank: (false, 0),
            },
            merge_tolerance,
        );
    }

    // Refinement touches original pixels: afford it for the best only.
    candidates.sort_by(|a, b| {
        b.quality
            .partial_cmp(&a.quality)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    candidates.truncate(MAX_REFINED);
    let mut refined: Vec<RegionCandidate> = Vec::new();
    for mut candidate in candidates {
        candidate.rect = refine_rect(&view, candidate.rect, radius, field.threshold);
        let rw = candidate.rect.width() as f32;
        let rh = candidate.rect.height() as f32;
        let rmin = rw.min(rh);
        let rmax = rw.max(rh);
        let refined_bar = candidate.sources.has(Sources::SPLIT)
            && rmin >= 18.0
            && rmax >= 180.0
            && rmax >= rmin * 5.0;
        if rmin < 36.0
            && !refined_bar
            && !is_valid_compact_control(&view, candidate.rect, field.threshold)
        {
            continue;
        }
        merge_candidate(&mut refined, candidate, 2);
    }
    refined
}

// ── Detector & cursor ────────────────────────────────────────────────

/// Frozen per-capture candidate index. Detection runs ONCE; hover and
/// hierarchy switching only query this. `pub` with private fields: the
/// binary passes it through opaquely from the background analysis into
/// the session.
#[derive(Clone)]
pub struct RegionDetector {
    image_width: i32,
    image_height: i32,
    candidates: Vec<RegionCandidate>,
}

impl RegionDetector {
    /// Build an empty detector (used when AT-SPI2 or compositor windows arrive
    /// without or before pixel-based detection).
    pub fn empty(width: i32, height: i32) -> Self {
        Self {
            image_width: width,
            image_height: height,
            candidates: Vec::new(),
        }
    }

    /// Analyze a capture (RGBA8, `width`×`height`).
    pub fn analyze(rgba: &[u8], width: u32, height: u32) -> Self {
        let (w, h) = (width as i32, height as i32);
        let mut candidates = RgbaView::new(rgba, w, h)
            .map(detect_regions)
            .unwrap_or_default();
        // Best-first for the cap, then stable area order for hierarchy
        // queries (children before parents).
        candidates.sort_by(|a, b| {
            b.quality
                .partial_cmp(&a.quality)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.rect.area().cmp(&b.rect.area()))
        });
        candidates.truncate(MAX_CANDIDATES);
        layout::resolve_groups(&mut candidates);
        candidates.sort_by_key(|c| c.rect.area());
        Self {
            image_width: w,
            image_height: h,
            candidates,
        }
    }

    /// Build from fixed candidates — the test injection path.
    #[cfg(any(test, feature = "test-support"))]
    pub fn from_candidates(width: i32, height: i32, candidates: Vec<RegionCandidate>) -> Self {
        Self {
            image_width: width,
            image_height: height,
            candidates,
        }
    }

    fn bounds(&self) -> IntRect {
        IntRect::new(0, 0, self.image_width, self.image_height)
    }

    /// The full-image rect (hover treats it as "no hit").
    pub fn image_bounds(&self) -> IntRect {
        self.bounds()
    }

    /// How many candidates survived scoring (diagnostics logging).
    pub fn candidate_count(&self) -> usize {
        self.candidates.len()
    }

    #[cfg(test)]
    fn candidates(&self) -> &[RegionCandidate] {
        &self.candidates
    }

    /// Inject compositor window rects (already in this image's pixel
    /// space, clipped to its bounds). They join the hierarchy as
    /// high-quality parents; hover still prefers UI candidates.
    pub fn add_window_rects(&mut self, windows: &[IntRect]) {
        self.add_window_rects_with_z(&windows.iter().map(|&r| (r, false, 0)).collect::<Vec<_>>());
    }
    pub fn add_window_rects_with_z(&mut self, windows: &[(IntRect, bool, u64)]) {
        for &(window, focused, recency) in windows {
            let clipped = IntRect::new(
                window.left.max(0),
                window.top.max(0),
                window.right.min(self.image_width),
                window.bottom.min(self.image_height),
            );
            if clipped.width() < 8 || clipped.height() < 8 {
                continue;
            }
            merge_candidate(
                &mut self.candidates,
                RegionCandidate {
                    rect: clipped,
                    quality: 0.92,
                    sources: Sources::WINDOW,
                    z_rank: (focused, recency),
                },
                2,
            );
        }
        self.candidates.sort_by_key(|c| c.rect.area());
    }

    /// Inject AT-SPI2 semantic UI/DOM rects (already in this image's pixel
    /// space, clipped to its bounds) along with role-derived quality and the
    /// owning window's stacking rank.
    pub fn add_a11y_candidates(&mut self, items: &[(IntRect, f32, (bool, u64))]) {
        for &(rect, quality, z_rank) in items {
            let clipped = IntRect::new(
                rect.left.max(0),
                rect.top.max(0),
                rect.right.min(self.image_width),
                rect.bottom.min(self.image_height),
            );
            if clipped.width() < 8 || clipped.height() < 8 {
                continue;
            }
            merge_candidate(
                &mut self.candidates,
                RegionCandidate {
                    rect: clipped,
                    quality,
                    // A contour can raise a toolbar's quality from 0.95 to 1.0.
                    // Preserve the original semantic tier across that merge.
                    sources: if quality >= 0.97 {
                        Sources::A11Y_CONTROL_TIER
                    } else {
                        Sources::A11Y_CONTAINER
                    },
                    z_rank,
                },
                2,
            );
        }
        self.candidates.sort_by_key(|c| c.rect.area());
    }

    /// Topmost compositor `WINDOW` candidate covering `(x, y)` in Z-order.
    fn topmost_window_at(&self, x: i32, y: i32) -> Option<&RegionCandidate> {
        let mut best_window: Option<&RegionCandidate> = None;
        for candidate in &self.candidates {
            if !candidate.sources.has(Sources::WINDOW) || !candidate.rect.contains_point(x, y) {
                continue;
            }
            if best_window.is_none_or(|current| {
                (candidate.z_rank, std::cmp::Reverse(candidate.rect.area()))
                    > (current.z_rank, std::cmp::Reverse(current.rect.area()))
            }) {
                best_window = Some(candidate);
            }
        }
        best_window
    }

    /// Whether `candidate` is a pure AT-SPI2 region owned by a window stacked
    /// strictly below the topmost compositor window at the queried point.
    fn is_buried_a11y(
        candidate: &RegionCandidate,
        topmost_window: Option<&RegionCandidate>,
    ) -> bool {
        candidate.sources.has(Sources::A11Y)
            && !candidate.sources.has_pixel()
            && topmost_window.is_some_and(|top| candidate.z_rank < top.z_rank)
    }

    fn is_reliable_ui(candidate: &RegionCandidate) -> bool {
        !candidate.sources.has(Sources::WINDOW)
            && (candidate.sources.has(Sources::A11Y) || candidate.quality >= 0.72)
    }

    fn has_reliable_at(&self, x: i32, y: i32, top: Option<&RegionCandidate>) -> bool {
        top.is_some()
            || self.candidates.iter().any(|c| {
                c.rect.contains_point(x, y)
                    && Self::is_reliable_ui(c)
                    && !Self::is_buried_a11y(c, top)
            })
    }

    /// Only actual controls can anchor a range. A desktop or window
    /// fallback must leave Shift-drag available for free selection.
    pub fn range_anchor(&self, rect: IntRect) -> bool {
        rect != self.bounds()
            && self
                .candidates
                .iter()
                .any(|c| c.rect == rect && !c.sources.has(Sources::WINDOW))
    }

    /// A fast diagonal move can skip the corner cell entirely. Probe
    /// the other two corners so the same endpoint works in either order,
    /// including tables with unequal row heights and column widths.
    pub fn range_peer(&self, anchor: IntRect, x: i32, y: i32) -> Option<IntRect> {
        if anchor.contains_point(x, y) {
            return Some(anchor);
        }
        if let Some(peer) = self.aligned_peer(anchor, x, y) {
            return Some(peer);
        }
        if (anchor.left..anchor.right).contains(&x) || (anchor.top..anchor.bottom).contains(&y) {
            return None;
        }
        let cx = anchor.left.midpoint(anchor.right);
        let cy = anchor.top.midpoint(anchor.bottom);
        [(x, cy), (cx, y)].into_iter().find_map(|(u, v)| {
            let corner = self.aligned_peer(anchor, u, v)?;
            self.aligned_peer(corner, x, y)
        })
    }

    /// Match the press level even when the pointer crosses nested text.
    /// Allow small outline differences, but never include a common parent
    /// when the pointer is over the rule between two cells.
    fn aligned_peer(&self, anchor: IntRect, x: i32, y: i32) -> Option<IntRect> {
        let top = self.topmost_window_at(x, y);
        let weak = !self.has_reliable_at(x, y, top);
        let aligned = |a: i32, b: i32| a.abs_diff(b) <= 2;
        self.candidates
            .iter()
            .filter(|c| {
                let r = c.rect;
                r.contains_point(x, y)
                    && !c.sources.has(Sources::WINDOW)
                    && Self::visible_in_hierarchy(c, top, weak)
                    && (((r.right <= anchor.left + 2 || r.left >= anchor.right - 2)
                        && aligned(r.top, anchor.top)
                        && aligned(r.bottom, anchor.bottom))
                        || ((r.bottom <= anchor.top + 2 || r.top >= anchor.bottom - 2)
                            && aligned(r.left, anchor.left)
                            && aligned(r.right, anchor.right)))
            })
            .min_by(|a, b| rank(a).total_cmp(&rank(b)))
            .map(|c| c.rect)
    }

    /// Best candidate covering a point (image px).
    ///
    /// Priority:
    /// 1. Innermost reliable component (skip wheel-only visual parts).
    ///    Eligible regions include `A11Y` owned by a non-buried window,
    ///    pixel candidates with `quality >= 0.72`, or the topmost compositor
    ///    `WINDOW`. Drop any ancestor containing a smaller non-twin
    ///    eligible region at `(x, y)`.
    /// 2. Hypothesis-grade pixel fallback (`quality < 0.72`, likewise leaf-first)
    ///    when neither reliable UI nor a compositor window covers `(x, y)`,
    /// 3. Full image bounds.
    fn region_at(&self, x: i32, y: i32) -> IntRect {
        let best_window = self.topmost_window_at(x, y);
        let allow_weak = !self.has_reliable_at(x, y, best_window);
        let active: Vec<&RegionCandidate> = self
            .candidates
            .iter()
            .filter(|c| {
                c.rect.contains_point(x, y)
                    && !c.wheel_only()
                    && Self::visible_in_hierarchy(c, best_window, allow_weak)
            })
            .collect();
        if active.is_empty() {
            return self.bounds();
        }
        let is_leaf = |candidate: &RegionCandidate| {
            !active.iter().any(|other| {
                other.rect != candidate.rect
                    && candidate.rect.contains_rect(other.rect)
                    && !is_border_twin(candidate.rect, other.rect)
            })
        };
        let mut best_ui: Option<&RegionCandidate> = None;
        let mut leaf_window: Option<&RegionCandidate> = None;
        for &candidate in &active {
            if !is_leaf(candidate) {
                continue;
            }
            if candidate.sources.has(Sources::WINDOW) {
                leaf_window = Some(candidate);
            } else if best_ui.is_none_or(|current| rank(candidate) < rank(current)) {
                best_ui = Some(candidate);
            }
        }
        if let Some(inner) = best_ui
            && let Some(button) = self.icon_button(inner, best_window)
        {
            return button;
        }
        best_ui
            .or(leaf_window)
            .map(|c| c.rect)
            .unwrap_or_else(|| self.bounds())
    }

    /// A centered square glyph can score just as well as the enclosing
    /// button (Firefox fixture: 0.98 vs 1.00). Promote only a tight, wide
    /// control on default hover. The wheel can still reach the glyph.
    fn icon_button(
        &self,
        inner: &RegionCandidate,
        top: Option<&RegionCandidate>,
    ) -> Option<IntRect> {
        let icon = inner.rect;
        let side = icon.height();
        if side > 64 || icon.width().abs_diff(side) > (side / 5) as u32 {
            return None;
        }
        self.candidates
            .iter()
            .filter(|candidate| {
                let outer = candidate.rect;
                let h = outer.height();
                let w = outer.width();
                // A visible border does not turn an AT-SPI toolbar into a
                // button. Flat controls can still own higher-scoring glyphs.
                !candidate.wheel_only()
                    && candidate.quality >= 0.9
                    && (!candidate.sources.has(Sources::A11Y)
                        || candidate.sources.has(Sources::A11Y_CONTROL_TIER))
                    && !candidate.sources.has(Sources::WINDOW)
                    && !Self::is_buried_a11y(candidate, top)
                    && outer.contains_rect(icon)
                    && (2 * h..=6 * h).contains(&w)
                    && (h / 3..=h * 4 / 5).contains(&side)
                    && (icon.left - outer.left).abs_diff(outer.right - icon.right) <= (h / 5) as u32
                    && (icon.top - outer.top).abs_diff(outer.bottom - icon.bottom) <= (h / 5) as u32
            })
            .min_by_key(|c| c.rect.area())
            .map(|c| c.rect)
    }

    fn visible_in_hierarchy(
        candidate: &RegionCandidate,
        top: Option<&RegionCandidate>,
        allow_weak: bool,
    ) -> bool {
        // A buried window may geometrically contain a foreground control.
        // Use the same winner as hover, including its equal-rank tie break.
        if candidate.sources.has(Sources::WINDOW) {
            return top.is_some_and(|window| candidate.rect == window.rect);
        }
        if Self::is_buried_a11y(candidate, top) {
            return false;
        }
        allow_weak || Self::is_reliable_ui(candidate)
    }

    /// Smallest parent of `current` containing `point` that is not a mere
    /// concentric border twin, or the full image when none exists before
    /// `self.bounds()`.
    fn parent_of(&self, current: IntRect, x: i32, y: i32) -> IntRect {
        let bounds = self.bounds();
        let topmost = self.topmost_window_at(x, y);
        let allow_weak = !self.has_reliable_at(x, y, topmost);
        let find_parent = |skip_twins: bool| {
            self.candidates
                .iter()
                .filter(|c| {
                    c.rect.contains_point(x, y)
                        && Self::visible_in_hierarchy(c, topmost, allow_weak)
                        && c.rect != current
                        && c.rect.contains_rect(current)
                        && (!skip_twins || !is_border_twin(current, c.rect))
                })
                .min_by_key(|c| c.rect.area())
                .map(|c| c.rect)
        };
        if let Some(parent) = find_parent(true) {
            return parent;
        }
        if !is_border_twin(current, bounds) {
            return bounds;
        }
        find_parent(false).unwrap_or(bounds)
    }

    /// Largest child of `current` containing `point`, skipping concentric
    /// border twins so wheeling down never shrinks into duplicate borders
    /// once at a leaf control.
    fn child_of(&self, current: IntRect, x: i32, y: i32) -> IntRect {
        let topmost = self.topmost_window_at(x, y);
        let allow_weak = !self.has_reliable_at(x, y, topmost);
        let find_child = |skip_twins: bool| {
            self.candidates
                .iter()
                .filter(|c| {
                    c.rect.contains_point(x, y)
                        && Self::visible_in_hierarchy(c, topmost, allow_weak)
                        && c.rect != current
                        && current.contains_rect(c.rect)
                        && (!skip_twins || !is_border_twin(current, c.rect))
                })
                .max_by_key(|c| c.rect.area())
                .map(|c| c.rect)
        };
        if let Some(child) = find_child(true) {
            return child;
        }
        if current == self.bounds() {
            return find_child(false).unwrap_or(current);
        }
        current
    }
}

/// Two rects are concentric border twins when all four sides sit within
/// 4 image px (e.g. a compositor `WINDOW` rect or outer 2..4 px border
/// surviving `merge_candidate(..., 2)` around an inner client rect) and
/// their areas differ by less than 10% (preserving small controls inside
/// tight wrappers).
fn is_border_twin(a: IntRect, b: IntRect) -> bool {
    const MAX_SIDE_DIFF: i32 = 4;
    let (area_a, area_b) = (a.area(), b.area());
    let max_area = area_a.max(area_b);
    if max_area <= 0 {
        return false;
    }
    (a.left - b.left).abs() <= MAX_SIDE_DIFF
        && (a.top - b.top).abs() <= MAX_SIDE_DIFF
        && (a.right - b.right).abs() <= MAX_SIDE_DIFF
        && (a.bottom - b.bottom).abs() <= MAX_SIDE_DIFF
        && (max_area - area_a.min(area_b)) * 100 < max_area * 10
}

/// Ranking for `region_at`: reliable bounds first (quality ≥ 0.72),
/// then smaller rects at equal quality — the innermost solid frame
/// under the cursor, so labeled compact buttons/inputs beat a 20×
/// larger enclosing panel while weak hypotheses stay fallback-only.
fn rank(candidate: &RegionCandidate) -> f32 {
    let tier = if candidate.quality >= 0.72 {
        0.
    } else {
        10000.
    };
    let size = (candidate.rect.area().max(0) as f32).sqrt().sqrt();
    tier + size / candidate.quality.max(0.1).powi(2)
}

/// Hover state for the smart-selection phase: small pointer moves do
/// not jump rects, and a wheel-selected level survives clicks until the
/// pointer actually leaves.
pub struct SelectionCursor {
    current: Option<IntRect>,
    anchor: (f32, f32),
    manual_level: bool,
}

impl Default for SelectionCursor {
    fn default() -> Self {
        Self {
            current: None,
            anchor: (0., 0.),
            manual_level: false,
        }
    }
}

impl SelectionCursor {
    /// Update the hovered candidate for a pointer position (image px).
    /// Returns the current rect.
    pub fn hover(&mut self, detector: &RegionDetector, x: i32, y: i32) -> IntRect {
        if self.manual_level
            && let Some(current) = self.current
            && current.contains_point(x, y)
        {
            // Wheel-stepped parent selections get 12 image px (~6 logical px on
            // 2× HiDPI) of jitter slack so click tremors do not snap back to an
            // inner child while the pointer stays inside `current`.
            let distance =
                ((x as f32 - self.anchor.0).powi(2) + (y as f32 - self.anchor.1).powi(2)).sqrt();
            if distance <= 12. {
                return current;
            }
        }
        let rect = detector.region_at(x, y);
        if !self.manual_level
            && let Some(current) = self.current
            && current.contains_point(x, y)
        {
            let enters_child =
                rect != current && current.contains_rect(rect) && !is_border_twin(current, rect);
            let distance =
                ((x as f32 - self.anchor.0).powi(2) + (y as f32 - self.anchor.1).powi(2)).sqrt();
            if !enters_child && distance <= 3. {
                return current;
            }
        }
        self.current = Some(rect);
        self.anchor = (x as f32, y as f32);
        self.manual_level = false;
        rect
    }

    /// Wheel step: positive grows to the parent region, negative
    /// shrinks to the child. The chosen level sticks until the pointer
    /// leaves the rect (or moves beyond the manual tolerance).
    pub fn step(&mut self, detector: &RegionDetector, x: i32, y: i32, direction: i32) -> IntRect {
        let current = self.hover(detector, x, y);
        let rect = if direction > 0 {
            detector.parent_of(current, x, y)
        } else if direction < 0 {
            detector.child_of(current, x, y)
        } else {
            current
        };
        self.current = Some(rect);
        self.anchor = (x as f32, y as f32);
        self.manual_level = true;
        rect
    }

    /// Is the current rect a wheel-chosen level (not plain hover)?
    pub fn manual_level(&self) -> bool {
        self.manual_level
    }

    pub fn reset(&mut self) {
        self.current = None;
        self.manual_level = false;
    }
}

#[cfg(test)]
mod tests {
    use super::edges::{ComponentBounds, EdgeField, build_edge_field, connected_components};
    use super::image::{GrayImage, RgbaBuf, RgbaView, canny};
    use super::proposals::refine_rect;
    use super::{
        IntRect, RegionCandidate, RegionDetector, SelectionCursor, Sources, analysis_size,
        detect_regions, scale_rect,
    };

    /// A W×H RGBA image: dark background with a light panel.
    fn panel_image(w: i32, h: i32, panel: IntRect) -> RgbaBuf {
        let mut data = vec![32u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                if panel.contains_point(x, y) {
                    data[i] = 220;
                    data[i + 1] = 220;
                    data[i + 2] = 225;
                } else {
                    data[i] = 32;
                    data[i + 1] = 32;
                    data[i + 2] = 36;
                }
                data[i + 3] = 255;
            }
        }
        RgbaBuf {
            width: w,
            height: h,
            data,
        }
    }

    fn candidate(rect: IntRect, quality: f32, sources: Sources) -> RegionCandidate {
        RegionCandidate {
            rect,
            quality,
            sources,
            z_rank: (false, 0),
        }
    }

    #[test]
    fn analysis_size_caps_the_long_edge() {
        assert_eq!(analysis_size(800, 600), (800, 600));
        let (w, h) = analysis_size(2560, 1440);
        assert_eq!(w.max(h), 1280);
        assert_eq!((w, h), (1280, 720));
        // portrait
        let (w, h) = analysis_size(600, 3000);
        assert_eq!((w, h), (256, 1280));
    }

    #[test]
    fn thin_outputs_cannot_produce_out_of_bounds_candidates() {
        for (w, h) in [(10000, 3), (4, 3840)] {
            let pixels = vec![255; (w * h * 4) as usize];
            assert!(RegionDetector::analyze(&pixels, w, h).candidates.is_empty());
            let (aw, ah) = analysis_size(w as i32, h as i32);
            assert_eq!(
                scale_rect(IntRect::new(0, 0, aw, ah), aw, ah, w as i32, h as i32),
                IntRect::new(0, 0, w as i32, h as i32)
            );
        }
    }

    #[test]
    fn scale_rect_rounds_half_up_per_edge() {
        let rect = IntRect::new(10, 20, 300, 200);
        let scaled = scale_rect(rect, 1280, 720, 2560, 1440);
        assert_eq!(scaled, IntRect::new(20, 40, 600, 400));
    }

    #[test]
    fn connected_components_bounds_and_count() {
        let mut image = GrayImage::new(100, 100);
        for y in 10..20 {
            for x in 10..30 {
                image.set(x, y, 255);
            }
        }
        for y in 50..60 {
            for x in 70..90 {
                image.set(x, y, 128);
            }
        }
        let components: Vec<ComponentBounds> = connected_components(&image, true)
            .into_iter()
            .filter(|c| c.pixels > 0)
            .collect();
        assert_eq!(components.len(), 2);
        assert!(components.iter().any(|c| c.left == 10
            && c.top == 10
            && c.right == 30
            && c.bottom == 20
            && c.pixels == 200));
        assert!(
            components
                .iter()
                .any(|c| c.left == 70 && c.top == 50 && c.right == 90 && c.bottom == 60)
        );
    }

    #[test]
    fn canny_finds_a_step_edge() {
        let mut image = GrayImage::new(80, 60);
        for y in 0..60 {
            for x in 40..80 {
                image.set(x, y, 200);
            }
        }
        let edges = canny(&image, 12., 30.);
        let hits: Vec<(i32, i32)> = (0..60)
            .flat_map(|y| (0..80).map(move |x| (x, y)))
            .filter(|&(x, y)| edges.at(x, y) != 0)
            .collect();
        assert!(!hits.is_empty());
        assert!(hits.iter().all(|&(x, _)| (38..=42).contains(&x)));
    }

    #[test]
    fn refinement_snaps_to_the_true_edge() {
        let image = panel_image(200, 150, IntRect::new(40, 30, 160, 90));
        let estimate = IntRect::new(37, 27, 164, 93);
        let refined = refine_rect(&image.view(), estimate, 6, 8);
        assert_eq!(refined, IntRect::new(40, 30, 160, 90));
    }

    #[test]
    fn detect_regions_finds_a_solid_panel() {
        let panel = IntRect::new(40, 30, 160, 90);
        let image = panel_image(240, 160, panel);
        let candidates = detect_regions(image.view());
        assert!(!candidates.is_empty());
        assert!(
            candidates.iter().any(|c| (c.rect.left - 40).abs() <= 2
                && (c.rect.top - 30).abs() <= 2
                && (c.rect.right - 160).abs() <= 2
                && (c.rect.bottom - 90).abs() <= 2),
            "no candidate matches the panel: {candidates:?}"
        );
    }

    #[test]
    fn edge_field_threshold_stays_inside_its_clamps() {
        let image = panel_image(240, 160, IntRect::new(40, 30, 160, 90));
        let EdgeField { threshold, .. } = build_edge_field(image.view());
        assert!((5..=18).contains(&threshold), "threshold {threshold}");
    }

    #[test]
    fn region_at_prefers_ui_over_window_candidates() {
        let window = candidate(IntRect::new(0, 0, 380, 280), 0.92, Sources::WINDOW);
        let control = candidate(IntRect::new(100, 100, 200, 180), 0.85, Sources::CONTOUR);
        let detector =
            RegionDetector::from_candidates(400, 300, vec![window.clone(), control.clone()]);
        assert_eq!(detector.region_at(150, 140), control.rect);
        // outside the control: the window candidate takes over
        assert_eq!(detector.region_at(50, 50), window.rect);
        // and a total miss falls back to the full image
        assert_eq!(detector.region_at(390, 290), IntRect::new(0, 0, 400, 300));
    }

    #[test]
    fn cursor_hovers_debounces_and_steps_hierarchy() {
        let panel = candidate(IntRect::new(40, 30, 160, 90), 0.9, Sources::CONTOUR);
        let window = candidate(IntRect::new(0, 0, 240, 100), 0.92, Sources::WINDOW);
        let full = IntRect::new(0, 0, 240, 160);
        let detector = RegionDetector::from_candidates(240, 160, vec![panel.clone(), window]);
        let mut cursor = SelectionCursor::default();

        // hover inside the panel
        assert_eq!(cursor.hover(&detector, 100, 60), panel.rect);
        // small move: no jump
        assert_eq!(cursor.hover(&detector, 101, 61), panel.rect);
        // move out of the panel: the window rect
        assert_eq!(
            cursor.hover(&detector, 10, 50),
            IntRect::new(0, 0, 240, 100)
        );
        // step down into the panel again (manual level)
        assert_eq!(cursor.step(&detector, 100, 60, -1), panel.rect);
        assert!(cursor.manual_level());
        // hover within tolerance keeps the manual level
        assert_eq!(cursor.hover(&detector, 101, 61), panel.rect);
        assert!(cursor.manual_level());
        // step up: panel → window → full bounds
        assert_eq!(
            cursor.step(&detector, 100, 60, 1),
            IntRect::new(0, 0, 240, 100)
        );
        assert_eq!(cursor.step(&detector, 100, 60, 1), full);
        // reset
        cursor.reset();
        assert!(!cursor.manual_level());
    }

    #[test]
    fn window_rects_merge_into_candidates() {
        let mut detector = RegionDetector::from_candidates(
            240,
            160,
            vec![candidate(
                IntRect::new(10, 10, 100, 100),
                0.9,
                Sources::CONTOUR,
            )],
        );
        detector.add_window_rects(&[IntRect::new(0, 0, 240, 160), IntRect::new(-5, -5, 4, 4)]);
        // the tiny clipped-out rect is dropped, the window kept
        assert_eq!(detector.candidates().len(), 2);
        assert!(
            detector
                .candidates()
                .iter()
                .any(|c| c.sources.has(Sources::WINDOW))
        );
    }

    #[test]
    fn analyze_end_to_end_on_synthetic_screen() {
        // two panels on one dark screen
        let mut image = panel_image(300, 200, IntRect::new(20, 20, 140, 90));
        for y in 120..170 {
            for x in 160..280 {
                let i = (y * 300 + x) * 4;
                image.data[i] = 200;
                image.data[i + 1] = 210;
                image.data[i + 2] = 200;
            }
        }
        let detector = RegionDetector::analyze(&image.data, 300, 200);
        assert!(!detector.candidates().is_empty());
        // hovering inside the second panel must return it (not bounds)
        let rect = detector.region_at(200, 140);
        assert!(rect.left >= 155 && rect.right <= 285, "got {rect:?}");
        assert!(rect.top >= 115 && rect.bottom <= 175, "got {rect:?}");
    }

    #[test]
    fn analyze_rejects_truncated_input() {
        let detector = RegionDetector::analyze(&[0u8; 16], 100, 100);
        assert!(detector.candidates().is_empty());
        let view = RgbaView::new(&[0u8; 16], 100, 100);
        assert!(view.is_none());
    }

    fn solid_rgba(w: i32, h: i32, rgb: [u8; 3]) -> RgbaBuf {
        RgbaBuf {
            width: w,
            height: h,
            data: [rgb[0], rgb[1], rgb[2], 255].repeat((w * h) as usize),
        }
    }

    fn set_px(buf: &mut RgbaBuf, x: i32, y: i32, rgb: [u8; 3]) {
        if x < 0 || y < 0 || x >= buf.width || y >= buf.height {
            return;
        }
        let i = ((y * buf.width + x) * 4) as usize;
        buf.data[i] = rgb[0];
        buf.data[i + 1] = rgb[1];
        buf.data[i + 2] = rgb[2];
        buf.data[i + 3] = 255;
    }

    /// Antialiased 1px rounded-rectangle stroke along the centerline of the
    /// outer pixel ring of `rect`, leaving rounded corners open while axis-
    /// aligned straight spans remain crisp 1px borders.
    fn stroke_rounded_rect(buf: &mut RgbaBuf, rect: IntRect, radius: f32, stroke: [u8; 3]) {
        let x0 = rect.left as f32 + 0.5;
        let y0 = rect.top as f32 + 0.5;
        let x1 = rect.right as f32 - 0.5;
        let y1 = rect.bottom as f32 - 0.5;
        let r = (radius - 0.5).max(0.5);
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        let hx = (x1 - x0) * 0.5 - r;
        let hy = (y1 - y0) * 0.5 - r;
        for y in (rect.top - 2).max(0)..=(rect.bottom + 2).min(buf.height - 1) {
            for x in (rect.left - 2).max(0)..=(rect.right + 2).min(buf.width - 1) {
                let dx = (x as f32 + 0.5 - cx).abs() - hx;
                let dy = (y as f32 + 0.5 - cy).abs() - hy;
                let sdf = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - r;
                let alpha = (1.0 - sdf.abs()).clamp(0.0, 1.0);
                if alpha <= 0.0 {
                    continue;
                }
                let i = ((y * buf.width + x) * 4) as usize;
                for c in 0..3 {
                    let base = f32::from(buf.data[i + c]);
                    let fg = f32::from(stroke[c]);
                    buf.data[i + c] = (base * (1.0 - alpha) + fg * alpha).round() as u8;
                }
            }
        }
    }

    fn assert_rect_near(actual: IntRect, expected: IntRect, tol: i32) {
        assert!(
            (actual.left - expected.left).abs() <= tol
                && (actual.top - expected.top).abs() <= tol
                && (actual.right - expected.right).abs() <= tol
                && (actual.bottom - expected.bottom).abs() <= tol,
            "expected {expected:?} (±{tol} px), got {actual:?}"
        );
    }

    #[test]
    fn detects_hollow_rounded_border_card_on_same_background() {
        // #f8fafc page with a 1px #cbd5e1 rounded card (r = 12 px) and an
        // identical #f8fafc interior; also verify a compact 32 px-tall pill
        // input (r = 10 px) whose corner arcs consume >30% of vertical sides.
        let bg = [0xf8, 0xfa, 0xfc];
        let border = [0xcb, 0xd5, 0xe1];
        let card = IntRect::new(50, 40, 310, 200);
        let mut image = solid_rgba(360, 240, bg);
        stroke_rounded_rect(&mut image, card, 12.0, border);

        let detector = RegionDetector::analyze(&image.data, 360, 240);
        assert!(
            detector.candidates().iter().any(|c| {
                (c.rect.left - card.left).abs() <= 2
                    && (c.rect.top - card.top).abs() <= 2
                    && (c.rect.right - card.right).abs() <= 2
                    && (c.rect.bottom - card.bottom).abs() <= 2
            }),
            "card missing from candidates: {:?}",
            detector.candidates()
        );
        assert_rect_near(detector.region_at(180, 120), card, 2);

        let pill_input = IntRect::new(90, 96, 250, 128);
        let mut pill_scene = solid_rgba(340, 220, bg);
        stroke_rounded_rect(&mut pill_scene, pill_input, 10.0, border);
        let pill_detector = RegionDetector::analyze(&pill_scene.data, 340, 220);
        assert_rect_near(pill_detector.region_at(170, 112), pill_input, 2);
    }

    #[test]
    fn refinement_prefers_crisp_panel_edge_over_drop_shadow() {
        // Bright panel [60, 50, 260, 170] surrounded by an 8 px dark drop
        // shadow whose steepest band (3..4 px outside) has per-pixel diff ≈ 52.
        let panel = IntRect::new(60, 50, 260, 170);
        let mut image = solid_rgba(320, 220, [214, 218, 224]);
        let shadow_luma = [58u8, 68, 86, 138, 170, 190, 203, 210];
        for y in 0..220 {
            for x in 0..320 {
                if panel.contains_point(x, y) {
                    set_px(&mut image, x, y, [248, 250, 252]);
                    continue;
                }
                let dx = (panel.left - x).max(x - (panel.right - 1)).max(0);
                let dy = (panel.top - y).max(y - (panel.bottom - 1)).max(0);
                let dist = dx.max(dy);
                if (1..=8).contains(&dist) {
                    let v = shadow_luma[(dist - 1) as usize];
                    set_px(&mut image, x, y, [v, v, v.saturating_add(4)]);
                }
            }
        }

        let seeded_on_shadow = IntRect::new(57, 47, 263, 173);
        let refined = refine_rect(&image.view(), seeded_on_shadow, 6, 8);
        assert_rect_near(refined, panel, 1);

        let detector = RegionDetector::analyze(&image.data, 320, 220);
        assert_rect_near(detector.region_at(160, 110), panel, 1);
        // Stepping up from the panel must go straight to the full screen
        // rather than stopping on a leftover drop-shadow halo candidate.
        let mut cursor = SelectionCursor::default();
        assert_rect_near(cursor.hover(&detector, 160, 110), panel, 1);
        assert_eq!(
            cursor.step(&detector, 160, 110, 1),
            IntRect::new(0, 0, 320, 220)
        );
    }

    #[test]
    fn hover_prefers_labeled_button_inside_panel() {
        let full = IntRect::new(0, 0, 420, 280);
        let panel = IntRect::new(20, 20, 400, 260);
        let button = IntRect::new(60, 60, 156, 90);
        let rounded_button = IntRect::new(200, 60, 296, 90);
        let mut image = solid_rgba(420, 280, [28, 32, 40]);

        for y in panel.top..panel.bottom {
            for x in panel.left..panel.right {
                set_px(&mut image, x, y, [246, 248, 250]);
            }
        }
        for y in button.top..button.bottom {
            for x in button.left..button.right {
                let on_border = x == button.left
                    || x == button.right - 1
                    || y == button.top
                    || y == button.bottom - 1;
                let color = if on_border {
                    [100, 116, 139]
                } else {
                    [232, 236, 242]
                };
                set_px(&mut image, x, y, color);
            }
        }
        stroke_rounded_rect(&mut image, rounded_button, 8.0, [148, 163, 184]);

        // Faux glyph strokes inside y = 70..80 (six character cells with stems
        // and crossbars so interior texture matches a real `[ Submit ]` label).
        let ink = [30, 41, 59];
        for base_x in [74, 214] {
            for glyph in 0..6 {
                let gx = base_x + glyph * 11;
                for y in 70..80 {
                    set_px(&mut image, gx, y, ink);
                    set_px(&mut image, gx + 1, y, ink);
                    if glyph % 2 == 0 {
                        set_px(&mut image, gx + 6, y, ink);
                    }
                }
                for x in gx..gx + 7 {
                    set_px(&mut image, x, 70, ink);
                    set_px(&mut image, x, 75, ink);
                    set_px(&mut image, x, 79, ink);
                }
            }
        }

        // Unbordered body label directly on the panel at y = 144..156: plain
        // text words without a control frame must still be rejected so hover
        // over body copy selects the enclosing panel, not a glyph cluster.
        for glyph in 0..8 {
            let gx = 74 + glyph * 10;
            for y in 144..156 {
                set_px(&mut image, gx, y, ink);
                if glyph % 2 == 0 {
                    set_px(&mut image, gx + 5, y, ink);
                }
            }
            for x in gx..gx + 6 {
                set_px(&mut image, x, 144, ink);
                set_px(&mut image, x, 150, ink);
                set_px(&mut image, x, 155, ink);
            }
        }

        let detector = RegionDetector::analyze(&image.data, 420, 280);
        assert_rect_near(detector.region_at(100, 75), button, 2);
        assert_rect_near(detector.region_at(248, 75), rounded_button, 2);
        assert_rect_near(detector.region_at(110, 150), panel, 2);
        assert_rect_near(detector.region_at(250, 150), panel, 2);

        let mut cursor = SelectionCursor::default();
        assert_rect_near(cursor.hover(&detector, 100, 75), button, 2);
        let stepped_panel = cursor.step(&detector, 100, 75, 1);
        assert_rect_near(stepped_panel, panel, 2);
        assert!(cursor.manual_level());
        // HiDPI click/scroll tremor (~9 px > old 6 px cap, <= 12 px) keeps
        // the wheel-chosen parent instead of snapping back to the button.
        assert_eq!(cursor.hover(&detector, 108, 79), stepped_panel);
        assert!(cursor.manual_level());
        assert_eq!(cursor.step(&detector, 108, 79, 1), full);
    }

    fn fill_rect(buf: &mut RgbaBuf, rect: IntRect, rgb: [u8; 3]) {
        for y in rect.top.max(0)..rect.bottom.min(buf.height) {
            for x in rect.left.max(0)..rect.right.min(buf.width) {
                set_px(buf, x, y, rgb);
            }
        }
    }

    /// Paint dense synthetic glyph rows across `rect` (8 px tall glyph cells
    /// on an 11 px vertical pitch) so dilated `barriers` cover >55% of the
    /// pane interior and drop `background` connected-component fill well
    /// below the 0.72 threshold.
    fn paint_dense_text_block(buf: &mut RgbaBuf, rect: IntRect, ink: [u8; 3]) {
        let mut row_idx = 0i32;
        let mut y0 = rect.top + 6;
        while y0 + 8 <= rect.bottom - 4 {
            let indent = (row_idx % 3) * 8;
            let right_trim = ((row_idx * 17) % 36) + 6;
            let mut gx = rect.left + 8 + indent;
            let mut glyph = 0i32;
            while gx + 6 <= rect.right - right_trim {
                // Skip every 6th cell as a word space so lines mirror real
                // code/prose rather than continuous rules.
                if (glyph + row_idx) % 6 != 4 {
                    for y in y0..y0 + 8 {
                        set_px(buf, gx, y, ink);
                        if glyph % 2 == 0 {
                            set_px(buf, gx + 4, y, ink);
                        }
                    }
                    for x in gx..gx + 5 {
                        set_px(buf, x, y0, ink);
                        if glyph % 3 != 1 {
                            set_px(buf, x, y0 + 4, ink);
                        }
                        set_px(buf, x, y0 + 7, ink);
                    }
                }
                gx += 8;
                glyph += 1;
            }
            y0 += 11;
            row_idx += 1;
        }
    }

    #[test]
    fn detects_populated_waybar_and_dense_tiled_split_panes() {
        // 800×300 desktop: 30 px screen-flush Waybar `[0, 800) × [0, 30)`
        // with 4px-padded workspace/status pills, internal separators, and
        // clock glyphs, over two T-junction tiled panes `[0, 400) × [30, 300)`
        // and `[400, 800) × [30, 300)` packed with dense code/terminal text.
        let (w, h) = (800, 300);
        let waybar = IntRect::new(0, 0, 800, 30);
        let left_pane = IntRect::new(0, 30, 400, 300);
        let right_pane = IntRect::new(400, 30, 800, 300);

        let mut image = solid_rgba(w, h, [22, 24, 33]);
        fill_rect(&mut image, waybar, [20, 22, 30]);
        fill_rect(&mut image, left_pane, [30, 34, 46]);
        fill_rect(&mut image, right_pane, [244, 246, 250]);
        // 1px bar bottom rule + 1px vertical splitter meeting at a T-junction.
        fill_rect(&mut image, IntRect::new(0, 29, 800, 30), [72, 78, 96]);
        fill_rect(&mut image, IntRect::new(400, 30, 401, 300), [84, 92, 112]);

        // Waybar pills at y = 4..26 (landing directly on `inset_support`'s
        // 4 px ring) plus internal separators and unbordered title/clock text.
        for &(x0, x1, fill) in &[
            (6, 94, [48, 56, 78]),
            (102, 186, [38, 44, 62]),
            (690, 794, [44, 50, 70]),
        ] {
            let pill = IntRect::new(x0, 4, x1, 26);
            fill_rect(&mut image, pill, fill);
            for gx in (x0 + 8..x1 - 8).step_by(9) {
                for y in 9..21 {
                    set_px(&mut image, gx, y, [226, 232, 240]);
                }
                for x in gx..gx + 5 {
                    set_px(&mut image, x, 9, [226, 232, 240]);
                    set_px(&mut image, x, 20, [226, 232, 240]);
                }
            }
        }
        // Internal bar separators and dense center window-title glyphs.
        fill_rect(&mut image, IntRect::new(200, 5, 201, 25), [90, 98, 120]);
        fill_rect(&mut image, IntRect::new(676, 5, 677, 25), [90, 98, 120]);
        for gx in (220..650).step_by(8) {
            if gx % 48 == 4 {
                continue;
            }
            for y in 9..21 {
                set_px(&mut image, gx, y, [210, 216, 228]);
            }
            for x in gx..gx + 5 {
                set_px(&mut image, x, 9, [210, 216, 228]);
                set_px(&mut image, x, 15, [210, 216, 228]);
            }
        }

        paint_dense_text_block(&mut image, left_pane, [214, 222, 236]);
        paint_dense_text_block(&mut image, right_pane, [36, 42, 56]);

        // Verify the test scene actually breaks `background` fill (< 0.72) so
        // `component_proposals(&background, true)` alone cannot rescue the panes.
        let field = build_edge_field(image.view());
        let barriers = super::image::dilate_linf1(&field.combined);
        for pane in [left_pane, right_pane] {
            let mut clear = 0i64;
            for y in pane.top..pane.bottom {
                for x in pane.left..pane.right {
                    clear += i64::from(barriers.at(x, y) == 0);
                }
            }
            let fill_ratio = clear as f64 / pane.area() as f64;
            assert!(
                fill_ratio < 0.55,
                "expected dense text to break background fill (< 0.55), got {fill_ratio:.3}"
            );
        }

        let detector = RegionDetector::analyze(&image.data, w as u32, h as u32);
        assert_rect_near(detector.region_at(400, 15), waybar, 2);
        assert_rect_near(detector.region_at(200, 160), left_pane, 2);
        assert_rect_near(detector.region_at(600, 160), right_pane, 2);

        let mut cursor = SelectionCursor::default();
        assert_rect_near(cursor.hover(&detector, 200, 160), left_pane, 2);
        let parent = cursor.step(&detector, 200, 160, 1);
        assert!(
            parent == IntRect::new(0, 30, 800, 300)
                || (parent.left == 0
                    && (parent.top - 30).abs() <= 2
                    && parent.right == 800
                    && parent.bottom == 300)
                || parent == IntRect::new(0, 0, w, h),
            "unexpected parent step from left tiled pane: {parent:?}"
        );
    }

    #[test]
    fn detects_ide_t_junction_sidebar_and_split_editors() {
        // 840×520 IDE layout:
        // - top toolbar:       [0, 840) × [0, 34)
        // - left file sidebar: [0, 220) × [34, 494)
        // - top-left editor:   [220, 530) × [34, 340)
        // - top-right editor:  [530, 840) × [34, 340)
        // - bottom terminal:   [220, 840) × [340, 494)
        // - bottom statusbar:  [0, 840) × [494, 520)
        let (w, h) = (840, 520);
        let toolbar = IntRect::new(0, 0, 840, 34);
        let sidebar = IntRect::new(0, 34, 220, 494);
        let editor_left = IntRect::new(220, 34, 530, 340);
        let editor_right = IntRect::new(530, 34, 840, 340);
        let terminal = IntRect::new(220, 340, 840, 494);
        let statusbar = IntRect::new(0, 494, 840, 520);

        let mut image = solid_rgba(w, h, [30, 33, 42]);
        fill_rect(&mut image, toolbar, [24, 26, 34]);
        fill_rect(&mut image, sidebar, [27, 30, 39]);
        fill_rect(&mut image, editor_left, [33, 37, 48]);
        fill_rect(&mut image, editor_right, [33, 37, 48]);
        fill_rect(&mut image, terminal, [22, 25, 33]);
        fill_rect(&mut image, statusbar, [38, 74, 132]);

        // Structural 1px splitters forming nested T-junctions on both axes.
        let rule = [68, 74, 92];
        fill_rect(&mut image, IntRect::new(0, 34, 840, 35), rule);
        fill_rect(&mut image, IntRect::new(0, 493, 840, 494), rule);
        fill_rect(&mut image, IntRect::new(220, 34, 221, 494), rule);
        fill_rect(&mut image, IntRect::new(220, 340, 840, 341), rule);
        fill_rect(&mut image, IntRect::new(530, 34, 531, 340), rule);

        paint_dense_text_block(&mut image, sidebar, [178, 186, 204]);
        paint_dense_text_block(&mut image, editor_left, [212, 220, 234]);
        paint_dense_text_block(&mut image, editor_right, [212, 220, 234]);
        paint_dense_text_block(&mut image, terminal, [168, 218, 186]);

        let detector = RegionDetector::analyze(&image.data, w as u32, h as u32);
        assert_rect_near(detector.region_at(420, 17), toolbar, 2);
        assert_rect_near(detector.region_at(110, 240), sidebar, 2);
        assert_rect_near(detector.region_at(375, 180), editor_left, 2);
        assert_rect_near(detector.region_at(685, 180), editor_right, 2);
        assert_rect_near(detector.region_at(530, 420), terminal, 2);
        assert_rect_near(detector.region_at(420, 507), statusbar, 2);
    }

    #[test]
    fn isolated_floating_dividers_do_not_hallucinate_screen_panels() {
        let (w, h) = (800, 600);
        let full = IntRect::new(0, 0, w, h);

        // 1. Floating horizontal & vertical rules in open space plus a half-
        //    width rule anchored to ONLY the left screen edge.
        let mut rules_scene = solid_rgba(w, h, [246, 248, 250]);
        fill_rect(
            &mut rules_scene,
            IntRect::new(180, 150, 620, 152),
            [80, 90, 110],
        );
        fill_rect(
            &mut rules_scene,
            IntRect::new(520, 260, 522, 510),
            [80, 90, 110],
        );
        fill_rect(
            &mut rules_scene,
            IntRect::new(0, 420, 360, 422),
            [80, 90, 110],
        );

        let detector = RegionDetector::analyze(&rules_scene.data, w as u32, h as u32);
        assert_eq!(detector.region_at(400, 80), full);
        assert_eq!(detector.region_at(400, 220), full);
        assert_eq!(detector.region_at(200, 360), full);
        assert_eq!(detector.region_at(200, 500), full);
        assert_eq!(detector.region_at(660, 380), full);

        // 2. Unbordered prose paragraphs and an unbordered icon grid on open
        //    background must not produce half-screen or grid-frame boxes.
        let mut prose_scene = solid_rgba(w, h, [250, 250, 252]);
        paint_dense_text_block(
            &mut prose_scene,
            IntRect::new(80, 60, 720, 240),
            [32, 38, 48],
        );
        for row in 0..3 {
            for col in 0..5 {
                let ix = 140 + col * 110;
                let iy = 320 + row * 72;
                for dy in 0..16 {
                    set_px(&mut prose_scene, ix + dy, iy + dy, [45, 55, 72]);
                    set_px(&mut prose_scene, ix + 15 - dy, iy + dy, [45, 55, 72]);
                }
            }
        }
        let prose_detector = RegionDetector::analyze(&prose_scene.data, w as u32, h as u32);
        assert_eq!(prose_detector.region_at(400, 150), full);
        assert_eq!(prose_detector.region_at(310, 360), full);
    }

    #[test]
    fn detects_downscaled_three_column_t_junction_panes() {
        // 1600×900 (> 1280 long-edge cap, exercising downscale + scale_rect +
        // refine_rect) with a 32 px top bar and three T-junction columns
        // `[0, 260) × [32, 900)`, `[260, 1100) × [32, 900)`, and
        // `[1100, 1600) × [32, 900)`.
        let (w, h) = (1600, 900);
        let top_bar = IntRect::new(0, 0, 1600, 32);
        let col_left = IntRect::new(0, 32, 260, 900);
        let col_mid = IntRect::new(260, 32, 1100, 900);
        let col_right = IntRect::new(1100, 32, 1600, 900);

        let mut image = solid_rgba(w, h, [24, 27, 36]);
        fill_rect(&mut image, top_bar, [18, 20, 28]);
        fill_rect(&mut image, col_left, [28, 32, 43]);
        fill_rect(&mut image, col_mid, [34, 39, 52]);
        fill_rect(&mut image, col_right, [26, 30, 40]);
        fill_rect(&mut image, IntRect::new(0, 32, 1600, 34), [76, 84, 104]);
        fill_rect(&mut image, IntRect::new(260, 32, 262, 900), [76, 84, 104]);
        fill_rect(&mut image, IntRect::new(1100, 32, 1102, 900), [76, 84, 104]);

        paint_dense_text_block(&mut image, col_left, [196, 206, 224]);
        paint_dense_text_block(&mut image, col_mid, [214, 222, 236]);
        paint_dense_text_block(&mut image, col_right, [188, 214, 198]);

        let detector = RegionDetector::analyze(&image.data, w as u32, h as u32);
        assert_rect_near(detector.region_at(800, 16), top_bar, 2);
        assert_rect_near(detector.region_at(130, 450), col_left, 2);
        assert_rect_near(detector.region_at(680, 450), col_mid, 2);
        assert_rect_near(detector.region_at(1350, 450), col_right, 2);
    }

    #[test]
    fn hierarchy_step_skips_concentric_border_twins() {
        let full = IntRect::new(0, 0, 800, 600);
        let button = candidate(IntRect::new(140, 140, 220, 172), 0.88, Sources::CONTOUR);
        let client = candidate(IntRect::new(100, 100, 500, 400), 0.90, Sources::CONTOUR);
        let window_twin = candidate(IntRect::new(98, 98, 502, 402), 0.92, Sources::WINDOW);
        let outer_border_twin = candidate(IntRect::new(96, 96, 504, 404), 0.86, Sources::CONTOUR);

        let detector = RegionDetector::from_candidates(
            800,
            600,
            vec![
                button.clone(),
                client.clone(),
                window_twin,
                outer_border_twin.clone(),
            ],
        );
        let mut cursor = SelectionCursor::default();

        assert_eq!(cursor.hover(&detector, 180, 156), button.rect);
        // First notch up lands on the panel; second notch skips both 2 px and
        // 4 px concentric twins straight to full-screen bounds.
        assert_eq!(cursor.step(&detector, 180, 156, 1), client.rect);
        assert_eq!(cursor.step(&detector, 180, 156, 1), full);

        // Stepping back down from full bounds lands on the outermost window
        // frame, then skips the inner border twins straight to the button.
        assert_eq!(cursor.step(&detector, 180, 156, -1), outer_border_twin.rect);
        assert_eq!(cursor.step(&detector, 180, 156, -1), button.rect);

        // Also verify when a distinct enclosing workspace container exists
        // before `full`: the twin is skipped in favor of that container.
        let workspace = candidate(IntRect::new(40, 32, 760, 568), 0.91, Sources::SPLIT);
        let nested_detector = RegionDetector::from_candidates(
            800,
            600,
            vec![
                button.clone(),
                client.clone(),
                candidate(IntRect::new(97, 97, 503, 403), 0.92, Sources::WINDOW),
                workspace.clone(),
            ],
        );
        cursor.reset();
        assert_eq!(cursor.hover(&nested_detector, 180, 156), button.rect);
        assert_eq!(cursor.step(&nested_detector, 180, 156, 1), client.rect);
        assert_eq!(cursor.step(&nested_detector, 180, 156, 1), workspace.rect);
        assert_eq!(cursor.step(&nested_detector, 180, 156, 1), full);
    }

    fn point_in_rounded_rect(x: i32, y: i32, rect: IntRect, radius: f32) -> bool {
        let x0 = rect.left as f32 + 0.5;
        let y0 = rect.top as f32 + 0.5;
        let x1 = rect.right as f32 - 0.5;
        let y1 = rect.bottom as f32 - 0.5;
        let r = (radius - 0.5).max(0.5);
        let cx = (x0 + x1) * 0.5;
        let cy = (y0 + y1) * 0.5;
        let hx = (x1 - x0) * 0.5 - r;
        let hy = (y1 - y0) * 0.5 - r;
        let dx = (x as f32 + 0.5 - cx).abs() - hx;
        let dy = (y as f32 + 0.5 - cy).abs() - hy;
        let sdf = dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - r;
        sdf <= 0.0
    }

    #[test]
    fn detects_split_panes_inside_floating_rounded_window() {
        // 900×580 wallpaper desktop with a floating r = 12 px rounded IDE
        // window `[60, 840) × [40, 540)` containing:
        // - header bar:        [60, 840) × [40, 72)
        // - left sidebar:      [60, 260) × [72, 510)
        // - top-left editor:   [260, 550) × [72, 370)
        // - top-right editor:  [550, 840) × [72, 370)
        // - bottom terminal:   [260, 840) × [370, 510)
        // - footer statusbar:  [60, 840) × [510, 540)
        let (w, h) = (900, 580);
        let window = IntRect::new(60, 40, 840, 540);
        let header = IntRect::new(60, 40, 840, 72);
        let sidebar = IntRect::new(60, 72, 260, 510);
        let editor_left = IntRect::new(260, 72, 550, 370);
        let editor_right = IntRect::new(550, 72, 840, 370);
        let terminal = IntRect::new(260, 370, 840, 510);
        let footer = IntRect::new(60, 510, 840, 540);

        let mut image = solid_rgba(w, h, [14, 18, 26]);
        for y in window.top..window.bottom {
            for x in window.left..window.right {
                if !point_in_rounded_rect(x, y, window, 12.0) {
                    continue;
                }
                let rgb = if y < 72 {
                    [26, 29, 38]
                } else if y >= 510 {
                    [36, 70, 126]
                } else if x < 260 {
                    [29, 33, 44]
                } else if y < 370 {
                    [34, 39, 52]
                } else {
                    [22, 26, 35]
                };
                set_px(&mut image, x, y, rgb);
            }
        }

        // Interior 1 px divider rules meeting the straight outer window walls
        // at tight T-junctions, with a 1 px scrollbar/antialiasing break along
        // the editor splitter to exercise `extract_rails`'s gap tolerance.
        let rule = [74, 82, 102];
        fill_rect(&mut image, IntRect::new(60, 72, 840, 73), rule);
        fill_rect(&mut image, IntRect::new(60, 509, 840, 510), rule);
        fill_rect(&mut image, IntRect::new(260, 72, 261, 510), rule);
        fill_rect(&mut image, IntRect::new(260, 370, 840, 371), rule);
        fill_rect(&mut image, IntRect::new(550, 72, 551, 220), rule);
        fill_rect(&mut image, IntRect::new(550, 221, 551, 370), rule);
        stroke_rounded_rect(&mut image, window, 12.0, [92, 102, 126]);

        paint_dense_text_block(&mut image, sidebar, [182, 190, 208]);
        paint_dense_text_block(&mut image, editor_left, [214, 222, 236]);
        paint_dense_text_block(&mut image, editor_right, [214, 222, 236]);
        paint_dense_text_block(&mut image, terminal, [168, 218, 186]);

        let detector = RegionDetector::analyze(&image.data, w as u32, h as u32);
        assert_rect_near(detector.region_at(450, 56), header, 2);
        assert_rect_near(detector.region_at(160, 260), sidebar, 2);
        assert_rect_near(detector.region_at(400, 210), editor_left, 2);
        assert_rect_near(detector.region_at(700, 210), editor_right, 2);
        assert_rect_near(detector.region_at(550, 440), terminal, 2);
        assert_rect_near(detector.region_at(450, 525), footer, 2);
    }

    #[test]
    fn detects_subtle_compact_controls_on_high_contrast_text_page() {
        // 1600×900 HiDPI page (downscaled to 1280×720, scale = 1.25): dense
        // high-contrast ink pushes `field.threshold` to its upper clamp (18),
        // while compact 28 px-tall controls (`~22` analysis px < old 24 px
        // `weak_lines` floor) have subtle 1 px borders with contrast = 10.
        let (w, h) = (1600, 900);
        let subtle_button = IntRect::new(120, 80, 280, 108);
        let subtle_input = IntRect::new(320, 80, 580, 108);
        let bg = [246, 248, 250];
        let subtle_border = [236, 238, 240];

        let mut image = solid_rgba(w, h, bg);
        // Subtle filled compact button (step contrast = 10) and subtle 1 logical-px
        // (2 physical-px on HiDPI) bordered compact input (stroke contrast = 10).
        fill_rect(&mut image, subtle_button, subtle_border);
        fill_rect(
            &mut image,
            IntRect::new(
                subtle_input.left,
                subtle_input.top,
                subtle_input.right,
                subtle_input.top + 2,
            ),
            subtle_border,
        );
        fill_rect(
            &mut image,
            IntRect::new(
                subtle_input.left,
                subtle_input.bottom - 2,
                subtle_input.right,
                subtle_input.bottom,
            ),
            subtle_border,
        );
        fill_rect(
            &mut image,
            IntRect::new(
                subtle_input.left,
                subtle_input.top,
                subtle_input.left + 2,
                subtle_input.bottom,
            ),
            subtle_border,
        );
        fill_rect(
            &mut image,
            IntRect::new(
                subtle_input.right - 2,
                subtle_input.top,
                subtle_input.right,
                subtle_input.bottom,
            ),
            subtle_border,
        );

        // High-contrast body copy elsewhere on the page drives the gradient
        // histogram's 35th percentile to the global threshold clamp (18).
        paint_dense_text_block(&mut image, IntRect::new(100, 180, 1500, 820), [20, 24, 32]);

        let (analysis_w, analysis_h) = analysis_size(w, h);
        let downscaled = super::image::downscale(&image.view(), analysis_w, analysis_h);
        let field = build_edge_field(downscaled.view());
        assert_eq!(field.threshold, 18);

        let detector = RegionDetector::analyze(&image.data, w as u32, h as u32);
        assert_rect_near(detector.region_at(200, 94), subtle_button, 2);
        assert_rect_near(detector.region_at(450, 94), subtle_input, 2);
    }

    #[test]
    fn only_centered_icons_promote_to_compact_buttons_on_hover() {
        let mut detector = RegionDetector::empty(800, 600);
        let icon = IntRect::new(182, 112, 218, 148);
        let button = IntRect::new(110, 100, 290, 160);
        let side_icon = IntRect::new(120, 112, 156, 148);
        let panel = IntRect::new(0, 30, 400, 230);
        let z = (true, 0);
        detector.add_a11y_candidates(&[(icon, 0.97, z), (panel, 0.95, z)]);
        assert_eq!(detector.region_at(200, 130), icon);
        detector.add_a11y_candidates(&[(button, 0.97, z), (side_icon, 0.97, z)]);
        assert_eq!(detector.region_at(200, 130), button);
        assert_eq!(detector.child_of(button, 200, 130), icon);
        assert_eq!(detector.region_at(130, 130), side_icon);
    }

    #[test]
    fn centered_thumbnail_does_not_promote_a_large_banner() {
        let image = IntRect::new(240, 90, 360, 210);
        let banner = IntRect::new(0, 50, 600, 250);
        let mut detector = RegionDetector::empty(800, 600);
        detector.add_a11y_candidates(&[(image, 0.97, (true, 1)), (banner, 0.95, (true, 1))]);
        assert_eq!(detector.region_at(300, 150), image);
    }

    #[test]
    fn wheel_skips_an_occluded_window_in_both_directions() {
        let mut detector = RegionDetector::empty(1000, 800);
        let front = IntRect::new(0, 0, 800, 600);
        let back = IntRect::new(100, 100, 300, 260);
        let button = IntRect::new(120, 120, 220, 160);
        detector.add_window_rects_with_z(&[(back, false, 10), (front, true, 50)]);
        detector.add_a11y_candidates(&[(button, 0.97, (true, 50))]);
        assert_eq!(detector.parent_of(button, 150, 140), front);
        assert_eq!(detector.child_of(front, 150, 140), button);
    }

    #[test]
    fn a11y_and_window_z_order_beat_buried_windows_and_weak_noise() {
        let mut detector = RegionDetector::from_candidates(
            1000,
            800,
            vec![candidate(
                IntRect::new(50, 50, 120, 120),
                0.55,
                Sources::LINES,
            )],
        );
        // Buried smaller window vs larger foreground window.
        let buried = IntRect::new(100, 100, 300, 260);
        let foreground = IntRect::new(0, 0, 800, 600);
        detector.add_window_rects_with_z(&[(buried, false, 10), (foreground, true, 50)]);

        // Weak tier-2 pixel candidate (quality 0.55 < 0.72) must not beat foreground WINDOW.
        assert_eq!(detector.region_at(80, 80), foreground);
        // Overlapping point inside buried & foreground must pick foreground by Z-order.
        assert_eq!(detector.region_at(150, 150), foreground);

        // Neither semantic tier counts as pixel evidence for a buried window.
        let buried_container = IntRect::new(100, 100, 300, 260);
        let buried_button = IntRect::new(120, 120, 220, 160);
        detector.add_a11y_candidates(&[
            (buried_container, 0.95, (false, 10)),
            (buried_button, 0.97, (false, 10)),
        ]);
        assert_eq!(detector.region_at(150, 150), foreground);
        assert_eq!(detector.parent_of(foreground, 150, 150), detector.bounds());

        // AT-SPI2 semantic button inside foreground window wins over WINDOW.
        let button = IntRect::new(120, 120, 220, 160);
        detector.add_a11y_candidates(&[(button, 0.97, (true, 50))]);
        assert_eq!(detector.region_at(150, 140), button);
    }

    #[test]
    fn hover_starts_at_innermost_reliable_region_so_wheel_down_cannot_shrink_further() {
        // High-quality outer container (e.g. AT-SPI2 terminal/list-item at 0.95..0.97
        // or crisp split-pane at 0.99) enclosing a lower-quality reliable child
        // (0.73..0.75 pixel card/control, where `(0.97 / 0.73)^8 > 9.6` previously
        // let the 6x-larger parent win `rank()`).
        let outer_panel = IntRect::new(40, 40, 640, 440); // 600x400 = 240,000
        let inner_card = IntRect::new(120, 120, 360, 280); // 240x160 = 38,400 (~6.25x smaller)
        let inner_twin = IntRect::new(123, 123, 357, 277); // 3px inset concentric border twin
        let weak_glyph = IntRect::new(180, 170, 196, 188); // < 0.72 sub-threshold glyph noise

        let mut detector = RegionDetector::from_candidates(
            800,
            600,
            vec![
                candidate(inner_card, 0.74, Sources::CONTOUR),
                candidate(inner_twin, 0.72, Sources::COMPONENT),
                candidate(weak_glyph, 0.58, Sources::COMPONENT),
            ],
        );
        detector.add_window_rects_with_z(&[(IntRect::new(0, 0, 760, 560), true, 10)]);
        detector.add_a11y_candidates(&[(outer_panel, 0.97, (true, 10))]);

        let mut cursor = SelectionCursor::default();
        // Default hover picks the crisper border of the innermost reliable child,
        // even directly over the `< 0.72` weak glyph fragment.
        assert_eq!(cursor.hover(&detector, 188, 179), inner_card);
        // Scrolling wheel down from default hover is a no-op: neither concentric
        // border twins (`inner_twin`) nor sub-threshold `< 0.72` fragments
        // (`weak_glyph`) may shrink the selection further.
        assert_eq!(cursor.step(&detector, 188, 179, -1), inner_card);
        // Scrolling wheel up walks `inner_card -> outer_panel -> window -> full`.
        assert_eq!(cursor.step(&detector, 188, 179, 1), outer_panel);
        assert_eq!(
            cursor.step(&detector, 188, 179, 1),
            IntRect::new(0, 0, 760, 560)
        );
        assert_eq!(cursor.step(&detector, 188, 179, 1), detector.bounds());
    }

    #[test]
    fn foreground_floating_window_beats_enclosing_background_split_pane_on_hover() {
        let split_pane = IntRect::new(0, 32, 1300, 1000);
        let mut detector = RegionDetector::from_candidates(
            1600,
            1000,
            vec![candidate(split_pane, 0.92, Sources::SPLIT)],
        );
        let floating = IntRect::new(420, 220, 1180, 760);
        detector.add_window_rects_with_z(&[
            (IntRect::new(0, 32, 1600, 1000), false, 10),
            (floating, true, 50),
        ]);

        let mut cursor = SelectionCursor::default();
        assert_eq!(cursor.hover(&detector, 800, 500), floating);
        assert_eq!(cursor.step(&detector, 800, 500, -1), floating);
        assert_eq!(cursor.step(&detector, 800, 500, 1), split_pane);
        assert_eq!(cursor.step(&detector, 800, 500, 1), detector.bounds());
    }

    #[test]
    fn cursor_immediately_descends_into_child_within_hover_debounce_and_blocks_toolbar_icon_promotion()
     {
        let toolbar = IntRect::new(100, 100, 300, 150); // 200x50 (4:1 Container)
        let center_btn = IntRect::new(182, 107, 218, 143); // 36x36 centered Control
        let mut detector = RegionDetector::empty(600, 400);
        let z = (true, 1);
        detector.add_a11y_candidates(&[(toolbar, 0.95, z), (center_btn, 0.97, z)]);

        let mut cursor = SelectionCursor::default();
        // 1 px outside `center_btn`: hovers the enclosing `toolbar`.
        assert_eq!(cursor.hover(&detector, 181, 125), toolbar);
        // Moving just 2 px across the border into `center_btn` (within the 3 px
        // lateral jitter radius) must immediately select `center_btn`, and the
        // 0.95 `Container` toolbar must not promote the 0.97 `Control` button.
        assert_eq!(cursor.hover(&detector, 183, 125), center_btn);
        assert_eq!(cursor.step(&detector, 183, 125, -1), center_btn);
    }

    #[test]
    fn outlined_toolbar_preserves_button_hover_and_wheel_hierarchy() {
        let toolbar = IntRect::new(100, 100, 300, 150);
        let button = IntRect::new(182, 107, 218, 143);
        let mut image = solid_rgba(600, 400, [240, 240, 240]);
        fill_rect(&mut image, toolbar, [40, 40, 40]);
        fill_rect(&mut image, button, [60, 120, 230]);
        let mut detector = RegionDetector::analyze(&image.data, 600, 400);
        // Pixels alone look like a centered glyph on a wide button.
        assert_eq!(detector.region_at(200, 125), toolbar);
        let z = (true, 1);
        detector.add_a11y_candidates(&[(toolbar, 0.95, z), (button, 0.97, z)]);

        let mut cursor = SelectionCursor::default();
        assert_eq!(cursor.hover(&detector, 181, 125), toolbar);
        assert_eq!(cursor.hover(&detector, 183, 125), button);
        assert_eq!(cursor.hover(&detector, 200, 125), button);
        assert_eq!(cursor.step(&detector, 200, 125, 1), toolbar);
        assert_eq!(cursor.step(&detector, 200, 125, -1), button);
    }

    #[test]
    fn downscaled_2k_cjk_quote_header_neither_collapses_nor_steals_hover_from_chat_bubble() {
        // 2560×1440 (2× downscaled to 1280×720): a chat bubble `[300, 200, 1300, 380]`
        // contains a 6 px left quote bar, a 76×22 px 4-glyph CJK header (`~38×11`
        // analysis px, < 12 analysis-px `inset_support` floor) with aligned internal
        // horizontal strokes at `y + 7` and `y + 16`, plus a genuine 124×22 px
        // bordered compact button (`~62×11` analysis px).
        let (w, h) = (2560, 1440);
        let bubble = IntRect::new(300, 200, 1300, 380);
        let cjk_word = IntRect::new(344, 220, 420, 242);
        let compact_btn = IntRect::new(1120, 220, 1244, 242);

        let mut image = solid_rgba(w, h, [212, 215, 224]);
        fill_rect(&mut image, bubble, [238, 241, 247]);
        stroke_rounded_rect(&mut image, bubble, 12.0, [176, 184, 198]);
        // Left vertical blue quote bar.
        fill_rect(&mut image, IntRect::new(322, 218, 328, 286), [38, 86, 200]);

        // Four 16×22 CJK-like glyphs ("回 复 干 极"): outer vertical stems on the
        // first/last glyph, partial top/bottom strokes with inter-character gaps,
        // and aligned internal horizontal strokes at `y = 227` and `y = 236` that
        // previously lured `refine_rect` into collapsing `220..242` -> `227..237`.
        let ink = [52, 58, 70];
        for (idx, gx) in [344, 363, 385, 404].into_iter().enumerate() {
            if idx == 0 {
                fill_rect(&mut image, IntRect::new(gx, 221, gx + 2, 241), ink);
                fill_rect(&mut image, IntRect::new(gx + 14, 221, gx + 16, 241), ink);
                fill_rect(&mut image, IntRect::new(gx, 221, gx + 16, 223), ink);
                fill_rect(&mut image, IntRect::new(gx, 239, gx + 16, 241), ink);
            } else {
                fill_rect(&mut image, IntRect::new(gx + 7, 220, gx + 9, 242), ink);
                if idx == 3 {
                    fill_rect(&mut image, IntRect::new(gx + 14, 222, gx + 16, 240), ink);
                }
                fill_rect(&mut image, IntRect::new(gx + 2, 221, gx + 13, 222), ink);
            }
            // Aligned internal horizontal bars across all 4 glyphs (10 px apart).
            fill_rect(&mut image, IntRect::new(gx + 1, 227, gx + 15, 229), ink);
            fill_rect(&mut image, IntRect::new(gx + 1, 235, gx + 15, 237), ink);
        }

        // Genuine 124×22 (`11` analysis px tall!) 1px-bordered button with inner label.
        fill_rect(&mut image, compact_btn, [224, 232, 248]);
        stroke_rounded_rect(&mut image, compact_btn, 4.0, [92, 118, 172]);
        for gx in (1146..1216).step_by(12) {
            fill_rect(&mut image, IntRect::new(gx, 227, gx + 7, 229), ink);
            fill_rect(&mut image, IntRect::new(gx, 233, gx + 7, 235), ink);
            fill_rect(&mut image, IntRect::new(gx + 3, 226, gx + 5, 236), ink);
        }

        // 1. `refine_rect` itself must not collapse the 22 px glyph box onto its
        //    10 px internal horizontal stroke band (`227..237`).
        let refined_word = refine_rect(&image.view(), cjk_word, 6, 12);
        assert!(
            refined_word.height() >= 16,
            "expected refine_rect to resist inward glyph collapse, got {refined_word:?}"
        );

        // 2. Full pipeline must reject the unbordered CJK phrase (hovering it
        //    selects `bubble`) while still detecting the real 124×22 compact button.
        let detector = RegionDetector::analyze(&image.data, w as u32, h as u32);
        assert_rect_near(detector.region_at(382, 231), bubble, 2);
        assert_rect_near(detector.region_at(1182, 231), compact_btn, 2);
    }

    #[test]
    fn downscaled_4k_labeled_compact_button_survives_pre_refinement_and_rejects_cjk_phrase() {
        // 3840×2160 (3× downscaled to 1280×720): 30 px tall 2 px-bordered
        // compact buttons (`10` analysis px < 12 `inset_support` floor) with
        // non-3-aligned edges and dense labels (`interior_density > 0.30`)
        // rely on `crisp_control` after snapping `scaled_rect` onto the true
        // border, while an unbordered CJK phrase in the same bubble is still
        // rejected.
        let (w, h) = (3840, 2160);
        let bubble = IntRect::new(400, 180, 1900, 480);

        let mut image = solid_rgba(w, h, [212, 215, 224]);
        fill_rect(&mut image, bubble, [238, 241, 247]);
        stroke_rounded_rect(&mut image, bubble, 12.0, [176, 184, 198]);

        let ink = [52, 58, 70];
        let buttons = [
            IntRect::new(1501, 281, 1663, 311),
            IntRect::new(1502, 341, 1664, 371),
        ];
        for &btn in &buttons {
            fill_rect(&mut image, btn, [224, 232, 248]);
            stroke_rounded_rect(&mut image, btn, 4.0, [92, 118, 172]);
            stroke_rounded_rect(
                &mut image,
                IntRect::new(btn.left + 1, btn.top + 1, btn.right - 1, btn.bottom - 1),
                3.0,
                [92, 118, 172],
            );
            for gx in (btn.left + 12..btn.right - 14).step_by(7) {
                fill_rect(
                    &mut image,
                    IntRect::new(gx, btn.top + 8, gx + 5, btn.top + 11),
                    ink,
                );
                fill_rect(
                    &mut image,
                    IntRect::new(gx, btn.bottom - 11, gx + 5, btn.bottom - 8),
                    ink,
                );
                fill_rect(
                    &mut image,
                    IntRect::new(gx + 2, btn.top + 8, gx + 4, btn.bottom - 8),
                    ink,
                );
            }
        }

        // Unbordered 4-glyph 26 px CJK phrase inside the same bubble.
        for (idx, gx) in [521, 544, 569, 592].into_iter().enumerate() {
            if idx == 0 {
                fill_rect(&mut image, IntRect::new(gx, 222, gx + 2, 246), ink);
                fill_rect(&mut image, IntRect::new(gx + 16, 222, gx + 18, 246), ink);
                fill_rect(&mut image, IntRect::new(gx, 222, gx + 18, 224), ink);
                fill_rect(&mut image, IntRect::new(gx, 244, gx + 18, 246), ink);
            } else {
                fill_rect(&mut image, IntRect::new(gx + 8, 221, gx + 10, 247), ink);
                if idx == 3 {
                    fill_rect(&mut image, IntRect::new(gx + 16, 223, gx + 18, 245), ink);
                }
                fill_rect(&mut image, IntRect::new(gx + 2, 222, gx + 15, 224), ink);
            }
            fill_rect(&mut image, IntRect::new(gx + 1, 229, gx + 17, 231), ink);
            fill_rect(&mut image, IntRect::new(gx + 1, 238, gx + 17, 240), ink);
        }

        let detector = RegionDetector::analyze(&image.data, w as u32, h as u32);
        assert_rect_near(detector.region_at(560, 234), bubble, 2);
        for &btn in &buttons {
            assert_rect_near(
                detector.region_at((btn.left + btn.right) / 2, (btn.top + btn.bottom) / 2),
                btn,
                2,
            );
        }
    }

    #[test]
    fn flat_a11y_control_button_promotes_centered_pixel_glyph_while_container_toolbar_does_not() {
        let icon = IntRect::new(182, 112, 218, 148); // 36×36 centered pixel glyph (0.99)
        let flat_button = IntRect::new(110, 100, 290, 160); // 180×60 flat A11Y Control (0.97)
        let toolbar = IntRect::new(110, 100, 290, 160); // 180×60 A11Y Container (0.95)
        let z = (true, 1);

        // Flat A11Y Control (0.97) wrapping a higher-scoring pixel glyph (0.99) should promote.
        let mut with_button = RegionDetector::from_candidates(
            600,
            400,
            vec![candidate(icon, 0.99, Sources::CONTOUR)],
        );
        with_button.add_a11y_candidates(&[(flat_button, 0.97, z)]);
        assert_eq!(with_button.region_at(200, 130), flat_button);
        assert_eq!(with_button.child_of(flat_button, 200, 130), icon);

        // Pure A11Y Container toolbar (0.95) must NOT promote a centered pixel glyph (0.99).
        let mut with_toolbar = RegionDetector::from_candidates(
            600,
            400,
            vec![candidate(icon, 0.99, Sources::CONTOUR)],
        );
        with_toolbar.add_a11y_candidates(&[(toolbar, 0.95, z)]);
        assert_eq!(with_toolbar.region_at(200, 130), icon);
    }

    #[test]
    fn hover_uses_a_shared_frame_only_when_it_contains_one_group() {
        // Keep the shell and icon geometry fixed. Only the number of
        // independent groups changes, even at fractional display scale.
        for scale in [1., 1.25, 2.] {
            let px = |v: i32| (v as f32 * scale).round() as i32;
            let rect = |l, t, r, b| IntRect::new(px(l), px(t), px(r), px(b));
            let (w, h) = (px(360), px(160));
            let frame = rect(20, 40, 340, 82);
            let mut im = solid_rgba(w, h, [31, 35, 39]);
            fill_rect(&mut im, frame, [51, 55, 59]);
            let add = |im: &mut RgbaBuf, dx| {
                fill_rect(im, rect(38 + dx, 51, 58 + dx, 71), [235; 3]);
                for i in 0..5 {
                    let x = 72 + dx + i * 9;
                    fill_rect(im, rect(x, 54, x + 6, 68), [235; 3]);
                }
            };
            add(&mut im, 0);
            let single = RegionDetector::analyze(&im.data, w as u32, h as u32);
            let (x, y) = (px(45), px(60));
            let mut cursor = SelectionCursor::default();
            assert_eq!(cursor.hover(&single, x, y), frame);
            let group = cursor.step(&single, x, y, -1);
            assert_rect_near(group, rect(38, 51, 114, 71), 5);
            let icon = cursor.step(&single, x, y, -1);
            assert_rect_near(icon, rect(38, 51, 58, 71), 2);
            assert_eq!(cursor.step(&single, x, y, 1), group);
            assert_eq!(cursor.step(&single, x, y, 1), frame);

            add(&mut im, 154);
            let shared = RegionDetector::analyze(&im.data, w as u32, h as u32);
            assert_eq!(shared.region_at(x, y), group);
            assert_eq!(shared.region_at(px(85), y), group);
            assert_eq!(shared.region_at(px(158), y), frame);
            assert_eq!(shared.parent_of(group, x, y), frame);
            assert_eq!(shared.child_of(group, x, y), icon);
            let text = shared.child_of(group, px(85), y);
            assert_rect_near(text, rect(72, 54, 114, 68), 2);
        }
    }

    #[test]
    fn grid_captions_and_repeated_rows_keep_their_parts() {
        let mut image = solid_rgba(520, 330, [247; 3]);
        let ink = [50; 3];
        let tile = IntRect::new(80, 40, 144, 104);
        let caption = IntRect::new(70, 116, 154, 130);
        fill_rect(&mut image, tile, ink);
        fill_rect(&mut image, caption, ink);
        for y in [70, 146, 222] {
            fill_rect(&mut image, IntRect::new(252, y, 292, y + 40), ink);
            fill_rect(&mut image, IntRect::new(304, y, 400, y + 14), ink);
            fill_rect(&mut image, IntRect::new(304, y + 25, 430, y + 39), ink);
            fill_rect(&mut image, IntRect::new(450, y, 484, y + 12), ink);
        }
        let detector = RegionDetector::analyze(&image.data, 520, 330);
        let group = detector.region_at(104, 68);
        assert_eq!(group, detector.region_at(104, 123));
        assert_rect_near(group, IntRect::new(70, 40, 154, 130), 5);
        assert_rect_near(detector.child_of(group, 104, 123), caption, 2);
        let row = detector.region_at(272, 168);
        assert_rect_near(row, IntRect::new(252, 146, 484, 186), 6);
        assert_eq!(row, detector.region_at(362, 181));
        assert_ne!(row, detector.region_at(272, 230));
    }

    #[test]
    fn high_resolution_short_buttons_keep_native_bounds() {
        let mut image = solid_rgba(3840, 2160, [212, 215, 224]);
        let panel = IntRect::new(30, 30, 3810, 2130);
        fill_rect(&mut image, panel, [238, 241, 247]);
        let buttons = [
            IntRect::new(513, 285, 613, 305),
            IntRect::new(90, 220, 190, 238),
        ];
        for r in buttons {
            fill_rect(&mut image, r, [224, 232, 248]);
            stroke_rounded_rect(&mut image, r, 4., [92, 118, 172]);
        }
        for x in (536..591).step_by(11) {
            fill_rect(&mut image, IntRect::new(x, 291, x + 7, 293), [52, 58, 70]);
            fill_rect(&mut image, IntRect::new(x, 297, x + 7, 299), [52, 58, 70]);
            fill_rect(
                &mut image,
                IntRect::new(x + 3, 290, x + 5, 300),
                [52, 58, 70],
            );
        }
        let detector = RegionDetector::analyze(&image.data, 3840, 2160);
        for r in buttons {
            let (x, y) = (r.left + 50, r.top + 9);
            assert_eq!(detector.region_at(x, y), r);
            assert_eq!(detector.child_of(r, x, y), r);
            assert_eq!(detector.parent_of(r, x, y), panel);
        }
    }

    #[test]
    fn equal_luma_control_and_merged_semantic_icon_use_the_same_wheel_chain() {
        // Both fills round to luma 76. A grayscale edge pass loses the icon.
        let mut image = solid_rgba(400, 250, [0, 130, 0]);
        let icon = IntRect::new(182, 112, 218, 148);
        let button = IntRect::new(110, 100, 290, 160);
        fill_rect(&mut image, icon, [255, 0, 0]);
        let mut d = RegionDetector::analyze(&image.data, 400, 250);
        assert_eq!(d.region_at(200, 130), icon);
        d.add_a11y_candidates(&[(button, 0.97, (true, 1)), (icon, 0.97, (true, 1))]);
        assert_eq!(d.region_at(200, 130), button);
        assert_eq!(d.child_of(button, 200, 130), icon);
    }
}

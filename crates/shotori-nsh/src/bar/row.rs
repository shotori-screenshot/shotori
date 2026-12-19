//! Preserve the original row budget at fractional display scales.
use model::placement::{BAR_PAD, BTN_GAP, BTN_SIZE};
pub(super) fn snap(v: f32, scale: f32) -> f32 {
    if scale > 0. && scale.is_finite() {
        (v * scale).round() / scale
    } else {
        v
    }
}

fn bar_chrome_width(scale: f32) -> f32 {
    2. * snap(1., scale) + 2. * snap(BAR_PAD, scale)
}

pub(super) fn entry_snapped_width(width: f32, is_separator: bool, scale: f32) -> f32 {
    if is_separator {
        // `separator()` is `w(1.)` + `mx(5.)` on both sides.
        snap(1., scale) + 2. * snap(5., scale)
    } else {
        snap(width, scale)
    }
}

/// Partition `items` into `items[..visible_end]` (inline) and
/// `items[overflow_start..overflow_end]` (inside the `...` popover).
///
/// Returns `(items.len(), items.len(), items.len())` when every item fits
/// within `max_width` at `scale`, so no `...` trigger is rendered.
pub(super) fn split_overflow(
    leading_w: &[f32],
    trailing_w: &[f32],
    items: &[(f32, bool)],
    max_width: f32,
    scale: f32,
) -> (usize, usize, usize) {
    let chrome = bar_chrome_width(scale);
    let gap = snap(BTN_GAP, scale);
    let fixed_count = leading_w.len() + trailing_w.len();
    let fixed_sum: f32 = leading_w
        .iter()
        .chain(trailing_w.iter())
        .map(|&w| snap(w, scale))
        .sum();
    let item_widths: Vec<f32> = items
        .iter()
        .map(|&(w, is_sep)| entry_snapped_width(w, is_sep, scale))
        .collect();

    let total_count = fixed_count + items.len();
    let full_width = chrome
        + fixed_sum
        + item_widths.iter().sum::<f32>()
        + (total_count.saturating_sub(1) as f32) * gap;
    if full_width <= max_width + 0.01 {
        return (items.len(), items.len(), items.len());
    }

    let more_w = snap(BTN_SIZE, scale);
    let mut overflow_end = items.len();
    while overflow_end > 0 && items[overflow_end - 1].1 {
        overflow_end -= 1;
    }

    // Prefix sums of snapped item widths for O(1) slice width checks.
    let mut prefix = Vec::with_capacity(items.len() + 1);
    prefix.push(0.);
    for &w in &item_widths {
        prefix.push(prefix.last().copied().unwrap_or(0.) + w);
    }

    for k in (0..overflow_end).rev() {
        let mut vis_end = k;
        while vis_end > 0 && items[vis_end - 1].1 {
            vis_end -= 1;
        }
        let mut overflow_start = k;
        while overflow_start < overflow_end && items[overflow_start].1 {
            overflow_start += 1;
        }
        if overflow_start >= overflow_end {
            continue;
        }
        let vis_count = fixed_count + vis_end + 1; // +1 for the `...` trigger
        let vis_width = chrome
            + fixed_sum
            + prefix[vis_end]
            + more_w
            + (vis_count.saturating_sub(1) as f32) * gap;
        if vis_width <= max_width + 0.01 {
            return (vis_end, overflow_start, overflow_end);
        }
    }

    let mut overflow_start = 0;
    while overflow_start < overflow_end && items[overflow_start].1 {
        overflow_start += 1;
    }
    (0, overflow_start, overflow_end)
}

#[cfg(test)]
mod tests {
    use super::split_overflow;
    use model::placement::{BTN_GAP, BTN_SIZE, GRIP_W};
    use model::settings::{DEFAULT_ROW, ToolbarItem};

    fn default_row_specs() -> Vec<(f32, bool)> {
        DEFAULT_ROW
            .iter()
            .map(|item| match item {
                ToolbarItem::Button(_) | ToolbarItem::Custom(_) => (BTN_SIZE, false),
                ToolbarItem::Separator => (11., true),
            })
            .collect()
    }

    #[test]
    fn normal_displays_never_overflow_at_integer_or_fractional_dpi() {
        let specs = default_row_specs();
        for (logical_w, scale) in [
            (1920., 1.0),
            (1536., 1.25),
            (1280., 1.5),
            (1097., 1.75),
            (960., 2.0),
            (1000., 3.0),
        ] {
            let avail = logical_w - 16.;
            let (vis, over_start, over_end) =
                split_overflow(&[GRIP_W], &[GRIP_W], &specs, avail, scale);
            assert_eq!(
                (vis, over_start, over_end),
                (specs.len(), specs.len(), specs.len()),
                "unexpected overflow on {logical_w}px @ {scale}x"
            );
        }
    }

    #[test]
    fn narrow_display_splits_within_budget_and_trims_boundary_separators() {
        let specs = default_row_specs();
        let (vis, over_start, over_end) = split_overflow(&[GRIP_W], &[GRIP_W], &specs, 464., 1.0);
        assert!(vis > 0 && vis < specs.len());
        assert!(over_start < over_end);
        assert!(!specs[vis - 1].1, "visible row must not end on a separator");
        assert!(
            !specs[over_start].1,
            "overflow menu must not start with a separator"
        );
        // Verify total rendered width stays within 464px (including grips + `...`).
        let count = 2 + vis + 1;
        let items_sum: f32 = specs[..vis].iter().map(|(w, _)| *w).sum();
        let width = 18. + 2. * GRIP_W + items_sum + BTN_SIZE + (count - 1) as f32 * BTN_GAP;
        assert!(width <= 464., "visible width {width} exceeds 464px");
    }

    #[test]
    fn boundary_separator_is_dropped_between_visible_and_overflow() {
        // 3 buttons, separator, 3 buttons; choose width so the split falls on the separator.
        let specs = vec![
            (BTN_SIZE, false),
            (BTN_SIZE, false),
            (BTN_SIZE, false),
            (11., true),
            (BTN_SIZE, false),
            (BTN_SIZE, false),
            (BTN_SIZE, false),
        ];
        // Chrome 18 + 3 buttons (96) + `...` (32) + 3 gaps (9) = 155px;
        // adding separator (14) + 4th button (35) = 204px. Budget 175px splits right at the separator.
        let (vis, over_start, over_end) = split_overflow(&[], &[], &specs, 175., 1.0);
        assert_eq!(vis, 3);
        assert_eq!(over_start, 4);
        assert_eq!(over_end, 7);
    }

    #[test]
    fn degenerate_tiny_width_moves_all_items_to_overflow_without_panicking() {
        let specs = default_row_specs();
        let (vis, over_start, over_end) = split_overflow(&[GRIP_W], &[GRIP_W], &specs, 40., 1.0);
        assert_eq!(vis, 0);
        assert_eq!(over_start, 0);
        assert_eq!(over_end, specs.len());
    }
}

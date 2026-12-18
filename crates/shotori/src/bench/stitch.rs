//! Fixed viewport walks isolate matching from capture and page generation.
use super::{noise, run};
use crate::model::scroll_sheet::{Axis, Fold, PreviewGeometry, ScrollSheet, SheetLimits};
use crate::platform::capture::transpose_rgba;

const W: u32 = 1200;
const H: u32 = 700;
// A one-row noise valley must fall on the coarse three-row sweep.
const STEP: u32 = 198;

pub(super) fn measure() -> Result<(), String> {
    for (name, axis, steps, reject) in [
        ("stitch-short", Axis::Vertical, 1, false),
        ("stitch-tall", Axis::Vertical, 60, false),
        ("stitch-horizontal", Axis::Horizontal, 1, false),
        ("stitch-reject", Axis::Vertical, 1, true),
        ("stitch-reject-padded", Axis::Vertical, 1, true),
    ] {
        let mut page = noise(W, H + steps * STEP + H * 2);
        // Empty margins make every lateral correction eligible, even
        // when the two viewport interiors have no content in common.
        if name == "stitch-reject-padded" {
            for row in page.as_chunks_mut::<{ W as usize * 4 }>().0 {
                row[..20 * 4].fill(255);
                row[(W as usize - 20) * 4..].fill(255);
            }
        }
        let frame = |top: u32| {
            let row = W as usize * 4;
            let pixels = &page[top as usize * row..(top + H) as usize * row];
            match axis {
                Axis::Vertical => pixels.to_vec(),
                Axis::Horizontal => transpose_rgba(pixels, W, H),
            }
        };
        let (w, h) = if axis == Axis::Vertical {
            (W, H)
        } else {
            (H, W)
        };
        let mut sheet = ScrollSheet::new_with_axis(w, h, &frame(0), SheetLimits::default(), axis)
            .map_err(|reason| format!("{name} seed failed: {reason:?}"))?;
        for i in 1..=steps {
            let outcome = sheet.push(&frame(i * STEP));
            if !matches!(outcome, Fold::GrewBottom { growth: STEP, .. }) {
                return Err(format!("{name} setup step {i}: {outcome:?}"));
            }
        }
        let end = steps * STEP;
        let frames = if reject {
            [frame(end + H), frame(end + 2 * H)]
        } else {
            [frame(end - STEP), frame(end)]
        };
        drop(page);
        if steps > 1 {
            let (width, height) = sheet.dimensions();
            let pixels = sheet.canvas().to_vec();
            run(
                "stitch-preview",
                Box::new(move || {
                    PreviewGeometry::slice_oriented(
                        &pixels,
                        width,
                        height,
                        height - 2400,
                        2400,
                        240,
                        axis,
                    )
                    .2
                }),
            );
        }
        // Alternate frames within the same captured extent. A repeated
        // identical input would benchmark only the duplicate-frame guard.
        let mut index = 0;
        for pixels in &frames {
            let outcome = sheet.push(pixels);
            if !matches!(
                (reject, outcome),
                (true, Fold::Refused(_)) | (false, Fold::Shifted { .. })
            ) {
                return Err(format!("{name} unexpected walk: {outcome:?}"));
            }
        }
        run(
            name,
            Box::new(move || {
                std::hint::black_box(sheet.push(&frames[index]));
                index ^= 1;
                Vec::new()
            }),
        );
    }
    Ok(())
}

#[test]
#[ignore = "explicit timing run"]
fn stitch_timings() {
    measure().unwrap();
}

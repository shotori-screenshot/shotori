//! A failed copy can outlive the sampler. Keep navigation on the delivered
//! pixels, including any repaints accepted after the user pressed Copy.

use super::{Axis, Cmd, Preview, PreviewGeometry, Receiver, ScrollEvent, Sender};
use crate::ScrollControls;
use std::sync::Arc;
use std::thread::JoinHandle;

/// Drop before handing the image to Save or Pin. Closing both queues wakes
/// the worker even if a pending release has filled the preview queue. The
/// join lets the editor reclaim the original allocation without a clone.
#[must_use]
pub struct FrozenPreview {
    commands: Sender<Cmd>,
    events: Receiver<ScrollEvent>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for FrozenPreview {
    fn drop(&mut self) {
        self.commands.close();
        self.events.close();
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            eprintln!("[shotori] frozen preview worker panicked");
        }
    }
}

/// Reuse the live camera and scroll commands without starting a capture
/// source, a compositor effect or a timeout. The input is in display order,
/// while viewport and peek positions remain on the sheet's growth axis.
pub fn frozen_preview(
    geom: PreviewGeometry,
    axis: Axis,
    size: (u32, u32),
    rgba: Arc<Vec<u8>>,
    viewport: (u32, u32),
    peek_end: Option<u32>,
    initial_seek_id: u64,
) -> anyhow::Result<(ScrollControls, Receiver<ScrollEvent>, FrozenPreview)> {
    anyhow::ensure!(
        !rgba.is_empty() && model::scroll_sheet::frame_matches(&rgba, size),
        "invalid frozen preview pixels"
    );
    anyhow::ensure!(geom.get_box().is_some(), "empty preview well");
    let dimensions = match axis {
        Axis::Vertical => size,
        Axis::Horizontal => (size.1, size.0),
    };
    let len = dimensions.1;
    let span = viewport.1.clamp(1, len);
    let viewport = (viewport.0.min(len - span), span);
    let mut preview = Preview::new(geom);
    preview.peek_end = peek_end.map(|end| end.min(len));
    preview.seek_id = initial_seek_id;

    // Keep at most one request waiting. The UI already coalesces subsequent
    // drag/wheel commands in PreviewRequest until the worker is ready.
    let (tx, commands) = async_channel::bounded(1);
    let (events, rx) = async_channel::bounded(2);
    let worker = std::thread::Builder::new()
        .name("shotori-preview".into())
        .spawn(move || {
            let mut first = true;
            while !commands.is_closed() {
                let Some(window) = preview.window(dimensions, viewport) else {
                    break;
                };
                let pixels = PreviewGeometry::output_slice(
                    &rgba,
                    size,
                    window.top,
                    window.rows,
                    window.sample_w,
                    axis,
                );
                if events
                    .send_blocking(window.bitmap(axis, preview.seek_id, pixels))
                    .is_err()
                {
                    break;
                }
                if first && window.rows < len && !commands.is_closed() {
                    let (width, height, pixels) =
                        PreviewGeometry::output_overview(&rgba, size, window.sample_w, axis);
                    if events
                        .send_blocking(ScrollEvent::Overview {
                            width,
                            height,
                            rgba: Arc::new(pixels),
                            viewport,
                            sheet_len: len,
                            window_rows: window.rows,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                first = false;
                loop {
                    match commands.recv_blocking() {
                        Ok(Cmd::Peek(request)) => {
                            preview.aim(request, dimensions, viewport);
                            break;
                        }
                        Err(_) | Ok(Cmd::Cancel | Cmd::Finish) => return,
                        Ok(_) => {}
                    }
                }
            }
        })?;
    let guard = FrozenPreview {
        commands: tx.clone(),
        events: rx.clone(),
        worker: Some(worker),
    };
    Ok((ScrollControls { tx }, rx, guard))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PreviewRequest;

    #[test]
    fn frozen_navigation_matches_live_slices_and_follows_the_last_viewport() {
        const W: u32 = 32;
        const H: u32 = 112;
        let pixel = |x: u32, y: u32| [x as u8, y as u8, (x * y) as u8, (x + y) as u8];
        let sheet: Vec<_> = (0..H)
            .flat_map(|y| (0..W).flat_map(move |x| pixel(x, y)))
            .collect();
        for axis in [Axis::Vertical, Axis::Horizontal] {
            let (size, pixels) = match axis {
                Axis::Vertical => ((W, H), sheet.clone()),
                Axis::Horizontal => (
                    (H, W),
                    (0..W)
                        .flat_map(|x| (0..H).flat_map(move |y| pixel(x, y)))
                        .collect(),
                ),
            };
            let pixels = Arc::new(pixels);
            let geom = PreviewGeometry::new();
            geom.set_box(24, W, 11);
            let (controls, events, guard) =
                frozen_preview(geom, axis, size, pixels.clone(), (80, 16), Some(36), 41).unwrap();
            let check = |top, id, manual| {
                let ScrollEvent::Preview {
                    width,
                    height,
                    rgba,
                    seek_id,
                    window_top,
                    window_rows,
                    peeking,
                    ..
                } = events.recv_blocking().unwrap()
                else {
                    panic!("missing exact preview")
                };
                assert_eq!(
                    (window_top, window_rows, seek_id, peeking),
                    (top, 24, id, manual)
                );
                let expected = PreviewGeometry::slice_oriented(&sheet, W, H, top, 24, 11, axis);
                assert_eq!((width, height), (expected.0, expected.1));
                assert_eq!(*rgba, expected.2);
            };
            check(12, 41, true);
            let ScrollEvent::Overview {
                width,
                height,
                rgba,
                viewport,
                ..
            } = events.recv_blocking().unwrap()
            else {
                panic!("missing frozen overview")
            };
            let expected = PreviewGeometry::slice_oriented(&sheet, W, H, 0, H, 11, axis);
            assert_eq!(
                (width, height, viewport),
                (expected.0, expected.1, (80, 16))
            );
            assert_eq!(*rgba, expected.2);
            let mut request = PreviewRequest::default();
            request.seek(0., 42);
            controls.flush_preview(&mut request);
            check(0, 42, true);
            request.wheel(-10);
            controls.flush_preview(&mut request);
            check(10, 42, true);
            request.follow();
            controls.flush_preview(&mut request);
            check(72, 42, false);
            drop(guard);
            assert!(events.is_closed() && events.is_empty());
            assert!(Arc::try_unwrap(pixels).is_ok());
        }
    }

    #[test]
    fn closing_a_backlogged_preview_releases_the_only_full_image() {
        let geom = PreviewGeometry::new();
        geom.set_box(16, 1, 1);
        let pixels = Arc::new(vec![77; 5000 * 4]);
        let (controls, events, guard) = frozen_preview(
            geom.clone(),
            Axis::Horizontal,
            (5000, 1),
            pixels.clone(),
            (4990, 10),
            None,
            0,
        )
        .unwrap();
        let mut request = PreviewRequest::default();
        request.seek(0.5, 1);
        controls.flush_preview(&mut request);
        // The worker can only take the command after sending both initial
        // frames, so the next send must wait for a slot or shutdown.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !controls.tx.is_empty() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(events.is_full());
        drop(guard);
        assert!(Arc::try_unwrap(pixels).is_ok());
        assert!(matches!(
            events.try_recv(),
            Ok(ScrollEvent::Preview {
                width: 16,
                height: 1,
                ..
            })
        ));
        assert!(matches!(
            events.try_recv(),
            Ok(ScrollEvent::Overview {
                width: 4096,
                height: 1,
                ..
            })
        ));
        assert!(
            frozen_preview(
                geom,
                Axis::Vertical,
                (1, 1),
                Arc::new(vec![1; 3]),
                (0, 1),
                None,
                0
            )
            .is_err()
        );
    }
}

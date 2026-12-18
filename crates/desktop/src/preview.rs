//! Optional startup accelerator. Native objects and grabs stay on the
//! producer thread. Only logical pointer coordinates and GPUI keys cross.
use super::capture::Capture;
use async_channel::Receiver;
use gpui_kit::{Keystroke, Pixels, Point};
use platform::driver::PreviewBackend;
use std::{
    sync::{Arc, atomic::AtomicBool},
    thread,
};

pub type Input = ::platform::preview::Input<Point<Pixels>, Keystroke>;
pub struct Handoff {
    pub output: String,
    pub events: Receiver<Input>,
    pub mapped: Arc<AtomicBool>,
}

type Producer = platform::driver::Producer<Point<Pixels>, Keystroke>;

pub fn start(c: Arc<Capture>, dim: [u8; 4]) -> Option<Handoff> {
    use platform::capture::DisplayTarget;
    c.native_name()?;
    start_with(c, dim, crate::backend().preview())
}

fn start_with(c: Arc<Capture>, dim: [u8; 4], producer: Option<Producer>) -> Option<Handoff> {
    let show = producer?;
    // The window never waits on the producer. Bound queued input during
    // slow driver startup without dropping the press or release.
    let (tx, events) = async_channel::bounded(256);
    let mapped = Arc::new(AtomicBool::new(false));
    let ready = mapped.clone();
    let output = c.output_name.clone();
    let worker = thread::Builder::new()
        .name("shotori-preview".into())
        .spawn(move || {
            if let Err(err) = show(
                crate::surface::SurfaceRole::Overlay.spec(),
                c,
                dim,
                tx,
                ready,
            ) {
                eprintln!("[shotori] preview unavailable: {err:#}");
            }
        });
    if let Err(err) = worker {
        eprintln!("[shotori] preview thread: {err}");
        return None;
    }
    Some(Handoff {
        output,
        events,
        mapped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    #[test]
    fn failed_native_setup_disconnects_without_cancelling_the_editor() {
        let frame = Arc::new(Capture::for_test((0, 0), 1.));
        let preview = start_with(
            frame,
            [0; 4],
            Some(|_, _, _, _, _| anyhow::bail!("no display")),
        )
        .unwrap();
        assert!(preview.events.recv_blocking().is_err());
    }

    #[test]
    fn optional_preview_preserves_frame_identity_and_retires_after_handoff() {
        let frame = Arc::new(Capture::for_test((-100, 20), 1.25));
        assert!(start_with(frame.clone(), [0; 4], None).is_none());
        let preview = start_with(
            frame.clone(),
            [4; 4],
            Some(|spec, frame, dim, events, mapped| {
                assert_eq!(spec, crate::surface::SurfaceRole::Overlay.spec());
                assert_eq!(frame.output_name, "test-output");
                assert_eq!(dim, [4; 4]);
                events.send_blocking(Input::SecondaryDown)?;
                while !mapped.load(Ordering::Acquire) && !events.is_closed() {
                    thread::sleep(std::time::Duration::from_millis(1));
                }
                Ok(())
            }),
        )
        .unwrap();
        assert_eq!(preview.output, frame.output_name);
        assert!(matches!(
            preview.events.recv_blocking(),
            Ok(Input::SecondaryDown)
        ));
        preview.mapped.store(true, Ordering::Release);
        assert!(preview.events.recv_blocking().is_err());
    }
}

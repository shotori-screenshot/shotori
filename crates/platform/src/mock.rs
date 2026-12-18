//! Finite, compositor-free desktop for caller tests. A second sample
//! disconnects so workers never need an external event to terminate.
use crate::{
    capture::{Capture, DesktopBackend},
    clipboard::ClipboardBackend,
    diagnostics::Session,
    driver::{
        Decoder, Notification, NotificationBackend, Platform, PreviewBackend, ScrollBackend,
        SurfaceBackend,
    },
    scroll::{FrameSource, RegionFrame, ScrollRect, StartupError},
    surface::{Keyboard, SurfaceSpec},
};

pub struct MockPlatform;

impl DesktopBackend for MockPlatform {
    fn freeze(&self) -> anyhow::Result<Vec<Capture>> {
        Ok(vec![Capture {
            output_name: "synthetic".into(),
            identity: crate::capture::OutputIdentity::Native,
            width: 160,
            height: 120,
            rgba: vec![255; 160 * 120 * 4],
            ..Capture::for_test((0, 0), 1.)
        }])
    }
    fn display_uuid(&self, name: &str) -> Option<uuid::Uuid> {
        (name == "synthetic").then(|| uuid::Uuid::from_u128(42))
    }
}

struct Sample(bool);
impl FrameSource for Sample {
    fn capture_region(&mut self, rect: ScrollRect) -> anyhow::Result<RegionFrame> {
        anyhow::ensure!(!self.0, "mock display disconnected");
        self.0 = true;
        anyhow::ensure!(rect.fits(160, 120), "outside display");
        RegionFrame::new(
            rect,
            rect.width as u32,
            rect.height as u32,
            vec![255; (rect.width * rect.height * 4) as usize],
        )
    }
}
impl ScrollBackend for MockPlatform {
    fn open_region(
        &self,
        output: String,
        rect: ScrollRect,
    ) -> Result<impl FrameSource + 'static, StartupError> {
        if output != "synthetic" || !rect.fits(160, 120) {
            return Err(StartupError::OutsideOutput);
        }
        Ok(Sample(false))
    }
}

impl SurfaceBackend for MockPlatform {
    type Point = (i32, i32);
    type Bounds = ScrollRect;
    type Window = std::cell::RefCell<Vec<ScrollRect>>;
    type Options = Keyboard;

    fn configure(
        &self,
        spec: SurfaceSpec<Self::Point>,
        options: &mut Keyboard,
    ) -> anyhow::Result<()> {
        *options = spec.keyboard;
        Ok(())
    }
    fn restrict_input(&self, window: &Self::Window, regions: &[ScrollRect]) -> anyhow::Result<()> {
        *window.borrow_mut() = regions.to_vec();
        Ok(())
    }
}

impl PreviewBackend for MockPlatform {
    type Key = String;
}
impl NotificationBackend for MockPlatform {
    fn notify(&self, _: Notification<'_>) -> anyhow::Result<bool> {
        Ok(false)
    }
}
struct Unavailable;
impl ClipboardBackend for Unavailable {}
impl Platform for MockPlatform {
    fn session(&self) -> Session {
        Session {
            protocol: "mock",
            display: "synthetic".into(),
            desktop: String::new(),
            snap_backend: None,
        }
    }
    fn clipboard(&self, _: Decoder) -> impl ClipboardBackend {
        Unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BackendError, capture::capture_with, ipc::Channel};
    #[test]
    fn mock_desktop_without_helpers_or_ipc() {
        let driver = MockPlatform;
        let frames = capture_with(&driver).unwrap();
        assert_eq!(frames[0].output_name, driver.session().display);
        assert!(driver.preview().is_none());
        assert!(driver.clipboard_helper(None).is_none());
        assert_eq!(
            driver
                .clipboard(|_| unreachable!())
                .read(&[])
                .unwrap_err()
                .downcast_ref(),
            Some(&BackendError::Unsupported("clipboard read"))
        );
        let rect = ScrollRect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        let window = std::cell::RefCell::new(vec![rect]);
        driver.restrict_input(&window, &[]).unwrap();
        assert!(window.borrow().is_empty());
        let mut keyboard = Keyboard::None;
        driver
            .configure(
                SurfaceSpec {
                    name: "synthetic",
                    keyboard: Keyboard::Capture,
                    level: crate::surface::Level::Overlay,
                    placement: crate::surface::Placement::FillDisplay,
                    pointer: crate::surface::Pointer::Interactive,
                },
                &mut keyboard,
            )
            .unwrap();
        assert_eq!(keyboard, Keyboard::Capture);
        assert!(matches!(
            driver
                .connect_or_bind("test", std::time::Duration::from_secs(1))
                .unwrap(),
            Channel::LocalOnly
        ));
    }
}

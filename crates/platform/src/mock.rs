//! Finite, compositor-free desktop for caller tests. A second sample
//! disconnects so workers never need an external event to terminate.
use crate::{
    capture::{Capture, DesktopBackend},
    clipboard::ClipboardBackend,
    diagnostics::Session,
    driver::{
        Decoder, Notification, NotificationBackend, PinBackend, Platform, ScrollBackend,
        SurfaceBackend,
    },
    effects::EffectsConfig,
    scroll::{FrameSource, RegionFrame, RegionRequest, ScrollRect, StartupError},
    surface::{Keyboard, SurfaceRole},
};

pub struct MockPlatform;

impl DesktopBackend for MockPlatform {
    fn freeze(&self, _: &EffectsConfig) -> anyhow::Result<Vec<Capture>> {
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

struct Sample(Option<RegionFrame>);
impl FrameSource for Sample {
    fn capture_once(&mut self) -> anyhow::Result<RegionFrame> {
        self.0
            .take()
            .ok_or_else(|| anyhow::anyhow!("mock display disconnected"))
    }
}

impl ScrollBackend for MockPlatform {
    fn open_region(
        &self,
        request: RegionRequest,
    ) -> Result<impl FrameSource + 'static, StartupError> {
        let rect = *request
            .rect
            .lock()
            .map_err(|_| anyhow::anyhow!("poisoned region"))?;
        if request.output != "synthetic"
            || rect.x < 0
            || rect.y < 0
            || rect.width <= 0
            || rect.height <= 0
            || rect.x.saturating_add(rect.width) > 160
            || rect.y.saturating_add(rect.height) > 120
        {
            return Err(StartupError::OutsideOutput);
        }
        let frame = RegionFrame::new(
            rect,
            rect.width as u32,
            rect.height as u32,
            vec![255; (rect.width * rect.height * 4) as usize],
        )?;
        Ok(Sample(Some(frame)))
    }
}

impl SurfaceBackend for MockPlatform {
    type Point = (i32, i32);
    type Bounds = ScrollRect;
    type Window = std::cell::RefCell<Vec<ScrollRect>>;
    type Options = Keyboard;
    type Key = String;
    fn configure(
        &self,
        role: SurfaceRole<Self::Point>,
        options: &mut Keyboard,
    ) -> anyhow::Result<()> {
        *options = role.keyboard();
        Ok(())
    }
    fn restrict_input(&self, window: &Self::Window, regions: &[ScrollRect]) -> anyhow::Result<()> {
        *window.borrow_mut() = regions.to_vec();
        Ok(())
    }
}
impl PinBackend for MockPlatform {}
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
    use crate::{
        BackendError,
        capture::capture_with,
        pin::{PinSpec, Prepared},
    };
    #[test]
    fn mock_desktop_without_helpers_or_ipc() {
        let driver = MockPlatform;
        let frames = capture_with(&driver, &EffectsConfig::off()).unwrap();
        assert_eq!(frames[0].output_name, driver.session().display);
        assert!(driver.preview().is_none());
        assert!(driver.clipboard_helper(None).is_none());
        assert_eq!(
            driver
                .clipboard(|_| unreachable!())
                .read()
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
            .configure(SurfaceRole::Overlay, &mut keyboard)
            .unwrap();
        assert_eq!(keyboard, Keyboard::Capture);
        assert!(matches!(
            driver
                .prepare_pin(PinSpec::new(1, 1, vec![0; 4], rect))
                .unwrap(),
            Prepared::Local(_)
        ));
    }
}

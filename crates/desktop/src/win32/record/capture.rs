//! WGC delivers textures on a free-threaded pool. Keep one pending frame
//! and one current frame so a crop can move even when the desktop is idle.
use anyhow::{Context, Result, ensure};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use windows::{
    Foundation::TypedEventHandler,
    Graphics::{
        Capture::*,
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
    },
    Win32::{
        Graphics::{Direct3D11::ID3D11Texture2D, Dxgi::IDXGIDevice, Gdi::HMONITOR},
        System::WinRT::{Direct3D11::*, Graphics::Capture::IGraphicsCaptureItemInterop},
    },
    core::{Interface, factory},
};

struct Frame(Direct3D11CaptureFrame);
impl Drop for Frame {
    fn drop(&mut self) {
        if let Err(err) = self.0.Close() {
            eprintln!("[shotori] release WGC frame: {err}");
        }
    }
}

pub(super) struct Capture {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    item: GraphicsCaptureItem,
    frames: async_channel::Receiver<windows::core::Result<Frame>>,
    current: Option<Frame>,
    closed: Arc<AtomicBool>,
    arrival_token: i64,
    closed_token: i64,
    size: (u32, u32),
}

impl Capture {
    pub fn start(
        monitor: HMONITOR,
        device: &IDXGIDevice,
        size: (u32, u32),
        cursor: bool,
    ) -> Result<Self> {
        ensure!(
            GraphicsCaptureSession::IsSupported()?,
            "Windows Graphics Capture unavailable"
        );
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        let item: GraphicsCaptureItem = unsafe { interop.CreateForMonitor(monitor)? };
        Self::from_item(item, device, size, cursor)
    }

    pub fn restart(&mut self, device: &IDXGIDevice) -> Result<()> {
        // Clearing the mailbox alone races FrameArrived and can strand an
        // idle desktop with no new damage. A new pool supplies its own first
        // frame, and late callbacks can only reach the previous receiver.
        *self = Self::from_item(
            self.item.clone(),
            device,
            self.size,
            self.session.IsCursorCaptureEnabled()?,
        )?;
        Ok(())
    }

    fn from_item(
        item: GraphicsCaptureItem,
        device: &IDXGIDevice,
        size: (u32, u32),
        cursor: bool,
    ) -> Result<Self> {
        let dimensions = item.Size()?;
        ensure!(
            (dimensions.Width as u32, dimensions.Height as u32) == size,
            "display size changed while starting capture"
        );
        let device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(device)? }.cast()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            3,
            dimensions,
        )?;
        let session = pool.CreateCaptureSession(&item)?;
        session.SetIsCursorCaptureEnabled(cursor)?;
        let (tx, frames) = async_channel::bounded(1);
        let arrival_token = pool.FrameArrived(
            &TypedEventHandler::<Direct3D11CaptureFramePool, _>::new(move |sender, _| {
                // Never hold the controller or capture pool through its own callback.
                let frame = sender.ok()?.TryGetNextFrame().map(Frame);
                drop(tx.force_send(frame));
                Ok(())
            }),
        )?;
        let closed = Arc::new(AtomicBool::new(false));
        let flag = closed.clone();
        let closed_token = item.Closed(&TypedEventHandler::new(move |_, _| {
            flag.store(true, Ordering::Release);
            Ok(())
        }))?;
        let capture = Self {
            session,
            pool,
            item,
            frames,
            current: None,
            closed,
            arrival_token,
            closed_token,
            size,
        };
        capture.session.StartCapture()?;
        Ok(capture)
    }

    pub fn check(&self) -> Result<()> {
        ensure!(
            !self.closed.load(Ordering::Acquire),
            "recording monitor disconnected"
        );
        Ok(())
    }

    pub fn texture(&mut self, refresh: bool) -> Result<Option<ID3D11Texture2D>> {
        if let Ok(frame) = self.frames.try_recv() {
            let frame = frame.context("receiving WGC frame")?;
            let size = frame.0.ContentSize()?;
            ensure!(
                (size.Width as u32, size.Height as u32) == self.size,
                "monitor geometry changed during recording"
            );
            self.current = Some(frame);
        } else if !refresh {
            return Ok(None);
        }
        let Some(frame) = &self.current else {
            return Ok(None);
        };
        let access: IDirect3DDxgiInterfaceAccess = frame.0.Surface()?.cast()?;
        Ok(Some(unsafe { access.GetInterface()? }))
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.frames.close();
        for result in [
            self.item.RemoveClosed(self.closed_token),
            self.pool.RemoveFrameArrived(self.arrival_token),
            self.session.Close(),
        ] {
            if let Err(err) = result {
                eprintln!("[shotori] stop WGC: {err}");
            }
        }
        drop(self.current.take());
        while let Ok(frame) = self.frames.try_recv() {
            drop(frame);
        }
        if let Err(err) = self.pool.Close() {
            eprintln!("[shotori] close WGC pool: {err}");
        }
    }
}

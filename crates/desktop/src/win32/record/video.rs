//! Match the monitor's adapter and crop BGRA to limited-range BT.709 NV12.
//! Input stays in the WGC pool. Each output belongs to the MFT until released.
use anyhow::{Context, Result, bail};
use platform::record::PhysicalRect;
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Foundation::{HMODULE, RECT},
        Graphics::{
            Direct3D::D3D_DRIVER_TYPE_UNKNOWN,
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::HMONITOR,
        },
    },
    core::Interface,
};

pub(super) fn adapter(monitor: HMONITOR) -> Result<IDXGIAdapter1> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    for i in 0.. {
        let adapter = match unsafe { factory.EnumAdapters1(i) } {
            Ok(a) => a,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e.into()),
        };
        for j in 0.. {
            let output = match unsafe { adapter.EnumOutputs(j) } {
                Ok(o) => o,
                Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(e) => return Err(e.into()),
            };
            if unsafe { output.GetDesc()? }.Monitor == monitor {
                return Ok(adapter);
            }
        }
    }
    bail!("no DXGI adapter owns the selected monitor")
}

pub(super) struct Processor {
    pub device: ID3D11Device,
    video: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    processor: ID3D11VideoProcessor,
    desc: ID3D11VideoProcessorEnumerator,
}

impl Processor {
    pub fn new(
        adapter: &IDXGIAdapter1,
        size: (u32, u32),
        crop: PhysicalRect,
        fps: u32,
    ) -> Result<Self> {
        let mut device = None;
        let mut immediate = None;
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut immediate),
            )?;
            let device = device.context("missing D3D11 device")?;
            let immediate = immediate.context("missing D3D11 context")?;
            // Media Foundation can use the immediate context from its own threads.
            let _previous = immediate
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let video: ID3D11VideoDevice = device.cast()?;
            let context: ID3D11VideoContext1 = immediate.cast()?;
            let rate = DXGI_RATIONAL {
                Numerator: fps,
                Denominator: 1,
            };
            let desc =
                video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: rate,
                    InputWidth: size.0,
                    InputHeight: size.1,
                    OutputFrameRate: rate,
                    OutputWidth: crop.width,
                    OutputHeight: crop.height,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                })?;
            let processor = video.CreateVideoProcessor(&desc, 0)?;
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            Ok(Self {
                device,
                video,
                context,
                processor,
                desc,
            })
        }
    }

    pub fn convert(&self, input: &ID3D11Texture2D, crop: PhysicalRect) -> Result<ID3D11Texture2D> {
        let mut texture = None;
        let mut source = None;
        let mut target = None;
        unsafe {
            self.device.CreateTexture2D(
                &D3D11_TEXTURE2D_DESC {
                    Width: crop.width,
                    Height: crop.height,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: DXGI_FORMAT_NV12,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    ..Default::default()
                },
                None,
                Some(&mut texture),
            )?;
            let texture = texture.context("missing NV12 surface")?;
            self.video.CreateVideoProcessorInputView(
                input,
                &self.desc,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut source),
            )?;
            self.video.CreateVideoProcessorOutputView(
                &texture,
                &self.desc,
                &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                },
                Some(&mut target),
            )?;
            let target = target.context("missing video output view")?;
            let rect = RECT {
                left: crop.x as i32,
                top: crop.y as i32,
                right: (crop.x + crop.width) as i32,
                bottom: (crop.y + crop.height) as i32,
            };
            self.context
                .VideoProcessorSetStreamSourceRect(&self.processor, 0, true, Some(&rect));
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(source),
                ..Default::default()
            };
            let result = self.context.VideoProcessorBlt(
                &self.processor,
                &target,
                0,
                std::slice::from_ref(&stream),
            );
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result?;
            Ok(texture)
        }
    }
}

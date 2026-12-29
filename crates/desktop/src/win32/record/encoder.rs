//! Asynchronous Media Foundation encoder. Enumerate hardware on the capture
//! adapter only. The event generator grants input credits and signals drain.
use anyhow::{Context, Result, bail, ensure};
use platform::record::{EncodedPacket, VideoConfig};
use record::h264::{self, NAL_IDR};
use std::{mem::ManuallyDrop, ptr::null_mut};
use windows::{
    Win32::{
        Foundation::{E_NOTIMPL, LUID},
        Graphics::Direct3D11::{ID3D11Device, ID3D11Texture2D},
        Media::MediaFoundation::*,
        System::{Com::CoTaskMemFree, Variant::VARIANT},
    },
    core::{GUID, Interface},
};

fn candidates(luid: LUID) -> Result<Vec<IMFActivate>> {
    let mut attrs = None;
    let mut raw = null_mut();
    let mut count = 0;
    let media = |subtype| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: subtype,
    };
    unsafe {
        MFCreateAttributes(&mut attrs, 1)?;
        let attrs = attrs.context("missing encoder attributes")?;
        let id = ((luid.HighPart as u64) << 32) | u64::from(luid.LowPart);
        attrs.SetBlob(&MFT_ENUM_ADAPTER_LUID, &id.to_le_bytes())?;
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&media(MFVideoFormat_NV12)),
            Some(&media(MFVideoFormat_H264)),
            &attrs,
            &mut raw,
            &mut count,
        )?;
        let mut result = Vec::new();
        if !raw.is_null() {
            // Transfer each COM reference before freeing the task-allocated array.
            for entry in std::slice::from_raw_parts_mut(raw, count as usize) {
                if let Some(item) = entry.take() {
                    result.push(item);
                }
            }
            CoTaskMemFree(Some(raw.cast()));
        }
        Ok(result)
    }
}

fn media_type(cfg: &VideoConfig, format: GUID) -> Result<IMFMediaType> {
    let pair = |a: u32, b: u32| (u64::from(a) << 32) | u64::from(b);
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &format)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pair(cfg.width, cfg.height))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pair(cfg.max_fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        if format == MFVideoFormat_H264 {
            let pixels = u64::from(cfg.width) * u64::from(cfg.height);
            let bitrate =
                (pixels.saturating_mul(cfg.max_fps.into()) / 8).clamp(500_000, 100_000_000);
            t.SetUINT32(&MF_MT_AVG_BITRATE, bitrate as u32)?;
            // Baseline excludes B frames. The shared muxer uses PTS as DTS.
            t.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Base.0 as u32)?;
        }
        Ok(t)
    }
}

pub(super) struct Encoder {
    activation: IMFActivate,
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    _manager: IMFDXGIDeviceManager,
    input: u32,
    output: u32,
    credits: usize,
    pending: usize,
    pub drained: bool,
}

impl Encoder {
    pub fn open(device: &ID3D11Device, luid: LUID, cfg: &VideoConfig) -> Result<Self> {
        let mut failure = None;
        for activation in candidates(luid)? {
            match Self::configure(&activation, device, cfg) {
                Ok(encoder) => return Ok(encoder),
                Err(err) => {
                    failure = Some(err);
                    drop(unsafe { activation.ShutdownObject() });
                }
            }
        }
        if let Some(err) = failure {
            return Err(err.context("hardware H.264 setup failed"));
        }
        bail!("no hardware H.264 encoder on the selected monitor's adapter")
    }

    fn configure(
        activation: &IMFActivate,
        device: &ID3D11Device,
        cfg: &VideoConfig,
    ) -> Result<Self> {
        unsafe {
            let transform: IMFTransform = activation.ActivateObject()?;
            let attrs = transform.GetAttributes()?;
            attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
            ensure!(
                attrs.GetUINT32(&MF_SA_D3D11_AWARE)? != 0,
                "encoder cannot consume D3D11 frames"
            );
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.context("missing DXGI device manager")?;
            manager.ResetDevice(device, token)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;
            let (mut inputs, mut outputs) = ([0], [0]);
            if let Err(error) = transform.GetStreamIDs(&mut inputs, &mut outputs)
                && error.code() != E_NOTIMPL
            {
                return Err(error.into());
            }
            let (input, output) = (inputs[0], outputs[0]);
            transform.SetOutputType(output, &media_type(cfg, MFVideoFormat_H264)?, 0)?;
            transform.SetInputType(input, &media_type(cfg, MFVideoFormat_NV12)?, 0)?;
            let events = transform.cast()?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            Ok(Self {
                activation: activation.clone(),
                transform,
                events,
                _manager: manager,
                input,
                output,
                credits: 0,
                pending: 0,
                drained: false,
            })
        }
    }

    pub fn ready(&self) -> bool {
        self.credits > 0 && self.pending < 16
    }
    pub fn pending(&self) -> bool {
        self.pending != 0
    }

    pub fn submit(
        &mut self,
        texture: &ID3D11Texture2D,
        pts: i64,
        duration: i64,
        force: bool,
    ) -> Result<()> {
        unsafe {
            let sample = MFCreateSample()?;
            let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
            buffer.SetCurrentLength(buffer.GetMaxLength()?)?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(pts)?;
            sample.SetSampleDuration(duration)?;
            if force {
                let codec: ICodecAPI = self.transform.cast()?;
                codec.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32))?;
            }
            self.transform.ProcessInput(self.input, &sample, 0)?;
        }
        self.credits -= 1;
        self.pending += 1;
        Ok(())
    }

    pub fn drain(&self) -> Result<()> {
        unsafe {
            self.transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, self.input as usize)?;
            self.transform
                .ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)?;
        }
        Ok(())
    }

    pub fn poll(&mut self) -> Result<Option<EncodedPacket>> {
        unsafe {
            loop {
                let event = match self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                    Ok(e) => e,
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(None),
                    Err(e) => return Err(e.into()),
                };
                event.GetStatus()?.ok()?;
                let kind = MF_EVENT_TYPE(event.GetType()? as i32);
                if kind == METransformNeedInput {
                    self.credits = self.credits.saturating_add(1);
                } else if kind == METransformDrainComplete {
                    self.drained = true;
                    return Ok(None);
                } else if kind == METransformHaveOutput
                    && let Some(sample) = self.output_sample()?
                {
                    self.pending = self.pending.saturating_sub(1);
                    return self.packet(&sample).map(Some);
                }
            }
        }
    }

    fn output_sample(&self) -> Result<Option<IMFSample>> {
        unsafe {
            let info = self.transform.GetOutputStreamInfo(self.output)?;
            let mut out = MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: self.output,
                ..Default::default()
            };
            if info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                    as u32
                == 0
            {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateAlignedMemoryBuffer(
                    info.cbSize,
                    info.cbAlignment.saturating_sub(1),
                )?)?;
                out.pSample = ManuallyDrop::new(Some(sample));
            }
            let result = self
                .transform
                .ProcessOutput(0, std::slice::from_mut(&mut out), &mut 0);
            // Both fields are owned even when ProcessOutput returns a status error.
            let sample = ManuallyDrop::take(&mut out.pSample);
            ManuallyDrop::drop(&mut out.pEvents);
            match result {
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
                Err(e) => Err(e.into()),
                Ok(()) => Ok(sample),
            }
        }
    }

    fn packet(&self, sample: &IMFSample) -> Result<EncodedPacket> {
        unsafe {
            let pts_ns = u64::try_from(sample.GetSampleTime()?)?
                .checked_mul(100)
                .context("invalid H.264 timestamp")?;
            let buffer = sample.ConvertToContiguousBuffer()?;
            let mut ptr = null_mut();
            let mut len = 0;
            buffer.Lock(&mut ptr, None, Some(&mut len))?;
            let mut data = if ptr.is_null() || len == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(ptr, len as usize).to_vec()
            };
            buffer.Unlock()?;
            ensure!(!data.is_empty(), "empty H.264 sample");
            let nals = h264::split_annex_b(&data);
            ensure!(
                !nals.is_empty(),
                "hardware encoder did not emit Annex-B H.264"
            );
            let has = |kind| nals.iter().any(|nal| h264::nal_type(nal) == Some(kind));
            let keyframe = has(NAL_IDR);
            // Resume can discard the encoder's very first IDR before it
            // reaches the muxer. Keep each replacement IDR self-contained.
            if keyframe && !(has(h264::NAL_SPS) && has(h264::NAL_PPS)) {
                let t = self.transform.GetOutputCurrentType(self.output)?;
                if let Ok(size) = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)
                    && size != 0
                {
                    let mut header = vec![0; size as usize];
                    t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None)?;
                    header.append(&mut data);
                    data = header;
                }
            }
            Ok(EncodedPacket {
                pts_ns,
                keyframe,
                data,
            })
        }
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            if !self.drained {
                drop(self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0));
            }
            drop(
                self.transform
                    .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0),
            );
            if let Err(err) = self.activation.ShutdownObject() {
                eprintln!("[shotori] shut down MFT: {err}");
            }
        }
    }
}

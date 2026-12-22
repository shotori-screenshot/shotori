# RFC 0002 · Native recording backends

**Accepted, implementation in progress.** The [recording chapter](record.md)
tracks shipped paths and their verification limits. This proposal covers
single-display silent H.264 recording, with a fixed encoded size per session.

## Decision

Shotori owns the platform adapters. Keep native frame handles in each
adapter until compression. A recording must not require a full-frame CPU
readback or silently switch to software encoding. Internal GPU copies or
color conversion may still occur. Measure those on real hardware.

| Platform | Capture and processing | Encoder |
| --- | --- | --- |
| Linux | Wayland DMA-BUF, Vulkan compute via ash | Vulkan Video |
| macOS 14+ | ScreenCaptureKit, CVPixelBuffer via Objective-C | VideoToolbox |
| Windows | Windows Graphics Capture, D3D11 video processor via windows-rs | Hardware Media Foundation transform |

The CLI and native editor ask desktop to open a source on the recording
worker. Only compressed Annex-B access units, parameter sets, keyframe
flags and monotonic nanosecond timestamps cross into the shared Rust
session. Disable frame reordering. Bound the raw frame backlog before
encoding. Never discard an arbitrary encoded reference frame. Finish or
abort outstanding work before reporting a terminal event. Keep IPC,
window hosting and clipboard capabilities explicit at the caller.

A 401-point selection on a 2x display yields 802 physical pixels. Moving it
changes the crop origin only. Retain native display identity across startup,
reject a detached display, and never fall back to the primary screen.
Exclude recording controls without excluding unrelated pins. A paused
session must resume on a fresh IDR and omit the paused interval.

## Alternatives

- A common CPU bitmap API makes a 4K BGRA frame traverse about 32 MiB of
  host memory per sample. Keep that traffic out of the recording contract.
- FFmpeg can process hardware frames. It would still need native capture,
  permissions and device interop, plus packaging and codec configuration.
  Keep it available for independent decode and benchmarking.
- High-level record-to-file wrappers can simplify standalone recording.
  Integrating their file ownership with partial recovery, drag and VFR
  would duplicate session policy. Apple direct recording also requires
  macOS 15. Prefer system bindings and the existing Objective-C bridge.

## Migration and acceptance

1. **Implemented.** Route both Linux entry points through desktop. Preserve the presented
   crop channel, Vulkan device selection and existing recording tests.
2. **Implemented, pending native verification.** Add macOS CLI file recording. Verify Retina and 1x crops, permission
   denial, hardware encoder refusal, disconnect, cursor and SIGINT on a Mac.
3. **Implemented, pending native verification.** Share the editor controls,
   pause/resume, IPC and crop math. Host the controls in AppKit, move the
   ScreenCaptureKit crop and offer file URLs through NSPasteboard.
   Record over the old grip position and decode every frame for leaks.
4. **Implemented, pending native verification.** Add Windows CLI and HUD. Match the monitor and D3D adapter, negotiate
   NV12 with a hardware transform, handle device loss and drain on finish.
   Repeat at mixed DPI and with more than one graphics adapter.

For each platform decode a static desktop and a moving test pattern. Check
duration, dimensions, keyframes after resume, cancellation and recovery.
Compare CPU time, dropped frames and GPU transfers at equal output quality
before making performance claims. Audio and new codecs need separate designs.

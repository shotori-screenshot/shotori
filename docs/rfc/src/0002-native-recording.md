# RFC 0002 · Native recording backends

**Accepted and implemented on Linux, macOS and Windows.** Hardware checks
are still pending on [macOS](record.md#macos-capture-and-controls) and
[Windows](record.md#windows-capture-and-controls).

This decision covers the default single-display H.264 path. It records
silent video at a fixed size per session. The
[experimental Linux portal](record.md#experimental-linux-portal-recording)
handles optional audio and additional codecs separately.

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

1. **Linux.** Both entry points use the desktop backend. Check Vulkan
   device selection and the channel for presented crop positions.
2. **macOS CLI.** File recording uses ScreenCaptureKit and VideoToolbox.
   Verify Retina and 1× crops, permission denial, hardware encoder refusal,
   disconnect, cursor visibility and SIGINT.
3. **macOS editor.** AppKit hosts the shared controls for recording,
   pausing and resuming. Move the crop and decode every frame to check
   for traces of the old grip. Test IPC and file URLs via NSPasteboard.
4. **Windows CLI and HUD.** The backend matches the monitor to a D3D
   adapter and negotiates NV12 with a hardware transform. Verify device
   loss and encoder drain at mixed DPI and with multiple adapters.

For each platform decode a static desktop and a moving test pattern. Check
duration, dimensions, keyframes after resume, cancellation and recovery.
Compare CPU time, dropped frames and GPU transfers at equal output quality
before making performance claims.

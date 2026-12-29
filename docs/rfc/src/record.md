# Recording a region to H.264

Shotori separates portable recording contracts (`platform::record`) from the
video session engine and container writer (`crates/record`). Native capture
and hardware encoding backends plug in behind those traits without adding
graphics or Wayland dependencies to `platform` or portable crates.

## Architecture

```d2
# Default paths share the native source factory. Linux portal sessions own a separate hardware pipeline.
cli: CLI
hud: Shared NSH controls
cli -> desktop: default
cli -> portal: Linux --portal
portal: ScreenCast portal
portal -> va: PipeWire DMA-BUF
va: GStreamer VA hardware encoder
va -> gst: compressed video
audio: Optional PipeWire-Pulse sources
audio -> gst: separate AAC tracks
gst: GStreamer fragmented MP4
gst -> part: verify and sync
out -> gif: optional HUD or CLI export
gif: FFmpeg GIF
hud -> desktop
desktop: desktop.record.open
mac: ScreenCaptureKit
vt: VideoToolbox
desktop -> mac: macOS
mac -> vt: CVPixelBuffer
vt -> source: AVCC converted to Annex-B
desktop -> wgc: Windows
wgc: Windows Graphics Capture
vp: D3D11 video processor
mf: Media Foundation hardware MFT
wgc -> vp: BGRA texture
vp -> mf: NV12 texture
mf -> source: Annex-B and PTS
desktop -> backend: Linux
backend: Native DMA-BUF source
gpu: Vulkan preprocess + H.264 encoder
source: PacketSource
clock: VfrClock (90 kHz)
h264: Annex-B to AVCC
mux: Fmp4Muxer
part: Private sibling MP4
recover: Verified partial MP4
out: Atomic output MP4

border: External grip drag
hud -> border
border -> vp: latest crop origin
border -> mac: latest crop origin
border -> gpu: presented origin + timestamp
backend -> gpu: zero-copy DMA-BUF
gpu -> source: H.264 Annex-B + PTS
source -> clock: monotonic ns
clock -> mux: strictly increasing ticks
source -> h264: access unit
h264 -> mux: length-prefixed NALs + avcC
mux -> part: ftyp, moov, moof + mdat
part -> out: rename exact paths or claim a unique name
part -> recover: seal complete fragments on error
gst -> recover: check video track and trim broken tail
recover -> save: normal save flow
save: Picker or configured destination
```

By default both CLI and editor defer opening the source to the recording worker.
`desktop::record::open` selects the native backend. `Host::Cli` has no
windows. `Host::Editor` carries the bounded crop channel even with dragging
disabled. The GTK edge fallback can overlap captured pixels. See
[RFC 0002](0002-native-recording.md) for the backend choices, alternatives
and remaining hardware checks.

## Shared controls and single-instance IPC

All three hosts mount `canvas::record_bar`. The Rust controller owns pause,
resume, save, copy, cancel, finalization, progress and the picker handoff.
It computes the same border color, grip bounds, drag threshold and position.
`PhysicalRect::moved` maps the new logical origin to chroma pairs without
changing the encoded dimensions. Only the host handles native input,
placement and presentation timing.

The bar in `canvas/record.rs` uses 305 × 38 points on Linux and 270 × 38
elsewhere. Placement reserves a 54-point format dropdown and a fixed
number of commands, including the extra Wayland laser. It uses the same surface and
controls as the scrolling preview in `canvas/live.rs`. Each 32-point
target owns a separate press lifetime. Pausing replaces the icon and
updates the status dot after acknowledgement. The laser uses the same
selected treatment. Clock changes affect only the fixed time column.
On GTK the return from a drag or bottom-edge reveal advances a generation
carried in every recording snapshot. A later stats message can replace
the queued update without losing the fade. Neither hiding nor teardown
waits for animation. Keep popup hints away from these controls. A
separate native tooltip can cross the sample boundary.

On GTK the menu points to the trigger rectangle inside the bar.
An out-of-bounds point can fall back to the window origin, covering
the clock. Prefer a deck position with 96 points clear for the menu.
After a drag, resolve the popup side from the current crop and deck.
Open down below the crop and up above it. In a margin that fits only
the bar, show the other format as a single row over the finish buttons.
A visible popover keeps the bottom edge controls awake. Check
`record_menu_prefers_clearance_and_stays_in_the_bar_for_narrow_margins`
and inspect the encoded frames using `docs/headless-e2e.md`.

Finalization removes the controls. A single native animation traverses
the track until the worker reports a total. The controller sends state
changes and actual progress, with no polling-driven animation messages.
When motion is reduced, center the waiting segment and retain the text.
Transfer percentages change the fill directly. Check both limits with
`transfer_progress_is_bounded_and_never_simulates_a_nonzero_start`.
Inspect saved frames while hovering over the lower bar, including pause
and resume. A clean final frame alone would miss transient overlays.

On Unix the CLI and editor elect one owner with `unix_system::ipc`. A per-display
Wayland endpoint and a private macOS temporary directory select the socket.
A stable file lock serializes stale socket recovery. Only the owner may
unlink its own socket inode. The CLI, portal and HUD all poll
`desktop::record::stop::StopChannel` on their existing event loops.
Accept a nonblocking stream and accumulate the five bytes of `stop\n`
across ticks. Keep at most 32 peers and discard incomplete commands after
two seconds. A slow caller cannot block sampling or input.

Hold completed peers through finalization and automatic delivery. Close
the listener and peers before waiting for a picker or an export retry.
The client needs orderly EOF within 15 seconds. Failure to send, connection
reset and timeout all return a failure exit status. EOF acknowledges
release of the recorder. The caller cannot infer whether the file was
saved. Check `record_stop_requires_orderly_eof_after_sending`,
`stop_retries_transient_reads_but_needs_eof_by_the_deadline` and
`split_stop_waits_for_the_command_and_releases_the_peer_before_retry`.

On Windows a named auto-reset event in the local login session elects
the owner. A peer signals stop, drops its handle and waits for the name
to disappear. This transport only implements the recording stop command.
Pin sessions remain process-local.

## Windows capture and controls

Target Windows 10 version 2004 or later with Media Foundation and hardware
H.264 support on the selected monitor's adapter. The worker resolves the
Win32 device name to an HMONITOR, matches the DXGI output and filters MFT
enumeration by adapter LUID. Failure to find a D3D11-aware hardware encoder
ends startup. There is no CPU fallback.

The free-threaded Windows Graphics Capture pool replaces the pending frame
when the worker falls behind. It retains the current texture for a drag on
an idle desktop. The D3D11 video processor crops BGRA and converts it to
limited-range BT.709 NV12. Each submission owns a new surface so the next
conversion cannot overwrite an outstanding encoder input. Only compressed
bytes reach the CPU muxer. Baseline H.264 avoids frame reordering.

The NSH bar and the five Win32 strips shared with scrolling use display
affinity to exclude themselves before capture starts. Failure to set it
aborts startup. The grip uses desktop pointer deltas under capture. Resume
opens a fresh frame pool on the same capture item. A callback from the
previous pool cannot supply the new mailbox. Force an IDR on the first
new submission and reject older encoder output. An earlier IDR may have
been discarded before it reached the muxer, so supply missing SPS and PPS
from the encoder sequence header when available. Disconnect, resize, device
loss or a stalled first frame or encoder enter partial recovery.

On stop or duration expiry the shared session freezes active wall time,
then drains outstanding packets through the same clock and muxer. A failed
drain preserves usable fragments. Synchronous sources have an empty drain.
See `finish_drains_delayed_samples_and_recovers_on_drain_failure`.

Windows hardware verification is pending. Run `cargo test -p desktop
synthetic_bgra_reaches_hardware_h264 -- --ignored` on Windows to exercise
cropping, conversion and hardware drain without capturing a screen. Then run
`shotori record --duration 5 --no-cursor demo.mp4`, decode the file,
then repeat with Ctrl+C and a second process using `record --stop`.
Check full-screen HUD exclusion, mixed-DPI grip movement, pause and resume,
clipboard file paste and monitor removal on Windows.

## macOS capture and controls

On macOS 14+ grant Screen Recording permission first. Run
`shotori record --duration 5 --no-cursor demo.mp4` or stop with Ctrl-C.
Use `--stop` or `--toggle` from a second process. Copy offers a file URL
via [NSPasteboard](exits.md#macos-services).

AppKit opens nonactivating panels for the HUD, border and optional grip.
The border passes all input through. ScreenCaptureKit excludes the recording
process by PID, leaving other pin processes visible. A missing filter owner
aborts interactive startup. Prefer a deck outside the crop or on another
display. If neither fits, `filtered_record_deck` places a visible control bar
inside the excluded overlay. A display smaller than the bar fails startup.

AppKit tracks drags in global points even as the grip window moves. The
worker takes the newest origin, updates SCStreamConfiguration.sourceRect
and leaves the encoder running. A timeout or rejected update fails through
partial recovery. On resume, discard queued raw input and reject host
timestamps earlier than the fresh-frame request before forcing an IDR.

`macos::record` resolves a CoreGraphics UUID, maps each edge to physical
pixels and rejects an empty crop. The Objective-C bridge in
`crates/macos/src/record.m` rechecks display identity and bounds before
creating SCStream. It converts even physical dimensions back to points
for sourceRect. A one-slot mailbox replaces unencoded frames under load.
No callback borrows Rust memory. A stream without a first frame times out
after five seconds. A stream failure enters normal partial recovery.

VideoToolbox must accept a hardware H.264 session with frame reordering
disabled. Each poll completes one encode before returning. The first
sample carries parameter sets. `packet_from_avcc` validates native NAL
lengths and recognizes IDRs before the shared muxer sees the packet.
Only compressed data crosses the FFI boundary. Stop invalidates the
encoder and releases native resources before terminal notification.

Portable tests cover malformed lengths, parameter sets, small display
fallback and a paused queue with an evicted movement event. Native build,
display selection, color, encoder availability, sustained throughput and
cancellation need verification on Apple hardware.

## Contracts in `platform::record`

`crates/platform/src/record.rs` defines dependency-free geometry, codec, and
buffer-exchange types:

- `RecordRegion` checks output bounds with checked integer addition and enforces
  `MIN_DIM = 16` logical pixels. `even_dimensions` rounds each physical edge
  down to an even integer for 4:2:0 encoders, returning `None` below 2 px.
- `VideoCodec::H264`, `VideoConfig`, and `EncodedPacket` carry elementary stream
  configuration and monotonic nanosecond timestamps.
- Under `#[cfg(unix)]`, `DmabufAllocator` and `DmabufCaptureSource` invert
  buffer ownership so the encoder allocates GPU memory once and hands owned
  file descriptors to the compositor.
- `Platform::open_dmabuf_capture` defaults to `RecordStartupError::Unsupported`
  until a platform driver implements it.

## Bitstream and VFR timing

- `crates/record/src/h264.rs` splits 3-byte and 4-byte Annex-B start codes,
  strips AUD units, extracts inline SPS/PPS parameter sets, rejects access units
  with no VCL slice (NAL type 1 or 5), and builds ISO/IEC 14496-15 `avcC`
  records (including the 4-byte High-profile extension for profiles 100, 110,
  122, and 144).
- `crates/record/src/clock.rs` maps monotonic nanoseconds onto a 90 kHz media
  timeline (`TIMESCALE = 90_000`). Paused intervals are subtracted from elapsed
  media time, resume requests an IDR keyframe, and duplicate or backward
  timestamps advance by one tick to keep fragment tables strictly increasing.

## Crash-safe fMP4 muxer

`crates/record/src/mux.rs` writes ISO BMFF Fragmented MP4 streams with
constant-memory per-GOP flushing:

- `ftyp` advertises `isom`, `iso6`, `avc1`, and `mp41`.
- `moov` sets `mvhd.next_track_ID = 2` (reserving track ID 2 for future audio),
  declares `avc1` with `avcC` and BT.709 `colr` (`nclx`, limited range), and
  emits `mvex`/`trex` defaults.
- Each fragment (`moof` + `mdat`) buffers samples until the next IDR or
  `max_fragment_ticks` (default 2 s), computing exact per-sample durations from
  the incoming frame's timestamp and patching `trun.data_offset` relative to
  the start of `moof` (`default-base-is-moof`).
- Advance `flushed_bytes` only after both boxes and a writer flush succeed.
  A failed write poisons the muxer. Retrying could append a second copy
  after half a box. Flushing empties the Rust buffer, with one disk sync
  at finalization. This does not guarantee durability on power loss.
- On normal shutdown, `finish_at` extends the last sample to the active
  session time when it exceeds the last PTS. A single static frame can
  span a full recording without encoding repeated pixels.
- Odd dimensions, zero `max_fps`, non-IDR samples before `moov`, and empty
  `finish()` calls are rejected explicitly.

## Session lifecycle and failure modes

- `crates/record/src/session.rs` owns a dedicated `shotori-record` worker thread
  created via `record::prepare_with`:

| Event / failure | File outcome |
| --- | --- |
| Normal `Finish` or `max_duration` | Flushes the final fragment and calls `sync_all`. Renames the sibling MP4 for exact paths or hands it to CLI delivery for generated names |
| `Cancel` or disconnected event receiver | Closes writer and removes the temporary file |
| `Pause` → `Resume` | Stops polling during pause, invalidates outstanding capture work on resume and waits for a fresh IDR even before the first sample |
| Source or encoder failure | Attempts to flush pending samples while the writer is healthy |
| Write or flush failure, including during `Finish` | Discards the incomplete tail and recovers through the last fully flushed fragment |
| No complete fragment after failure | Removes the temporary file and reports `partial_path: None` |
| File too short, size check, truncation or sync failure | `RecordEvent::Unverified` carries a diagnostic path. No playback or automatic export |
| Destination rejected or final rename failed | Reports the sealed sibling as `partial_path` |

After the source opens, compare the greater of unpaused wall time and
media time against the limit before every poll. Bound each poll by the
remaining time. Empty polls, stale IDRs and discarded P-frames cannot
postpone the check. Until the first written sample, also cap the wait at
five active seconds. An idle desktop may then stay static indefinitely
unless a duration was specified. Drain submitted packets once the limit
is reached. A delayed first IDR can still yield a file. With zero samples
report failure and remove the empty sibling. Check
`duration_limit_before_first_packet_drains_or_cleans_up` and
`duration_limit_applies_while_rejecting_packets_after_resume`.

After a static interval, the previous sample can predate Pause by seconds.
Add the time from receipt of that sample to Resume to its source PTS to
obtain a lower bound for the new IDR. The source must also discard old
pixels because encoding them after Resume can give them a new timestamp.
Only actual paused intervals are subtracted from the media timeline.
Accumulate them across repeated pauses while waiting for the IDR.
Check `resume_rejects_an_in_flight_idr_after_a_static_interval` and
`resume_before_first_sample_still_waits_for_an_idr`.

`finalize` detaches the file with `BufWriter::into_parts` so dropping the
buffer cannot retry the failed write. Check the actual file length before
trimming. Extending a short file would replace missing media with zeros.
After a successful sync, publish a recovered prefix with a no-clobber
hard link at the requested path or `<stem>.recovered.mp4`. If neither
works, keep `.<filename>.shotori-part-<pid>-<seq>.mp4` in place. Report
the actual path in `RecordEvent::Failed` even when the link succeeds.
Check `write_and_finish_failures_keep_only_complete_recording_fragments`,
`a_shortened_recording_is_never_zero_filled_or_offered_for_export` and
`interrupted_capture_never_replaces_previous_recordings`.

## Rebuilding the recording shader

In `crates/record/shaders` run
`glslc -O rgb_to_nv12.comp -o rgb_to_nv12.spv` and
`spirv-val --target-env vulkan1.0 rgb_to_nv12.spv`. The checked-in binary
uses Arch shaderc 2026.5-1, glslang and SPIRV-Tools 1.4.370.0 with the
default SPIR-V 1.0 target. After reviewing both files, update the pair with
`sha256sum rgb_to_nv12.comp rgb_to_nv12.spv > rgb_to_nv12.sha256`.
Run `bash scripts/check-record-shader.sh` from the repository root.
CI checks the pair, recompiles the source and validates both modules.
The matching compiler build must reproduce the exact bytes. Other
toolchains may reorder instructions and emit different IDs.

## Wayland DMA-BUF capture and Vulkan Video pipeline

`crates/wayland/src/record/events.rs` collects protocol events for the
pending frame and current DMA-BUF constraints. It uses the same output
transform conversion as screenshot capture. Modifier lists must contain
complete native-endian 64-bit words. Discard an incomplete offer and
keep other formats in the same batch. The first constraint after `Done`
starts a new list. See `constraint_updates_skip_partial_modifiers_without_losing_valid_offers`.

On Linux, `crates/wayland/src/record.rs` implements
`Platform::open_dmabuf_capture` without pulling any graphics or encoding
dependencies into `wayland`:

- Prefers `ext-image-copy-capture-v1` (with `ext-output-image-capture-source-v1`)
  for explicit DMA-BUF device, format, and modifier constraints plus
  damage-driven VFR frame delivery.
- Falls back to `zwlr-screencopy-manager-v1` v3 (`linux_dmabuf` +
  `copy_with_damage`) when `ext-image-copy-capture-v1` is absent.
- Keeps the in-flight frame request alive across poll timeouts so static
  screens generate zero redundant frames and zero CPU copies.
- On resume, cancel that request and return its slot. The last repaint
  may have occurred entirely during pause. Renew the ext session to get
  its unconditional first frame and verify the existing DMA-BUF ring is
  still compatible before reusing it. With wlr use `copy` once, then
  return to `copy_with_damage`. Check
  `resume_replaces_pending_capture_even_without_new_damage`.
- Settling at a new origin invalidates outstanding requests. Drain and release that slot
  before converting a fresh frame. A timestamp alone cannot identify stale
  requests after a long static interval. Wait for the implicit write fence
  on each exported plane before Vulkan reads it. A one-second fence timeout
  fails the source through normal partial-file recovery.

Under `#[cfg(target_os = "linux")]`, `crates/record/src/gpu/` drives the GPU
pipeline via dynamically loaded `libvulkan.so.1` (`ash` with `loaded` feature):

- `context.rs` matches the compositor's DRM device (`VK_EXT_physical_device_drm`),
  requires compute + `VK_KHR_video_encode_h264` queues, and allocates a 3-slot
  DMA-BUF ring exported as owned file descriptors for direct compositor writes.
- `convert.rs` runs an embedded SPIR-V compute shader (`rgb_to_nv12.spv`,
  compiled from `crates/record/shaders/rgb_to_nv12.comp`) over 2×2 pixel blocks
  to crop, undo frame transform, edge-replicate macroblock padding, and convert
  RGB/BGRX to BT.709 limited-range NV12 in VRAM, synchronizing with the encoder
  via a GPU-only semaphore.
- `encode_h264.rs` encodes Main-profile 4:2:0 H.264 on `VK_KHR_video_encode_h264`
  with a 2-slot DPB, VBR rate control (with CQP/disabled fallback), SPS frame
  cropping when padded to 16 px macroblocks, BT.709 VUI metadata, and driver-
  extracted SPS/PPS bytes. Bind the session parameters even for the
  initial RESET scope. RADV 26.3.2 dereferences them during reset and can
  crash the recording worker before the first frame if they are absent.
  In `encode_h264/setup.rs` check the macroblock extent, host mapping size
  and quantizer range before creating device resources. Images, bound
  session memory, parameters, bitstream storage and submission resources
  are acquired in order. Each completed allocation belongs to the encoder
  so an error in a later step runs the same cleanup as normal shutdown.
  Publish session handles to the owner only after Vulkan returns success.
  The feedback query uses the same video profile as the session. Run
  `invalid_device_ranges_fail_before_allocating_resources` and, on supported
  hardware, `initializes_h264_session_on_device`.
- `mod.rs` exposes `WaylandVulkanSource` implementing `record::PacketSource`.

On Linux, `shotori record` (`crates/cli/src/lib.rs`, `crates/shotori/src/commands/recording.rs`)
runs windowless with single-instance IPC (`--stop` / `--toggle`),
`SIGINT`/`SIGTERM` graceful finalization,
`--region`/`--output`/`--screen`/`--window` targets, `--fps`, `--duration`,
`--no-cursor`, and `--clipboard` (copying the finished file as `text/uri-list` +
`x-special/gnome-copied-files`).

### Retaining the last Wayland repaint

`WaylandVulkanSource` paces high-refresh outputs using 85% of the requested
frame interval to tolerate vsync jitter. A repaint inside that interval
can be the last update before the desktop goes idle. Discarding it left
the recording on an intermediate background for the remainder of the clip.

`Pacer` holds at most one early, matched DMA-BUF sample. It keeps the
original timestamp, transform and physical crop together. A newer valid
sample releases the previous slot. Stale timestamps cannot displace it.
On an idle poll, encode the held sample when the remaining interval has
elapsed. The encoder counts that interval as used, so a subsequent
repaint cannot immediately take the same slot. The media clock still
receives the original presentation time. Stop drains
the sample once without waiting for another repaint. Resume requires a
fresh IDR and cannot reuse a held pre-pause frame. See
`static_tail_preserves_the_latest_repaint_and_its_original_crop`,
`idle_delivery_cannot_spend_the_same_frame_slot_twice` and
`stop_drains_once_and_fresh_or_forced_frames_supersede_early_samples`.

## Experimental Linux portal recording

**Known limitations.** On Radeon 780M with GStreamer 1.28.10, PipeWire
1.6.12 and xdg-desktop-portal-wlr 0.8.4, AV1 portal capture triggered AMD
GPU context resets. Avoid AV1 on this configuration. A synthetic VA encode
alone did not reproduce it. H.264 and HEVC both produced decodable files
with two virtual AAC inputs in private Sway sessions. Startup could still
fail when the portal issued duplicate frame requests or delivered a corrupt
first timestamp. Verify on GNOME and KDE before claiming general support.
Live HDR and physical audio devices remain unverified.

`shotori record --portal --codec hevc --system-audio --microphone demo.mp4`
uses the desktop ScreenCast picker instead of the Wayland output probe.
The portal chooses one monitor or window. Explicit geometry and target flags
conflict with this mode. Version 4 or newer can return a replacement restore
token. Store it atomically in the private application cache under
`portal/restore-token`, and discard it when the portal stops returning one.
The stop channel and signals can interrupt selection.

This CLI-only alternative requires `gst-inspect-1.0`, `gst-launch-1.0`,
PipeWire, video parsers, ISO MP4 and the GStreamer VA plugin. The restricted
PipeWire descriptor is passed as stdin and MP4 output as stdout.
Convert to VA surfaces before queueing and dropping excess frames so the queue
cannot exhaust the DMA-BUF pool. Reject corrupt startup buffers. Require DMA-BUF input
and VA memory through encoding. Select `h264` (default), `hevc` or `av1`.
`--hdr` requires PQ input and P010 with HEVC or AV1. Missing plugins,
unsupported modifiers and driver negotiation failures are errors.
There is no software video fallback.

`--system-audio` and `--microphone` independently add the default monitor
and source through PipeWire-Pulse, the PulseAudio plugin and FDK AAC.
Both encode to 48 kHz stereo on the pipeline clock. The muxer writes
one-second fragments. Stop sends SIGINT to the separate process group’s
launcher with EOS enabled. Detect stalled output in ten-second intervals and bound finalization to five
seconds. After the writer exits, walk box boundaries through EOF. Read the
video track ID from `moov` and match it against `tfhd` in a fragment with
samples in `trun`. An early audio fragment alone cannot qualify a recording.
Advance the recovery boundary only after a complete, nonempty `mdat` paired
with its `moof`. A broken tail, including a truncated index, can be trimmed
back to the last such boundary once video exists.

After a successful process exit, `Outcome::Finished` returns the exact
destination or the synced sibling for a generated name.
Hand a verified prefix to CLI delivery as `Outcome::Interrupted`
with the original error. If writer shutdown, reading, trimming or syncing fails,
label the file unverified. Discard structurally invalid output with no
complete video fragment. Check
`portal_retains_complete_video_prefix_without_publishing_a_failed_capture`,
`portal_keeps_unverified_bytes_if_repair_fails` and
`portal_publishes_complete_files_and_retains_them_on_rename_failure`.

The native H.264 worker and editor remain silent. Test option conflicts,
token replacement, missing media and codec caps. Verify actual portal
selection, restore, hardware negotiation and A/V sync on each desktop.

## GIF export from the editor and CLI

Ctrl+R starts a recording from a selection. The format dropdown shows
MP4 or GIF. Selecting a format leaves capture running, including during
pause. Store the choice by atomic replacement of `last-record-format` in
the application state directory, independently of `settings.toml`. Even
discarding a recording keeps the last explicit choice. Missing, malformed
or unreadable state falls back to MP4. A failed state write is logged and
the session keeps its selection. Check
`recording_format_survives_reopen_and_is_independent_of_picker_overrides`.

Save and Copy consume the same selection. A duration limit or external
Stop on an editor recording uses Save. The native picker proposes the
selected format. An explicit `.gif` or `.mp4` extension takes priority
for this save alone, case-insensitively. Without an extension, complete
the suggested format without overwriting an existing file. Reject
unsupported suffixes. Only a successful picker export can update the
remembered directory. Automatic saves skip the picker and allocate a
unique name. A CLI recording follows its own destination, for example
`shotori record --duration 3 demo.gif`. Explicit audio and HDR are
incompatible with GIF.

With a directory argument or no path, `shotori record` suggests a timestamped
MP4 name at startup. Both the native worker and the portal keep a complete
`RecordOutput::Generated` file in its private sibling until CLI delivery.
The CLI uses [no-clobber publication](exits.md#file-and-notification-lifetimes)
to claim the name. If the name was taken before
or during capture, it tries `_1.mp4` through `_100.mp4` using the same
synced file. On success, diagnostics, notifications and any requested
clipboard offer use the actual path. A failed publication reports the
surviving sibling. Explicit file arguments and the private paths for GIF
conversion and clipboard-only capture use `RecordOutput::Exact`.
Check `generated_recording_stays_staged_after_a_late_collision`,
`portal_defers_generated_names_until_cli_delivery` and
`cli_generated_recordings_publish_once_without_replacing_existing_files`.

For explicit MP4 destinations the native worker, portal and editor use
the [image replacement check](export.md#publishing-a-complete-image).
Reject read-only files, symlinks and special files. A cross-device copy
checks again after syncing its temporary sibling and never claims a name
that appeared during the copy. Preserve the completed MP4 for recovery
when publication fails. Check
`exact_mp4_refuses_read_only_target_and_keeps_sealed_recording`,
`portal_keeps_complete_mp4_when_explicit_target_is_read_only`,
`explicit_mp4_picker_rejects_read_only_files_and_links_on_both_paths` and
`staged_copy_rechecks_the_destination_after_transfer`.

`crates/shotori/src/commands/recording.rs` reports interrupted CLI
captures as failures even when a partial file survives. Publish a verified
prefix in the requested format without replacing an older file. If GIF
conversion fails, try to publish an MP4 beside the requested GIF. A
clipboard-only request has no controls for retry. On interruption or a
rejected offer, use a unique default recording name in the working
directory. Report the final path and leave the previous clipboard alone.
Check `interrupted_cli_gif_uses_a_unique_destination`,
`failed_cli_gif_export_saves_mp4_beside_the_requested_target`,
`cli_copy_failure_saves_the_recording_without_replacing_a_file` and
`cli_fallback_save_failure_keeps_the_only_source`.

`crates/save_dialog/src/video.rs` keeps the fast same-device MP4 move
separate from conversion. The chosen format controls the progress label
after the picker closes. The controller runs conversion on an export
worker, using the pending segment throughout both passes. A percentage
would imply a known output size. Repeated finish requests cannot switch
formats during conversion. The functional checks include
`recording_destination_honors_explicit_format_and_protects_implicit_names`,
`rename_never_delivers_mp4_bytes_as_gif_or_clobbers_a_completed_name`
and `gif_export_keeps_pending_motion_instead_of_a_static_zero_percent`.

Both GIF paths record to a private MP4. The shared implementation
in `crates/save_dialog/src/gif.rs` runs FFmpeg twice, first generating a
palette and then applying it. A single filter graph can buffer the entire
decoded recording behind palette generation. The two passes share an
anonymous file for the palette and the same 15 fps and Lanczos scaling
filters. Width is limited to 1280 pixels with aspect ratio preserved.
Each 1/15-second interval takes its latest source frame. Round source
timestamps down and pass the final partial interval through. Rounding
both the repaint and the end up could put them on the same tick, losing
the last change. The completed GIF loops forever.

FFmpeg only writes to temporary files. Require successful process exits,
a GIF header with nonzero dimensions, a final block terminator and trailer,
then sync the temporary sibling before publication. A generated name
collision reuses the encoded file with a numeric suffix. Only successful
publication authorizes deleting the intermediate MP4 and offering the
final file URI for `copy_on_save`. Conversion failure leaves the previous
destination intact. The editor keeps the MP4 for another attempt and
shows a localized hint if FFmpeg is missing. The CLI publishes the MP4
under a unique name beside the requested GIF and reports failure.
Check `gif_is_published_after_encoding`,
`final_repaint_shorter_than_a_gif_tick_survives_resampling`,
`short_recording_keeps_one_frame_and_protects_unconfirmed_names`,
`truncated_encoder_output_is_not_publishable` and
`only_a_missing_executable_needs_ffmpeg_installation`.

## GUI exit, floating HUD, and settings

- `actions::CAPTURE_KEYS` registers `("record", "ctrl-r")`; `settings::ToolbarButton::Record`
  adds the button to `DEFAULT_ROW` with `assets/icons/record.svg`.
- `[record]` in `settings.toml` configures `fps` (`1..=240`, default `60`),
  `show_cursor` and `draggable` (both default `true`), and `max_duration_secs` (`0..=86_400`,
  default `0` for unlimited).
- Selecting `record` closes all frozen overlays and hands `Exit::Record` to
  `crates/shotori-nsh/src/record.rs`. On Linux,
  `crates/shotori-nsh/src/linux/record_frame.rs` draws the four outer
  `frame_strokes` on a `Layer::Overlay` window strictly
  outside the recorded rectangle, while `canvas::record_bar` floats outside the
  selection with `KeyboardMode::None` (below → above → right → left via
  `model::placement::record_deck`). If no other output can host the bar
  either, GTK places it at bottom center. The visible bar is captured.
  After two seconds away, only the bottom two pixels accept input to reveal
  it again. Pause and finalization keep it visible. Fail before starting the
  worker if the controls cannot open or fit.
- The Wayland laser button toggles pointer capture inside the recording
  rectangle without taking keyboard focus. `model::laser::Laser` keeps the
  latest dot and up to 256 timed segments in logical output coordinates.
  A press starts a separate path. Moves within 4 ms update the latest
  endpoint without resetting its age. Repeated positions add no ink.
  Each segment tapers and fades over 850 ms even while held. Release
  starts the dot's own 850 ms fade. Cancellation uses the last position
  to avoid drawing a line back to the origin. The existing GTK tick
  requests one last clearing repaint on expiry. Switching off clears
  all ink immediately and restores click-through.
- The GTK frame clips both the dot and the trail to the crop before
  compositing. Overlapping round caps replace coverage within each band
  to avoid bright spots. The captured pixels feed both MP4 and GIF, so
  the trail lifetime is independent of export frame rate and toolbar
  motion preferences. Check `laser_trail_ages_during_drag_and_leaves_a_steady_head`,
  `laser_keeps_dense_samples_bounded_and_separate_strokes_disjoint`,
  `laser_release_keeps_last_position_and_clears_after_a_delayed_tick`,
  `laser_click_has_no_trail_and_switching_off_clears_all_ink` and
  `laser_paints_a_continuous_fading_trail_clipped_to_the_crop`.
- In pointer mode only the external grip receives input. The border and interior stay
  click-through. Recording shares long capture's input helper but draws
  a dotted handle with the recording toolbar's background, border and text
  colors. It prefers the top edge, falls back below or
  beside the frame, and avoids the local HUD. Hide it when disabled, while
  finalizing or when no outside placement fits.
- Motion of two logical pixels starts a drag without changing the recording
  phase. Manual pause stays active. Only the grip receives drag events.
  The GTK frame clock consumes the latest motion once per refresh, independent
  of the encoder, FPS limit and IPC timer. The independent local HUD hides
  during motion because its layer can lag the outline by one refresh.
  After 65 ms without a move, the HUD returns outside the settled selection.
  A HUD on another output stays visible.
- During motion, pair each border origin with GTK presentation feedback.
  On the worker, match the captured timestamp to a presented origin within
  3 ms. GTK feedback can arrive on the next tick. Wait at most one worker
  poll interval. Discard unmatched frames to avoid capturing the wrong
  outline. Missing or incompatible presentation timestamps can reduce
  video updates during a drag without blocking the visible frame.
  A bounded queue drops old positions when the worker is paused or busy.
  After settling, drain any stale request before using the final origin.
- The converter maps the latest position through the original logical and
  upright output sizes, snaps to even physical coordinates and clamps against
  the original crop dimensions. Only the shader origin changes. The encoder,
  track size and output stay fixed. Cancellation restores the starting
  position. Disabling dragging restores full click-through.
- The floating HUD offers Pause/Resume, Format, Save, Copy and Cancel. Every session
  records into a hidden temporary file on the disk-backed clipboard cache
  directory (`$XDG_CACHE_HOME/shotori/clipboard/.shotori_rec_*.mp4`) so active
  captures avoid RAM-backed `/tmp`. When a finish action begins, the outer border
  hides and the HUD swaps to a live progress bar (indeterminate during encoder
  finalization, determinate percentage during 1 MiB cross-device transfers):
  - **Save** writes the selected format directly to `[export].save_dir`
    when `auto_save = true`. Otherwise close all overlays before opening
    `Picker::Video`. Restore progress during conversion or a cross-device
    transfer. Both paths honor `copy_on_save`. Remembered picker locations
    cannot redirect automatic saves.
  - **Copy** uses the private clipboard cache. Stage an MP4 by link or copy, or run
    [GIF conversion](#gif-export-from-the-editor-and-cli) into a unique
    cache path. Offer the file on Linux as `text/uri-list` and
    `x-special/gnome-copied-files` through the Wayland clipboard daemon.
    Wait for acknowledgement before removing the source MP4 for either
    format. On rejection, remove only the new staging file. Check
    `rejected_recording_offer_keeps_original_and_previous_clipboard` and
    `gif_copy_keeps_the_recording_until_the_file_offer_is_accepted`.
- `session.rs` enforces `max_duration` on active wall time so static screens
  still finalize promptly.

The controller distinguishes capture completion from delivery. A sealed
partial recording always enters Save, including an error while draining
after Copy. Respect the selected format and automatic save setting. On
success report the early stop and the final file. Keep the reason in
diagnostics because it may contain internal paths. Unverified bytes
are for diagnostics only. Never offer them for playback.

The progress channel keeps only the latest fraction. Join the export
worker for the actual result. On a failed offer, conversion or direct
save, keep the source and return to Format, Save, Copy and Cancel on
the same HUD. Discard stale input and release IPC waiters before waiting
for a decision. The recorder is finished and cannot resume. A failed
automatic save switches subsequent Save attempts to the picker.

Close all overlays before a native picker. If it fails, times out or
cannot publish the file, reopen the controls without starting another
recorder. Only explicit cancellation discards the source. The internal
MP4 lives in the private recording cache and is never a user handoff.

Check `rejected_copy_restores_actions_after_worker_exit_and_ignores_stale_input`,
`interrupted_copy_uses_the_normal_save_flow_and_keeps_the_format`,
`failed_automatic_save_allows_a_new_location_or_explicit_discard`,
`only_picker_cancellation_discards_a_finished_recording` and the
[picker transport](exits.md#file-and-notification-lifetimes).

## Checks

- `cargo test -p platform` covers `region_fits_respects_edges_and_overflow`,
  `even_dimensions_rounds_down_and_rejects_tiny`, and
  `map_region_to_physical_rounds_edges_and_aligns_even`.
- Check `move_record_frame` and `moved_crop` with the model and platform tests.
  In private Sway, drag between different solid backgrounds, both live and
  paused. Decode the MP4 to verify the color transition, stable dimensions
  and absence of recorded controls and grip. Dragging the border must leave
  the crop unchanged. Move up so the new crop covers the old grip and check
  every decoded frame for stale overlays. Repeat with dragging disabled.
- `cargo test -p record` covers Annex-B/AVCC parsing, VFR clock pause/resume,
  multi-GOP `moof`/`trun` offsets, and session atomic rename / partial recovery.
- `cargo test -p record initializes_h264_session_on_device -- --ignored`
  exercises session reset and checks SPS/PPS on a Vulkan Video H.264 device
  without capturing a desktop.
- `ffprobe_decodes_real_h264_fmp4` is `#[ignore]`d for minimal CI containers
  and verifies real `ffmpeg`-encoded High-profile H.264 through the native AVCC adapter, muxing and decoding
  when `ffmpeg` and `ffprobe` are installed.

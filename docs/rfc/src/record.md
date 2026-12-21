# Recording a region to H.264

Shotori separates portable recording contracts (`platform::record`) from the
video session engine and container writer (`crates/record`). Native capture
and hardware encoding backends plug in behind those traits without adding
graphics or Wayland dependencies to `platform` or portable crates.

## Architecture

```d2
# Zero-copy recording pipeline from DMA-BUF capture through H.264 fMP4 output.
backend: Native DMA-BUF source
gpu: Vulkan preprocess + H.264 encoder
source: PacketSource
clock: VfrClock (90 kHz)
h264: Annex-B to AVCC
mux: Fmp4Muxer
part: Sibling .part file
out: Atomic output MP4

backend -> gpu: zero-copy DMA-BUF
gpu -> source: H.264 Annex-B + PTS
source -> clock: monotonic ns
clock -> mux: strictly increasing ticks
source -> h264: access unit
h264 -> mux: length-prefixed NALs + avcC
mux -> part: ftyp, moov, moof + mdat
part -> out: sync + rename on finish
```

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
- Odd dimensions, zero `max_fps`, non-IDR samples before `moov`, and empty
  `finish()` calls are rejected explicitly.

## Session lifecycle and failure modes

- `crates/record/src/session.rs` owns a dedicated `shotori-record` worker thread
  created via `record::prepare_with`:

| Event / failure | File outcome |
| --- | --- |
| Normal `Finish` or `max_duration` | Flushes final fragment, calls `sync_all`, atomically renames sibling `.part` file to `output_path` |
| `Cancel` | Closes writer and removes sibling `.part` file |
| `Pause` → `Resume` | Drops frames while paused, calls `source.request_keyframe()`, drops non-IDR frames until the resumed IDR arrives |
| Mid-stream error with frames written | Flushes buffered samples into a playable partial fMP4 and reports `partial_path: Some(...)` |
| Error before first frame | Removes sibling `.part` file and reports `partial_path: None` |

## Wayland DMA-BUF capture and Vulkan Video pipeline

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
- `mod.rs` exposes `WaylandVulkanSource` implementing `record::PacketSource`.

`shotori record` (`crates/cli/src/lib.rs`, `crates/shotori/src/commands.rs`)
runs windowless with single-instance IPC (`--stop` / `--toggle`),
`SIGINT`/`SIGTERM` graceful finalization,
`--region`/`--output`/`--screen`/`--window` targets, `--fps`, `--duration`,
`--no-cursor`, and `--clipboard` (copying the finished file as `text/uri-list` +
`x-special/gnome-copied-files`).

## GUI exit, floating HUD, and settings

- `actions::CAPTURE_KEYS` registers `("record", "ctrl-r")`; `settings::ToolbarButton::Record`
  adds the button to `DEFAULT_ROW` with `assets/icons/record.svg`.
- `[record]` in `settings.toml` configures `fps` (`1..=240`, default `60`),
  `show_cursor` (default `true`), and `max_duration_secs` (`0..=86_400`,
  default `0` for unlimited).
- Selecting `record` closes all frozen overlays and hands `Exit::Record` to
  `crates/shotori-nsh/src/record.rs`. On Linux,
  `crates/shotori-nsh/src/linux/record_frame.rs` draws the four outer
  `frame_strokes` on a fully click-through `Layer::Overlay` window strictly
  outside the recorded rectangle, while `canvas::record_bar` floats outside the
  selection with `KeyboardMode::None` (below → above → right → left via
  `model::placement::record_deck`).
- The floating HUD offers Pause/Resume, Save, Copy, and Cancel. Every session
  records into a hidden temporary file on the disk-backed clipboard cache
  directory (`$XDG_CACHE_HOME/shotori/clipboard/.shotori_rec_*.mp4`) so active
  captures avoid RAM-backed `/tmp`. When Save or Copy begins, the outer border
  hides and the HUD swaps to a live progress bar (indeterminate during encoder
  finalization, determinate percentage during 1 MiB cross-device transfers):
  - **Save** moves the file directly to `[export].save_dir` when
    `auto_save = true`, or closes all overlays before opening `Picker::Video`
    and shows the compact progress bar again if the chosen destination is on
    another filesystem; honors `copy_on_save`.
  - **Copy** moves the video into the durable clipboard cache (keeping the
    newest 10 `shotori_*.mp4` files via `system::clipboard_files::stage_video`)
    and offers `text/uri-list` plus `x-special/gnome-copied-files` (without
    plain-text fallbacks) through the resident Wayland clipboard daemon.
- `WaylandVulkanSource` paces high-refresh outputs (e.g. 100 Hz/144 Hz) to
  `max_fps` with an 85% interval tolerance, and `session.rs` enforces
  `max_duration` on active wall time so static screens still finalize promptly.

## Checks

- `cargo test -p platform` covers `region_fits_respects_edges_and_overflow`,
  `even_dimensions_rounds_down_and_rejects_tiny`, and
  `map_region_to_physical_rounds_edges_and_aligns_even`.
- `cargo test -p record` covers Annex-B/AVCC parsing, VFR clock pause/resume,
  multi-GOP `moof`/`trun` offsets, and session atomic rename / partial recovery.
- `cargo test -p record initializes_h264_session_on_device -- --ignored`
  exercises session reset and checks SPS/PPS on a Vulkan Video H.264 device
  without capturing a desktop.
- `ffprobe_decodes_real_h264_fmp4` is `#[ignore]`d for minimal CI containers
  and verifies real `ffmpeg`-encoded High-profile H.264 muxing and decoding
  when `ffmpeg` and `ffprobe` are installed.

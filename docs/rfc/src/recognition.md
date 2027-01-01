# Reading text and QR codes

A rectangle drawn through a QR finder pattern would make the code harder
to read. The OCR and QR branches of `Session::act` in
`crates/shotori-nsh/src/delivery.rs` request an unmarked crop. Keep that snapshot
while handing control to the setup dialog or background worker.

For CLI requests, `crates/shotori/src/commands/recognition.rs` loads an
image or hands off to the [shared screen selection](startup.md).
OCR alone offers runtime and model setup. The text dispatcher keeps
distinct labels, notices and file, clipboard and stdout destinations.

## OCR is a pipeline with a cache

`crates/ocr/src/lib.rs` resolves a model set or a custom rapidocr-core configuration.
Detection locates text, optional classification handles orientation, and
recognition produces text using the configured dictionary. Model and
dictionary paths must belong to the same pipeline. See the repository's
`docs/ocr-custom-model.md` for the TOML fields.

The OCR settings page checks the current custom TOML and every enabled
stage's resources on entry, refocus and after an upright change. A config
timestamp says nothing about a dictionary installed separately. Do not
cache a readiness verdict. Keep active download controls mounted while
refreshing status. The upright option suppresses classification only.
Test removal and reinstallation without touching the TOML, a replacement
with a preserved timestamp, missing disabled stages and broken syntax.

Ordinary screenshots never warm up OCR. The first recognition request loads
ONNX Runtime through rapidocr-core's explicit library API. An absolute
`ORT_DYLIB_PATH` is a trusted override. With `system-onnxruntime`,
`crates/ocr/build.rs` probes the distro library directory via pkg-config.
Otherwise `crates/ocr/src/runtime.rs` selects the Microsoft 1.24.4 CPU archive
for GNU Linux or Windows (x64 and arm64), or Apple Silicon. Other targets
need an operator-provided library. This has no effect on QR or image editing.

Check the pinned SHA-256 before parsing the size-limited HTTPS response.
Stream only the exact library member into a private versioned directory
under the model cache. Verify its independent digest before installation
and again before loading. An invalid cached library is removed for retry.
Custom pipelines request only the runtime, never preset assets. CLI users
opt in with `ocr --download`. Missing assets in the GUI require the explicit
setup flow in `crates/shotori-nsh/src/panels.rs`. Blocking downloads run on a dedicated
thread. A cross-process lock serializes repair and download. Install
verified files atomically. Cache a successfully initialized engine only.
For example, cancelling halfway through setup must allow a later retry
without restarting just to clear a cached failure.

## QR needs more than one grayscale pass

`crates/qr/src/lib.rs` records transparency and chroma while converting to grayscale.
Run both normal and inverted polarities at native resolution. A screenshot
can contain dark and light themes side by side, so one successful pass
does not mean all codes have been found.

- White modules over transparency disappear over white. Retry over black
  only when some alpha is below 255.
- A single-pixel module can leave no rounding tolerance in the finder
  ratio 1:1:3:1:1. Restrict integer enlargement and the 3 by 3 sharpening
  retry to small crops up to 640 by 640.
- Luma is proportional to 77R + 150G + 29B. Different colors can give
  nearly the same sum. Bound the visibly chromatic pixels while converting
  to luma. Scan both red and blue inside that box, even after a successful
  decode on an earlier plane. Skip constant planes. Downsample to at most
  1,638,400 pixels per plane, accounting for rounding on narrow strips.
  Map each hit back by its sampling stride and the crop origin.
  If a small color plane adds no new payload,
  isolate strong channel edges barely visible in grayscale. Retry at
  4x inside a box up to 180 pixels per side using the local midpoint
  and biases of one eighth of the range. Nearest-neighbor sampling
  preserves sharp edges. If it adds nothing, sharpen that box and
  sample at 3x with bicubic interpolation to separate blurred rings.
  This keeps a neighboring ordinary code out of the row threshold
  without repeatedly sharpening the entire screen. See
  `luma_hit_preserves_color_retries_for_small_antialiased_neighbors`.

Sort hits by row and horizontal position, then keep the first occurrence
of each payload. See `luma_hit_does_not_hide_a_chromatic_neighbor` and
`duplicate_payload_uses_first_position_even_when_decoded_last`. Join
payloads for the clipboard. The overlay exits on scan failure too, so
a failed decode cannot leave a frozen desktop obscuring the result.

`crates/ocr/src/lib.rs` owns model downloads and the lazy inference engine.
`crates/ocr_service/src/lib.rs` supplies the startup settings, handles text
delivery and lets the settings window inspect a different model without
reconfiguring that engine. The QR scanner needs neither OCR nor the UI.

GTK adopts the desktop locale. On Linux, `crates/ocr/src/numeric_locale.rs`
temporarily selects the C numeric locale on the inference thread. This
keeps ONNX Runtime from reading decimal constants such as `0.5` as zero
on systems that use a decimal comma. The guard covers lazy model loading
and inference, then restores the previous locale even on error.

The capture overlay closes before recognition. A click-through indicator
appears at the top of the selected screen or near the source pin until
the worker finishes. Wayland uses `crates/shotori-nsh/src/linux/ocr_osd.rs`.
Windows and macOS use the shared NSH popup. Recognition can still finish
if the display disconnects and the indicator cannot open.

Run `cargo test -p qr` and `cargo test -p ocr`. A successful cache test
does not measure recognition accuracy on a particular language or font.

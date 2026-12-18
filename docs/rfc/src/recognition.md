# Reading text and QR codes

A rectangle drawn through a QR finder pattern would make the code harder
to read. Both `ocr_selection` and `qr_selection` in
`crates/editor/src/overlay/exits.rs` request an unmarked crop. Keep that snapshot
while handing control to the setup dialog or background worker.

`crates/editor/src/ocr_osd.rs` shares the [Progress role](startup.md) with background
custom actions. The chip uses the triggering display and leaves keyboard
focus with the user's application. Its top margin is 14 logical pixels
below any reserved panel space. A failure to open this window is logged
and leaves the background task running.

## OCR is a pipeline with a cache

`crates/ocr/src/lib.rs` resolves a model set or a custom rapidocr-core configuration.
Detection locates text, optional classification handles orientation, and
recognition produces text using the configured dictionary. Model and
dictionary paths must belong to the same pipeline. See the repository's
`docs/ocr-custom-model.md` for the TOML fields.

Warm-up can load existing files. Missing assets require the explicit
setup flow in `crates/editor/src/ocr_setup.rs`. Blocking downloads run on a dedicated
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
  nearly the same sum. If previous passes found nothing and chroma is
  present, try red and blue channels with bounded downsampling.

Deduplicate and order hits from top to bottom and left to right. Join
payloads for the clipboard. The overlay exits on scan failure too, so
a failed decode cannot leave a frozen desktop obscuring the result.

`crates/ocr/src/lib.rs` owns model downloads and the lazy inference engine.
`crates/ocr_service/src/lib.rs` supplies the startup settings, handles text
delivery and lets the settings window inspect a different model without
reconfiguring that engine. The QR scanner needs neither OCR nor the UI.

Run `cargo test -p qr` and `cargo test -p ocr`. A successful cache test
does not measure recognition accuracy on a particular language or font.

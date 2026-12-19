# Reading text and QR codes

A rectangle drawn through a QR finder pattern would make the code harder
to read. The OCR and QR branches of `Session::act` in
`crates/shotori-nsh/src/lib.rs` request an unmarked crop. Keep that snapshot
while handing control to the setup dialog or background worker.

## OCR is a pipeline with a cache

`crates/ocr/src/lib.rs` resolves a model set or a custom rapidocr-core configuration.
Detection locates text, optional classification handles orientation, and
recognition produces text using the configured dictionary. Model and
dictionary paths must belong to the same pipeline. See the repository's
`docs/ocr-custom-model.md` for the TOML fields.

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

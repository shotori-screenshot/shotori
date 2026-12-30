# Annotation Engine & Canvas Interaction Spec

See [tool behavior](../design/capture.md#what-each-tool-changes) for the
controls, [gestures](../rfc/src/gestures.md) for the path to undo and
[painting marks](../rfc/src/marks.md) for rendering and export. Capture
and [pin editing](../rfc/src/pins.md#temporary-annotation-layer) share
the annotation engine.

## 1. Module Map & Responsibilities

`crates/annotation/src/lib.rs` is a private crate module tree coordinated through
`ScreenshotSession` (`crates/model/src/session/annotations.rs`) and rendered by
`crates/shotori-nsh/src/canvas.rs` and `crates/model/src/export.rs`:

| Module | Owns |
| --- | --- |
| `crates/model/src/session/annotations/projection.rs` | Per-output mark, hover, eraser and loupe geometry derived from shared gesture state |
| `crates/annotation/src/defaults.rs` | Tool defaults and factory swatches. `Settings::new_annotations` seeds each session. |
| `crates/annotation/src/lib.rs` | `ShapeKind`, `Shape`, `SizeSpec` / `size_spec`, `Annotations` container, active tool state |
| `crates/annotation/src/parameters.rs` | `ShapeParameters`, `ArrowStyle`, `LineStyle`, `LineEnds`, `EndMarker`, `FilterArea`, `NumberFormat` |
| `crates/annotation/src/geometry.rs` | Bounds math, rotation (`ROTATION_HANDLE`), corner/sector/arc handles, square/circle & angle constraints |
| `crates/annotation/src/gesture.rs` | Pointer press/drag/release state machine, move/handle drags, uncommitted-gesture cancellation |
| `crates/annotation/src/select.rs` | Hit-testing (`ShapeHover`), single & `Shift` multi-select, marquee sweep, group movement & crop clamping |
| `crates/annotation/src/history.rs` | Undo/redo stacks, grouped deletions, optional sequence-badge renumbering (`renumber_on_delete`) |
| `crates/annotation/src/chrome.rs` | Selection frames, tiered handle roles (`Primary` / `Edge` / `Modifier`) & progressive corner-radius reveal, ellipse contours for overlay HUD |
| `crates/annotation/src/line.rs` | Straight/curved lines, arrows (7 silhouettes), polylines, smoothed pencil, `lyon_tessellation` stroke/draft paths & coverage |
| `crates/annotation/src/highlighter.rs` | Brush & rectangle highlighter, `Multiply` vs `Translucent` blending, `HighlighterCache` |
| `crates/annotation/src/filter.rs` | Mosaic & Gaussian/box blur (rectangle & brush coverage), reversible intensity/diameter |
| `crates/annotation/src/number.rs` | Sequence badges (`Decimal`, `Alphabetic`, `Roman`), drag-out leader arrows, `ab_glyph` rasterization & `NumberCache` |
| `crates/annotation/src/text.rs` | `cosmic-text` multilingual shaping, `TextStyle` (font, bold/italic, HSLA outline & background, padding, radius, `TextWrap`) |
| `crates/annotation/src/text/editor.rs` | Inline text layout, caret, selection, hit testing and input method composition |
| `crates/model/src/session/inline_text.rs` | Desktop coordinates for text selection, preview updates and commit |
| `crates/annotation/src/spotlight.rs` | Rectangle/ellipse cutout regions, shared dimming mask/opacity, optional outline, wheel modifiers |
| `crates/annotation/src/magnifier.rs` | Rectangular loupe source + destination lens, `1..=8` zoom, 4 `LensConnector` styles, shadow, antialiasing, annotation-sampling toggle |
| `crates/annotation/src/eraser.rs` | Object brush and Alt cuts for solid pencil strokes, one history entry per sweep |
| `crates/annotation/src/raster.rs` | Authoritative CPU RGBA8 pixel compositor shared by canvas caches and exported images, plus `BakedLayer` dual-matte sprite extraction for zero-reupload GPU drag planes |
| `crates/shotori-nsh/src/bar.rs` | Tool grid, hit testing, size adjustments and swatches |

## 2. Core Data & Geometry Invariants

- **Desktop-global logical coordinates**: every `Shape.bounds`,
  `Shape.points`, and sequence `number_tip` is stored in desktop-global
  logical `Pixels`. `Shape::translate` must move **all** coordinate fields
  together so multi-output projection and group drags never desynchronize
  a badge from its arrow tip or a polyline from its bounding box.
- **Region vs point-cloud vs freehand**:
  - `ShapeKind::is_region()` (`Rectangle`, `Ellipse`, `Magnifier`,
    `Spotlight`) stores canonical geometry in `bounds` (edited via corner,
    rotation, or arc handles).
  - Point-based marks (`Line`, `Arrow`, `Polyline`, `Pencil`, brush
    `Highlighter`, brush `Mosaic`/`Blur`, brush `Eraser`) store vertices
    or stroke trails in `points`.
  - `Shape::is_freehand()` (`Pencil` and brush `Highlighter`) paints live
    vector paths (`draft_paths`) during pointer drag and materializes into
    the raster layer on release.
- **Unified `SizeSpec` (`size_spec`)**: slider bounds and mouse-wheel
  stepping read the exact same `(min, max)` range per `ShapeKind`. Never
  hardcode separate min/max constants in `crates/shotori-nsh/src/bar.rs`.
- **Crop containment**: moving or nudging selected marks (single or
  multi-selection) clamps the group inside the active crop bounds while
  preserving relative spacing between grouped marks.

## 3. Live Preview vs Export Parity (`raster.rs`)

A control existing in the toolbar is **not** completion: live display,
async preview caches, hit-testing, undo/redo, and final PNG/JPEG/WebP
export must agree visually across `1.0×`, `1.25×` (fractional), and `2×+`
scales.

### Compositing & Sampling Order

1. **Base capture pixels** (RGBA8 physical crop).
2. **Ordinary mark & filter layer** (in creation order, skipping marks
   hidden by whole-object `Eraser` / active inline text re-edits).
3. **Spotlights**: dim outside the union of active spotlight regions using
   shared spotlight opacity, plus per-spotlight outlines.
4. **Magnifiers (`Lens`)**:
   - When annotation sampling is enabled, magnifiers sample the
     **completed ordinary annotation layer** regardless of creation order.
   - Magnifiers **never** recursively sample other magnifiers.
   - When annotation sampling is disabled, magnifiers sample the raw
     base capture.
   - Keep the texture shortcut in `canvas/lens.rs` limited to the first
     smooth, unshadowed rectangular lens on one screen. The source must
     be the same immutable capture as the underlying image. Cover the
     fallback for existing marks and the handoff on release.
   - Live drafts and committed magnifiers must follow the exact same
     sampling policy, and async raster jobs must never overwrite newer
     frames or flash stale spotlight/mark states.

## 4. Interaction, History & Focus Contracts

- **Innermost-first `Escape`**: `Escape` cancels the innermost active
  operation first (open popover/menu → inline text/number editor →
  in-progress polyline/drag → active annotation tool → capture overlay).
  With the default bindings, right-click finishes a live polyline
  before a second click leaves the tool.
- **Cancel uncommitted drags before mutating marks**: switching tools,
  deleting marks, or firing `ClearAnnotations` must cancel any active
  move/handle gesture first so releasing the mouse button later cannot
  corrupt a different mark.
- **Focus restoration after toolbar menus/popovers**: closing or
  confirming a font selector, color picker, or parameter popover must
  return keyboard focus to the overlay canvas (or active text editor)
  without clearing the selected mark, so `Ctrl+Z` and typing work
  immediately without an extra canvas click.
- **Whole-object eraser & grouped history**: erasing marks (brush or
  rectangle) and optional sequence renumbering record clean, reversible
  history entries (`UndoAnnotation` / `RedoAnnotation`).
- **Alt + eraser** locks partial erasure on press. Only solid pencil strokes
  split. Keep unrelated objects in order and restore the entire sweep on undo.
- **Multi-selection rules**:
  - Before a crop exists, Shift-drag on a detected region starts a rectangular
    range across rows and columns in `session/smart.rs`. Inside a finalized crop,
    `Shift`-click toggles mark membership; `Select`-tool drag (or
    `Shift`-drag when no drawing tool is armed) sweeps a selection
    marquee, while plain blank-canvas drag moves the crop.
  - Multi-selection draws one frame per mark with **no** individual resize
    handles; style controls edit the primary mark; dragging a grouped
    magnifier translates both its source and destination rects together.
- **Inline sequence value editing**: double-clicking a `Number` badge
  reuses `text_editing` gates (blocking canvas drags), live-previews valid
  positive integers, keeps the last valid preview on invalid input, and
  restores the original value if committed empty/invalid.

## Export snapshots

The NSH session projects paths, text sprites and a sampled backdrop in
`canvas/preview.rs`. Keep drafts separate from committed ink. Preserve
the full sampling order for lenses that include annotations. A leading simple
lens may project later solid pencil strokes twice. Cache opaque stroke chunks
separately and keep translucent joins on one path.
For single-mark translation, retain the lower and upper groups and offset
the live viewport. Only consecutive body motions can reuse this split.
Rejoin the sampled stack when the moving mark touches a skipped layer.
`model/src/session/export.rs` supplies native sampled layers and export jobs.
The optional polling worker in `model/src/session/raster_preview.rs` is
independent. A display resize invalidates its drag planes as well as its
filtered pixels and pending result.
Keep GTK effect previews above all other marks.
Keep the number sprite mounted while its arrow tip changes. Check live
frames during both creation and handle dragging before testing release. See the
[measured scenarios](../canvas-performance.md).
Copy, save and pin include marks. Recognition calls `original_selection`
to preserve the original image. The model also supports detached
`crop_job` snapshots. Keep in-flight buffers immutable when editing.

## Regression checks

Use `cargo test -p annotation` for geometry and history, `cargo test -p model`
for gestures and `cargo test -p shotori-nsh` for editor input. Exercise the
changed controls in an [isolated session](../headless-e2e.md) with synthetic
content. At 1.25× scale, compare frames during input, after release and
after undo with the exported image.

| Exercise | What to check |
| --- | --- |
| Drag ink under a filter and back, then cancel or commit. | The filter stays above the ink. Cancellation restores the original pixels. Undo reverses a committed move in one step. |
| Edit a [swatch](../design/toolbar.md#color-picker) on a selected mark, then undo. | Saving updates the palette slot and the mark. Undo restores the previous mark color. |
| Change color while typing. Dismiss the font menu and continue typing. | Focus stays in the editor. The text frame follows the new glyph bounds even if an older render finishes late. |
| Type a [long run of letters](../headless-e2e.md#reviewing-crop-editing), change the font, then click and drag across a line break. | The caret and selection follow the visible glyphs. Typing replaces exactly the highlighted text. |
| Compose over a selection with an IME. Cancel, then start composing again and switch tools. | Cancellation restores the selection. Only confirmed text appears in the exported image. |
| Switch from a rectangle to an ellipse on a narrow display. | Check access to both rows, slider position and tool defaults. Adjusting the rectangle radius leaves stroke width unchanged. |
| Pull a number's leader back into its badge. Group it with another mark. | The badge stays visible. Each grouped mark keeps its own frame without resize handles. |
| Draw the first rectangular lens backwards over a pattern. Overlap source and destination, then repeat with existing ink. | The source outline appears immediately. Compare the live texture with the released raster. Wheel input outside both regions leaves zoom unchanged. |
| Hold a spotlight drag still, resume and release. | The dimmed image stays stable during the pause. Late frames cannot erase newer ink or revive a dismissed spotlight. |

The [editing scenes](testing-and-verification.md#capture-scenes-and-actions)
provide starting states for these checks. Replay the gesture to test
pointer tracking, focus and asynchronous updates.

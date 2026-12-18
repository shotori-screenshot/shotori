# Reading the code

The [Native Shell entry point](startup.md#native-shell-capture) is active.
GPUI view code and widget tests remain in the workspace. References to
GPUI lifecycle, layout and focus describe those retained implementations.
The session, rasterizer, platform drivers and stitching logic serve NSH.

Follow a drag across two displays. Each overlay sees a local pointer position.
The session adds the origin of the window that received the press, even after
the pointer leaves it. Otherwise the selection would jump at the seam.
The session stores one logical rectangle. Export can then resample two
different physical pixel grids into a single image.

[Freezing the desktop](capture.md) explains where those grids come from.
[RFC 0001](0001-desktop.md) lists what a second platform must supply.

## How to change this book

Current chapters describe the code in this checkout. Start with an observable
example, trace the owning symbols, explain the decision and its failure mode,
and point to a test that would detect a regression. For algorithms include
units, intermediate values and a counterexample. Keep detailed protocol
anecdotes beside the implementation and link related chapters here.

Give a proposal a stable number, a status, alternatives, migration steps and
acceptance checks. When code lands, update the corresponding current chapter
in the same change and mark exactly which proposal steps shipped. Preserve
the rationale. Use repository history to read how a previous version worked.

## Build and read offline

Install mdBook 0.5.2, D2 0.11.0 and Node.js 22.12+ with npm on your
`PATH`. From the repository root, install KaTeX and build the book.

```sh
npm ci --prefix docs/rfc
mdbook build docs/rfc
```

Open `target/rfc/index.html` in a MathML-capable browser or use
`mdbook serve docs/rfc` while editing. The built directory is portable.
Only dependency setup needs network access. For diagram and formula
conventions see [maintaining the book](engineering.md).

## Choose a route

- **A drag leaves a trail.** Trace the [gesture](gestures.md), check
  [which marks get replayed](replay.md), then compare the
  [display and export caches](preview.md).
- **A wrong pixel at the seam.** Start with [selection](selection.md),
  follow [composition](export.md), then check [marks](marks.md).
- **A missing panel or a jumping outline.** Compare [display identity](capture.md)
  with [candidate ranking](regions.md). One decides where to open a window,
  the other decides what the pointer selects.
- **A repeated paragraph in a long image.** Trace [offset verification](scroll.md)
  before changing the preview. The preview is a downsampled view of the sheet.
- **A port.** Read [startup](startup.md), [desktop exits](exits.md) and
  [RFC 0001](0001-desktop.md). The [source index](sources.md) lists every
  Rust file by its primary chapter. Cross-cutting files also appear in the
  narrative where their behavior matters.

The index measures source paths. Review behavior separately using the
[tool geometry examples](marks.md), [control-to-file map](settings.md)
and [native handoff checks](startup.md). Each points to owning symbols
and regression checks so a change can be reviewed in both directions.

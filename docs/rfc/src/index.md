# Reading the code

Follow a drag across two displays. Each overlay sees a local pointer position.
The session adds the origin of the window that received the press, even after
the pointer leaves it. Otherwise the selection would jump at the seam.
The session stores one logical rectangle. Export can then resample two
different physical pixel grids into a single image.

[Freezing the desktop](capture.md) explains where those grids come from.
[RFC 0001](0001-desktop.md) asks which parts a second platform must supply.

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

From the repository root run `mdbook build docs/rfc` and open
`target/rfc/index.html`. For live editing use `mdbook serve docs/rfc`.

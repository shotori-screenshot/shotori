# From command to window

A clipboard offer has to survive the process that took the screenshot.
That constraint explains why `src/main.rs` examines private child-process
arguments before clap parses the public commands in `src/args.rs`.
Re-execution gives clipboard and notification work their own lifetimes.
The tray can launch short-lived captures without taking over their editor state.

```text
main
├─ private helper invocation → clipboard or notification worker
├─ command runner → outputs, file processing, full capture, pin, settings …
└─ interactive capture
   ├─ start compositor query ──────────────────┐
   └─ freeze outputs → optional static preview │
                     → warm cached OCR        │
                     → collect window snapshot┘
                     → check explicit target → GPUI → one overlay per output
```

## Choosing a target

`src/commands.rs::apply_target` lets the GUI check explicit targets before
creating windows. The temporary session clones the existing `Arc<Capture>` handles,
so validation uses the same layout without copying pixels. An unknown output or entirely off-screen region fails early.
A missing focused window warns and falls back to interactive selection.
Noninteractive callers cannot rely on a later drag to repair a target.

A capture with window snapping disabled may still need IPC to satisfy an
explicit window target. The pending query therefore depends on both settings
and command arguments. A missing snapshot should leave manual selection usable.

## Who owns an early drag?

In `src/ui/fast_select.rs` the preview paints a static frame while GPUI
starts. It forwards input through a bounded channel. If the user presses
before the editor appears, Wayland keeps the grab on that surface. Keep
the connection alive until release or the editor could receive a press
without its matching release. No selection is drawn by that preview.

The real overlay uses bare layer-shell windows pinned by display ID.
A normal decorated root would paint over the frozen image and change
the surface inset. Route actions along the focused window's path.
`actions.rs` defines the vocabulary, while the view handling the action
already owns the mutable window. Trying to look up that same window during
dispatch can lose the update.

## Which window gets the keyboard?

After [display matching](capture.md), each GPUI desktop view chooses a
`SurfaceRole` from `src/platform/surface.rs`. The Linux implementation of
`window_options` translates the role, display ID and logical size into
a transparent layer-shell window. The caller opens a bare view and owns
its lifetime. Settings and pin history still use regular decorated windows.

| Role | Layer | Keyboard | Placement |
| --- | --- | --- | --- |
| Overlay | Overlay | Exclusive | Entire output |
| [Pin](pins.md) | Top | On demand | Entire output |
| [Scroll frame](scroll.md) | Overlay | Exclusive only without a preview, otherwise disabled | Entire output |
| Scroll preview | Overlay | Exclusive | Top left with a local offset |
| [Progress](recognition.md) | Overlay | Disabled | Top center below reserved panels |

Only exclusive roles request initial focus. Keep compositor namespaces
stable because users can target them in window rules. A global desktop
origin of (−1280, 20) still gives a full-output surface a local origin of
(0, 0). Supply the actual logical size even with four anchored edges.
Hyprland honors client sizes and a zero-sized request can prevent the
first configure. The static preview above uses a separate Wayland
connection and retains its own input grab.

Run `cargo test platform::surface` to check the role mapping without
opening a compositor window.

Trace startup with `SHOTORI_BOOT=1` inside the private compositor described
in [verification](engineering.md). Compare capture, preview commit, first
overlay render and preview retirement separately.

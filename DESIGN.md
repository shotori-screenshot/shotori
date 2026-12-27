---
version: alpha
name: Shotori Capsule
colors:
  dark:
    accent: "#FF6A00"
    panel: "#202028"
    ink: "#E8E8EE"
    rim: "#3E3E4C"
    hover: "#2C2C3A"
  light:
    accent: "#FF6A00"
    panel: "#FAFAFC"
    ink: "#30343B"
    rim: "#C3C7CE"
    hover: "#EAEDF2"
typography:
  command:
    fontFamily: system-ui
    fontSize: 12px
  hint:
    fontFamily: system-ui
    fontSize: 11.5px
  row:
    fontFamily: system-ui
    fontSize: 14px
    lineHeight: 20px
  title:
    fontFamily: system-ui
    fontSize: 20px
    fontWeight: 600
    lineHeight: 28px
rounded:
  panel: 14px
  control: 8px
  hint: 7px
spacing:
  rim: 1px
  command-gap: 3px
  inset: 6px
  panel-padding: 8px
  row-gap: 8px
  selection-gap: 10px
motion:
  hover:
    duration: 95ms
    timingFunction: ease-out
  press:
    duration: 120ms
    timingFunction: cubic-bezier(0.2, 0.8, 0.3, 1.35)
  pending:
    duration: 1200ms
    timingFunction: ease-in-out
  enter:
    duration: 160ms
    timingFunction: ease
  slide:
    duration: 150ms
    timingFunction: ease
  notice:
    duration: 85ms
    timingFunction: ease
  popup:
    duration: 110ms
    timingFunction: ease
  reorder:
    duration: 105ms
    timingFunction: ease-out
  navigation:
    duration: 175ms
    timingFunction: ease-out
  sidebar:
    duration: 180ms
    timingFunction: cubic-bezier(0.333333, 1, 0.666667, 1)
  snap:
    duration: 110ms
    timingFunction: cubic-bezier(0.333333, 1, 0.666667, 1)
components:
  command:
    rounded: "{rounded.control}"
    width: 32px
    height: 32px
  toolbar:
    rounded: "{rounded.panel}"
    height: 44px
---

# Shotori Capsule

A person taking a screenshot should be able to see the subject, predict
the next gesture and finish immediately. Every new feature has two
deliverables in its first working version. The command has to work, and
its visible states and transitions have to explain what the command did.

**Start with a sibling.** The [annotation toolbar](docs/design/toolbar.md)
defines floating controls. The [collage strip](docs/design/collage.md)
shows a disclosure and reorderable selection. The
[settings window](docs/design/settings.md) defines standalone panels.

![Toolbar reference, dark](docs/design/toolbar-dark.png)
![Toolbar reference, light](docs/design/toolbar-light.png)

## How to use the values

The YAML above is a compact interchange view of [the Rust
roles](crates/shotori-nsh/src/capsule.rs). A `px` here means one logical
point in Shotori's NSH layout at 1×. Read the [geometry and palette
rules](docs/design/foundations.md) before converting to physical pixels.
The colors describe the base Shotori palettes, before compositing and
overrides. Runtime code resolves semantic colors from the active theme.
Use the platform UI font. Keep glyphs centered at 18 points.

## Before implementing

Choose the surface, name the comparable control, and trace the command
from input through commit, cancellation and recovery. Pick the state
cue and motion role for each change. A reveal may be interrupted, a
slider must track the pointer and a frozen image must remain intact.
The [design guide](docs/design/capsule.md) routes each decision.

| Need | Read and reuse |
| --- | --- |
| Color, opacity, typography, shape, shadow, spacing, scale | [Foundations](docs/design/foundations.md) |
| Input, feedback, focus, labels, localization, recovery | [Control contracts](docs/design/controls.md) |
| Trigger, start, end, time, easing, interruption, reduced motion | [Motion](docs/design/motion.md) |
| Crop, marks, HUD, snapping, export integrity | [Capture and annotation](docs/design/capture.md) |
| Tools, menus, picker, overflow | [Toolbar](docs/design/toolbar.md) |
| Repeated capture, thumbnails, disclosure, discard | [Collage](docs/design/collage.md) |
| Recording, scrolling, pins, recognition, notifications, tray | [Overlays](docs/design/overlays.md) |
| Preferences, History, OCR setup | [Windows](docs/design/settings.md) |
| Start a component, review a change, document a variance | [Delivery and review](docs/design/review.md) |
| Diagnose a CI failure | [Automated checks](docs/design/checks.md) |

## Before handing off

Run `cargo xtask check-design` and the repository checks. Verify the
changed interaction on its native rendering path. Capture a transition
in progress, the settled state and the reduced-motion result. Report
what was exercised and which platforms still need review. A still
image can establish spacing. It cannot establish timing.

For [capture on multiple displays](docs/headless-e2e.md#keyboard-focus-across-displays),
park the pointer away from the focused display. Press Ctrl+A three times
and check the crop and toolbar on each step. Repeat after moving the
pointer to another display while aiming.

For [smart regions](docs/design/capture.md), hover a button in an
outlined toolbar. Verify that the button is selected first and that
the wheel can reach the toolbar and return to the button.

Review [save and recovery](docs/design/overlays.md#notifications-file-pickers-and-tray)
with separate cancellation, timeout, failed-write and rejected clipboard
cases. Keep the user's work available for retry in scroll and recording
controls. Compare the saved sheet with the original and decode saved
video through its last complete fragment.

In [History](docs/design/settings.md#history), switch tabs while one
store is locked. Verify loading, failure, retry and a genuine empty
result separately. In a [collage](docs/design/collage.md), repeat the
desktop screenshot shortcut and check the finished image and history.

For [recording](docs/headless-e2e.md#recording-deck-and-live-pixel-regression),
use a single format dropdown. Verify the checkmark and label agree
without moving the commands. Reopen the editor and exercise both
Save and Copy with the restored choice. Decode the actual files and
verify the last repaint and the pending state during conversion. On
Wayland, draw two separate laser strokes. Check that both formats show
the fading trail and preserve the gap between strokes.

For [scroll capture](docs/headless-e2e.md#scroll-frame-and-preview-regression),
check the last rows after an immediate finish. A repeated rejected frame
keeps the alignment warning visible and the last good preview in place.
Drag the rail while paused and check that the image follows the thumb
without easing or jumping back on release. Reject a pin, change the
background and retry. Compare the pinned pixels with the original sheet.

[Repository skill](.agents/skills/shotori-capsule/SKILL.md) ·
[Contributing](CONTRIBUTING.md) · [Origins of the approach](docs/design/review.md#design-system-references)

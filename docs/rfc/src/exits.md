# Clipboard, files and helpers

The resident tray installs an NSH menu and uses explicit quit mode while
the instance lock is held. The launcher only starts and reaps detached
commands. Standalone NSH panels open external files and links through
their own host. Menu entries launch isolated commands. Interactive
exports run in the NSH session for copy and direct save, or in
`shotori::commands::deliver` after the windows have been removed.

`shotori tray` starts the launcher on all platforms. The tray's
Screenshot entry spawns `capture`, Screenshot history spawns `history`, and
Pin history spawns `pin --history`; on macOS the status item opens its menu on
either click, while other backends also map a primary click to `capture`.
On macOS, standalone panels run with NSH's accessory activation policy, so opening
settings or history never adds a Dock tile; closing the panel exits
its process. Because settings and tray are separate processes, the tray
watches `settings.toml` and rebuilds its menu when the language changes.
With `--no-config`, the tray uses the system language and skips this watcher.

On Windows and macOS the resident process registers `[tray_keys]` with
`global-hotkey` on the native event-loop thread. Only press events cross
to the NSH engine. Menu clicks and shortcuts share the command dispatcher,
including explicit quit. The menu shows registered chords and updates them
when the bindings change. Settings and Quit fall back to their standard
menu shortcuts if no global key is active. Settings changes retain unchanged registrations
and release removed chords. A failed registration marks the affected chord in the menu
and leaves the menu and other bindings available. The manager is dropped
when the host returns. Native mapping tests require no desktop.

On Wayland, bind the CLI directly. For example, in niri's `binds` block
these commands work even when the tray is closed.

```kdl
Mod+S { spawn "shotori" "capture"; }
Mod+V { spawn "shotori" "pin" "--clipboard"; }
Mod+H { spawn "shotori" "history"; }
```

## Launch at login

`desktop::login` registers only the current user's tray. Linux writes
`autostart/top.mengh04.shotori.tray.desktop` under the XDG config directory
atomically, escaping the executable for both desktop strings and Exec.
The XDG session must process autostart entries. Windows enables the HKCU
Run entry with `auto-launch` and removes it directly to avoid touching HKLM.
Both pass `tray` so signing in cannot open a capture. macOS uses
`auto-launch` with SMAppService for the main bundle, whose default is the
menu bar. Querying `smappservice-rs` directly preserves pending approval.

The [settings switch](settings.md) applies a change, reads it back and
saves the requested value. If saving fails, restore the prior registration.
Test pending consent, partial writes, rollback and XDG quoting with
`cargo test -p desktop login::`.

## Copy and paste

All overlays share one session. [Recognition](recognition.md) requests the original pixels. Copy and save
normally include the user's marks.
The Linux [collage controller](collage.md) delivers only the completed
image. It calls `save_interactive` after teardown so picker cancellation
can return to its strip without draining the one-shot pending-save slot.

`crates/shotori-nsh/src/delivery.rs` snapshots the selected pixels on the
editor thread and queues encoding and delivery on one worker. Two crops
can wait behind the current one. Failed offers and full queues leave
the editor available for retry. The worker acknowledges the clipboard
before touching history or automatic saves. The host can remove the
overlay immediately and drains accepted jobs in order after teardown.
Test with `copy_ready_precedes_history_lock_and_close_drains_in_order`.

When `[history].enabled` is turned on (off by default), successful interactive
image copies persist the already-encoded final cropped PNG into a private
local store (`crates/model/src/screenshot_history.rs`, under
`$XDG_DATA_HOME/shotori/screenshot-history`) with atomic writes and automatic
oldest-first eviction capped by `[history].max_entries`. History accepts at most
80,000 physical pixels per edge, 512 MiB of decoded RGBA and 520 MiB
of encoded data. Skip oversized copies before opening the store. When
notifications are enabled, the copy confirmation distinguishes a skipped
oversize image from a failed cache write. Either outcome leaves the
clipboard intact. Eviction never touches explicit saves or pin history. Opening a cached capture for
re-annotation (`shotori history --edit <ID>`) constructs an image-only session
(`crates/model/src/session/image_layer.rs`) on a neutral backdrop with zero
screen capture, omits live-screen-only exits (`scroll`, `record`), exports at
the original full source resolution, and leaves the original history entry
intact.

The initial selection covers the source. Keep a single scale for both
axes when fitting the preview, including very tall and wide images.
Intersect the selection with source pixels using the [rounded crop
edges](export.md#why-a-one-pixel-seam-appears). Place ink relative to
that rounded origin. If the crop contains no pixels, hide the toolbar
and leave the editor open on any delivery shortcut. Ctrl+A selects the
whole image again. Check `backdrop_selections_cannot_export_the_original_image`,
`image_editor_keeps_empty_crops_open_for_reselection`,
`image_fit_preserves_both_axes_on_tiny_and_fractional_outputs` and
`long_image_marks_align_with_the_native_source_and_subcrop`.

The shared clipboard API ranks input formats. The native reader matches
those preferences against advertised types. For file-backed offers,
`crates/system/src/clipboard_files.rs` creates a unique path per copy
and prunes old copies in the private directory supplied by the backend.

A Wayland clipboard is an offer served on demand. If a short-lived editor
wrote PNG bytes into memory and quit, a paste five seconds later would have
no source. The Linux implementation in `crates/wayland/src/clipboard.rs`
re-executes the binary as a daemon. The entry point calls
`clipboard::run_helper` before CLI parsing. Backends without a resident
helper return `None`. It serves
image/png until replaced. The optional file URI offer gives clients that
cannot transfer large images a private runtime file to read. Reading from
the clipboard for a pin goes the other way and can yield text or an image.

### When can the caller exit?

`crates/clipboard/src/lib.rs` selects a `ClipboardBackend` independently of the
capture driver. A port may implement image writes, text writes and reads
separately. Omitted operations return `BackendError::Unsupported`.
Both image representations are borrowed for the call. A native owner
can consume tightly packed RGBA8 directly. Wayland takes the PNG, so
a 240 by 170 crop avoids sending a second 163,200-byte raw buffer.
The caller reads the file URI preference once per image.

```d2
# Copy returns only after the new owner has registered its offer.
caller: Editor or CLI
child: Clipboard child
seat: Wayland selection
target: Pasting application
caller -> child: PNG or UTF-8 on stdin
child -> seat: Set selection and round trip
child -> caller: Startup status on stdout
target -> child: Request advertised MIME
child -> target: Stream bytes
seat -> child: Cancel on replacement
```

The child reads stdin to EOF. After sending the payload the parent waits
up to five seconds for a status byte. A 1 confirms a live offer after
the selection round trip. A 2 reports a missing data-control protocol.
An unknown byte, premature EOF, timeout or immediate cancellation fails
the handoff. A successful child can outlive the caller and serve repeated
pastes until another owner replaces it. A stalled receiver must never
block dispatch. A worker polls for writable space and resumes partial
writes so a full nonblocking pipe cannot truncate a PNG.

For a paste, prefer supported image formats to text, compare MIME names
case-insensitively and request the exact advertised spelling. Bound the
transfer to ten seconds and 128 MiB, reject empty data and decode images
through `model::input`. A missing protocol is distinct from an empty
clipboard. Run `cargo test --workspace clipboard` for status, timeout and format cases.

## History transactions

The history browser keeps worker diagnostics out of the status line.
It translates failed reads, previews, changes, reveal and copy commands
at display time. Switching tabs invalidates late replies, including a
failed reveal from the previous tab. See
`history_actions_display_localized_recovery_instead_of_backend_details`.

Screenshot copies and [pins](pins.md) share the storage protocol in
`crates/model/src/history.rs`. Each has its own private directory, limit
and permanent `.history.lock`. Readers take a shared lock. A writer holds
the exclusive lock from reading the current entries through retiring files.
Locking the manifest itself would leave waiters on an obsolete file after
replacement. Clear keeps the lock and unrelated files.

1. Check the dimensions and prepare any new PNG in a private temporary
   file. Finish encoding and flush the large payload before taking the
   lock. Multiple processes can prepare images in parallel.
2. Under the lock, read the latest index. Skip externally removed files.
   Apply the mutation to that snapshot. Insert at the front, evict from
   the tail and preserve order during pin edits. A zero limit skips
   insertion entirely.
3. Stage two copies of the next index. Publish a new payload under a
   fresh name without replacing any existing PNG. A changed pin keeps its
   public ID. Failure to publish `index.json` rolls back just the new file.
4. The atomic replacement of `index.json` commits the change. Refresh
   `index.backup.json` with the same metadata, including after deletion.
   The backup contains no image data. On Unix, sync directory entries
   after naming the PNG and again before retiring old files.
5. Delete only names present in the locked snapshot and absent from the
   committed one. Never sweep all PNGs. An interrupted cleanup may leave
   an unlisted file. A valid index, even an empty one, remains authoritative.

The v1 index identifies its store kind. Older v1 files use the presence
of pin geometry to distinguish nonempty stores. Reject a different kind,
a future schema, a link, an index above 2 MiB or an I/O error without
rewriting the index or evicting images. The History window uses
`try_entries` to report an unavailable list and offer Retry. A caller
using the best-effort `entries` fallback cannot authorize a write from it.

For a missing or malformed index, try the independent copy first. If
neither is usable, inspect only regular PNGs with the original
`milliseconds-pid-sequence.png` name or its pin revision suffix. Decode
one at a time under the history limits. Recover IDs, dimensions and
timestamps, ordering by numeric time and sequence. Skip damaged images
and unrelated files. Ambiguous revisions block a rewrite. Recovery is
in memory until a successful mutation publishes both indexes. Neither
a backup index nor a filename can recover deleted pixels.

Run `cargo test -p model history::tests`. In particular,
`independent_processes_keep_every_snapshot_and_pin_edit` checks decoded
pixels from four simultaneous writers. Check failed publication with
`failed_publication_keeps_evicted_and_edited_pixels`, recovery with
`broken_or_missing_primary_keeps_the_latest_pixels_and_metadata` and
`legacy_recovery_recognizes_only_managed_pngs_and_respects_clear`.

## File and notification lifetimes

[Recording Copy](record.md#gif-export-from-the-editor-and-cli) offers
a file in the selected format. Keep the current file and the nine most
recent earlier MP4 or GIF recordings together. A pending MP4 offer uses
a new hard link or a completed cross-device copy. Keep the hidden source
until the native clipboard accepts the offer. A rejection discards only
the newly staged file, including for GIF. Prune only after the new
offer succeeds. Compare modification times because the two formats use
different suffixes for same-second collisions. Skip unrelated names,
active capture files and non-regular files. Check
`rejected_recording_offer_keeps_original_and_previous_clipboard` and
`recording_cache_shares_one_limit_and_protects_the_current_offer`.

An MP4 save with a generated name has no pending recipient.
`move_file_unique_with_progress` uses `TempPath::persist_noclobber`
so a volume supporting exclusive rename can accept a recording even
without hard links. Disable cleanup on the original path before the
first attempt. A failed write or exhausted name range must leave that
file intact. Across volumes, both Save and Copy write and sync one
temporary file in the destination directory. A collision retries the
next suffix with those same bytes, keeping transfer progress monotonic.
Check `unique_move_preserves_the_source_on_error_and_name_exhaustion`.

`crates/model/src/export.rs` owns filename construction and hands pixels to `image_codec` for encoding. A direct save
already has a destination. A portal save needs a normal interactive
window, so `desktop::lifecycle` removes exclusive layer surfaces first.
Quitting the event loop alone can strand unflushed close requests.
Leave time for the compositor to process the teardown. Cancellation has
no output file to advertise.

On Unix the picker child returns a path through an anonymous file. A
successful empty reply means cancellation. Timeout, process failure and
invalid paths are errors. On Linux a save uses the FileChooser portal
directly through ashpd. Explicit cancellation ends the request. A missing
portal can fall back to Zenity, where GTK startup failure and cancellation
normally share exit code 1. Give Cancel and Escape a dedicated exit code
in this child. Treat an ambiguous exit as failure, including with older
fallbacks that ignore the override. This protects [temporary recordings](record.md)
and lets a collage display its retry message.

The editor keeps its pixels in memory across successive image picker
choices. When [publication](export.md#publishing-a-complete-image) fails,
reopen the native picker with a localized retry title. Update the remembered
directory, send the success notification and perform any optional copy
only after publication. Cancellation on any attempt ends the picker loop.
A fixed test path has no fallback. A failed direct save leaves the editor
or collage available. A sheet whose controls have closed can instead
choose a different location.

If the picker itself fails or times out after the only editor closed,
report the failure and try to retain a full-resolution PNG in the private
notification cache. The error includes the recovery path even with
notifications disabled. A supported notification action opens that
file. If storage also fails, report both failures. Recovery files use
the existing cache cleanup policy. They are eligible for removal after
24 hours on subsequent cache activity or on explicit cache clearing.
Cancellation never creates a recovery file. This flow changes neither
history store nor the clipboard.

[Scroll sheets](scroll.md#recovering-a-failed-copy) and
[recordings](record.md#gui-exit-floating-hud-and-settings) retain
their controls after a rejected clipboard offer. A failed native picker
restores those controls. The user can retry without managing cache files.
If a scroll preview cannot reopen after a failed exit, use the same PNG
recovery path under the long screenshot failure title. Report the cache
path on stderr even when desktop notifications are disabled.

Check `failed_write_reuses_pixels_and_only_commits_the_successful_path`,
`cancellation_and_picker_errors_end_the_attempt_even_after_a_failed_write`
and `cache_cleanup_removes_only_expired_notification_images`.

Check `portal_cancel_never_launches_a_second_picker`,
`fallback_distinguishes_cancel_from_startup_failure`,
`portal_save_requires_an_absolute_local_file` and
`picker_handles_cancel_non_utf8_failure_and_timeout`.

`crates/notification/src/lib.rs` delegates thumbnail generation and delivery to a child.
The child asks `NotificationBackend` to show the message. On Linux,
`crates/wayland/src/notification.rs` returns whether the user activated
the default action. Only then does the child open the target.
For a copy the child can read PNG bytes from stdin. For a save it can read
the saved file. A desktop without a notification service must still be
able to save. Likewise, `tray.rs` keeps its launcher independent of the
GUI process it starts.

## Windows services

The Windows clipboard receives image data through arboard (PNG and DIB),
Unicode text or a file list (CF_HDROP) for copied recordings. It survives
process exit without a daemon. Notification activation is unavailable. The notification
helper posts summary and body only. A native picker returns a path or
cancellation through a channel. A timeout discards late replies.

Configuration lives in the roaming application directory. Data and cache
use local application storage. Private cache directories reject final
reparse points and apply a protected access list. History opens reject
reparse points on the opened handle. Custom commands run under `cmd.exe`.
Assign the suspended process to a job before resuming it so a timeout
can terminate descendants holding pipes. Rust 1.100 and newer expose the
primary thread handle. Older supported compilers use a threads-only
snapshot of the suspended child, require exactly one thread and verify
its owner before resuming. Startup errors kill and reap the child. Windows
CI tests output, timeout and failed startup on stable and Rust 1.97,
builds the executable and runs its version command.

## External input and commands

`crates/fs/src/lib.rs::read_limited` reads at most limit + 1 bytes. With a
four-byte limit a fifth byte distinguishes an exact fit from truncation.
Separate configuration and image budgets prevent treating small text
files like large pixel buffers. A packed image also needs a valid decoded
size before allocation.

`crates/custom_action/src/lib.rs` selects a file, stdin, OCR text or metadata as input
to a configured shell command. Output policy determines whether the result
becomes text, an image, a pin, a notification or structured instructions.
Bound the captured pipes. A shell can fork a child that keeps the pipe
open after the shell exits, so `crates/unix_system/src/process.rs` provides process
group handling for timeouts. The deadline includes pipe I/O even when
the direct child exits successfully.

Custom actions and capture hooks share `crates/system/src/process.rs`.
It drains pipes concurrently even after the retained diagnostic prefix
is full. The timeout covers the process group and its pipes.

Run `cargo test -p fs`, `cargo test --workspace clipboard`, `cargo test -p image_codec` and
`cargo test --workspace custom_action`. A clipboard unit test alone cannot establish
that an external client can paste after the editor has quit.

## macOS services

The general pasteboard owns PNG or UTF-8 text after the sender exits.
Reads follow the caller's format order and retain NSData through decoding.
For file copy, the driver resolves the path and offers a file URL through
NSPasteboard. A [recording](record.md) copied without an explicit destination
lives in the clipboard cache so the URL survives process exit.
The picker child runs the native rfd dialog
on its main thread. Linux and macOS share private directory checks, XDG
paths and process-group timeouts. macOS opens targets with /usr/bin/open
and posts local notifications through UserNotifications under the app
bundle identity (`UNUserNotificationCenter`), so banners and permissions
belong to Shotori. Without a bundle identifier, the helper reports that
notifications require Shotori.app and exits before creating the notification
center. This leaves the completed capture untouched. Notifications have no
activation callback. See `notifications_require_a_bundle_and_never_report_activation`.

//! Keep overlay handles scoped to the app that created them.
use gpui_kit::{AnyWindowHandle, App, Window};

// ── Overlay teardown ─────────────────────────────────────────────────
// The save dialog is a regular window; the overlays are layer-shell
// surfaces on the Overlay layer with exclusive keyboard — until unmapped
// they would sit on top of the dialog and starve it of input. Gotchas
// (both measured):
// 1. `handle.update()` on the window whose action handler is currently
//    running is a no-op — the current window removes itself through its
//    own `window` reference.
// 2. The compositor only learns of the destructions when the run loop
//    flushes the connection, so the caller delays `cx.quit()` by ~150ms
//    (see save_selection) instead of quitting the moment the last window
//    closes.

#[derive(Default)]
struct Overlays(Vec<AnyWindowHandle>);
impl gpui_kit::Global for Overlays {}

pub fn register_overlay(handle: AnyWindowHandle, cx: &mut App) {
    cx.default_global::<Overlays>().0.push(handle);
}

/// Unmap every overlay window (idempotent). The caller passes its own
/// `window` — the current window removes itself directly.
pub fn close_overlays(window: &mut Window, cx: &mut App) {
    let current = window.window_handle();
    window.remove_window();
    let handles = std::mem::take(&mut cx.default_global::<Overlays>().0);
    for handle in handles {
        if handle == current {
            continue;
        }
        if let Err(error) = handle.update(cx, |_, w, _| w.remove_window()) {
            // A nested action can temporarily take another window out of
            // GPUI's map. Retry after dispatch, only for registered overlays.
            eprintln!("[shotori] overlay close deferred: {error}");
            cx.defer(move |cx| {
                if cx.windows().contains(&handle)
                    && let Err(error) = handle.update(cx, |_, w, _| w.remove_window())
                {
                    eprintln!("[shotori] overlay close retry failed: {error}");
                    register_overlay(handle, cx);
                }
            });
        }
    }
}

/// Unmap every overlay and quit once the destroys are flushed — the
/// shared teardown of every flow that hands off to something outside the
/// app loop (the portal save dialog, background OCR). Quitting the moment
/// the last window closes leaves frozen frames mapped on screen: the
/// compositor only learns of the surface destructions when the run loop
/// flushes the connection (measured), so quit waits ~150ms.
pub fn quit_after_close(window: &mut Window, cx: &mut App) {
    cx.set_quit_mode(gpui_kit::QuitMode::Explicit);
    close_overlays(window, cx);
    quit_after_flush(cx);
}

pub fn quit_after_flush(cx: &mut App) {
    use platform::driver::Platform;
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(crate::backend().capabilities().close_delay)
            .await;
        cx.update(|cx| cx.quit());
    })
    .detach();
}

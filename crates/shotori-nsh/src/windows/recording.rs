//! Keep NSH controls and native drag strips out of the WGC monitor stream.
use super::{
    scroll_frame::{Border, Gesture},
    *,
};
use crate::record::{Controller, RecordHud};
use geometry::{Bounds, point, px, size};
use std::cell::RefCell;

pub(super) fn exclude(hwnd: HWND) -> Result<()> {
    if unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) } == 0 {
        return Err(io::Error::last_os_error()).context("excluding recording controls");
    }
    Ok(())
}

fn display(output: &str) -> Result<(RECT, f32)> {
    let rect = desktop::monitor_rects()?
        .remove(output)
        .context("recording monitor disconnected")?;
    let info = desktop::capture::probe_outputs()?
        .into_iter()
        .find(|i| i.name == output)
        .context("recording monitor disconnected")?;
    Ok((rect, info.native_scale))
}

fn controls(hud: RecordHud) -> Result<Overlay> {
    let (monitor, scale) = display(&hud.output)?;
    let (x, y, w, h) = hud.rect;
    let edge = |v: i32| (v as f32 * scale).round() as i32;
    let surface = Overlay {
        view: AppView::new(
            None,
            AppOptions {
                transparent: true,
                skip_taskbar: true,
                ..Default::default()
            },
        )?,
        bounds: RECT {
            left: monitor.left + edge(x),
            right: monitor.left + edge(x + w),
            top: monitor.top + edge(y),
            bottom: monitor.top + edge(y + h),
        },
        origin: (monitor.left, monitor.top),
        scale,
    };
    let hwnd = surface.hwnd();
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
        SetLastError(0);
        if SetWindowLongW(hwnd, GWL_EXSTYLE, style | WS_EX_NOACTIVATE as i32) == 0
            && GetLastError() != 0
        {
            return Err(io::Error::last_os_error().into());
        }
    }
    surface.place()?;
    exclude(hwnd)?;
    surface.view.load(App::Rust(hud.root));
    // NSH also paints the first frame and releases its startup cloak.
    surface.view.show();
    unsafe {
        ensure!(
            SetTimer(hwnd, 0x108, 16, None) != 0,
            "record timer unavailable"
        );
    }
    Ok(surface)
}

fn pump(mut handler: impl FnMut(&MSG) -> Result<(bool, bool)>) -> Result<()> {
    let mut msg = MSG::default();
    loop {
        ensure!(
            unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0,
            "record message loop ended"
        );
        let (done, handled) = handler(&msg)?;
        if done {
            return Ok(());
        }
        if !handled {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

pub(crate) fn record_progress(hud: RecordHud, mut tick: impl FnMut() -> bool) -> Result<()> {
    with_ole(|| {
        let _hud = controls(hud)?;
        pump(|_| Ok((tick(), false)))
    })
}

pub(crate) fn record(
    state: Rc<RefCell<Controller>>,
    hud: Option<RecordHud>,
    start: impl FnOnce(),
) -> Result<()> {
    with_ole(|| {
        let hud = controls(hud.context("missing recording controls")?)?;
        let output = state.borrow().output.clone();
        let (_, scale) = display(&output)?;
        let mut border = Border::create(hud.hwnd(), &output, true)?;
        let redraw = |s: &Controller, border: &Border| -> Result<()> {
            let screen = Bounds::new(
                point(px(0.), px(0.)),
                size(px(s.screen.0 as f32), px(s.screen.1 as f32)),
            );
            let strokes = if s.finalizing {
                [Bounds::default(); 4]
            } else {
                model::placement::frame_strokes(s.rect).map(|b| b.intersect(&screen))
            };
            border.place_pieces(strokes, s.grip(), scale, s.border_color())?;
            if let Some(deck) = s.local_deck() {
                let edge = |v: i32| (v as f32 * scale).round() as i32;
                ensure!(
                    unsafe {
                        SetWindowPos(
                            hud.hwnd(),
                            HWND_TOPMOST,
                            hud.origin.0 + edge(deck.x),
                            hud.origin.1 + edge(deck.y),
                            0,
                            0,
                            SWP_NOACTIVATE | SWP_NOSIZE,
                        )
                    } != 0,
                    "cannot move record controls"
                );
            }
            Ok(())
        };
        redraw(&state.borrow(), &border)?;
        start();
        let mut delta = (0., 0.);
        pump(|msg| {
            let mut s = state.borrow_mut();
            let handled = match border.gesture(msg) {
                Some(Gesture::Begin) => {
                    delta = (0., 0.);
                    true
                }
                Some(Gesture::Motion(x, y, released)) => {
                    delta = (
                        f64::from(x) / f64::from(scale),
                        f64::from(y) / f64::from(scale),
                    );
                    s.drag_motion(delta, released);
                    true
                }
                Some(Gesture::Cancel) => {
                    s.drag_motion(delta, true);
                    false
                }
                None => false,
            };
            let (done, changed) = s.tick();
            let moved = s.advance_drag();
            if changed || moved {
                redraw(&s, &border)?;
            }
            if moved {
                s.publish_crop(record::CropUpdate::Positioned((s.rect.x, s.rect.y)));
            }
            Ok((done, handled))
        })
    })
}

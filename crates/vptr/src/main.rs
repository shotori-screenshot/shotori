//! # vptr — virtual pointer + keyboard injector for interactive e2e tests
//!
//! Drives the pointer through the `zwlr_virtual_pointer_v1` protocol and
//! keystrokes through `zwp_virtual_keyboard_v1`, so scripts (and agents)
//! can drive real UIs on a live compositor — the missing half of
//! screenshot-tool e2e: `grim` sees the pixels, this pokes them. Built
//! during the pin work to reproduce click → Esc flows without a
//! human; the keyboard half landed with the configurable-shortcuts
//! feature (the settings recorder only reacts to real key events).
//!
//! ## Usage
//!
//! ```text
//! # global logical coordinates (niri IPC resolves the output layout):
//! vptr gclick  GX GY      # left-click
//! vptr grclick GX GY      # right-click (context menus)
//! vptr gmove   GX GY      # hover / drag-to position
//!
//! # raw protocol mode (no niri needed — see the mapping note below):
//! vptr click   X Y [W H]  # move+left-click
//! vptr rclick  X Y [W H]  # move+right-click
//! vptr move    X Y [W H]  # move only
//! vptr down | up          # press / release the left button
//! vptr scroll N           # N lines (negative scrolls up)
//!
//! # keyboard & interactive session (raw protocol mode; chord in Shotori syntax):
//! vptr key CHORD          # one-shot injection (attaches a keyboard,
//!                         # sends, detaches)
//! vptr keep [W H]         # hold a PERSISTENT virtual pointer+keyboard and
//!                         # execute pointer/keyboard commands from stdin
//!                         # (default desktop extent W×H = 1920×1080):
//!                         #   move X Y [W H]
//!                         #   click | dclick | rclick X Y [W H]
//!                         #   drag X1 Y1 X2 Y2 [STEPS [INTERVAL_MS]]
//!                         #   down [left|right] | up [left|right]
//!                         #   scroll | hscroll LINES [STEPS [INTERVAL_MS]]
//!                         #   mods shift|ctrl|alt|super|shift+alt|none
//!                         #   key CHORD | CHORD
//!                         #   extent W H | sleep MS
//! ```
//!
//! Why `keep` is mandatory for headless drags and keyboard focus:
//! 1. Compositors derive `wl_seat` capabilities from attached devices;
//!    starting `vptr keep` BEFORE launching shotori raises `seat0` from
//!    `capabilities: 0` to `3` (`keyboard | pointer`), so layer-shell
//!    overlays receive real pointer & keyboard focus.
//! 2. Short-lived `vptr down` processes destroy their `zwlr_virtual_pointer_v1`
//!    on exit, causing wlroots to auto-release held buttons before the next
//!    `vptr move` starts. Driving `drag`/`down`/`move`/`up` over `vptr keep`'s
//!    single persistent pointer preserves button grabs across frames.
//!
//! ## Headless sway recipe (a zero-footprint interactive e2e desktop)
//!
//! ```sh
//! WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=vulkan \
//!     sway -c sway.conf &      # renders to memory: no window anywhere
//! mkfifo input.fifo
//! vptr keep 1600 1000 < input.fifo &
//! exec 3>input.fifo            # keep FIFO writer open across commands
//! shotori &
//! sleep 3
//! printf "drag 200 150 960 620\nkey r\ndrag 320 240 720 480\nscroll 5 3\n" >&3
//! grim -o HEADLESS-1 out.png   # inspect real GPU pixels
//! ```
//! Start the keeper BEFORE launching shotori: the capability timeline
//! is what breaks, not the devices themselves.
//!
//! ## The coordinate-mapping trap (measured, don't re-derive)
//!
//! `motion_absolute(x, y, x_extent, y_extent)` maps the FRACTIONS
//! `x/x_extent`, `y/y_extent` onto the compositor's whole pointer
//! space — **the union of all outputs**, not the output you are looking
//! at. On a 3-output niri desktop spanning x ∈ [-720, 3456] (4176 px),
//! passing `x=810, x_extent=1920` lands at global
//! `-720 + 810/1920 · 4176 = 1041.9`, not at 810. The `g*` commands
//! hide this: they ask niri for the output layout (`Request::Outputs`,
//! same socket as the window-snap backend), take the union, and
//! convert a global target to the fraction pair. Use them.
//!
//! ## Shotori e2e pattern
//!
//! ```sh
//! # pin at a known rect, then exercise it headlessly:
//! SHOTORI_DEBUG_TARGET=HDMI-A-1 SHOTORI_DEBUG_SELECTION=560,280,500,350 \
//!     SHOTORI_DEBUG_ACTION=pin target/release/shotori &
//! sleep 3
//! target/release/vptr grclick 810 455   # open the pin menu
//! grim -o HDMI-A-1 /tmp/proof.png                            # then inspect the pixels
//! target/release/vptr gclick 890 534              # menu: Close
//! ```
//!
//! (Build the tool with `cargo build --release -p vptr`.)

mod command;
mod devices;

use anyhow::{Context as _, Result, anyhow};
use std::{process::ExitCode, thread::sleep, time::Duration};
use wayland::diagnostics::PointerSpace;
use wayland_client::protocol::wl_keyboard::KeyState;
use wayland_client::protocol::wl_pointer::{Axis, AxisSource, ButtonState};

use command::{
    Chord, DEFAULT_EXTENT, KeepCommand, coordinate, extent, parse_chord, parse_keep_command,
    parse_xy_extent, scroll_lines,
};
use devices::{Devices, Keyboard, Pointer};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match run(&args) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("vptr: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[&str]) -> Result<ExitCode> {
    match args {
        ["key", chord] => {
            let chord = parse_chord(chord).map_err(anyhow::Error::msg)?;
            let mut devices = Devices::connect()?;
            let kb = devices.keyboard()?;
            devices.sync()?;
            inject_chord(&kb, &mut devices, chord)?;
        }
        ["keep", dimensions @ ..] => {
            let (w, h) = if dimensions.is_empty() {
                DEFAULT_EXTENT
            } else {
                extent(dimensions).map_err(anyhow::Error::msg)?
            };
            keep_devices(w, h)?;
        }
        [mode @ ("gclick" | "grclick" | "gmove"), x, y] => {
            let x = coordinate(x, "GX").map_err(anyhow::Error::msg)?;
            let y = coordinate(y, "GY").map_err(anyhow::Error::msg)?;
            let Some(space) = PointerSpace::niri() else {
                eprintln!("vptr: niri output layout unavailable — use the raw modes");
                return Ok(ExitCode::from(3));
            };
            let Some((x, y)) = space.target(x, y) else {
                eprintln!("vptr: target ({x},{y}) is outside {space:?}");
                return Ok(ExitCode::from(4));
            };
            move_once(mode, (x, y, space.width, space.height))?;
        }
        [mode @ ("click" | "rclick" | "move"), rest @ ..] => {
            let target = parse_xy_extent(rest, DEFAULT_EXTENT.0, DEFAULT_EXTENT.1)
                .map_err(anyhow::Error::msg)?;
            move_once(mode, target)?;
        }
        [mode @ ("down" | "up")] => {
            let mut devices = Devices::connect()?;
            let ptr = devices.pointer()?;
            let (now, state) = if *mode == "down" {
                (1000, ButtonState::Pressed)
            } else {
                (1100, ButtonState::Released)
            };
            ptr.button(now, BTN_LEFT, state);
            ptr.frame();
            devices.sync()?;
        }
        ["scroll", lines] | ["scrollloop", lines, _] => {
            let lines = scroll_lines(lines).map_err(anyhow::Error::msg)?;
            let times = args
                .get(2)
                .map(|n| n.parse::<u32>())
                .transpose()
                .context("invalid repeat count")?
                .unwrap_or(1);
            if !(1..=50).contains(&times) {
                return Err(anyhow!("scrollloop count must be 1..=50"));
            }
            let mut devices = Devices::connect()?;
            let ptr = devices.pointer()?;
            for k in 0..times {
                if k > 0 {
                    sleep(Duration::from_millis(250));
                }
                wheel(&ptr, 1200 + k * 250, Axis::VerticalScroll, lines);
                devices.sync()?;
            }
        }
        _ => usage_and_exit(),
    }
    Ok(ExitCode::SUCCESS)
}

fn move_once(mode: &str, (x, y, w, h): (u32, u32, u32, u32)) -> Result<()> {
    let mut devices = Devices::connect()?;
    let ptr = devices.pointer()?;
    ptr.motion_absolute(1000, x, y, w, h);
    ptr.frame();
    devices.sync()?;
    sleep(Duration::from_millis(120));
    let button = match mode {
        "gclick" | "click" => BTN_LEFT,
        "grclick" | "rclick" => BTN_RIGHT,
        _ => return Ok(()),
    };
    ptr.button(1050, button, ButtonState::Pressed);
    ptr.frame();
    devices.sync()?;
    sleep(Duration::from_millis(90));
    ptr.button(1100, button, ButtonState::Released);
    ptr.frame();
    devices.sync()
}

// wlroots drops wheel frames with no discrete steps. Use continuous
// motion for fractional lines that would round to zero.
fn wheel(ptr: &Pointer, now: u32, axis: Axis, lines: f64) {
    let value = lines * -15.;
    let discrete = -lines.round() as i32;
    if discrete != 0 {
        ptr.axis_source(AxisSource::Wheel);
        ptr.axis_discrete(now, axis, value, discrete);
    } else {
        ptr.axis_source(AxisSource::Continuous);
        ptr.axis(now, axis, value);
    }
    ptr.frame();
}

/// Hold a virtual pointer + keyboard open until stdin closes, executing
/// pointer gestures and keyboard chords on the SAME persistent devices.
/// Compositors derive seat capabilities from attached devices; a headless
/// session that starts device-less leaves clients without focus paths, and
/// short-lived `vptr down` invocations lose button grabs when their process
/// exits. Keeping both devices alive for the whole session fixes both.
fn keep_devices(mut extent_w: u32, mut extent_h: u32) -> Result<()> {
    let mut devices = Devices::connect()?;
    let ptr = devices.pointer()?;
    let kb = devices.keyboard()?;
    devices.sync()?;
    eprintln!("vptr: keeper ready ({extent_w}x{extent_h})");

    let mut now_ms: u32 = 1000;
    let mut held_mods: (Vec<u32>, u32) = (Vec::new(), 0);
    let advance = |now: &mut u32, ms: u64| {
        if ms > 0 {
            sleep(Duration::from_millis(ms));
        }
        *now = now.wrapping_add(ms.max(1) as u32);
    };

    use std::io::BufRead as _;
    let stdin = std::io::stdin();
    for line in stdin.lock().lines() {
        let line = line.context("reading keeper commands")?;
        let cmd = match parse_keep_command(&line, extent_w, extent_h) {
            Ok(Some(cmd)) => cmd,
            Ok(None) => continue,
            Err(err) => {
                eprintln!("vptr: {err} in {line:?}");
                continue;
            }
        };
        match cmd {
            KeepCommand::Extent { w, h } => {
                extent_w = w;
                extent_h = h;
            }
            KeepCommand::Sleep(ms) => advance(&mut now_ms, ms),
            KeepCommand::Move { x, y, w, h } => {
                ptr.motion_absolute(now_ms, x, y, w, h);
                ptr.frame();
                devices.sync()?;
                advance(&mut now_ms, 16);
            }
            KeepCommand::Click {
                x,
                y,
                w,
                h,
                button,
                count,
            } => {
                ptr.motion_absolute(now_ms, x, y, w, h);
                ptr.frame();
                devices.sync()?;
                advance(&mut now_ms, 50);
                for n in 0..count {
                    if n > 0 {
                        advance(&mut now_ms, 70);
                    }
                    ptr.button(now_ms, button, ButtonState::Pressed);
                    ptr.frame();
                    devices.sync()?;
                    advance(&mut now_ms, 45);
                    ptr.button(now_ms, button, ButtonState::Released);
                    ptr.frame();
                    devices.sync()?;
                }
                advance(&mut now_ms, 20);
            }
            KeepCommand::Button { button, pressed } => {
                let state = if pressed {
                    ButtonState::Pressed
                } else {
                    ButtonState::Released
                };
                ptr.button(now_ms, button, state);
                ptr.frame();
                devices.sync()?;
                advance(&mut now_ms, 20);
            }
            KeepCommand::Drag {
                interval_ms,
                x1,
                y1,
                x2,
                y2,
                w,
                h,
                steps,
            } => {
                let clamp_x = |v: f64| (v.max(0.).round() as u32).min(w.saturating_sub(1));
                let clamp_y = |v: f64| (v.max(0.).round() as u32).min(h.saturating_sub(1));
                ptr.motion_absolute(now_ms, clamp_x(x1), clamp_y(y1), w, h);
                ptr.frame();
                devices.sync()?;
                advance(&mut now_ms, 35);
                ptr.button(now_ms, BTN_LEFT, ButtonState::Pressed);
                ptr.frame();
                devices.sync()?;
                advance(&mut now_ms, 20);
                for step in 1..=steps {
                    let t = f64::from(step) / f64::from(steps);
                    let x = clamp_x(x1 + (x2 - x1) * t);
                    let y = clamp_y(y1 + (y2 - y1) * t);
                    ptr.motion_absolute(now_ms, x, y, w, h);
                    ptr.frame();
                    devices.sync()?;
                    advance(&mut now_ms, interval_ms);
                }
                advance(&mut now_ms, 25);
                ptr.button(now_ms, BTN_LEFT, ButtonState::Released);
                ptr.frame();
                devices.sync()?;
                advance(&mut now_ms, 25);
            }
            KeepCommand::Scroll {
                axis,
                lines,
                steps,
                interval_ms,
            } => {
                for step in 0..steps {
                    // Keep the historical 40 ms cadence and 15 ms tail when
                    // replaying scripts that omit an explicit interval.
                    if step > 0 && interval_ms.is_none() {
                        advance(&mut now_ms, 25);
                    }
                    wheel(&ptr, now_ms, axis, lines);
                    devices.sync()?;
                    advance(&mut now_ms, interval_ms.unwrap_or(15));
                }
            }
            KeepCommand::Mods { codes, mask } => {
                for old in held_mods.0.iter().rev() {
                    kb.key(now_ms, *old, KeyState::Released);
                }
                kb.modifiers(0, 0, 0, 0);
                advance(&mut now_ms, 10);
                for &code in &codes {
                    kb.key(now_ms, code, KeyState::Pressed);
                }
                kb.modifiers(mask, 0, 0, 0);
                devices.sync()?;
                held_mods = (codes, mask);
                advance(&mut now_ms, 15);
            }
            KeepCommand::Key(chord) => {
                inject_chord(&kb, &mut devices, chord)?;
                if held_mods.1 != 0 {
                    for &code in &held_mods.0 {
                        kb.key(now_ms, code, KeyState::Pressed);
                    }
                    kb.modifiers(held_mods.1, 0, 0, 0);
                    devices.sync()?;
                }
                advance(&mut now_ms, 20);
            }
        }
    }
    Ok(())
}

/// Send one chord through the given (already keymapped) virtual
/// keyboard: modifiers request + modifier keys, the key, then release.
fn inject_chord(
    kb: &Keyboard,
    devices: &mut Devices,
    Chord { mods, mask, key }: Chord,
) -> Result<()> {
    // The wire carries RAW EVDEV codes: wlroots applies the +8 into
    // libxkbcommon keycode space itself (measured: an evdev-21 "y"
    // sent as 29 landed as "k", exactly one +8 off). Modifiers go
    // through the protocol's own `modifiers` request — pressing the
    // modifier keys alone raced the client's modifiers event and the
    // chord arrived without ctrl (also measured); the explicit
    // depressed-mask request is deterministic.
    for m in &mods {
        kb.key(1000, *m, KeyState::Pressed);
    }
    if mask != 0 {
        kb.modifiers(mask, 0, 0, 0);
    }
    devices.sync()?;
    sleep(Duration::from_millis(120));
    kb.key(1100, key, KeyState::Pressed);
    devices.sync()?;
    sleep(Duration::from_millis(90));
    kb.key(1150, key, KeyState::Released);
    if mask != 0 {
        kb.modifiers(0, 0, 0, 0);
    }
    devices.sync()?;
    for m in mods.iter().rev() {
        kb.key(1200, *m, KeyState::Released);
    }
    devices.sync()?;
    Ok(())
}

fn usage_and_exit() -> ! {
    eprintln!(
        "usage: vptr gclick|grclick|gmove GX GY   (global logical coords, via niri IPC)\n\
         \x20      vptr click|rclick|move X Y [W H]  (raw fraction mode)\n\
         \x20      vptr down | up                    (left button press/release)\n\
         \x20      vptr scroll N                     (lines; negative = up)\n\
         \x20      vptr key CHORD                    (e.g. ctrl-y, escape, ctrl-shift-f1)\n\
         \x20      vptr keep [W H]                   (persistent pointer+keyboard stdin session)"
    );
    std::process::exit(2);
}

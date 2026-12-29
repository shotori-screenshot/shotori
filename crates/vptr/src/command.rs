//! Parse and validate complete commands before accessing compositor devices.

use super::{BTN_LEFT, BTN_RIGHT};
use wayland_client::protocol::wl_pointer::Axis;

pub(super) const DEFAULT_EXTENT: (u32, u32) = (1920, 1080);

#[derive(Debug, PartialEq)]
pub(super) struct Chord {
    pub mods: Vec<u32>,
    pub mask: u32,
    pub key: u32,
}

#[derive(Debug, PartialEq)]
pub(super) enum KeepCommand {
    Extent {
        w: u32,
        h: u32,
    },
    Sleep(u64),
    Move {
        x: u32,
        y: u32,
        w: u32,
        h: u32,
    },
    Click {
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        button: u32,
        count: u32,
    },
    Button {
        button: u32,
        pressed: bool,
    },
    Drag {
        x1: f64,
        y1: f64,
        x2: f64,
        y2: f64,
        w: u32,
        h: u32,
        steps: u32,
        interval_ms: u64,
    },
    Scroll {
        axis: Axis,
        lines: f64,
        steps: u32,
        interval_ms: Option<u64>,
    },
    Mods {
        codes: Vec<u32>,
        mask: u32,
    },
    Key(Chord),
}

fn parse_button_name(token: Option<&str>) -> Result<u32, String> {
    match token.unwrap_or("left") {
        "left" => Ok(BTN_LEFT),
        "right" => Ok(BTN_RIGHT),
        other => Err(format!("unknown button {other:?} (expected left|right)")),
    }
}

fn parse_mods_spec(spec: &str) -> Result<(Vec<u32>, u32), String> {
    let trimmed = spec.trim().to_lowercase();
    if trimmed == "none" || trimmed == "off" || trimmed == "clear" {
        return Ok((Vec::new(), 0));
    }
    parse_modifiers(trimmed.split(['+', '-', ',']))
}

fn parse_modifiers<'a>(parts: impl Iterator<Item = &'a str>) -> Result<(Vec<u32>, u32), String> {
    let mut codes = Vec::new();
    let mut mask = 0;
    for part in parts {
        // wlroots uses the XKB depressed-mask bits for these modifiers.
        let bit = match part {
            "shift" => 1,
            "ctrl" => 4,
            "alt" => 8,
            "super" => 64,
            other => return Err(format!("unknown modifier {other:?}")),
        };
        if mask & bit == 0 {
            mask |= bit;
            codes.push(key_code(part).ok_or_else(|| format!("missing evdev code for {part:?}"))?);
        }
    }
    Ok((codes, mask))
}

pub(super) fn coordinate(s: &str, name: &str) -> Result<f64, String> {
    s.parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && n.abs() <= f64::from(u32::MAX))
        .ok_or_else(|| format!("bad {name} {s:?}"))
}

pub(super) fn scroll_lines(s: &str) -> Result<f64, String> {
    // Wayland axis values are signed 24.8 fixed point.
    s.parse::<f64>()
        .ok()
        .filter(|lines| lines.abs() * 15. * 256. <= f64::from(i32::MAX))
        .ok_or_else(|| format!("bad LINES {s:?}"))
}

pub(super) fn extent(tokens: &[&str]) -> Result<(u32, u32), String> {
    let [w, h] = tokens else {
        return Err("expected W H".into());
    };
    let positive = |s: &str, name: &str| {
        s.parse::<u32>()
            .ok()
            .filter(|&n| n != 0)
            .ok_or_else(|| format!("bad {name} {s:?}"))
    };
    Ok((positive(w, "W")?, positive(h, "H")?))
}

pub(super) fn parse_xy_extent(
    tokens: &[&str],
    default_w: u32,
    default_h: u32,
) -> Result<(u32, u32, u32, u32), String> {
    let [x, y, dimensions @ ..] = tokens else {
        return Err("expected X Y [W H]".into());
    };
    let x = coordinate(x, "X")?;
    let y = coordinate(y, "Y")?;
    let (w, h) = if dimensions.is_empty() {
        (default_w, default_h)
    } else {
        extent(dimensions)?
    };
    Ok((x.max(0.).round() as u32, y.max(0.).round() as u32, w, h))
}

pub(super) fn parse_keep_command(
    line: &str,
    default_w: u32,
    default_h: u32,
) -> Result<Option<KeepCommand>, String> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return Ok(None);
    }
    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let head = tokens[0];
    let rest = &tokens[1..];
    match head {
        "extent" => {
            let (w, h) = extent(rest)?;
            Ok(Some(KeepCommand::Extent { w, h }))
        }
        "sleep" => {
            if rest.len() != 1 {
                return Err("usage: sleep MS".into());
            }
            let ms = rest[0]
                .parse::<u64>()
                .map_err(|_| format!("bad MS {:?}", rest[0]))?;
            Ok(Some(KeepCommand::Sleep(ms)))
        }
        "move" => {
            let (x, y, w, h) = parse_xy_extent(rest, default_w, default_h)?;
            Ok(Some(KeepCommand::Move { x, y, w, h }))
        }
        "click" | "dclick" | "rclick" => {
            let (x, y, w, h) = parse_xy_extent(rest, default_w, default_h)?;
            let (button, count) = match head {
                "rclick" => (BTN_RIGHT, 1),
                "dclick" => (BTN_LEFT, 2),
                _ => (BTN_LEFT, 1),
            };
            Ok(Some(KeepCommand::Click {
                x,
                y,
                w,
                h,
                button,
                count,
            }))
        }
        "down" | "up" if rest.len() <= 1 => {
            // Bare `down` / `up` on its own line is an arrow key in legacy
            // chord streams only if someone meant a key; require `key up` /
            // `key down` for arrow keys and treat `down [left|right]` / `up`
            // as pointer buttons, matching the CLI subcommands.
            let button = parse_button_name(rest.first().copied())?;
            Ok(Some(KeepCommand::Button {
                button,
                pressed: head == "down",
            }))
        }
        "drag" => {
            if !(4..=6).contains(&rest.len()) {
                return Err("usage: drag X1 Y1 X2 Y2 [STEPS [INTERVAL_MS]]".into());
            }
            let x1 = coordinate(rest[0], "X1")?;
            let y1 = coordinate(rest[1], "Y1")?;
            let x2 = coordinate(rest[2], "X2")?;
            let y2 = coordinate(rest[3], "Y2")?;
            let steps = if let Some(s) = rest.get(4) {
                s.parse::<u32>()
                    .map_err(|_| format!("bad STEPS {s:?}"))?
                    .clamp(1, if rest.len() == 6 { 4096 } else { 256 })
            } else {
                16
            };
            let interval_ms = match rest.get(5) {
                Some(ms) => ms
                    .parse::<u64>()
                    .ok()
                    .filter(|n| (1..=12).contains(n))
                    .ok_or("drag interval must be 1..=12 ms")?,
                None => 12,
            };
            Ok(Some(KeepCommand::Drag {
                interval_ms,
                x1,
                y1,
                x2,
                y2,
                w: default_w.max(1),
                h: default_h.max(1),
                steps,
            }))
        }
        "scroll" | "hscroll" => {
            if rest.is_empty() || rest.len() > 3 {
                return Err("usage: scroll|hscroll LINES [STEPS [INTERVAL_MS]]".into());
            }
            let lines = scroll_lines(rest[0])?;
            let steps = if let Some(s) = rest.get(1) {
                s.parse::<u32>()
                    .map_err(|_| format!("bad STEPS {s:?}"))?
                    .clamp(1, 200)
            } else {
                1
            };
            let interval_ms = rest
                .get(2)
                .map(|s| {
                    s.parse::<u64>()
                        .ok()
                        .filter(|ms| (1..=40).contains(ms))
                        .ok_or("scroll interval must be 1..=40 ms")
                })
                .transpose()?;
            let axis = if head == "hscroll" {
                Axis::HorizontalScroll
            } else {
                Axis::VerticalScroll
            };
            Ok(Some(KeepCommand::Scroll {
                axis,
                lines,
                steps,
                interval_ms,
            }))
        }
        "mods" => {
            if rest.len() != 1 {
                return Err("usage: mods shift|ctrl|alt|super|shift+alt|none".into());
            }
            let (codes, mask) = parse_mods_spec(rest[0])?;
            Ok(Some(KeepCommand::Mods { codes, mask }))
        }
        "key" => {
            if rest.len() != 1 {
                return Err("usage: key CHORD".into());
            }
            Ok(Some(KeepCommand::Key(parse_chord(rest[0])?)))
        }
        _ if rest.is_empty() => Ok(Some(KeepCommand::Key(parse_chord(head)?))),
        other => Err(format!("unknown command {other:?}")),
    }
}

/// Resolve raw evdev codes up front. No malformed chord can leave a
/// partially pressed modifier on the persistent keyboard.
pub(super) fn parse_chord(chord: &str) -> Result<Chord, String> {
    let lower = chord.to_ascii_lowercase();
    let mut parts = lower.split('-');
    let key = parts
        .next_back()
        .and_then(key_code)
        .ok_or_else(|| format!("unknown key in chord {chord:?}"))?;
    let (mods, mask) = parse_modifiers(parts)?;
    Ok(Chord { mods, mask, key })
}

/// evdev keycode for a key name (the +8 into libxkbcommon space
/// happens at the call site). Letters and digits are contiguous runs;
/// the rest is the sparse table e2e chords actually need.
fn key_code(name: &str) -> Option<u32> {
    let lower = name.to_lowercase();
    if let Some(rest) = lower.strip_prefix('f')
        && let Ok(n) = rest.parse::<u32>()
    {
        return match n {
            1..=10 => Some(58 + n), // F1=59 .. F10=68
            11 => Some(87),
            12 => Some(88),
            _ => None,
        };
    }
    Some(match lower.as_str() {
        "escape" | "esc" => 1,
        "1" => 2,
        "2" => 3,
        "3" => 4,
        "4" => 5,
        "5" => 6,
        "6" => 7,
        "7" => 8,
        "8" => 9,
        "9" => 10,
        "0" => 11,
        "minus" => 12,
        "equal" => 13,
        "backspace" => 14,
        "tab" => 15,
        "q" => 16,
        "w" => 17,
        "e" => 18,
        "r" => 19,
        "t" => 20,
        "y" => 21,
        "u" => 22,
        "i" => 23,
        "o" => 24,
        "p" => 25,
        "leftbracket" | "[" => 26,
        "rightbracket" | "]" => 27,
        "enter" | "return" => 28,
        "ctrl" => 29,
        "a" => 30,
        "s" => 31,
        "d" => 32,
        "f" => 33,
        "g" => 34,
        "h" => 35,
        "j" => 36,
        "k" => 37,
        "l" => 38,
        "semicolon" | ";" => 39,
        "apostrophe" | "'" => 40,
        "grave" | "`" => 41,
        "shift" => 42,
        "backslash" | "\\" => 43,
        "z" => 44,
        "x" => 45,
        "c" => 46,
        "v" => 47,
        "b" => 48,
        "n" => 49,
        "m" => 50,
        "comma" | "," => 51,
        "dot" | "." => 52,
        "slash" | "/" => 53,
        "alt" => 56,
        "space" => 57,
        "capslock" => 58,
        "home" => 102,
        "up" => 103,
        "pageup" => 104,
        "left" => 105,
        "right" => 106,
        "end" => 107,
        "down" => 108,
        "pagedown" => 109,
        "insert" => 110,
        "delete" => 111,
        "super" | "cmd" | "win" => 125,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_parser_skips_comments_and_blank_lines() {
        assert_eq!(parse_keep_command("", 1600, 1000), Ok(None));
        assert_eq!(parse_keep_command("   # comment", 1600, 1000), Ok(None));
    }

    #[test]
    fn keep_scroll_accepts_a_bounded_frame_interval() {
        assert_eq!(
            parse_keep_command("scroll 1 6 6", 1920, 1080),
            Ok(Some(KeepCommand::Scroll {
                axis: Axis::VerticalScroll,
                lines: 1.,
                steps: 6,
                interval_ms: Some(6)
            }))
        );
        for ms in ["0", "41", "nan"] {
            assert!(parse_keep_command(&format!("hscroll 1 6 {ms}"), 1920, 1080).is_err());
        }
    }

    #[test]
    fn keep_parser_covers_pointer_drag_scroll_mods_and_legacy_chords() {
        assert_eq!(
            parse_keep_command("click 120 340", 1600, 1000),
            Ok(Some(KeepCommand::Click {
                x: 120,
                y: 340,
                w: 1600,
                h: 1000,
                button: BTN_LEFT,
                count: 1,
            }))
        );
        assert_eq!(
            parse_keep_command("dclick 50 60 800 600", 1600, 1000),
            Ok(Some(KeepCommand::Click {
                x: 50,
                y: 60,
                w: 800,
                h: 600,
                button: BTN_LEFT,
                count: 2,
            }))
        );
        assert_eq!(
            parse_keep_command("rclick 10 20", 1600, 1000),
            Ok(Some(KeepCommand::Click {
                x: 10,
                y: 20,
                w: 1600,
                h: 1000,
                button: BTN_RIGHT,
                count: 1,
            }))
        );
        assert_eq!(
            parse_keep_command("drag 100 120 500 420 24", 1600, 1000),
            Ok(Some(KeepCommand::Drag {
                x1: 100.0,
                y1: 120.0,
                x2: 500.0,
                y2: 420.0,
                w: 1600,
                h: 1000,
                steps: 24,
                interval_ms: 12,
            }))
        );
        assert_eq!(
            parse_keep_command("scroll -3 4", 1600, 1000),
            Ok(Some(KeepCommand::Scroll {
                axis: Axis::VerticalScroll,
                lines: -3.0,
                steps: 4,
                interval_ms: None,
            }))
        );
        assert_eq!(
            parse_keep_command("mods shift+alt", 1600, 1000),
            Ok(Some(KeepCommand::Mods {
                codes: vec![42, 56],
                mask: 9,
            }))
        );
        assert_eq!(
            parse_keep_command("mods none", 1600, 1000),
            Ok(Some(KeepCommand::Mods {
                codes: Vec::new(),
                mask: 0,
            }))
        );
        assert_eq!(
            parse_keep_command("ctrl-y", 1600, 1000),
            Ok(Some(KeepCommand::Key(Chord {
                mods: vec![29],
                mask: 4,
                key: 21
            })))
        );
        assert_eq!(
            parse_keep_command("key down", 1600, 1000),
            Ok(Some(KeepCommand::Key(Chord {
                mods: vec![],
                mask: 0,
                key: 108
            })))
        );
    }

    #[test]
    fn invalid_protocol_values_and_unknown_keys_are_rejected_before_dispatch() {
        for line in [
            "move nan 1",
            "click -inf 1",
            "drag 1 2 3 1e90",
            "extent 0 1",
            "move 1 2 0 50",
            "hscroll infinity",
            "scroll -900000",
            "key ctrl-",
            "unknown",
            "mods +",
        ] {
            assert!(parse_keep_command(line, 100, 100).is_err(), "{line}");
        }
        assert_eq!(
            parse_chord("Ctrl-ctrl-Shift-Y").unwrap(),
            Chord {
                mods: vec![29, 42],
                mask: 5,
                key: 21
            }
        );
        assert_eq!(scroll_lines("-0.5"), Ok(-0.5));
    }

    #[test]
    fn keep_parser_rejects_malformed_lines_cleanly() {
        assert!(matches!(
            parse_keep_command("drag 1 2 3 4 1000 3", 1600, 1000),
            Ok(Some(KeepCommand::Drag {
                steps: 1000,
                interval_ms: 3,
                ..
            }))
        ));
        assert!(parse_keep_command("drag 1 2 3 4 1000 0", 1600, 1000).is_err());
        assert!(parse_keep_command("drag 1 2 3", 1600, 1000).is_err());
        assert!(parse_keep_command("click nope 10", 1600, 1000).is_err());
        assert!(parse_keep_command("mods bogus", 1600, 1000).is_err());
        assert!(parse_keep_command("unknown two words", 1600, 1000).is_err());
    }
}

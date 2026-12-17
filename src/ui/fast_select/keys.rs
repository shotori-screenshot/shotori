//! Keep the compositor keymap and modifier state for shortcuts typed
//! before the editor has keyboard focus. Only parse XKB on keyboard use.
use gpui_kit::{Keystroke, Modifiers};
use std::{fs::File, os::unix::fs::FileExt};
use wayland_client::{
    WEnum,
    protocol::wl_keyboard::{Event, KeyState, KeymapFormat},
};
use xkbcommon::xkb;

#[derive(Default)]
pub(super) struct Keys {
    map: Option<(File, u32)>,
    masks: [u32; 4],
    pending: Vec<([u32; 4], u32)>,
}

impl Keys {
    pub(super) fn event(&mut self, e: Event) -> Option<bool> {
        match e {
            Event::Keymap {
                format: WEnum::Value(KeymapFormat::XkbV1),
                fd,
                size,
            } => self.map = Some((fd.into(), size)),
            Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => self.masks = [mods_depressed, mods_latched, mods_locked, group],
            Event::Key {
                key,
                state: WEnum::Value(KeyState::Pressed),
                ..
            } => match key {
                1 => return Some(true),
                // Holding a modifier alone must not start the editor.
                29 | 42 | 54 | 56 | 97 | 100 | 125 | 126 => {}
                _ => {
                    if self.pending.len() < 32 {
                        self.pending.push((self.masks, key));
                    }
                    return Some(false);
                }
            },
            _ => {}
        }
        None
    }

    pub(super) fn strokes(self) -> anyhow::Result<Vec<Keystroke>> {
        use anyhow::Context;
        if self.pending.is_empty() {
            return Ok(Vec::new());
        }
        let (fd, size) = self.map.context("no preview keymap")?;
        // Wayland may send the same open file description to several
        // clients. Its shared seek offset can already be at EOF.
        anyhow::ensure!(size > 0 && size <= 4 * 1024 * 1024, "invalid keymap size");
        let mut data = vec![0; size as usize];
        fd.read_exact_at(&mut data, 0)?;
        let mut source = String::from_utf8(data)?;
        source.truncate(source.trim_end_matches('\0').len());
        anyhow::ensure!(!source.contains('\0'), "invalid keymap");
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let map = xkb::Keymap::new_from_string(
            &ctx,
            source,
            xkb::KEYMAP_FORMAT_TEXT_V1,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .context("invalid preview keymap")?;
        let mut state = xkb::State::new(&map);
        let mut result = Vec::new();
        for ([depressed, latched, locked, group], code) in self.pending {
            state.update_mask(depressed, latched, locked, 0, 0, group);
            let active = |name: &str| state.mod_name_is_active(name, xkb::STATE_MODS_EFFECTIVE);
            let modifiers = Modifiers {
                control: active(xkb::MOD_NAME_CTRL),
                shift: active(xkb::MOD_NAME_SHIFT),
                alt: active(xkb::MOD_NAME_ALT),
                platform: active(xkb::MOD_NAME_LOGO),
                ..Default::default()
            };
            let sym = state.key_get_one_sym(xkb::Keycode::new(code.saturating_add(8)));
            let key = match sym {
                xkb::Keysym::Return | xkb::Keysym::KP_Enter => "enter".into(),
                xkb::Keysym::space => "space".into(),
                _ => sym
                    .key_char()
                    .filter(|c| !c.is_control())
                    .map(|c| c.to_ascii_lowercase().to_string())
                    .unwrap_or_else(|| xkb::keysym_get_name(sym).to_ascii_lowercase()),
            };
            result.push(Keystroke {
                modifiers,
                key,
                key_char: None,
            });
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keymap_read_ignores_shared_fd_position() {
        use std::io::Write;
        let mut file = tempfile::tempfile().unwrap();
        let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap =
            xkb::Keymap::new_from_names(&ctx, "", "", "us", "", None, xkb::KEYMAP_COMPILE_NO_FLAGS)
                .unwrap();
        let source = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1);
        file.write_all(source.as_bytes()).unwrap();
        let keys = Keys {
            map: Some((file, source.len() as u32)),
            pending: vec![([0; 4], 31)],
            ..Default::default()
        };
        assert_eq!(keys.strokes().unwrap()[0].key, "s");
    }

    #[test]
    fn missing_or_truncated_map_rejects_pending_shortcuts() {
        let mut keys = Keys::default();
        keys.pending.push(([0; 4], 31));
        assert!(keys.strokes().is_err());
        let keys = Keys {
            map: Some((tempfile::tempfile().unwrap(), 100)),
            pending: vec![([0; 4], 31)],
            ..Default::default()
        };
        assert!(keys.strokes().is_err());
    }
}

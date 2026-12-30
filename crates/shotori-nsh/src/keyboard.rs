//! Native keyboard events share one chord and command path for overlays and pin editors.
use super::*;

impl Session {
    pub(super) fn key_on(
        &mut self,
        index: usize,
        key: &str,
        ctrl: bool,
        shift: bool,
        alt: bool,
    ) -> Result<bool> {
        // Use the key recipient only if neither the compositor nor the
        // pointer identified a screen.
        self.screen_focus.get_or_insert(index);
        self.key(key, ctrl, shift, alt)
    }

    pub(super) fn key(&mut self, key: &str, ctrl: bool, shift: bool, alt: bool) -> Result<bool> {
        self.key_with_settings(key, ctrl, shift, alt, &settings::current())
    }

    pub(super) fn key_with_settings(
        &mut self,
        key: &str,
        ctrl: bool,
        shift: bool,
        alt: bool,
        settings: &settings::Settings,
    ) -> Result<bool> {
        let stroke = actions::Keystroke::from_event(
            key,
            actions::Modifiers {
                control: ctrl,
                shift,
                alt,
                ..Default::default()
            },
        );
        let key = stroke.key.as_str();
        let modified = ctrl || shift || alt;
        if self.forward_key(key, modified) {
            return Ok(false);
        }
        if !modified && key == "escape" && self.dismiss_controls() {
            self.paint()?;
            return Ok(false);
        }
        self.ctrl = ctrl;
        self.shift = shift;
        self.alt = alt;
        if self.text.is_some() {
            self.finish_input(key == "enter");
            self.editor.finish_or_exit_annotation();
            self.paint()?;
            return Ok(false);
        }
        if !modified && key == "escape" {
            self.pressed = None;
            if !self.editor.escape_interaction() {
                return Ok(true);
            }
        } else if !modified && key == "enter" {
            if self.editor.annotations().is_drawing_polyline() {
                self.editor.finish_or_exit_annotation();
            } else {
                return self.shortcut("copy");
            }
        } else {
            let chord = actions::canonical_chord(&stroke);
            if let Some((id, _)) = settings
                .keys()
                .iter()
                .find(|(_, v)| !v.is_empty() && **v == chord)
            {
                // Pin editing shares drawing commands. It owns neither capture
                // exits nor selection resizing.
                if self.controls.pin
                    && !actions::ANNOTATION_KEYS.iter().any(|(tool, _)| *tool == id)
                {
                    return Ok(false);
                }
                return self.shortcut(id.strip_prefix("tool_").unwrap_or(id));
            }
            if !self.controls.pin
                && let Some(action) = settings
                    .custom_actions()
                    .iter()
                    .find(|a| a.shortcut.as_deref() == Some(chord.as_str()))
            {
                return self.shortcut(&action.toolbar_id());
            }
            if alt {
                return Ok(false);
            }
            let step = if shift { 10. } else { 1. };
            match key {
                "left" | "right" | "up" | "down" if !ctrl => {
                    let (x, y) = match key {
                        "left" => (-step, 0.),
                        "right" => (step, 0.),
                        "up" => (0., -step),
                        _ => (0., step),
                    };
                    self.editor.nudge(point(px(x), px(y)));
                }
                "[" | "]" if ctrl => {
                    use annotation::LayerOrder::*;
                    self.editor
                        .reorder_selected_annotations(match (key, shift) {
                            ("[", true) => SendToBack,
                            ("]", true) => BringToFront,
                            ("[", false) => SendBackward,
                            _ => BringForward,
                        });
                }
                "z" if ctrl && shift => return self.act("redo"),
                "backspace" if ctrl && shift => return self.act("clear"),
                "d" if ctrl && !shift => {
                    self.editor.duplicate_selected_annotations();
                }
                "backspace" if !ctrl => {
                    self.editor.pop_polyline_vertex();
                }
                "]" | "+" | "=" | "plus" | "equal" => return self.act("larger"),
                "[" | "-" | "minus" => return self.act("smaller"),
                _ => return Ok(false),
            }
        }
        self.paint()?;
        Ok(false)
    }

    pub(super) fn command_allowed(&self, id: &str) -> bool {
        if id == "collage" {
            return cfg!(target_os = "linux")
                && !self.controls.pin
                && !self.controls.image_only
                && !self.editor.is_image_editor();
        }
        self.editor.collage_count().is_none()
            || (!id.starts_with("custom:")
                && settings::ToolbarButton::from_id(id)
                    .is_none_or(settings::ToolbarButton::allowed_in_collage))
    }

    pub(super) fn shortcut(&mut self, id: &str) -> Result<bool> {
        // Reject unavailable commands before confirming a drag or hover.
        if !self.command_allowed(id) {
            return Ok(false);
        }
        let capture = matches!(
            id,
            "copy" | "save" | "pin" | "ocr" | "qr" | "scroll" | "record" | "collage"
        );
        let export = capture || id.starts_with("custom:");
        let drag = (export || bar::kind(id).is_some()) && self.editor.confirm_selection_drag();
        if drag {
            // The physical release may arrive after a tool has been activated.
            self.pressed = None;
            self.last_drag = None;
            self.last_press = None;
        }
        let confirmed = drag || (capture && self.editor.select_hovered());
        let close = self.act(id)?;
        // Exports can leave the editor open without repainting the selection.
        if confirmed && export && !close {
            self.paint()?;
        }
        Ok(close)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::selected_session;

    #[test]
    fn configured_chords_reach_save_and_remapped_pin_tools() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("settings.toml");
        std::fs::write(
            &path,
            "[keys]\nsave='ctrl-enter'\ntool_spotlight='shift-alt-u'\n",
        )?;
        let (cfg, diagnostics) = settings::Settings::load(Some(&path));
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let (mut s, _screens) = selected_session()?;
        assert!(s.key_with_settings("enter", true, false, false, &cfg)?);
        assert!(matches!(s.exit.take(),Some(Exit::Image{action,..}) if action=="save"));
        s.controls.pin = true;
        assert!(!s.key_with_settings("enter", true, false, false, &cfg)?);
        assert!(s.exit.take().is_none());
        s.key_with_settings("U", false, true, true, &cfg)?;
        assert_eq!(s.editor.annotations().tool(), Some(ShapeKind::Spotlight));
        Ok(())
    }

    #[test]
    fn text_field_owns_modified_enter_and_tool_keys() -> Result<()> {
        let (mut s, _screens) = selected_session()?;
        s.act("text")?;
        s.input(0, Input::Press, 125., 120.)?;
        assert!(s.text.is_some());
        for (key, ctrl, shift) in [
            ("enter", true, false),
            ("enter", false, true),
            ("h", false, true),
        ] {
            assert!(s.forward_key(key, ctrl || shift));
            assert!(!s.key(key, ctrl, shift, false)?);
            assert!(s.text.is_some());
        }
        assert!(s.forward_key("escape", false));
        s.text_event(
            s.edit_id,
            editing::Event::Key(actions::parse_keystroke("escape").unwrap()),
        )?;
        assert!(s.text.is_none());
        Ok(())
    }
}

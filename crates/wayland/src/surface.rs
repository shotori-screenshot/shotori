//! Layer-shell realization of the shared window and input policies.
use gpui_kit::{Bounds, Pixels, Point, Window};
use platform::surface::{Keyboard, Level, Placement, SurfaceSpec};

pub fn restrict_input(window: &Window, regions: &[Bounds<Pixels>]) {
    // None restores full-surface input, the opposite of an empty hit list.
    window.set_input_region(Some(regions));
}

pub fn native_kind(spec: SurfaceSpec<Point<Pixels>>) -> gpui_kit::WindowKind {
    use gpui_kit::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
    use gpui_kit::{WindowKind, px};

    let keyboard = match spec.keyboard {
        Keyboard::Capture => KeyboardInteractivity::Exclusive,
        Keyboard::OnDemand => KeyboardInteractivity::OnDemand,
        Keyboard::None => KeyboardInteractivity::None,
    };
    let mut shell = LayerShellOptions {
        namespace: spec.name.into(),
        keyboard_interactivity: keyboard,
        layer: match spec.level {
            Level::Floating => Layer::Top,
            Level::Overlay => Layer::Overlay,
        },
        anchor: Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        exclusive_zone: Some(px(-1.)),
        ..Default::default()
    };
    match spec.placement {
        Placement::FillDisplay => {}
        Placement::At(origin) => {
            shell.anchor = Anchor::TOP | Anchor::LEFT;
            shell.margin = Some((origin.y, px(0.), px(0.), origin.x));
        }
        Placement::WorkAreaTopCenter { offset } => {
            // Top alone centers the chip. Zone zero respects space
            // reserved by a desktop panel without claiming any itself.
            shell.anchor = Anchor::TOP;
            shell.exclusive_zone = Some(px(0.));
            shell.margin = Some((px(offset), px(0.), px(0.), px(0.)));
        }
    }

    WindowKind::LayerShell(shell)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::layer_shell::{Anchor, KeyboardInteractivity as Keys, Layer, LayerShellOptions};
    use gpui_kit::{WindowKind, point, px};

    fn shell(spec: SurfaceSpec<Point<Pixels>>) -> LayerShellOptions {
        let WindowKind::LayerShell(shell) = native_kind(spec) else {
            panic!("desktop surfaces require layer-shell");
        };
        shell
    }

    #[test]
    fn layer_and_keyboard_are_independent_of_placement_and_name() {
        let spec = SurfaceSpec {
            name: "another-client",
            placement: Placement::FillDisplay,
            keyboard: Keyboard::OnDemand,
            level: Level::Floating,
            pointer: platform::surface::Pointer::Passthrough,
        };
        let floating = shell(spec);
        assert_eq!(floating.namespace, spec.name);
        assert_eq!(floating.layer, Layer::Top);
        assert_eq!(floating.keyboard_interactivity, Keys::OnDemand);
        assert_eq!(floating.anchor, Anchor::all());
        assert_eq!(floating.exclusive_zone, Some(px(-1.)));
        assert_eq!(floating.margin, None);
        let positioned = shell(SurfaceSpec {
            placement: Placement::At(point(px(43.), px(17.))),
            level: Level::Overlay,
            keyboard: Keyboard::Capture,
            ..spec
        });
        assert_eq!(positioned.layer, Layer::Overlay);
        assert_eq!(positioned.keyboard_interactivity, Keys::Exclusive);
        assert_eq!(positioned.anchor, Anchor::TOP | Anchor::LEFT);
        assert_eq!(positioned.margin, Some((px(17.), px(0.), px(0.), px(43.))));
        let centered = shell(SurfaceSpec {
            placement: Placement::WorkAreaTopCenter { offset: 9.5 },
            keyboard: Keyboard::None,
            ..spec
        });
        assert_eq!(centered.anchor, Anchor::TOP);
        assert_eq!(centered.exclusive_zone, Some(px(0.)));
        assert_eq!(centered.margin, Some((px(9.5), px(0.), px(0.), px(0.))));
        assert_eq!(centered.keyboard_interactivity, Keys::None);
    }
}

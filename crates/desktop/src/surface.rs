//! GPUI desktop surface roles. The UI supplies logical dimensions and the
//! matched display, and keeps ownership of the view and its live hit regions.

use gpui_kit::{
    AnyWindowHandle, AppContext, AsyncApp, Bounds, Context, DisplayId, Entity, IntoElement, Pixels,
    Point, Render, Size, Window, WindowHandle, WindowOptions,
};

use platform::{
    driver::SurfaceBackend,
    surface::{Keyboard, Level, Placement, Pointer, SurfaceSpec},
};

type Spec = SurfaceSpec<Point<Pixels>>;

#[derive(Clone, Copy)]
pub enum SurfaceRole {
    Overlay,
    Pin,
    ScrollFrame { chrome_free: bool },
    ScrollPreview { origin: Point<Pixels> },
    Progress,
}

impl SurfaceRole {
    pub(crate) fn spec(self) -> Spec {
        use Keyboard::{Capture, OnDemand};
        use Level::{Floating, Overlay};
        use Placement::{At, FillDisplay, WorkAreaTopCenter};
        use Pointer::{Interactive, Passthrough};
        match self {
            Self::Overlay => Spec {
                name: "shotori-overlay",
                placement: FillDisplay,
                level: Overlay,
                keyboard: Capture,
                pointer: Interactive,
            },
            Self::Pin => Spec {
                name: "shotori-pin",
                placement: FillDisplay,
                level: Floating,
                keyboard: OnDemand,
                pointer: Passthrough,
            },
            Self::ScrollFrame { chrome_free } => Spec {
                name: "shotori-scroll-frame",
                placement: FillDisplay,
                level: Overlay,
                keyboard: if chrome_free { Capture } else { Keyboard::None },
                pointer: Passthrough,
            },
            Self::ScrollPreview { origin } => Spec {
                name: "shotori-scroll-preview",
                placement: At(origin),
                level: Overlay,
                keyboard: Capture,
                pointer: Interactive,
            },
            Self::Progress => Spec {
                name: "shotori-ocr-osd",
                placement: WorkAreaTopCenter { offset: 14. },
                level: Overlay,
                keyboard: Keyboard::None,
                pointer: Passthrough,
            },
        }
    }

    pub fn plan(
        self,
        display_id: Option<DisplayId>,
        logical_size: Size<Pixels>,
    ) -> anyhow::Result<SurfacePlan> {
        let mut plan = self.base_plan(display_id, logical_size)?;
        crate::backend().configure(plan.spec, &mut plan.options)?;
        Ok(plan)
    }

    // Synthetic GPUI IDs in policy tests are not native monitor handles.
    fn base_plan(
        self,
        display_id: Option<DisplayId>,
        logical_size: Size<Pixels>,
    ) -> anyhow::Result<SurfacePlan> {
        use gpui_kit::{WindowBackgroundAppearance, WindowBounds, point, px};
        // Progress chips are advisory. Every interactive surface must
        // target the same display as its frozen pixels.
        anyhow::ensure!(
            display_id.is_some() || matches!(self, Self::Progress),
            "no matched display for desktop surface"
        );
        let spec = self.spec();
        // niri ignores size on four-edge surfaces, Hyprland honors it.
        // Integer-scale defaults requested 960×540 for a rotated 720×1280
        // 1.5× output. Zero dimensions left Hyprland waiting for configure.
        let options = WindowOptions {
            app_id: Some(platform::APP_ID.into()),
            titlebar: None,
            window_background: WindowBackgroundAppearance::Transparent,
            focus: spec.keyboard == Keyboard::Capture,
            display_id,
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                point(px(0.), px(0.)),
                logical_size,
            ))),
            ..Default::default()
        };
        Ok(SurfacePlan { spec, options })
    }
}

/// Planning is separate so multi-display callers can validate every target
/// before opening any windows. Keep the native options paired with their policy.
pub struct SurfacePlan {
    spec: Spec,
    options: WindowOptions,
}

// GPUI requires an infallible root builder. A paint-free host can return
// an empty element on setup failure without constructing a business view.
struct Content<V>(Option<Entity<V>>);
impl<V: Render + 'static> Render for Content<V> {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.0 {
            Some(view) => view.clone().into_any_element(),
            None => gpui_kit::Empty.into_any_element(),
        }
    }
}

pub struct SurfaceHandle<V>(WindowHandle<Content<V>>);
impl<V> Copy for SurfaceHandle<V> {}
impl<V> Clone for SurfaceHandle<V> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<V: 'static> From<SurfaceHandle<V>> for AnyWindowHandle {
    fn from(handle: SurfaceHandle<V>) -> Self {
        handle.0.into()
    }
}

impl<V: Render + 'static> SurfaceHandle<V> {
    pub fn entity(&self, cx: &AsyncApp) -> anyhow::Result<Entity<V>> {
        self.0
            .read_with(cx, |content, _| content.0.clone())?
            .ok_or_else(|| anyhow::anyhow!("missing surface content"))
    }

    pub fn update<R>(
        &self,
        cx: &mut AsyncApp,
        f: impl FnOnce(&mut V, &mut Window, &mut Context<V>) -> R,
    ) -> anyhow::Result<R> {
        let view = self.entity(cx)?;
        self.0.update(cx, |_, window, cx| {
            view.update(cx, |view, cx| f(view, window, cx))
        })
    }
}

impl SurfacePlan {
    pub async fn open<V: gpui_kit::Render + 'static>(
        self,
        cx: &mut gpui_kit::AsyncApp,
        build: impl FnOnce(&mut Window, &mut gpui_kit::App) -> gpui_kit::Entity<V> + 'static,
    ) -> anyhow::Result<SurfaceHandle<V>> {
        self.open_with(
            cx,
            |window, spec| initialize(crate::backend(), window, spec),
            build,
        )
        .await
    }

    async fn open_with<V: gpui_kit::Render + 'static>(
        self,
        cx: &mut gpui_kit::AsyncApp,
        setup: impl FnOnce(&Window, &Spec) -> anyhow::Result<()> + 'static,
        build: impl FnOnce(&mut Window, &mut gpui_kit::App) -> gpui_kit::Entity<V> + 'static,
    ) -> anyhow::Result<SurfaceHandle<V>> {
        // GPUI draws before open_window resolves. Installing an empty region
        // afterwards would erase the first frame's interactive controls.
        // The view builder is infallible, so relay setup errors to the caller.
        let failure = std::rc::Rc::new(std::cell::Cell::new(None));
        let result = failure.clone();
        let handle = cx
            .open_window(self.options, move |window, cx| {
                let view = match setup(window, &self.spec) {
                    Ok(()) => Some(build(window, cx)),
                    Err(error) => {
                        result.set(Some(error));
                        None
                    }
                };
                cx.new(|_| Content(view))
            })
            .await?;
        if let Some(error) = failure.take() {
            handle.update(cx, |_, window, _| window.remove_window())?;
            return Err(error);
        }
        Ok(SurfaceHandle(handle))
    }
}

fn initialize<B: SurfaceBackend>(
    backend: &B,
    window: &B::Window,
    spec: &SurfaceSpec<B::Point>,
) -> anyhow::Result<()> {
    backend.apply(window, spec)?;
    if spec.pointer == Pointer::Passthrough {
        backend.restrict_input(window, &[])?;
    }
    Ok(())
}

/// Replace the interactive area with the union of these window-local
/// logical rectangles. An empty list passes every pointer event through.
pub fn restrict_input(window: &Window, regions: &[Bounds<Pixels>]) -> anyhow::Result<()> {
    crate::backend().restrict_input(window, regions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{WindowBackgroundAppearance, WindowBounds, point, px, size};

    #[gpui_kit::test]
    async fn failed_native_setup_removes_the_new_window(cx: &mut gpui_kit::TestAppContext) {
        let plan = SurfaceRole::Progress
            .base_plan(None, size(px(80.), px(32.)))
            .unwrap();
        let result = plan
            .open_with(
                &mut cx.to_async(),
                |_, _| anyhow::bail!("input unavailable"),
                |_, _| -> Entity<gpui_kit::EmptyView> {
                    panic!("failed setup must skip construction")
                },
            )
            .await;
        assert_eq!(result.err().unwrap().to_string(), "input unavailable");
        cx.update(|cx| assert!(cx.windows().is_empty()));
    }

    #[test]
    fn surface_policy_keeps_roles_out_of_the_driver() {
        let origin = point(px(43.), px(17.));
        for (role, name, level, placement, keyboard, pointer) in [
            (
                SurfaceRole::Overlay,
                "shotori-overlay",
                Level::Overlay,
                Placement::FillDisplay,
                Keyboard::Capture,
                Pointer::Interactive,
            ),
            (
                SurfaceRole::Pin,
                "shotori-pin",
                Level::Floating,
                Placement::FillDisplay,
                Keyboard::OnDemand,
                Pointer::Passthrough,
            ),
            (
                SurfaceRole::ScrollFrame { chrome_free: false },
                "shotori-scroll-frame",
                Level::Overlay,
                Placement::FillDisplay,
                Keyboard::None,
                Pointer::Passthrough,
            ),
            (
                SurfaceRole::ScrollFrame { chrome_free: true },
                "shotori-scroll-frame",
                Level::Overlay,
                Placement::FillDisplay,
                Keyboard::Capture,
                Pointer::Passthrough,
            ),
            (
                SurfaceRole::ScrollPreview { origin },
                "shotori-scroll-preview",
                Level::Overlay,
                Placement::At(origin),
                Keyboard::Capture,
                Pointer::Interactive,
            ),
            (
                SurfaceRole::Progress,
                "shotori-ocr-osd",
                Level::Overlay,
                Placement::WorkAreaTopCenter { offset: 14. },
                Keyboard::None,
                Pointer::Passthrough,
            ),
        ] {
            assert_eq!(
                role.spec(),
                Spec {
                    name,
                    level,
                    placement,
                    keyboard,
                    pointer
                }
            );
        }
    }

    #[test]
    fn surface_roles_preserve_display_geometry_and_focus_policy() {
        for (role, focus) in [
            (SurfaceRole::Overlay, true),
            (SurfaceRole::Pin, false),
            (SurfaceRole::ScrollFrame { chrome_free: true }, true),
            (SurfaceRole::ScrollFrame { chrome_free: false }, false),
            (
                SurfaceRole::ScrollPreview {
                    origin: point(px(43.), px(17.)),
                },
                true,
            ),
            (SurfaceRole::Progress, false),
        ] {
            let display = Some(DisplayId::new(7));
            let logical = size(px(720.), px(1280.));
            assert_eq!(
                role.base_plan(None, logical).is_ok(),
                matches!(role, SurfaceRole::Progress)
            );
            #[cfg(windows)]
            let options = role.base_plan(display, logical).unwrap().options;
            #[cfg(not(windows))]
            let options = role.plan(display, logical).unwrap().options;
            assert_eq!(options.display_id, display);
            assert_eq!(
                options.window_bounds,
                Some(WindowBounds::Windowed(Bounds::new(
                    point(px(0.), px(0.)),
                    logical
                )))
            );
            assert_eq!(options.focus, focus);
            assert!(options.titlebar.is_none());
            assert_eq!(
                options.window_background,
                WindowBackgroundAppearance::Transparent
            );
        }
    }
}

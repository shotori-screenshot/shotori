//! Private, single-output P1 fixture. Only the foreground pin is movable.
//! Run through scripts/pin-p1/run.py, never as the normal pin host.
#[cfg(not(target_os = "linux"))]
fn main() {}

#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    probe::run()
}

#[cfg(target_os = "linux")]
mod probe {
    use anyhow::{Context, Result, ensure};
    use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
    use nsh_core::{
        element::{AnyValue, ImageSrc, NoEvent, PropError, PropSpec, Root, TsTypes},
        prelude::*,
    };
    use nsh_platform_linux::{
        App, AppView,
        gtk4::{
            self as gtk,
            cairo::{RectangleInt, Region},
            gdk, glib,
            prelude::*,
        },
    };
    use std::{cell::Cell, rc::Rc, sync::Arc};

    type Rect = [f32; 4];
    const START: Rect = [120., 160., 320., 200.];

    #[derive(Default, Clone)]
    struct Fixture {
        images: Arc<Vec<(ImageSrc, Rect)>>,
        updates: Option<async_channel::Receiver<Rect>>,
    }
    impl PartialEq for Fixture {
        fn eq(&self, other: &Self) -> bool {
            Arc::ptr_eq(&self.images, &other.images)
        }
    }
    impl Props for Fixture {
        fn spec(_: &mut TsTypes) -> Vec<PropSpec> {
            vec![]
        }
        fn initial() -> Self {
            Self::default()
        }
        fn set(&mut self, name: &str, v: Option<AnyValue>) -> Result<bool, PropError> {
            ().set(name, v)
        }
        fn set_slot(&mut self, _: &str, _: Option<Slot>) -> bool {
            false
        }
        fn set_children(&mut self, _: Children) -> bool {
            false
        }
    }
    struct Board;
    impl Component for Board {
        type Props = Fixture;
        type Event = NoEvent;
        fn view(f: Fixture, _: Scope<NoEvent>) -> impl IntoElement {
            let mut canvas = view().flex_1().overflow_hidden();
            for (i, (src, initial)) in f.images.iter().enumerate().rev() {
                let r = signal(*initial);
                let mut pin = view()
                    .absolute()
                    .left(move || px(r.get()[0]))
                    .top(move || px(r.get()[1]))
                    .w(move || px(r.get()[2]))
                    .h(move || px(r.get()[3]));
                if i == 0
                    && let Some(rx) = f.updates.clone()
                {
                    spawn(async move {
                        while let Ok(rect) = rx.recv().await {
                            r.set(rect);
                        }
                    });
                    let shadow = |y, blur, spread, color| BoxShadow {
                        offset_y: Points(y),
                        blur: Points(blur),
                        spread: Points(spread),
                        color: rgba(color).into(),
                        ..Default::default()
                    };
                    pin = pin.shadow([
                        shadow(5., 18., -2., 0x00000059),
                        shadow(0., 12., 1., 0xff6a0088),
                    ]);
                }
                canvas = canvas.child(
                    pin.child(
                        image(src.clone())
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Stretch),
                    )
                    .child(
                        view()
                            .absolute()
                            .left_0()
                            .top_0()
                            .w_full()
                            .h_full()
                            .border_1()
                            .border_color(rgba(0xff6a0099)),
                    ),
                );
            }
            canvas
        }
    }

    fn region(surface: &gdk::Surface, images: &[(ImageSrc, Rect)], active: Rect) {
        let area = Region::create();
        for (i, (_, rect)) in images.iter().enumerate() {
            let [x, y, w, h] = if i == 0 { active } else { *rect };
            let (l, t) = (x.round() as i32, y.round() as i32);
            if let Err(e) = area.union_rectangle(&RectangleInt::new(
                l,
                t,
                (x + w).round() as i32 - l,
                (y + h).round() as i32 - t,
            )) {
                eprintln!("input region: {e}");
                return;
            }
        }
        surface.set_input_region(Some(&area));
    }

    pub fn run() -> Result<()> {
        ensure!(
            std::env::var_os("XDG_RUNTIME_DIR")
                .is_some_and(|d| std::path::Path::new(&d).join("pin-p1-seat").is_file()),
            "run the private P1 harness"
        );
        gtk::init()?;
        let display = gdk::Display::default().context("display")?;
        let monitor = display
            .monitors()
            .item(0)
            .and_downcast::<gdk::Monitor>()
            .context("monitor")?;
        ensure!(
            monitor.connector().as_deref() == Some("HEADLESS-1"),
            "expected private Sway"
        );
        let css = gtk::CssProvider::new();
        css.load_from_string("window.p1,window.p1 .nsh-dark,window.p1 .nsh-light { background:transparent;box-shadow:none; }");
        gtk::style_context_add_provider_for_display(
            &display,
            &css,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
        );
        let win = gtk::Window::builder().decorated(false).build();
        win.init_layer_shell();
        win.set_monitor(Some(&monitor));
        win.set_namespace(Some("pin-p1"));
        win.add_css_class("p1");
        win.set_layer(Layer::Overlay);
        win.set_exclusive_zone(-1);
        win.set_keyboard_mode(KeyboardMode::OnDemand);
        for edge in [Edge::Left, Edge::Top, Edge::Right, Edge::Bottom] {
            win.set_anchor(edge, true);
        }
        let bounds = monitor.geometry();
        win.set_default_size(bounds.width(), bounds.height());
        let scale = monitor.scale_factor() as u32;
        let mut images = Vec::new();
        for path in std::env::args().skip(1) {
            let bytes = std::fs::read(&path)?;
            let i = images.len() as i32 - 1;
            let rect = if i < 0 {
                START
            } else {
                [
                    (90 + i % 3 * 580) as f32,
                    (410 + i / 3 * 220) as f32,
                    320.,
                    200.,
                ]
            };
            ensure!(
                bytes.len() == (320 * 200 * 4 * scale * scale) as usize,
                "wrong raster size"
            );
            images.push((ImageSrc::rgba(320 * scale, 200 * scale, bytes), rect));
        }
        ensure!(!images.is_empty(), "missing fixture");
        let images = Arc::new(images);
        let (tx, rx) = async_channel::bounded(1);
        let fixture = Fixture {
            images: images.clone(),
            updates: Some(rx),
        };
        let app = AppView::new(Default::default());
        win.set_child(Some(&app.widget()));
        app.load(App::Rust(Root::new::<Board>(move || fixture.clone())));
        let current = Rc::new(Cell::new(START));
        let init = images.clone();
        win.connect_map(move |win| {
            if let Some(surface) = win.surface() {
                region(&surface, &init, START)
            }
        });
        let pos = current.clone();
        let window = win.downgrade();
        let update = move |rect: Rect| {
            if let Some(surface) = window.upgrade().and_then(|win| win.surface()) {
                region(&surface, &images, rect);
                pos.set(rect);
                if let Err(e) = tx.force_send(rect) {
                    eprintln!("pin geometry: {e}");
                }
            }
        };
        let pointer = gtk::EventControllerLegacy::new();
        pointer.set_propagation_phase(gtk::PropagationPhase::Capture);
        let mut_anchor = Cell::new(None);
        let cursor = Cell::new((0., 0.));
        pointer.connect_event(move |_, event| {
            use gdk::EventType::*;
            if let Some((x, y)) = event.position() {
                cursor.set((x as f32, y as f32));
            }
            let (x, y) = cursor.get();
            let [l, t, w, h] = current.get();
            let inside = x >= l && x < l + w && y >= t && y < t + h;
            match event.event_type() {
                ButtonPress => {
                    eprintln!("press {x} {y}");
                    if inside {
                        mut_anchor.set(Some((x - l, y - t)));
                    }
                }
                MotionNotify | ButtonRelease => {
                    if let Some((a, b)) = mut_anchor.get() {
                        update([x - a, y - b, w, h]);
                    }
                    if event.event_type() == ButtonRelease {
                        mut_anchor.set(None);
                    }
                }
                Scroll if inside => {
                    if let Some(scroll) = event.downcast_ref::<gdk::ScrollEvent>() {
                        let lines = -scroll.deltas().1 as f32;
                        let nw = (w * 1.12f32.powf(lines)).clamp(16., 32000.);
                        let factor = nw / w;
                        if nw != w {
                            update([x - (x - l) * factor, y - (y - t) * factor, nw, nw * 0.625]);
                        }
                        eprintln!("zoom {nw}");
                    }
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        win.add_controller(pointer);
        win.present();
        glib::MainLoop::new(None, false).run();
        Ok(())
    }
}

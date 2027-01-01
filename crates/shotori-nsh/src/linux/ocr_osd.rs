//! Non-interactive feedback shared by capture and pin recognition.
use super::*;
use geometry::{Bounds, Pixels};
use std::{f64::consts::TAU, time::Instant};

type Rect = Bounds<Pixels>;

pub(crate) fn recognize(output: &str, rgba: Vec<u8>, w: u32, h: u32) -> Result<String> {
    let _progress = Progress::show(output, None);
    let task = gtk::gio::spawn_blocking(move || ocr_service::run_ocr(&rgba, w, h));
    glib::MainContext::default()
        .block_on(task)
        .map_err(|_| anyhow::anyhow!("OCR worker panicked"))?
}

// The pin worker already runs off the UI thread. Dropping the sole sender
// closes the HUD on every exit path, even if inference fails or unwinds.
pub(crate) fn pin_progress(output: String, rect: Rect) -> async_channel::Sender<()> {
    let (tx, rx) = async_channel::bounded(1);
    glib::idle_add_once(move || {
        if !rx.is_closed() {
            let progress = Progress::show(&output, Some(rect));
            glib::MainContext::default().spawn_local(async move {
                let _ = rx.recv().await;
                drop(progress);
            });
        }
    });
    tx
}

struct Progress(gtk::Window);

impl Drop for Progress {
    fn drop(&mut self) {
        self.0.destroy();
    }
}

impl Progress {
    fn show(output: &str, pin: Option<Rect>) -> Option<Self> {
        let monitor = scroll_monitor(output).ok()?;
        let win = gtk::Window::builder()
            .decorated(false)
            .resizable(false)
            .focusable(false)
            .build();
        win.init_layer_shell();
        win.set_namespace(Some("shotori-ocr-osd"));
        win.set_monitor(Some(&monitor));
        win.set_layer(Layer::Overlay);
        win.set_keyboard_mode(KeyboardMode::None);
        win.set_anchor(Edge::Top, true);
        let theme = ui::theme::c();
        let css = gtk::CssProvider::new();
        css.load_from_string(&format!(
            "window {{ background: #{:08x}; color: #{:08x}; border: 1px solid #{:08x};
             border-radius: 999px; padding: 7px 16px; font-size: 13px; font-weight: 500;
             box-shadow: none; }}",
            theme.capsule_sheet_surface(),
            theme.toolbar_text,
            theme.capsule_border()
        ));
        #[allow(deprecated)]
        win.style_context()
            .add_provider(&css, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 9);
        row.append(&spinner(theme));
        row.append(&gtk::Label::new(Some(&i18n::t!("ocr.running"))));
        win.set_child(Some(&row));
        if let Some(rect) = pin {
            let screen = monitor.geometry();
            let (_, size) = win.preferred_size();
            let (x, y) = model::pin::popup_origin(
                (screen.width(), screen.height()),
                model::pin::input_rect(rect),
                None,
                (size.width(), size.height()),
            );
            win.set_exclusive_zone(-1);
            win.set_anchor(Edge::Left, true);
            win.set_margin(Edge::Left, x);
            win.set_margin(Edge::Top, y);
        } else {
            win.set_exclusive_zone(0);
            win.set_margin(Edge::Top, 14);
        }
        win.connect_realize(|win| {
            if let Some(surface) = win.surface() {
                surface.set_input_region(Some(&gtk::cairo::Region::create()));
            }
        });
        win.present();
        Some(Self(win))
    }
}

fn spinner(theme: ui::theme::Theme) -> gtk::DrawingArea {
    let dot = gtk::DrawingArea::new();
    dot.set_size_request(19, 19);
    let animate = !model::settings::current().capture().reduce_motion
        && dot.settings().is_gtk_enable_animations();
    let start = Instant::now();
    dot.set_draw_func(move |_, ctx, w, h| {
        ctx.translate(w as f64 / 2., h as f64 / 2.);
        super::scroll_frame::color(ctx, theme.capsule_border());
        ctx.set_line_width(1.);
        ctx.arc(0., 0., 7., 0., TAU);
        let _ = ctx.stroke();
        let angle = if animate {
            start.elapsed().as_secs_f64() * TAU / 0.9
        } else {
            0.
        };
        super::scroll_frame::color(ctx, theme.accent);
        ctx.arc(7. * angle.sin(), -7. * angle.cos(), 2., 0., TAU);
        let _ = ctx.fill();
    });
    if animate {
        dot.add_tick_callback(|area, _| {
            area.queue_draw();
            glib::ControlFlow::Continue
        });
    }
    dot
}

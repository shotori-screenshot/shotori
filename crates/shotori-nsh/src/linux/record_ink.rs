//! Screen-anchored marks on the compositor overlay. Only annotation pixels
//! enter system memory. Never read back a desktop frame for the ink layer.
use super::*;
use crate::record::Controller;
use annotation::{Annotations, HighlightBlend, ShapeKind};
use anyhow::Context as _;
use geometry::{Bounds, Pixels, point, px, size};
use gtk::{
    cairo::Context,
    gdk_pixbuf::{Colorspace, Pixbuf},
};
use model::session::ScrollRect;
use std::time::{Duration, Instant};

const FADE: Duration = Duration::from_millis(850);

#[derive(Default)]
pub(crate) struct Ink {
    marks: Annotations,
    laser: bool,
    dot: Option<(f64, f64, Option<Instant>)>,
    pub menu: bool,
    text: String,
    cache: Vec<(Pixbuf, f64, f64)>,
}

pub(super) fn bounds(r: ScrollRect) -> Bounds<Pixels> {
    Bounds::new(
        point(px(r.x as f32), px(r.y as f32)),
        size(px(r.width as f32), px(r.height as f32)),
    )
}

impl Ink {
    pub fn drawing(&self) -> bool {
        self.laser || self.marks.tool().is_some()
    }

    fn select(&mut self, tool: Option<ShapeKind>, laser: bool) {
        if let Some(k) = tool.or(self.marks.tool()) {
            self.marks.toggle(k);
        }
        self.laser = laser && !self.laser;
        self.dot = None;
        self.menu = false;
    }

    pub(super) fn press(&mut self, r: ScrollRect, x: f64, y: f64) {
        let p = point(px(x as f32), px(y as f32));
        let area = bounds(r);
        if !area.contains(&p) {
            return;
        }
        if self.laser {
            self.dot = Some((x, y, None));
        } else if self.marks.tool() == Some(ShapeKind::Text) {
            let w = (area.right() - p.x).min(px(self.marks.text_size()
                * self.text.chars().count() as f32
                + 12.));
            let h = (area.bottom() - p.y).min(px(self.marks.text_size() * 1.6));
            self.marks
                .preview_text(Bounds::new(p, size(w, h)), self.text.clone());
            self.marks.finish_text_edit(true);
        } else {
            self.marks
                .set_highlighter_blend(HighlightBlend::Translucent);
            self.marks.begin(p, area, false);
        }
    }

    pub(super) fn motion(&mut self, r: ScrollRect, x: f64, y: f64, end: bool) {
        if self.laser {
            self.dot = Some((x, y, end.then(Instant::now)));
        } else if self.marks.is_pressed() {
            self.marks
                .drag_to(point(px(x as f32), px(y as f32)), bounds(r), false);
            if end {
                self.marks.end();
            }
        }
    }

    pub fn fade(&mut self, now: Instant) -> bool {
        let Some((_, _, Some(start))) = self.dot else {
            return false;
        };
        if now.duration_since(start) >= FADE {
            self.dot = None;
        }
        true
    }

    fn sprite(shape: &annotation::Shape) -> Option<(Pixbuf, f64, f64)> {
        let layer = Annotations::bake_source_over_layer(&[shape], 1.)?;
        let image = Pixbuf::from_bytes(
            &glib::Bytes::from_owned(layer.rgba),
            Colorspace::Rgb,
            true,
            8,
            layer.width as i32,
            layer.height as i32,
            layer.width as i32 * 4,
        );
        Some((
            image,
            f32::from(layer.bounds.left()) as f64,
            f32::from(layer.bounds.top()) as f64,
        ))
    }

    pub fn paint(&mut self, ctx: &Context, r: ScrollRect) -> Result<()> {
        ctx.save()?;
        ctx.rectangle(r.x.into(), r.y.into(), r.width.into(), r.height.into());
        ctx.clip();
        for shape in self.marks.committed().iter().skip(self.cache.len()) {
            self.cache
                .push(Self::sprite(shape).context("unsupported live annotation")?);
        }
        let draft = self.marks.draft_shape().and_then(Self::sprite);
        for (image, x, y) in self.cache.iter().chain(draft.iter()) {
            ctx.set_source_pixbuf(image, *x, *y);
            ctx.paint()?;
        }
        if let Some((x, y, released)) = self.dot {
            let alpha = released.map_or(1., |t| {
                (1. - t.elapsed().as_secs_f64() / FADE.as_secs_f64()).max(0.)
            });
            let glow = gtk::cairo::RadialGradient::new(x, y, 0., x, y, 22.);
            for (radius, g, b, a) in [
                (0., 1., 1., 1.),
                (0.12, 1., 1., 1.),
                (0.21, 0., 0., 1.),
                (0.45, 0., 0., 0.45),
                (1., 0., 0., 0.),
            ] {
                glow.add_color_stop_rgba(radius, 1., g, b, a * alpha);
            }
            ctx.set_source(&glow)?;
            ctx.paint()?;
        }
        ctx.restore()?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Action {
    Pointer,
    Laser,
    Tool(ShapeKind),
    Undo,
    Redo,
    Clear,
    Color,
    Size(bool),
}

impl Ink {
    fn apply(&mut self, action: Action) {
        match action {
            Action::Pointer => self.select(None, false),
            Action::Laser => self.select(None, true),
            Action::Tool(k) => self.select(Some(k), false),
            Action::Undo => {
                self.marks.undo();
            }
            Action::Redo => {
                self.marks.redo();
            }
            Action::Clear => {
                self.marks.clear_all();
                self.dot = None;
            }
            Action::Color => self
                .marks
                .set_color((self.marks.color_index() + 1) % self.marks.palette().len()),
            Action::Size(up) => {
                self.marks.step_size(up);
            }
        }
        if matches!(action, Action::Undo | Action::Redo | Action::Clear) {
            self.cache.clear();
        }
    }
}

pub(super) fn palette(
    state: Rc<RefCell<Controller>>,
    frame: &gtk::Window,
    hud: &gtk::Window,
) -> gtk::Window {
    use Action::*;
    use ShapeKind::*;
    let win = gtk::Window::builder().decorated(false).build();
    win.init_layer_shell();
    win.set_namespace(Some("shotori-record-ink"));
    win.set_monitor(hud.monitor().as_ref());
    // Keep the palette on the opposite edge from stop and pause.
    let deck = hud.downgrade();
    win.connect_show(move |win| {
        if let Some(hud) = deck.upgrade()
            && let Some(monitor) = hud.monitor()
        {
            let top = hud.margin(Edge::Top) >= monitor.geometry().height() / 2;
            win.set_anchor(Edge::Top, top);
            win.set_anchor(Edge::Bottom, !top);
        }
    });
    win.set_layer(Layer::Overlay);
    win.set_exclusive_zone(-1);
    win.set_keyboard_mode(KeyboardMode::None);
    let grid = gtk::Grid::builder()
        .column_spacing(3)
        .row_spacing(3)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    let entry = gtk::Entry::builder()
        .placeholder_text(i18n::t!("record.hud.place_text").as_ref())
        .max_length(120)
        .build();
    entry.set_visible(false);
    grid.attach(&entry, 0, 6, 3, 1);
    let session = state.clone();
    let window = win.downgrade();
    let border = frame.downgrade();
    entry.connect_activate(move |entry| {
        if let (Some(win), Some(frame)) = (window.upgrade(), border.upgrade()) {
            let mut s = session.borrow_mut();
            s.ink.text = entry.text().to_string();
            if !s.ink.text.trim().is_empty() {
                s.ink.apply(Tool(Text));
                record_frame::refresh(&frame, None, &s);
            }
            entry.set_visible(false);
            win.set_keyboard_mode(KeyboardMode::None);
        }
    });
    let swatch = gtk::DrawingArea::builder()
        .content_width(18)
        .content_height(16)
        .build();
    let session = state.clone();
    swatch.set_draw_func(move |_, ctx, _, _| {
        scroll_frame::color(ctx, session.borrow().ink.marks.color().0);
        if let Err(e) = ctx.paint() {
            eprintln!("[shotori] recording swatch: {e}");
        }
    });
    let value = gtk::Label::new(None);
    grid.attach(&value, 1, 5, 1, 1);
    for (index, (key, action)) in [
        ("toolbar.select", Pointer),
        ("record.hud.laser", Laser),
        ("toolbar.pencil", Tool(Pencil)),
        ("toolbar.arrow", Tool(Arrow)),
        ("toolbar.rectangle", Tool(Rectangle)),
        ("toolbar.ellipse", Tool(Ellipse)),
        ("toolbar.line", Tool(Line)),
        ("toolbar.highlighter", Tool(Highlighter)),
        ("toolbar.number", Tool(Number)),
        ("toolbar.text", Tool(Text)),
        ("settings.keys_page.undo", Undo),
        ("settings.keys_page.redo", Redo),
        ("toolbar.clear", Clear),
        ("toolbar.color_grid", Color),
        ("toolbar.line_width", Size(false)),
        ("toolbar.line_width", Size(true)),
    ]
    .into_iter()
    .enumerate()
    {
        let label = i18n::t!(key);
        let button = gtk::Button::with_label(&label);
        if matches!(action, Color) {
            button.set_child(Some(&swatch));
            button.set_tooltip_text(Some(&label));
        }
        if let Size(up) = action {
            button.set_label(if up { "+" } else { "−" });
            button.set_tooltip_text(Some(&label));
        }
        let (col, row) = match index {
            14 => (0, 5),
            15 => (2, 5),
            _ => (index as i32 % 3, index as i32 / 3),
        };
        grid.attach(&button, col, row, 1, 1);
        let session = state.clone();
        let window = win.downgrade();
        let border = frame.downgrade();
        let entry = entry.clone();
        let swatch = swatch.clone();
        let value = value.clone();
        button.connect_clicked(move |_| {
            let (Some(win), Some(frame)) = (window.upgrade(), border.upgrade()) else {
                return;
            };
            let mut s = session.borrow_mut();
            if matches!(action, Tool(Text)) && s.ink.marks.tool() != Some(Text) {
                win.set_keyboard_mode(KeyboardMode::OnDemand);
                entry.set_visible(true);
                entry.grab_focus();
                return;
            }
            entry.set_visible(false);
            win.set_keyboard_mode(KeyboardMode::None);
            s.ink.apply(action);
            value.set_text(&format!("{:.0}", s.ink.marks.tool_size()));
            swatch.queue_draw();
            record_frame::refresh(&frame, None, &s);
        });
    }
    let session = state;
    win.connect_show(move |_| {
        value.set_text(&format!("{:.0}", session.borrow().ink.marks.tool_size()));
        swatch.queue_draw();
    });
    win.connect_hide(move |win| {
        entry.set_visible(false);
        win.set_keyboard_mode(KeyboardMode::None);
    });
    win.set_child(Some(&grid));
    win
}

#[cfg(test)]
mod tests {
    use super::*;
    const AREA: ScrollRect = ScrollRect {
        x: 20,
        y: 30,
        width: 320,
        height: 190,
    };
    #[test]
    fn laser_expires_and_restores_click_through() {
        let mut ink = Ink::default();
        assert!(!ink.drawing());
        ink.apply(Action::Laser);
        ink.press(AREA, 45., 62.);
        assert!(!ink.fade(Instant::now()));
        ink.motion(AREA, 65., 72., true);
        assert!(ink.fade(Instant::now() + FADE));
        assert!(!ink.fade(Instant::now() + FADE));
        ink.apply(Action::Laser);
        assert!(!ink.drawing());
    }
    #[test]
    fn marks_can_be_baked_cleared_and_recovered() {
        use ShapeKind::*;
        let mut ink = Ink::default();
        for kind in [
            Pencil,
            Arrow,
            Rectangle,
            Ellipse,
            Line,
            Highlighter,
            Number,
            Text,
        ] {
            ink.text = "Hello".into();
            ink.apply(Action::Tool(kind));
            ink.press(AREA, 55., 65.);
            ink.motion(AREA, 88., 100., false);
            ink.motion(AREA, 110., 118., true);
            let shape = ink.marks.committed().last().unwrap();
            assert_eq!(shape.kind, kind);
            assert!(Annotations::bake_source_over_layer(&[shape], 1.).is_some());
        }
        ink.apply(Action::Clear);
        assert!(ink.marks.committed().is_empty());
        ink.apply(Action::Undo);
        assert_eq!(ink.marks.committed().len(), 8);
        ink.apply(Action::Redo);
        assert!(ink.marks.committed().is_empty());
        ink.apply(Action::Tool(Text));
        assert!(!ink.drawing());
    }
}

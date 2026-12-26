//! A non-activating layer follows the workspace, with no keyboard grab.
//! Destroy it on GTK's connection before starting another screencopy.
use super::*;
use crate::collage::{
    self, Action, DETAIL_GAP, FOOTER, Frame, GRIP_WIDTH, MARGIN, ROW, Request, Strip,
};

const COMPACT: i32 = FOOTER + 2 * MARGIN;
const EXPANDED: i32 = COMPACT + 360;

#[derive(Clone, Copy)]
struct Placement {
    screen: (i32, i32),
    size: (i32, i32),
    expanded: bool,
    x: i32,
    bottom: i32,
}

impl Placement {
    fn at(mut self, x: i32, bottom: i32) -> Self {
        let height = if self.expanded {
            self.size.1
        } else {
            COMPACT.min(self.size.1)
        };
        self.x = x.clamp(0, self.screen.0 - self.size.0);
        self.bottom = bottom.clamp(height, self.screen.1);
        self
    }

    fn regions(self) -> impl Iterator<Item = gtk::cairo::RectangleInt> {
        let y = self.bottom - MARGIN - FOOTER;
        let top = self.bottom - self.size.1 + MARGIN;
        let width = self.size.0 - 2 * MARGIN;
        [
            (y, FOOTER),
            (
                top,
                if self.expanded {
                    y - DETAIL_GAP - top
                } else {
                    0
                },
            ),
        ]
        .into_iter()
        .filter(move |(_, h)| *h > 0 && width > 0)
        .map(move |(y, h)| gtk::cairo::RectangleInt::new(self.x + MARGIN, y, width, h))
    }

    fn apply(self, win: &gtk::Window, layer: &gtk::Fixed, widget: &gtk::Widget) {
        // The invisible detail can extend above the screen in compact mode.
        // Only the visible panels take input, including during a reversal.
        layer.move_(widget, self.x.into(), (self.bottom - self.size.1).into());
        if let Some(surface) = win.surface() {
            let regions: Vec<_> = self.regions().collect();
            surface.set_input_region(Some(&gtk::cairo::Region::create_rectangles(&regions)));
        }
    }
}

// A moving layer can receive several local motions against the same old
// origin before a margin change reaches the compositor. Accumulating those
// deltas sent a 162 px drag all the way to the screen edge. Keep the grab
// stationary in output space and move only the embedded control.
fn attach_grip(
    window: &gtk::Window,
    widget: gtk::Widget,
    layer: gtk::Fixed,
    current: Rc<Cell<Placement>>,
) {
    let drag = gtk::EventControllerLegacy::new();
    drag.set_propagation_phase(gtk::PropagationPhase::Capture);
    let origin = Cell::new(None);
    let weak = window.downgrade();
    drag.connect_event(move |_, event| {
        let Some(win) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        let left = event
            .downcast_ref::<gdk::ButtonEvent>()
            .is_some_and(|e| e.button() == 1);
        let Some((x, y)) = event.position() else {
            return glib::Propagation::Proceed;
        };
        let (x, y) = (x.round() as i32, y.round() as i32);
        let pos = current.get();
        let pad = MARGIN * 2 + 1;
        if left
            && event.event_type() == gdk::EventType::ButtonPress
            && (pad..pad + GRIP_WIDTH).contains(&(x - pos.x))
            && (pos.bottom - pad - ROW..pos.bottom - pad).contains(&y)
        {
            origin.set(Some((x - pos.x, y - pos.bottom)));
            return glib::Propagation::Stop;
        }
        let released = left && event.event_type() == gdk::EventType::ButtonRelease;
        if let Some((dx, dy)) = origin.get()
            && (released || event.event_type() == gdk::EventType::MotionNotify)
        {
            if released {
                origin.set(None);
            }
            if released || event.time() != gdk::CURRENT_TIME {
                let next = pos.at(x - dx, y - dy);
                next.apply(&win, &layer, &widget);
                current.set(next);
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(drag);
}

pub(crate) fn show(strip: &mut Strip) -> Result<Request> {
    install_floating_css()?;
    let display = gdk::Display::default().context("no display")?;
    let mut enter = true;
    loop {
        let monitors = display.monitors();
        let Some(monitor) = monitors
            .iter::<gdk::Monitor>()
            .flatten()
            .find(|m| m.is_valid() && m.connector().as_deref() == Some(strip.output()))
            .or_else(|| {
                monitors
                    .iter::<gdk::Monitor>()
                    .flatten()
                    .find(|m| m.is_valid())
            })
        else {
            // A dock switch can briefly remove every output. Keep the
            // draft while GTK waits for the next display event.
            ensure!(!display.is_closed(), "display disconnected");
            glib::MainContext::default().iteration(true);
            continue;
        };
        let screen = (monitor.geometry().width(), monitor.geometry().height());
        let size = (screen.0.min(432), screen.1.min(EXPANDED));
        let win = gtk::Window::builder().decorated(false).build();
        win.init_layer_shell();
        win.set_namespace(Some("shotori-collage"));
        win.set_layer(Layer::Overlay);
        win.set_monitor(Some(&monitor));
        win.set_keyboard_mode(KeyboardMode::None);
        win.set_exclusive_zone(-1);
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            win.set_anchor(edge, true);
        }
        let (x, bottom) = strip
            .position
            .unwrap_or(((screen.0 - size.0) / 2, screen.1 - 40));
        win.add_css_class("shotori-collage");
        let (tx, actions) = async_channel::unbounded();
        let (frames, rx) = async_channel::bounded(1);
        let close = tx.clone();
        win.connect_close_request(move |_| {
            if let Err(error) = close.try_send(Action::Close) {
                eprintln!("[shotori] closing collage: {error}");
            }
            glib::Propagation::Stop
        });
        let app = AppView::new(Default::default());
        let position = Rc::new(Cell::new(
            Placement {
                screen,
                size,
                x,
                bottom,
                expanded: strip.expanded(),
            }
            .at(x, bottom),
        ));
        let widget = app.widget();
        widget.set_size_request(size.0, size.1);
        let layer = gtk::Fixed::new();
        layer.put(&widget, 0., 0.);
        win.set_child(Some(&layer));
        attach_grip(&win, widget.clone(), layer.clone(), position.clone());
        let mut frame = Frame::new(strip, size.0).first(enter);
        frames
            .try_send(frame.clone())
            .context("collage preview stopped")?;
        let remap = tx.clone();
        let refresh = move |_: &gdk::Monitor| {
            if let Err(error) = remap.try_send(Action::Remap) {
                eprintln!("[shotori] remapping collage: {error}");
            }
        };
        let invalidate = monitor.connect_invalidate(refresh.clone());
        let geometry = monitor.connect_geometry_notify(refresh);
        let shortcut = tx.downgrade();
        app.load(App::Rust(editor_root(collage::root(rx, tx))));
        win.present();
        enter = false;
        position.get().apply(&win, &layer, &widget);
        strip.arm_shortcut(shortcut.clone());
        let result: Result<Option<Request>> = glib::MainContext::default().block_on(async {
            while let Ok(action) = actions.recv().await {
                if matches!(action, Action::Remap) {
                    return Ok(None);
                }
                if let Some(request) = strip.apply(action) {
                    return Ok(Some(request));
                }
                if matches!(action, Action::Next) {
                    // Confirmation or the item limit rejected the gesture.
                    // The same mounted strip can handle a fresh press later.
                    strip.arm_shortcut(shortcut.clone());
                }
                let mut pos = position.get();
                if strip.expanded() != pos.expanded {
                    pos.expanded = strip.expanded();
                    pos = pos.at(pos.x, pos.bottom);
                    pos.apply(&win, &layer, &widget);
                    position.set(pos);
                }
                frame.update(strip, size.0, action);
                frames
                    .force_send(frame.clone())
                    .context("collage preview stopped")?;
            }
            anyhow::bail!("collage controls disconnected")
        });
        actions.close();
        monitor.disconnect(invalidate);
        monitor.disconnect(geometry);
        let pos = position.get();
        strip.position = Some((pos.x, pos.bottom));
        win.destroy();
        app.stop();
        display.sync();
        if let Some(request) = result? {
            return Ok(request);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(expanded: bool) -> Placement {
        Placement {
            screen: (1280, 800),
            size: (432, EXPANDED),
            x: 424,
            bottom: 760,
            expanded,
        }
    }

    #[test]
    fn disclosure_keeps_grip_fixed_and_excludes_gap_and_hidden_content() {
        let closed = strip(false);
        let opened = strip(true);
        let footer = closed.regions().collect::<Vec<_>>();
        assert_eq!(footer.len(), 1);
        let panels = opened.regions().collect::<Vec<_>>();
        assert_eq!(panels.len(), 2);
        assert_eq!(panels[0], footer[0]);
        assert_eq!(
            panels[1].y() + panels[1].height() + DETAIL_GAP,
            panels[0].y()
        );
        assert_eq!(panels[0].y() + panels[0].height(), closed.bottom - MARGIN);
        assert_eq!(panels[1].y(), opened.bottom - EXPANDED + MARGIN);
    }

    #[test]
    fn compact_grip_reaches_top_and_only_visible_content_reclamps() {
        let compact = strip(false).at(-30, 10);
        assert_eq!((compact.x, compact.bottom), (0, COMPACT));
        let expanded = strip(true).at(compact.x, compact.bottom);
        assert_eq!(expanded.bottom, EXPANDED);
        let collapsed = strip(false).at(expanded.x, expanded.bottom);
        assert_eq!(collapsed.bottom, EXPANDED);
        let edge = collapsed.at(1450, 850);
        assert_eq!((edge.x, edge.bottom), (1280 - 432, 800));
    }
}

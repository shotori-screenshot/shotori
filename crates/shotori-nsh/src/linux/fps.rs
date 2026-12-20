//! Read completed presentation timestamps without requesting continuous redraws.
use super::{Rc, RefCell, Session, gtk};
use gtk::prelude::*;
use ui::toolbar;

#[derive(Default)]
struct Samples {
    last: Option<i64>,
    gaps: Vec<i64>,
    span: i64,
}

impl Samples {
    fn push(&mut self, time: i64) -> Option<(f64, f64, f64)> {
        if time <= self.last.unwrap_or(0) {
            return None;
        }
        let gap = time - self.last.replace(time)?;
        if gap > 500_000 {
            self.gaps.clear();
            self.span = 0;
            return None;
        }
        self.gaps.push(gap);
        self.span += gap;
        let span = self.span;
        if span < 500_000 {
            return None;
        }
        self.gaps.sort_unstable();
        let n = self.gaps.len();
        let percentile = |p: usize| self.gaps[(n * p).div_ceil(100) - 1] as f64 / 1000.;
        let stats = (n as f64 * 1e6 / span as f64, percentile(95), percentile(99));
        self.gaps.clear();
        self.span = 0;
        Some(stats)
    }
}

pub(super) fn attach(win: &gtk::Window, content: &gtk::Widget, state: &Rc<RefCell<Session>>) {
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(content));
    let label = gtk::Label::builder()
        .can_target(false)
        .halign(gtk::Align::Start)
        .valign(gtk::Align::Start)
        .margin_start(12)
        .margin_top(12)
        .build();
    overlay.add_overlay(&label);
    win.set_child(Some(&overlay));
    let state = Rc::downgrade(state);
    win.connect_realize(move |win| {
        let Some(clock) = win.frame_clock() else {
            return;
        };
        let label = label.downgrade();
        let state = state.clone();
        let samples = RefCell::new(Samples::default());
        let next = std::cell::Cell::new(clock.frame_counter());
        let tool = std::cell::Cell::new(None);
        clock.connect_after_paint(move |clock| {
            let (Some(label), Some(session)) = (label.upgrade(), state.upgrade()) else {
                return;
            };
            let Ok(session) = session.try_borrow() else {
                return;
            };
            let marks = session.editor.annotations();
            let active = toolbar::BUTTONS
                .iter()
                .find(|m| toolbar::selected_state(m.button, marks));
            let current = active.map(|m| m.button);
            let mut samples = samples.borrow_mut();
            if tool.replace(current) != current {
                *samples = Samples::default();
                next.set(clock.frame_counter());
                label.set_text("");
            }
            for id in next.get().max(clock.history_start())..clock.frame_counter() {
                let Some(frame) = clock.timings(id) else {
                    continue;
                };
                if !frame.is_complete() {
                    continue;
                }
                next.set(id + 1);
                if let Some(stats) = samples.push(frame.presentation_time()) {
                    show(&label, active, stats);
                }
            }
        });
    });
}

fn show(
    label: &gtk::Label,
    active: Option<&toolbar::ButtonMeta>,
    (fps, p95, p99): (f64, f64, f64),
) {
    let name = active
        .map(|m| m.label())
        .unwrap_or_else(|| i18n::t!("diagnostics.selection"));
    let text = i18n::t!(
        "diagnostics.fps",
        tool = name,
        fps = format!("{fps:.1}"),
        p95 = format!("{p95:.1}"),
        p99 = format!("{p99:.1}")
    );
    label.set_markup(&format!(
        "<span background='#12202a' foreground='#85f3cf' font_family='monospace'>  {}  </span>",
        gtk::glib::markup_escape_text(&text)
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ignores_missing_feedback_duplicates_and_idle_time() {
        let mut s = Samples::default();
        for t in [
            0, 100, 100, 200, 1_000_000, 1_000_000, 0, 1_100_000, 1_200_000, 1_300_000, 1_400_000,
        ] {
            assert_eq!(s.push(t), None);
        }
        assert_eq!(s.push(1_500_000), Some((10., 100., 100.)));
    }
}

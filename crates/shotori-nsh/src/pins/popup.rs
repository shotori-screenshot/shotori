//! Shared pin panels. Native hosts own focus, placement and input regions.
use super::{Command, Pin, stepped_opacity};
use crate::{
    appearance::ink,
    canvas::Native,
    capsule::{self, ButtonStyle},
};
use Command::*;
use async_channel::{Receiver, Sender};
use nsh_core::{
    element::{NoEvent, Root},
    prelude::*,
};
use std::time::{Duration, Instant};
#[cfg(target_os = "macos")]
use ui::theme;

pub const LIFETIME: Duration = Duration::from_millis(1200);

pub struct Panel {
    pub size: (i32, i32),
    pub root: Root,
}

// Each concurrent pin OCR job holds one lease until inference returns.
// Native event loops observe the leases without queueing UI work from a worker.
#[cfg(any(not(target_os = "linux"), test))]
#[derive(Default)]
pub(crate) struct Recognition {
    jobs: std::sync::Arc<()>,
    failed: std::cell::Cell<bool>,
}

#[cfg(any(not(target_os = "linux"), test))]
impl Recognition {
    pub fn start(&self) -> std::sync::Arc<()> {
        self.jobs.clone()
    }

    pub fn update<W>(
        &self,
        slot: &mut Option<W>,
        hidden: bool,
        open: impl FnOnce() -> anyhow::Result<W>,
    ) {
        if hidden || std::sync::Arc::strong_count(&self.jobs) == 1 {
            self.failed.set(false);
            *slot = None;
        } else if slot.is_none() && !self.failed.get() {
            match open() {
                Ok(window) => *slot = Some(window),
                Err(e) => {
                    self.failed.set(true);
                    eprintln!("[shotori] pin OCR indicator: {e:#}");
                }
            }
        }
    }
}

#[cfg(any(not(target_os = "linux"), test))]
pub(crate) fn recognizing() -> Panel {
    let label = i18n::t!("ocr.running").into_owned();
    let width = label
        .chars()
        .map(|c| if c.is_ascii() { 8 } else { 13 })
        .sum::<i32>();
    Panel {
        size: ((width + 58).clamp(112, 360), 36),
        root: root(Contents::Recognizing(label)),
    }
}

#[derive(Clone)]
struct Actions {
    tx: Sender<Command>,
    zoom: u32,
    opacity: u8,
    collapsed: bool,
    gray: bool,
    invert: bool,
    #[cfg(target_os = "linux")]
    unlock: bool,
}
impl Actions {
    fn send(&self, cmd: Command) -> bool {
        if !matches!(cmd, Opacity(_)) {
            dismiss(&self.tx);
        }
        if let Err(e) = self.tx.try_send(cmd) {
            eprintln!("[shotori] pin menu: {e}");
            return false;
        }
        true
    }
}

pub fn dismiss(tx: &Sender<Command>) {
    if let Err(e) = tx.try_send(Menu(None)) {
        eprintln!("[shotori] dismiss pin menu: {e}");
    }
}

pub fn menu(pin: &Pin, size: (f32, f32), tx: &Sender<Command>, unlock: bool) -> Panel {
    let width = pin
        .collapsed
        .map_or(size.0, |saved| f32::from(saved.expanded_size.width));
    let data = Actions {
        tx: tx.clone(),
        zoom: (100. * width / f32::from(pin.rect.size.width).max(1.)).round() as u32,
        opacity: pin.opacity,
        collapsed: pin.collapsed.is_some(),
        gray: pin.gray,
        invert: pin.invert,
        #[cfg(target_os = "linux")]
        unlock,
    };
    Panel {
        size: (276, 292 + if unlock { 28 } else { 0 }),
        root: root(Contents::Commands(data)),
    }
}

/// Reuse the mounted surface during a wheel burst. Recreating a native
/// view for each notch flashes and races earlier hide timers.
pub struct Badge<T> {
    pub window: T,
    pub size: (i32, i32),
    tx: Sender<String>,
    until: Instant,
}
impl<T> Badge<T> {
    pub fn expired(&self) -> bool {
        Instant::now() >= self.until
    }
    pub fn show<E>(
        slot: &mut Option<Self>,
        label: String,
        open: impl FnOnce(Panel) -> Result<T, E>,
        reposition: impl FnOnce(&T, (i32, i32)) -> Result<(), E>,
    ) -> Result<(), E> {
        let size = if label.ends_with('%') {
            (80, 32)
        } else {
            ((label.chars().count() as i32 * 14 + 30).clamp(96, 360), 32)
        };
        let until = Instant::now() + LIFETIME;
        if let Some(active) = slot
            && active.size == size
            && active.tx.force_send(label.clone()).is_ok()
        {
            active.until = until;
            return reposition(&active.window, size);
        }
        let (tx, rx) = async_channel::bounded(1);
        let window = open(Panel {
            size,
            root: root(Contents::Notice(label, rx)),
        })?;
        *slot = Some(Self {
            window,
            tx,
            size,
            until,
        });
        Ok(())
    }
}

#[derive(Default, Clone)]
enum Contents {
    #[default]
    Empty,
    Commands(Actions),
    Notice(String, Receiver<String>),
    #[cfg(any(not(target_os = "linux"), test))]
    Recognizing(String),
}
impl PartialEq for Contents {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Commands(a), Self::Commands(b)) => a.tx.same_channel(&b.tx),
            (Self::Notice(_, a), Self::Notice(_, b)) => a.same_channel(b),
            #[cfg(any(not(target_os = "linux"), test))]
            (Self::Recognizing(a), Self::Recognizing(b)) => a == b,
            (Self::Empty, Self::Empty) => true,
            _ => false,
        }
    }
}
fn root(contents: Contents) -> Root {
    #[cfg(target_os = "macos")]
    crate::macos::refresh_appearance();
    Root::new::<Popup>(move || Native(contents.clone()))
}

fn entrance(notice: bool) -> MotionSpec {
    let duration = if notice {
        capsule::NOTICE_MS
    } else {
        capsule::POPUP_MS
    };
    MotionSpec::new(KeyframeTiming::new(duration)).track(
        MotionChannel::Scale,
        [Keyframe::new(0.97), Keyframe::new(1.)],
    )
}

struct Popup;
impl Component for Popup {
    type Props = Native<Contents>;
    type Event = NoEvent;
    fn view(Native(contents): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let notice = !matches!(contents, Contents::Commands(..));
        let panel = view()
            .flex_1()
            .rounded(px(if notice { 16. } else { 12. }))
            .border_1()
            .border_color(ink(|c| c.capsule_border()))
            .bg(ink(|c| c.capsule_sheet_surface()));
        #[cfg(target_os = "macos")]
        let panel = if theme::native_material() {
            panel
                .bg(move || rgba(crate::appearance::current().toolbar_bg).opacity(0.12))
                .border_color(rgba(0))
                .backdrop_blur(px(18.))
                .glass_effect(nsh_core::GlassEffect::Regular)
        } else {
            panel
        };
        #[cfg(windows)]
        let panel = panel.windows_backdrop(Some(nsh_core::WindowsBackdrop::default()));
        let panel = panel.when(capsule::enabled(), |v| {
            v.bind_motion(&motion().entering(entrance(notice)))
        });
        match contents {
            Contents::Empty => panel,
            #[cfg(any(not(target_os = "linux"), test))]
            Contents::Recognizing(label) => panel
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(9.))
                .child(
                    view()
                        .size(px(16.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(ink(|c| c.capsule_border()))
                        .items_center()
                        .when(capsule::enabled(), |v| v.animate_spin())
                        .child(view().size(px(4.)).rounded(px(2.)).bg(ink(|c| c.accent))),
                )
                .child(
                    text(label)
                        .text_size(px(13.))
                        .text_color(ink(|c| c.toolbar_text)),
                ),
            Contents::Notice(label, rx) => {
                let value = signal(label);
                spawn(async move {
                    while let Ok(s) = rx.recv().await {
                        value.set(s);
                    }
                });
                panel.items_center().justify_center().child(
                    text(move || value.get())
                        .text_size(px(capsule::LABEL))
                        .text_color(ink(|c| c.toolbar_text)),
                )
            }
            Contents::Commands(actions) => panel.child(scroll().flex_1().child(commands(actions))),
        }
    }
}

fn glyph(name: &str, style: ButtonStyle) -> impl IntoElement {
    let path = match name {
        "cw" => "M21 4v6h-6 M21 10a9 9 0 1 0 -2 8",
        "flip-h" => "M12 3v18 M8 6L2 18h6z M16 6l6 12h-6z",
        "flip-v" => "M3 12h18 M6 8L18 2v6z M6 16l12 6H6z",
        "collapse" => "M3 9h6V3 M15 3v6h6 M21 15h-6v6 M9 21v-6H3",
        "expand" => "M9 3H3v6 M15 3h6v6 M21 15v6h-6 M9 21H3v-6",
        "restore" => "M3 11l5-5 M3 11l5 5 M3 11h11q7 0 7 8",
        "history" => "M3 4v6h6 M3 10a9 9 0 1 1 2 8 M12 7v5l3 2",
        "paste" => "M8 5H5v16h14V5h-3 M8 3h8v4H8z M9 12h6 M9 16h4",
        _ => "",
    };
    let svg = if !path.is_empty() {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="24" height="24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></svg>"#
        )
    } else if name == "qr" {
        include_str!("../../../../assets/icons/lucide/scan-qr-code.svg").into()
    } else {
        ui::toolbar::glyph(name).to_owned()
    };
    style.glyph(svg, 16.)
}

pub(crate) fn unlock_button() -> nsh_base::ButtonElement {
    let lock = ButtonStyle::Plain.glyph(ui::toolbar::glyph("lock"), 13.);
    capsule::button(
        i18n::t!("pin.menu.unlock").into_owned(),
        ButtonStyle::Plain,
        lock,
    )
    .size(px(super::CHIP as f32))
    .rounded(px(5.))
    .bg(ink(|c| c.capsule_sheet_surface()))
    .border_1()
    .border_color(ink(|c| c.capsule_border()))
    .cursor(Cursor::Pointer)
}

fn commands(a: Actions) -> impl IntoElement {
    let fg = ink(|c| c.toolbar_text);
    let opacity = signal(a.opacity);
    let tool = |cmd: Command, name: &str, key: &str, active: bool| {
        let sender = a.clone();
        let label = i18n::t!(key).into_owned();
        let style = if active {
            ButtonStyle::Solid { selected: true }
        } else {
            ButtonStyle::Plain
        };
        capsule::button(label.clone(), style, glyph(name, style))
            .size(px(28.))
            .tooltip(capsule::hint(label))
            .when(matches!(cmd, Collapse), |b| b.expanded(Some(!a.collapsed)))
            .disabled(move || {
                if let Opacity(delta) = cmd {
                    let current = opacity.get();
                    return stepped_opacity(current, delta) == current;
                }
                false
            })
            .on_press(move || {
                if sender.send(cmd)
                    && let Opacity(delta) = cmd
                {
                    opacity.update(|v| *v = stepped_opacity(*v, delta));
                }
            })
    };
    let mut strip = view().flex_row().justify_between();
    for (cmd, name, key, on) in [
        (Annotate, "pencil", "pin.menu.annotate", false),
        (RotateLeft, "rotate-ccw", "pin.menu.rotate_ccw", false),
        (RotateRight, "cw", "pin.menu.rotate_cw", false),
        (FlipH, "flip-h", "pin.menu.flip_h", false),
        (FlipV, "flip-v", "pin.menu.flip_v", false),
        (Gray, "blend", "pin.menu.grayscale", a.gray),
        (Invert, "contrast", "pin.menu.invert", a.invert),
        (
            Collapse,
            if a.collapsed { "expand" } else { "collapse" },
            if a.collapsed {
                "pin.menu.expand"
            } else {
                "pin.menu.collapse"
            },
            a.collapsed,
        ),
        (Ghost, "lock", "pin.menu.click_through", false),
    ] {
        strip = strip.child(tool(cmd, name, key, on));
    }
    let line = move || view().my(px(5.)).h(px(1.)).bg(ink(|c| c.capsule_border()));
    let reset = a.clone();
    let zoom = format!("{} · {}%", i18n::t!("pin.menu.reset_zoom"), a.zoom);
    let controls = view()
        .flex_row()
        .items_center()
        .child(
            capsule::button(
                zoom.clone(),
                ButtonStyle::Plain,
                text(zoom.clone())
                    .text_size(px(capsule::LABEL))
                    .text_color(fg)
                    .number_of_lines(1u32)
                    .text_overflow(nsh_core::EllipsizeMode::Middle),
            )
            .flex_1()
            .h(px(28.))
            .tooltip(capsule::hint(zoom))
            .on_press(move || {
                reset.send(Reset);
            }),
        )
        .child(view().w(px(1.)).h(px(16.)).bg(ink(|c| c.capsule_border())))
        .child(tool(
            Opacity(-10),
            "minus",
            "pin.menu.decrease_opacity",
            false,
        ))
        .child(
            view().w(px(46.)).items_center().child(
                text(move || format!("{}%", opacity.get()))
                    .text_size(px(capsule::LABEL))
                    .text_color(fg),
            ),
        )
        .child(tool(
            Opacity(10),
            "plus",
            "pin.menu.increase_opacity",
            false,
        ));
    let mut body = view()
        .p(px(8.))
        .child(strip)
        .child(line())
        .child(controls)
        .child(line());
    // Pin shortcuts are fixed; render their chord for this platform
    // (`⌘C` on macOS, `Ctrl+C` elsewhere).
    let row = |cmd: Command, name: &str, key: &str, hint: &str| {
        let sender = a.clone();
        let hint = if hint.is_empty() {
            String::new()
        } else {
            actions::pretty_keystroke(hint)
        };
        let label = i18n::t!(key).into_owned();
        // Keep labels and shortcut columns still while the glyph responds.
        capsule::button(
            label.clone(),
            ButtonStyle::Plain,
            glyph(name, ButtonStyle::Plain),
        )
        .h(px(28.))
        .flex_1()
        .flex_row()
        .justify_start()
        .px(px(8.))
        .gap(px(9.))
        .on_press(move || {
            sender.send(cmd);
        })
        .tooltip(capsule::hint(label.clone()))
        .child(
            text(label)
                .text_size(px(capsule::LABEL))
                .text_color(fg)
                .truncate()
                .flex_1(),
        )
        .child(
            text(hint)
                .text_size(px(capsule::HINT))
                .text_color(ink(|c| c.hint_text)),
        )
    };
    let ocr_hint = actions::factory_key("ocr").unwrap_or("ctrl-o");
    let qr_hint = actions::factory_key("qr").unwrap_or("ctrl-q");
    for (cmd, name, key, hint) in [
        (Copy, "copy", "toolbar.copy", "ctrl-c"),
        (Save, "save", "toolbar.save", "ctrl-s"),
        (Ocr, "scan-text", "pin.menu.ocr", ocr_hint),
        (Qr, "qr", "pin.menu.qr", qr_hint),
        (Paste, "paste", "pin.menu.paste", "ctrl-v"),
    ] {
        body = body.child(view().flex_row().child(row(cmd, name, key, hint)));
    }
    body = body.child(
        view()
            .flex_row()
            .child(row(
                History,
                "history",
                "pin.menu.history",
                super::history_chord(),
            ))
            .child(tool(Restore, "restore", "pin.menu.restore_closed", false)),
    );
    #[cfg(target_os = "linux")]
    if a.unlock {
        body = body.child(
            view()
                .flex_row()
                .child(row(Unlock, "lock", "pin.menu.unlock_all", "")),
        );
    }
    body.child(
        view()
            .flex_row()
            .child(row(Close, "x", "common.close", "escape")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opacity_keeps_the_menu_and_other_actions_release_input_first() {
        let (tx, rx) = async_channel::unbounded();
        let actions = Actions {
            tx,
            zoom: 5,
            opacity: 100,
            collapsed: false,
            gray: false,
            invert: false,
            #[cfg(target_os = "linux")]
            unlock: false,
        };
        assert!(actions.send(Opacity(-10)));
        assert!(actions.send(Opacity(-10)));
        assert!(actions.send(Reset));
        for _ in 0..2 {
            assert!(matches!(rx.try_recv(), Ok(Opacity(-10))));
        }
        assert!(matches!(rx.try_recv(), Ok(Menu(None))));
        assert!(matches!(rx.try_recv(), Ok(Reset)));
        assert!(rx.is_empty());
        drop(rx);
        assert!(!actions.send(Opacity(10)));
    }

    #[test]
    fn opacity_steps_stop_at_the_same_bounds_as_the_pin() {
        for (from, delta, to) in [
            (20, -10, 20),
            (25, -10, 20),
            (20, 10, 30),
            (100, 10, 100),
            (95, 10, 100),
            (100, -10, 90),
        ] {
            assert_eq!(stepped_opacity(from, delta), to);
        }
    }

    #[test]
    fn recognition_waits_for_setup_and_the_last_worker() {
        let jobs = Recognition::default();
        let mut slot = None;
        let first = jobs.start();
        let second = jobs.start();
        jobs.update(&mut slot, true, || panic!("setup"));
        jobs.update(&mut slot, false, || Ok(recognizing().size));
        assert_eq!(slot.unwrap().1, 36);
        drop(first);
        jobs.update(&mut slot, false, || panic!("reopened"));
        assert!(slot.is_some());
        drop(second);
        jobs.update(&mut slot, false, || panic!("finished"));
        assert!(slot.is_none());
    }

    #[test]
    fn repeated_percentages_update_the_existing_badge_and_extend_its_lifetime() {
        let (tx, rx) = async_channel::bounded(1);
        let mut slot = Some(Badge {
            window: (),
            size: (80, 32),
            tx,
            until: Instant::now(),
        });
        for label in ["80%", "100%"] {
            Badge::show(
                &mut slot,
                label.into(),
                |_| Err("unexpected remount"),
                |_, size| {
                    assert_eq!(size, (80, 32));
                    Ok(())
                },
            )
            .unwrap();
        }
        assert_eq!(rx.try_recv().as_deref(), Ok("100%"));
        assert!(!slot.unwrap().expired());
    }

    #[test]
    fn menu_and_notice_entrances_animate_only_the_chrome_scale() {
        use nsh_core::animation::{AnimationOp, Graph};
        let nodes = [2, 4, 6, 8, 10, 12, 14, 16, 18];
        let node = nodes[MotionChannel::Scale.index()];
        for (notice, duration) in [(true, capsule::NOTICE_MS), (false, capsule::POPUP_MS)] {
            let spec = entrance(notice);
            assert_eq!(spec.timing.duration_ms, duration);
            assert_eq!(
                spec.start_values().collect::<Vec<_>>(),
                [(MotionChannel::Scale, 0.97)]
            );
            for reduced in [false, true] {
                let mut graph = Graph::default();
                let mut finished = Vec::new();
                graph.apply(
                    AnimationOp::CreateValue { node, value: 0.97 },
                    &mut finished,
                );
                graph.apply(
                    AnimationOp::StartComposite {
                        animation: 20,
                        key: 22,
                        spec: spec.composite(&nodes, reduced),
                    },
                    &mut finished,
                );
                graph.tick(0., &mut finished);
                graph.tick(0.04, &mut finished);
                let middle = graph.value(node).unwrap();
                if reduced {
                    assert_eq!(middle, 1.);
                } else {
                    assert!(middle > 0.97 && middle < 1.);
                }
                graph.tick(0.13, &mut finished);
                assert_eq!(graph.value(node), Some(1.));
                assert!(!graph.is_animating());
            }
        }
    }
}

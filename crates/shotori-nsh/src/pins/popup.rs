//! Shared pin panels. Native hosts own focus, placement and input regions.
use super::{Command, Pin};
use crate::canvas::Native;
use Command::*;
use async_channel::{Receiver, Sender};
use nsh_core::{
    element::{ImageSrc, NoEvent, Root},
    prelude::*,
};
use std::time::{Duration, Instant};
use ui::theme::{self, Theme};

pub const LIFETIME: Duration = Duration::from_millis(1200);

pub struct Panel {
    pub size: (i32, i32),
    pub root: Root,
}

#[derive(Clone)]
struct Actions {
    tx: Sender<Command>,
    width: f32,
    height: f32,
    zoom: u32,
    opacity: u8,
    collapsed: bool,
    gray: bool,
    invert: bool,
    #[cfg(target_os = "linux")]
    unlock: bool,
}
impl Actions {
    fn send(&self, cmd: Command) {
        if !matches!(cmd, Opacity(_)) {
            dismiss(&self.tx);
        }
        if let Err(e) = self.tx.try_send(cmd) {
            eprintln!("[shotori] pin menu: {e}");
        }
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
        width: size.0,
        height: size.1,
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
}
impl PartialEq for Contents {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Commands(a), Self::Commands(b)) => a.tx.same_channel(&b.tx),
            (Self::Notice(_, a), Self::Notice(_, b)) => a.same_channel(b),
            (Self::Empty, Self::Empty) => true,
            _ => false,
        }
    }
}
fn root(contents: Contents) -> Root {
    // Resolve AppKit colors on the main thread before crossing into NSH.
    #[cfg(target_os = "macos")]
    let colors = crate::macos::popup_colors();
    #[cfg(not(target_os = "macos"))]
    let colors = None;
    Root::new::<Popup>(move || Native((contents.clone(), colors)))
}

struct Popup;
impl Component for Popup {
    type Props = Native<(Contents, Option<[u32; 5]>)>;
    type Event = NoEvent;
    fn view(Native((contents, colors)): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let c = if let Some([bg, fg, hint, accent, border]) = colors {
            Theme {
                toolbar_bg: bg,
                toolbar_text: fg,
                hint_text: hint,
                accent,
                toolbar_border: border,
                toolbar_hover: theme::alpha(fg, 28),
                toolbar_selected: theme::alpha(accent, 50),
                ..theme::c()
            }
        } else {
            theme::c()
        };
        let notice = matches!(contents, Contents::Notice(..));
        let panel = view()
            .flex_1()
            .rounded(px(if notice { 16. } else { 12. }))
            .border_1()
            .border_color(rgba(c.toolbar_border))
            .bg(rgba(c.toolbar_bg));
        #[cfg(target_os = "macos")]
        let panel = if colors.is_some() {
            panel
                .bg(rgba(c.toolbar_bg).opacity(0.77))
                .backdrop_blur(px(18.))
                .glass_effect(nsh_core::GlassEffect::Regular)
        } else {
            panel
        };
        #[cfg(windows)]
        let panel = panel.windows_backdrop(Some(nsh_core::WindowsBackdrop::default()));
        let animate = !reduce_motion() && !model::settings::current().capture().reduce_motion;
        let panel = if animate {
            let enter = motion().entering(
                MotionSpec::new(KeyframeTiming::new(if notice { 85. } else { 110. })).track(
                    MotionChannel::Scale,
                    [Keyframe::new(0.97), Keyframe::new(1.)],
                ),
            );
            panel.bind_motion(&enter)
        } else {
            panel
        };
        match contents {
            Contents::Empty => panel,
            Contents::Notice(label, rx) => {
                let value = signal(label);
                spawn(async move {
                    while let Ok(s) = rx.recv().await {
                        value.set(s);
                    }
                });
                panel.items_center().justify_center().child(
                    text(move || value.get())
                        .text_sm()
                        .text_color(rgba(c.toolbar_text)),
                )
            }
            Contents::Commands(actions) => {
                panel.child(scroll().flex_1().child(commands(actions, c, animate)))
            }
        }
    }
}

fn glyph(name: &str, color: u32) -> impl IntoElement {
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
    image(ImageSrc::svg_markup(
        &svg.replace("currentColor", &format!("#{:06x}", color >> 8)),
    ))
    .size(px(16.))
}

fn commands(a: Actions, c: Theme, animate: bool) -> impl IntoElement {
    let fg = rgba(c.toolbar_text);
    let hover = rgba(c.toolbar_hover);
    let opacity = signal(a.opacity);
    let button = move || {
        nsh_base::button()
            .h(px(28.))
            .rounded(px(6.))
            .items_center()
            .justify_center()
            .when(animate, |v| {
                v.transition_colors().duration(75_f32).ease_out()
            })
            .hover(move |v| v.bg(hover))
    };
    let tool = |cmd: Command, name: &str, key: &str, active: bool| {
        let sender = a.clone();
        let label = i18n::t!(key).into_owned();
        button()
            .w(px(28.))
            .accessibility_label(label.clone())
            .tooltip(
                view()
                    .p_2()
                    .rounded(px(6.))
                    .bg(rgba(c.toolbar_bg))
                    .child(text(label).text_xs().text_color(fg)),
            )
            .when(active, |s| s.bg(rgba(c.toolbar_selected)))
            .child(glyph(name, if active { c.accent } else { c.toolbar_text }))
            .on_press(move || {
                if let Opacity(d) = cmd {
                    opacity.update(|v| *v = (i16::from(*v) + d).clamp(20, 100) as u8);
                }
                sender.send(cmd);
            })
    };
    let mut strip = view().flex_row().justify_between();
    for (cmd, name, key, on) in [
        (
            Annotate(a.width, a.height),
            "pencil",
            "pin.menu.annotate",
            false,
        ),
        (RotateLeft, "rotate-ccw", "pin.menu.rotate_ccw", false),
        (RotateRight, "cw", "pin.menu.rotate_cw", false),
        (FlipH, "flip-h", "pin.menu.flip_h", false),
        (FlipV, "flip-v", "pin.menu.flip_v", false),
        (Gray, "blend", "pin.menu.grayscale", a.gray),
        (Invert, "contrast", "pin.menu.invert", a.invert),
        (
            Collapse,
            if a.collapsed { "expand" } else { "collapse" },
            "pin.menu.collapse",
            a.collapsed,
        ),
        (Ghost, "lock", "pin.menu.click_through", false),
    ] {
        strip = strip.child(tool(cmd, name, key, on));
    }
    let line = move || view().my(px(5.)).h(px(1.)).bg(rgba(c.toolbar_border));
    let reset = a.clone();
    let controls = view()
        .flex_row()
        .items_center()
        .child(
            button().flex_1().on_press(move || reset.send(Reset)).child(
                text(format!("{} · {}%", i18n::t!("pin.menu.reset_zoom"), a.zoom))
                    .text_sm()
                    .text_color(fg),
            ),
        )
        .child(view().w(px(1.)).h(px(16.)).bg(rgba(c.toolbar_border)))
        .child(tool(
            Opacity(-10),
            "minus",
            "pin.menu.decrease_opacity",
            false,
        ))
        .child(
            view().w(px(46.)).items_center().child(
                text(move || format!("{}%", opacity.get()))
                    .text_sm()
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
    let row = |cmd: Command, name: &str, key: &str, hint: &str| {
        let sender = a.clone();
        let hint = if cfg!(target_os = "macos") {
            hint.replace("Ctrl+", "⌘")
        } else {
            hint.to_owned()
        };
        button()
            .flex_1()
            .flex_row()
            .px(px(8.))
            .gap(px(9.))
            .on_press(move || sender.send(cmd))
            .child(glyph(name, c.toolbar_text))
            .child(text(i18n::t!(key).into_owned()).text_sm().text_color(fg))
            .child(view().flex_1())
            .child(text(hint).text_xs().text_color(rgba(c.hint_text)))
    };
    for (cmd, name, key, hint) in [
        (Copy, "copy", "toolbar.copy", "Ctrl+C"),
        (Save, "save", "toolbar.save", "Ctrl+S"),
        (Ocr, "scan-text", "pin.menu.ocr", "Ctrl+O"),
        (Qr, "qr", "pin.menu.qr", "Ctrl+Q"),
        (Paste, "paste", "pin.menu.paste", "Ctrl+V"),
    ] {
        body = body.child(view().flex_row().child(row(cmd, name, key, hint)));
    }
    body = body.child(
        view()
            .flex_row()
            .child(row(History, "history", "pin.menu.history", "Ctrl+H"))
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
            .child(row(Close, "x", "common.close", "Esc")),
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
            width: 24.,
            height: 15.,
            zoom: 5,
            opacity: 100,
            collapsed: false,
            gray: false,
            invert: false,
            #[cfg(target_os = "linux")]
            unlock: false,
        };
        actions.send(Opacity(-10));
        actions.send(Opacity(-10));
        actions.send(Reset);
        for _ in 0..2 {
            assert!(matches!(rx.try_recv(), Ok(Opacity(-10))));
        }
        assert!(matches!(rx.try_recv(), Ok(Menu(None))));
        assert!(matches!(rx.try_recv(), Ok(Reset)));
        assert!(rx.is_empty());
    }
}

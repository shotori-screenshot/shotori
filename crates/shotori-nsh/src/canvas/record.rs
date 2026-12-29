//! A fixed clock column keeps the transport in place during stats updates.
use super::{Native, live};
use crate::{capsule, record::FinishAction};
use model::placement::{BTN_GAP, BTN_SIZE, RECORD_FORMAT_W};
use nsh_core::{
    element::{NoEvent, Root},
    prelude::*,
};
use save_dialog::RecordingFormat;

#[derive(Clone, Debug, PartialEq)]
pub enum RecordHudUpdate {
    Controls {
        elapsed: String,
        paused: bool,
        format: RecordingFormat,
        failure: Option<String>,
        #[cfg(target_os = "linux")]
        menu_open: bool,
        #[cfg(target_os = "linux")]
        laser: bool,
        #[cfg(target_os = "linux")]
        reveal: u32,
    },
    Progress {
        label: String,
        fraction: Option<f32>,
    },
}

#[derive(Clone, Copy, Debug)]
pub enum RecordHudCmd {
    #[cfg(target_os = "linux")]
    ToggleLaser,
    TogglePause,
    #[cfg(target_os = "linux")]
    OpenFormatMenu,
    #[cfg(not(target_os = "linux"))]
    SelectFormat(RecordingFormat),
    Finish(FinishAction),
    Cancel,
}

#[derive(Clone, Default)]
struct RecordSub(
    Option<async_channel::Receiver<RecordHudUpdate>>,
    Option<async_channel::Sender<RecordHudCmd>>,
    i32,
    i32,
    RecordingFormat,
    Option<String>,
);
impl PartialEq for RecordSub {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.same_channel(b),
            (None, None) => true,
            _ => false,
        }
    }
}

pub fn record_bar(
    rx: async_channel::Receiver<RecordHudUpdate>,
    tx: async_channel::Sender<RecordHudCmd>,
    w: i32,
    h: i32,
    initial: RecordingFormat,
    failure: Option<String>,
) -> Root {
    Root::new::<RecordBar>(move || {
        Native(RecordSub(
            Some(rx.clone()),
            Some(tx.clone()),
            w,
            h,
            initial,
            failure.clone(),
        ))
    })
}

pub fn record_progress_bar(rx: async_channel::Receiver<RecordHudUpdate>, w: i32, h: i32) -> Root {
    Root::new::<RecordBar>(move || {
        Native(RecordSub(
            Some(rx.clone()),
            None,
            w,
            h,
            RecordingFormat::default(),
            None,
        ))
    })
}

#[cfg(not(target_os = "linux"))]
fn open_menu(
    selected: RecordingFormat,
    open: Signal<bool>,
    tx: &async_channel::Sender<RecordHudCmd>,
) {
    use model::placement::{RECORD_BAR_H, RECORD_FORMAT_X};
    use nsh_core::element::desktop::{MenuItem, popup_menu_at};
    let items = [RecordingFormat::Mp4, RecordingFormat::Gif]
        .into_iter()
        .map(|format| {
            let tx = tx.clone();
            MenuItem::new(crate::record::format_label(format))
                .checked(format == selected)
                .on_select(move || {
                    if let Err(error) = tx.try_send(RecordHudCmd::SelectFormat(format)) {
                        eprintln!("[shotori] record format: {error}");
                    }
                })
        })
        .collect();
    open.set(true);
    let closed = popup_menu_at(items, Point::new(px(RECORD_FORMAT_X), px(RECORD_BAR_H)));
    spawn(async move {
        closed.await;
        open.set(false);
    });
}

fn format_picker(
    selected: Signal<RecordingFormat>,
    open: Signal<bool>,
    tx: async_channel::Sender<RecordHudCmd>,
) -> impl IntoElement {
    use crate::record::format_label;
    let animate = capsule::enabled();
    let chevron = ui::toolbar::glyph("chevron-down");
    let content = view()
        .flex_row()
        .items_center()
        .gap(px(3.))
        .child(
            text(move || format_label(selected.get()))
                .text_size(px(capsule::LABEL))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(crate::appearance::ink(|c| c.toolbar_text)),
        )
        .child(
            capsule::ButtonStyle::Plain
                .glyph(chevron, 14.)
                .when(animate, |v| {
                    v.transition_transform()
                        .duration(capsule::ENTER_MS)
                        .ease_out()
                })
                .rotate(move || Radians(if open.get() { std::f32::consts::PI } else { 0. })),
        );
    capsule::pressable(animate, content)
        .accessibility_label(move || {
            Some(
                i18n::t!("record.hud.format", format = format_label(selected.get()))
                    .into_owned()
                    .into(),
            )
        })
        .expanded(move || Some(open.get()))
        .w(px(RECORD_FORMAT_W))
        .h(px(BTN_SIZE))
        .rounded(px(capsule::CONTROL_RADIUS))
        .bg(move || {
            rgba(if open.get() {
                crate::appearance::current().capsule_hover()
            } else {
                0
            })
        })
        .hover(move |s| s.bg(crate::appearance::ink(|c| c.capsule_hover())))
        .on_press(move || {
            if open.get_untracked() {
                return;
            }
            #[cfg(target_os = "linux")]
            if let Err(error) = tx.try_send(RecordHudCmd::OpenFormatMenu) {
                eprintln!("[shotori] record menu: {error}");
            }
            #[cfg(not(target_os = "linux"))]
            open_menu(selected.get_untracked(), open, &tx);
        })
}

struct RecordBar;
impl Component for RecordBar {
    type Props = Native<RecordSub>;
    type Event = NoEvent;

    fn view(
        Native(RecordSub(rx, tx, w, h, initial, failure)): Self::Props,
        _: Scope<NoEvent>,
    ) -> impl IntoElement {
        let in_progress = signal(tx.is_none());
        let failure = signal(failure);
        let elapsed = signal("00:00".to_owned());
        let paused = signal(false);
        let format = signal(initial);
        let menu = signal(false);
        #[cfg(target_os = "linux")]
        let laser = signal(false);
        let prog_label = signal(i18n::t!("record.hud.finalizing").into_owned());
        let prog_frac = signal::<Option<f32>>(None);

        let animate = capsule::enabled();
        #[cfg(target_os = "linux")]
        let visibility = animated_value(1.);
        if let Some(rx) = rx {
            spawn(async move {
                #[cfg(target_os = "linux")]
                let mut last_reveal = 0;
                while let Ok(update) = rx.recv().await {
                    match update {
                        RecordHudUpdate::Controls {
                            elapsed: e,
                            paused: p,
                            format: value,
                            failure: message,
                            #[cfg(target_os = "linux")]
                            menu_open,
                            #[cfg(target_os = "linux")]
                                laser: enabled,
                            #[cfg(target_os = "linux")]
                            reveal,
                        } => {
                            in_progress.set(false);
                            failure.set(message);
                            elapsed.set(e);
                            paused.set(p);
                            format.set(value);
                            #[cfg(target_os = "linux")]
                            {
                                menu.set(menu_open);
                                laser.set(enabled);
                                if animate && reveal != last_reveal {
                                    last_reveal = reveal;
                                    visibility.set(0.35);
                                    visibility.timing(1., capsule::ENTER_MS, Easing::EASE);
                                }
                            }
                        }
                        RecordHudUpdate::Progress { label, fraction } => {
                            in_progress.set(true);
                            prog_label.set(label);
                            prog_frac.set(fraction);
                        }
                    }
                }
            });
        }

        let deck = live::surface()
            .w(px(w as f32))
            .h(px(h as f32))
            .child(dynamic(move || {
                let Some(tx) = tx.clone().filter(|_| !in_progress.get()) else {
                    return progress(w, prog_label, prog_frac).when(animate && tx.is_some(), |v| {
                        v.bind_motion(&motion().entering(capsule::enter()))
                    });
                };
                use live::Icon;
                let mut row = nsh_base::toolbar()
                    .flex_row()
                    .items_center()
                    .gap(px(BTN_GAP));
                let controls = live::Controls {
                    side: BTN_SIZE,
                    hint: None,
                };
                let command = |button: nsh_base::ButtonElement, command| {
                    let send = tx.clone();
                    button.on_press(move || {
                        if let Err(e) = send.try_send(command) {
                            eprintln!("[shotori] record command: {e}");
                        }
                    })
                };
                let message = failure.get();
                // Replace the clock and capture-only toggles. Keeping all
                // remaining commands right-aligned preserves their hit cells.
                if message.is_none() {
                    row = row.child(command(
                        controls.toggle(
                            paused,
                            Icon("pause", "record.hud.pause"),
                            Icon("play", "record.hud.resume"),
                        ),
                        RecordHudCmd::TogglePause,
                    ));
                    #[cfg(target_os = "linux")]
                    {
                        let icon = Icon("laser", "record.hud.laser");
                        row = row.child(command(
                            controls.toggle(laser, icon, icon),
                            RecordHudCmd::ToggleLaser,
                        ));
                    }
                }
                row = row.child(format_picker(format, menu, tx.clone()));
                for (icon, action) in [
                    (
                        Icon("save", "record.hud.save"),
                        RecordHudCmd::Finish(FinishAction::Save),
                    ),
                    (
                        Icon("copy", "record.hud.copy"),
                        RecordHudCmd::Finish(FinishAction::Copy),
                    ),
                    (Icon("x", "record.hud.cancel"), RecordHudCmd::Cancel),
                ] {
                    row = row.child(command(controls.command(icon), action));
                }
                let retry = message.is_some();
                let status = view()
                    .flex_1()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(4.));
                let status = if let Some(message) = message {
                    status.child(
                        text(message)
                            .truncate()
                            .text_size(px(capsule::LABEL))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::appearance::ink(|c| c.toolbar_text)),
                    )
                } else {
                    status
                        .child(
                            view()
                                .size(px(8.))
                                .rounded(px(4.))
                                .when(animate, |v| {
                                    v.transition_colors().duration(capsule::HOVER_MS).ease_out()
                                })
                                .bg(move || rgba(crate::record::phase_ink(paused.get()))),
                        )
                        .child(
                            text(move || elapsed.get())
                                .text_size(px(capsule::LABEL))
                                .text_color(crate::appearance::ink(|c| c.toolbar_text)),
                        )
                };
                view()
                    .w_full()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .px(px(5.))
                    .gap(px(BTN_GAP))
                    .when(animate && retry, |v| {
                        v.bind_motion(&motion().entering(capsule::enter()))
                    })
                    .child(status)
                    .child(row)
            }));
        #[cfg(target_os = "linux")]
        let deck = view().flex_1().bind_opacity(&visibility).child(deck);
        deck
    }
}

fn progress(
    w: i32,
    label: Signal<String>,
    fraction: Signal<Option<f32>>,
) -> nsh_core::element::View {
    let track = (w - 22).max(0) as f32;
    let animate = capsule::enabled();
    view()
        .w_full()
        .h_full()
        .px(px(10.))
        .py(px(5.))
        .justify_between()
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(4.))
                .child(
                    text(move || label.get())
                        .flex_1()
                        .truncate()
                        .text_size(px(capsule::LABEL))
                        .text_color(crate::appearance::ink(|c| c.toolbar_text)),
                )
                .child(
                    text(move || {
                        fraction
                            .get()
                            .map(|f| format!("{}%", (f.clamp(0., 1.) * 100.).round() as u32))
                            .unwrap_or_default()
                    })
                    .text_size(px(capsule::HINT))
                    .text_color(crate::appearance::ink(|c| c.toolbar_text)),
                ),
        )
        .child(
            view()
                .w(px(track))
                .h(px(4.))
                .rounded(px(2.))
                .bg(crate::appearance::ink(|c| c.capsule_border()))
                .overflow_hidden()
                .child(
                    view()
                        .h_full()
                        .rounded(px(2.))
                        .bg(crate::appearance::ink(|c| c.accent))
                        .w(move || px(fill_width(track, fraction.get().unwrap_or_default()))),
                )
                .child(when(
                    move || fraction.get().is_none(),
                    move || {
                        capsule::pending_segment(
                            view()
                                .absolute()
                                .left_0()
                                .top_0()
                                .h_full()
                                .rounded(px(2.))
                                .bg(crate::appearance::ink(|c| c.accent)),
                            track,
                            animate,
                        )
                    },
                )),
        )
}

fn fill_width(track: f32, value: f32) -> f32 {
    if value > 0. {
        (track * value).max(6.).min(track)
    } else {
        0.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_progress_is_bounded_and_never_simulates_a_nonzero_start() {
        let track = model::placement::RECORD_BAR_W - 22.;
        for (fraction, width) in [
            (-1., 0.),
            (0., 0.),
            (0.001, 6.),
            (0.5, track / 2.),
            (1.5, track),
        ] {
            assert_eq!(fill_width(track, fraction), width);
        }
        assert_eq!(fill_width(1., 0.001), 1.);
        assert_eq!(fill_width(0., 1.), 0.);
    }
}

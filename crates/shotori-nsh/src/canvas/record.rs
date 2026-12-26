//! A fixed clock column keeps the transport in place during stats updates.
use super::{Native, live};
use crate::capsule;
use model::placement::BTN_GAP;
use nsh_core::{
    element::{NoEvent, Root},
    prelude::*,
};

#[derive(Clone, Debug, PartialEq)]
pub enum RecordHudUpdate {
    Recording {
        elapsed: String,
        paused: bool,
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
    Save,
    Copy,
    Cancel,
}

#[derive(Clone, Default)]
struct RecordSub(
    Option<async_channel::Receiver<RecordHudUpdate>>,
    Option<async_channel::Sender<RecordHudCmd>>,
    i32,
    i32,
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
) -> Root {
    Root::new::<RecordBar>(move || Native(RecordSub(Some(rx.clone()), Some(tx.clone()), w, h)))
}

pub fn record_progress_bar(rx: async_channel::Receiver<RecordHudUpdate>, w: i32, h: i32) -> Root {
    Root::new::<RecordBar>(move || Native(RecordSub(Some(rx.clone()), None, w, h)))
}

struct RecordBar;
impl Component for RecordBar {
    type Props = Native<RecordSub>;
    type Event = NoEvent;

    fn view(Native(RecordSub(rx, tx, w, h)): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let c = ui::theme::c();
        let in_progress = signal(tx.is_none());
        let elapsed = signal("00:00".to_owned());
        let paused = signal(false);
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
                        RecordHudUpdate::Recording {
                            elapsed: e,
                            paused: p,
                            #[cfg(target_os = "linux")]
                                laser: enabled,
                            #[cfg(target_os = "linux")]
                            reveal,
                        } => {
                            in_progress.set(false);
                            elapsed.set(e);
                            paused.set(p);
                            #[cfg(target_os = "linux")]
                            {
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
                use model::placement::BTN_SIZE;
                let mut row = nsh_base::toolbar()
                    .flex_row()
                    .items_center()
                    .gap(px(BTN_GAP));
                let controls = live::Controls {
                    side: BTN_SIZE,
                    hint: None,
                };
                let pause = controls.toggle(
                    paused,
                    Icon("pause", "record.hud.pause"),
                    Icon("play", "record.hud.resume"),
                );
                let actions = [
                    (pause, RecordHudCmd::TogglePause),
                    #[cfg(target_os = "linux")]
                    {
                        let icon = Icon("laser", "record.hud.laser");
                        (
                            controls.toggle(laser, icon, icon),
                            RecordHudCmd::ToggleLaser,
                        )
                    },
                    (
                        controls.command(Icon("save", "record.hud.save")),
                        RecordHudCmd::Save,
                    ),
                    (
                        controls.command(Icon("copy", "record.hud.copy")),
                        RecordHudCmd::Copy,
                    ),
                    (
                        controls.command(Icon("x", "record.hud.cancel")),
                        RecordHudCmd::Cancel,
                    ),
                ];
                for (button, command) in actions {
                    let send = tx.clone();
                    row = row.child(button.on_press(move || {
                        if let Err(e) = send.try_send(command) {
                            eprintln!("[shotori] record command: {e}");
                        }
                    }));
                }
                view()
                    .w_full()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .px(px(5.))
                    .gap(px(BTN_GAP))
                    .child(
                        view()
                            .flex_1()
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(4.))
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
                                    .text_color(rgba(c.toolbar_text)),
                            ),
                    )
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
    let c = ui::theme::c();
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
                        .text_color(rgba(c.toolbar_text)),
                )
                .child(
                    text(move || {
                        fraction
                            .get()
                            .map(|f| format!("{}%", (f.clamp(0., 1.) * 100.).round() as u32))
                            .unwrap_or_default()
                    })
                    .text_size(px(capsule::HINT))
                    .text_color(rgba(c.toolbar_text)),
                ),
        )
        .child(
            view()
                .w(px(track))
                .h(px(4.))
                .rounded(px(2.))
                .bg(rgba(c.capsule_border()))
                .overflow_hidden()
                .child(
                    view()
                        .h_full()
                        .rounded(px(2.))
                        .bg(rgba(c.accent))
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
                                .bg(rgba(c.accent)),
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
        for (fraction, width) in [(-1., 0.), (0., 0.), (0.001, 6.), (0.5, 113.), (1.5, 226.)] {
            assert_eq!(fill_width(226., fraction), width);
        }
        assert_eq!(fill_width(1., 0.001), 1.);
        assert_eq!(fill_width(0., 1.), 0.);
    }
}

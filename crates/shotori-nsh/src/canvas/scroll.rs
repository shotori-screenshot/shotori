//! The sample, rail and controls share a single measured preview well.
use super::{Native, live, preview};
use crate::capsule;
use model::placement::{BTN_GAP, BTN_SIZE};
use nsh_core::{
    element::{NoEvent, Root},
    prelude::*,
};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Update {
    camera: Camera,
    pub paused: bool,
    pub horizontal: bool,
    pub locked: bool,
    pub peeking: bool,
    pub status: String,
    pub image: Option<(u32, u32, Arc<Vec<u8>>)>,
    pub label: String,
}
#[derive(Clone, Copy, PartialEq, Default)]
struct Camera {
    ratio: f32,
    fraction: f32,
    viewport: Option<(u32, u32)>,
}
impl Update {
    pub fn scrollable(&self) -> bool {
        self.camera.fraction > 0. && self.camera.fraction < 1.
    }

    pub fn viewport(
        &mut self,
        peeking: bool,
        len: u32,
        top: u32,
        rows: u32,
        offset: Option<u32>,
        extent: u32,
    ) -> bool {
        let span = len.saturating_sub(rows);
        let camera = Camera {
            ratio: top.min(span) as f32 / span.max(1) as f32,
            fraction: rows.min(len) as f32 / len.max(1) as f32,
            viewport: offset.map(|o| (o, extent)),
        };
        let changed = self.camera != camera || self.peeking != peeking;
        self.peeking = peeking;
        self.camera = camera;
        changed
    }
}

// A status change must never resize the camera. Reserve the second line
// on narrow panels before the first sample, even for a short initial label.
const INSET: i32 = 7;
const RAIL: i32 = 14;
const LINE: i32 = 22;

fn header(w: i32, h: i32) -> (i32, i32) {
    let dimensions = if h >= 96 { LINE } else { 0 };
    let status = if h < 142 {
        0
    } else if w < 240 {
        36
    } else {
        LINE
    };
    (dimensions, status)
}

const COMMAND_GAP: i32 = 2;
const MIN_THUMB: i32 = 18;

// The camera must use the same well as the rendered bitmap, including the
// reserved rail. Otherwise part of a tall sheet can never be scrubbed to.
pub(crate) fn preview_size(w: i32, h: i32) -> (u32, u32) {
    let (dimensions, status) = header(w, h);
    let body = h - 2 * INSET - COMMAND_GAP - BTN_SIZE as i32 - dimensions - status;
    // A one-pixel preview looks like a stray rule and cannot be scrubbed.
    // A zero box also stops the worker resampling an invisible image.
    if body < MIN_THUMB || w <= 2 * INSET + RAIL {
        return (0, 0);
    }
    ((w - 2 * INSET - RAIL) as u32, body as u32)
}

pub enum PreviewCommand {
    Key(&'static str),
    Wheel(i32),
    Seek(f32),
}
#[derive(Clone, Default)]
struct Subscriber(
    Option<async_channel::Receiver<Update>>,
    Option<async_channel::Sender<PreviewCommand>>,
    i32,
    i32,
);
impl PartialEq for Subscriber {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => a.same_channel(b),
            (None, None) => true,
            _ => false,
        }
    }
}

pub fn progress(
    rx: async_channel::Receiver<Update>,
    tx: async_channel::Sender<PreviewCommand>,
    w: i32,
    h: i32,
) -> Root {
    Root::new::<Progress>(move || Native(Subscriber(Some(rx.clone()), Some(tx.clone()), w, h)))
}
struct Progress;
impl Component for Progress {
    type Props = Native<Subscriber>;
    type Event = NoEvent;
    fn view(Native(Subscriber(rx, tx, w, h)): Self::Props, _: Scope<NoEvent>) -> impl IntoElement {
        let c = ui::theme::c();
        let label = signal(String::new());
        let status = signal(String::new());
        let hint = signal("");
        let animate = capsule::enabled();
        let paused = signal(false);
        let horizontal = signal(false);
        let locked = signal(false);
        let peeking = signal(false);
        let sample = preview::Mounted::new();
        let fit = signal((0f32, 0f32, 0f32));
        let camera = signal(Camera::default());
        let (iw, ih) = preview_size(w, h);
        let (iw, ih) = (iw as f32, ih as f32);
        if let Some(rx) = rx {
            spawn(async move {
                // Each RGBA source has a fresh texture key. Keep the last
                // bitmap mounted across viewport and status-only updates.
                let mut previous = None;
                while let Ok(update) = rx.recv().await {
                    camera.set(update.camera);
                    label.set(update.label);
                    status.set(update.status);
                    if update.paused != paused.get_untracked()
                        || update.horizontal != horizontal.get_untracked()
                        || update.locked != locked.get_untracked()
                        || update.peeking != peeking.get_untracked()
                    {
                        hint.set("");
                    }
                    paused.set(update.paused);
                    horizontal.set(update.horizontal);
                    locked.set(update.locked);
                    peeking.set(update.peeking);
                    if let Some((w, h, bytes)) = update.image
                        && !previous
                            .as_ref()
                            .is_some_and(|old| Arc::ptr_eq(old, &bytes))
                    {
                        previous = Some(bytes.clone());
                        let (layers, layout) = preview::Layers::scroll((iw, ih), w, h, bytes);
                        sample.update(layers);
                        fit.set(layout);
                    }
                }
            });
        }
        let (dimensions, status_height) = header(w, h);
        let mut panel = live::surface()
            .flex_1()
            .p(px((INSET - 1) as f32))
            .when(ih == 0., |v| v.justify_center());
        if dimensions > 0 {
            panel = panel.child(
                view()
                    .h(px(dimensions as f32))
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        view()
                            .size(px(6.))
                            .rounded(px(3.))
                            .when(animate, |v| {
                                v.transition_colors().duration(capsule::HOVER_MS).ease_out()
                            })
                            .bg(move || rgba(if paused.get() { c.hint_text } else { c.accent })),
                    )
                    .child(
                        text(move || label.get())
                            .text_color(rgba(c.toolbar_text))
                            .text_size(px(capsule::LABEL)),
                    )
                    .child(
                        text(move || {
                            let key = hint.get();
                            if key.is_empty() {
                                String::new()
                            } else {
                                i18n::t!(key).into_owned()
                            }
                        })
                        .flex_1()
                        .truncate()
                        .text_size(px(capsule::HINT))
                        .text_color(rgba(c.hint_text)),
                    ),
            );
        }
        if status_height > 0 {
            panel = panel.child(view().h(px(status_height as f32)).overflow_hidden().child(
                dynamic(move || {
                    let current = status.get();
                    view()
                        .when(animate, |v| {
                            v.bind_motion(&motion().entering(capsule::enter()))
                        })
                        .child(
                            text(current)
                                .number_of_lines(if status_height > LINE { 2u32 } else { 1u32 })
                                .text_color(rgba(c.toolbar_text))
                                .text_size(px(capsule::HINT)),
                        )
                }),
            ));
        }
        let wheel = tx.clone();
        let scrub = tx.clone();
        let grab = signal(0f32);
        let thumb = move || (ih * camera.get().fraction).clamp(ih.min(MIN_THUMB as f32), ih);
        let seek = move |y: f32| {
            let travel = ih - thumb();
            if travel > 0.
                && let Some(tx) = &scrub
                && let Err(err) = tx.try_send(PreviewCommand::Seek(
                    ((y - grab.get()) / travel).clamp(0., 1.),
                ))
            {
                eprintln!("[shotori] scroll seek: {err}");
            }
        };
        let press = seek.clone();
        panel
            .child(
                view()
                    .w(px(iw + RAIL as f32))
                    .when(ih == 0., |v| v.hidden())
                    .h(px(ih))
                    .flex_row()
                    .overflow_hidden()
                    .on_wheel(move |event: &WheelEvent| {
                        let delta = event.delta.points(px(40.));
                        let d = if delta.x.0.abs() > delta.y.0.abs() {
                            delta.x.0
                        } else {
                            delta.y.0
                        };
                        let step = (d * 18. / 40.).round() as i32;
                        if step != 0
                            && fit.get().2 > 0.
                            && let Some(tx) = &wheel
                            && let Err(e) = tx.try_send(PreviewCommand::Wheel(step))
                        {
                            eprintln!("[shotori] scroll wheel: {e}");
                        }
                    })
                    .child(
                        view()
                            .w(px(iw))
                            .h(px(ih))
                            .items_center()
                            .rounded(px(capsule::CONTROL_RADIUS))
                            .bg(rgba(c.capsule_hover()))
                            .overflow_hidden()
                            .child(sample.render())
                            .child(
                                view()
                                    .w(move || px(fit.get().0))
                                    .h(move || px(fit.get().1))
                                    .overflow_hidden()
                                    .child(dynamic(move || {
                                        let (sw, sh, scale) = fit.get();
                                        let (o, n) = camera.get().viewport?;
                                        let horizontal = horizontal.get();
                                        let (o, n) = (o as f32 * scale, n as f32 * scale);
                                        if n + 1. >= if horizontal { sw } else { sh } {
                                            return None;
                                        }
                                        let mark = view()
                                            .absolute()
                                            .border_1()
                                            .border_color(rgba(c.accent));
                                        Some(if horizontal {
                                            mark.left(px(o)).w(px(n)).h_full()
                                        } else {
                                            mark.top(px(o)).h(px(n)).w_full()
                                        })
                                    })),
                            ),
                    )
                    .child(when(
                        move || camera.get().fraction > 0. && camera.get().fraction < 1.,
                        move || {
                            let press = press.clone();
                            let seek = seek.clone();
                            view()
                                .w(px(RAIL as f32))
                                .h(px(ih))
                                .items_center()
                                .rounded(px(7.))
                                .when(animate, |v| {
                                    v.transition_colors().duration(capsule::HOVER_MS).ease_out()
                                })
                                .hover(move |s| s.bg(rgba(c.capsule_hover())))
                                .when(animate, |v| {
                                    let fade =
                                        MotionSpec::new(KeyframeTiming::new(capsule::HOVER_MS))
                                            .track(
                                                MotionChannel::Opacity,
                                                [Keyframe::new(0.35), Keyframe::new(1.)],
                                            );
                                    v.bind_motion(&motion().entering(fade))
                                })
                                .claim_touches(
                                    TouchClaim::on_start().ask(|r: &ClaimRequest| r.claim()),
                                )
                                .keep_touches(true)
                                .on_responder_grant(move |e: &ResponderEvent| {
                                    let y = e.location.y.0;
                                    let off = y - camera.get().ratio * (ih - thumb());
                                    grab.set(if (0.0..=thumb()).contains(&off) {
                                        off
                                    } else {
                                        thumb() / 2.
                                    });
                                    press(y);
                                })
                                .on_responder_move(move |e: &ResponderEvent| seek(e.location.y.0))
                                .child(
                                    view()
                                        .pointer_events(PointerEvents::None)
                                        .w(px(4.))
                                        .h_full()
                                        .rounded(px(2.))
                                        .bg(rgba(c.capsule_border())),
                                )
                                .child(
                                    view()
                                        .absolute()
                                        .pointer_events(PointerEvents::None)
                                        .w(px(8.))
                                        .h(move || px(thumb()))
                                        .top(move || px(camera.get().ratio * (ih - thumb())))
                                        .rounded(px(4.))
                                        .bg(rgba(c.accent)),
                                )
                        },
                    )),
            )
            .child({
                use live::Icon;
                let (side, gap) = cells(w);
                let controls = live::Controls {
                    side,
                    hint: Some(hint),
                };
                let mut row = nsh_base::toolbar()
                    .flex_row()
                    .when(ih > 0., |v| v.mt(px(COMMAND_GAP as f32)))
                    .h(px(BTN_SIZE))
                    .gap(px(gap))
                    .items_center()
                    .justify_center();
                if let Some(tx) = tx {
                    // Keep the slots fixed through first growth and scrubbing.
                    // Disappearing controls can put Save under a held pointer.
                    let pause = controls.toggle(
                        paused,
                        Icon("pause", "scroll.action.pause"),
                        Icon("play", "scroll.action.resume"),
                    );
                    let axis = controls
                        .toggle(
                            horizontal,
                            Icon("arrow-right", "scroll.action.axis_horizontal"),
                            Icon("arrow-down", "scroll.action.axis_vertical"),
                        )
                        .disabled(move || locked.get());
                    let follow = controls
                        .command(Icon("eye", "scroll.action.follow"))
                        .disabled(move || !peeking.get());
                    for (cmd, button) in [
                        ("space", pause),
                        ("axis", axis),
                        ("follow", follow),
                        ("p", controls.command(Icon("pin", "toolbar.pin"))),
                        ("s", controls.command(Icon("save", "toolbar.save"))),
                        ("c", controls.command(Icon("copy", "toolbar.copy"))),
                        (
                            "escape",
                            controls.command(Icon("x", "scroll.action.cancel")),
                        ),
                    ] {
                        let send = tx.clone();
                        row = row.child(button.on_press(move || {
                            hint.set("");
                            if let Err(e) = send.try_send(PreviewCommand::Key(cmd)) {
                                eprintln!("[shotori] scroll command: {e}")
                            }
                        }));
                    }
                }
                row
            })
    }
}

fn cells(width: i32) -> (f32, f32) {
    let room = (width - 2 * INSET) as f32;
    let gap = ((room - BTN_SIZE * 7.) / 6.).clamp(1., BTN_GAP);
    (((room - 6. * gap) / 7.).floor().min(BTN_SIZE), gap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_fit_the_same_well_on_both_sides_of_each_breakpoint() {
        for w in 160..=460 {
            let (side, gap) = cells(w);
            assert!((20.0..=BTN_SIZE).contains(&side));
            assert!(7. * side + 6. * gap <= (w - 14) as f32);
            for h in [48, 49, 65, 66, 95, 96, 141, 142, 184, 400] {
                let (iw, ih) = preview_size(w, h);
                if h < 66 {
                    assert_eq!((iw, ih), (0, 0));
                    continue;
                }
                assert_eq!(iw + 14 + 14, w as u32);
                let labels =
                    22 * u32::from(h >= 96) + (if w < 240 { 36 } else { 22 }) * u32::from(h >= 142);
                assert_eq!(ih + 14 + labels + 2 + BTN_SIZE as u32, h as u32);
            }
        }
        assert_eq!(cells(264), (BTN_SIZE, BTN_GAP));
        assert_eq!(preview_size(264, 400), (236, 308));
    }

    #[test]
    fn camera_updates_do_not_replace_the_image_or_repeat_identical_positions() {
        let bitmap = Arc::new(vec![0; 4]);
        let mut state = Update {
            image: Some((1, 1, bitmap.clone())),
            ..Default::default()
        };
        assert!(!state.viewport(false, 0, 0, 0, None, 0));
        assert!(!state.scrollable());
        assert!(state.viewport(true, 200, 180, 40, Some(2), 20));
        assert_eq!(state.camera.ratio, 1.);
        assert!(state.scrollable());
        assert!(!state.viewport(true, 200, 160, 40, Some(2), 20));
        assert!(state.viewport(false, 200, 160, 40, Some(2), 20));
        assert!(Arc::ptr_eq(&bitmap, &state.image.unwrap().2));
    }
}

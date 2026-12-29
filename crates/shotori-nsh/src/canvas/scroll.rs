//! The sample, rail and controls share a single measured preview well.
use super::{Native, live, preview};
use crate::capsule;
use model::placement::{BTN_GAP, BTN_SIZE};
use nsh_core::{
    element::{ImageSrc, NoEvent, Root},
    geometry::{DevicePixels, Size},
    prelude::*,
};
use std::sync::Arc;

#[derive(Clone, Default)]
pub struct Update {
    camera: Camera,
    pub overview: Option<Overview>,
    pub seek_id: u64,
    pub paused: bool,
    pub finished: bool,
    pub busy: bool,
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

pub(crate) fn preview_has_status(w: i32, h: i32) -> bool {
    header(w, h).1 > 0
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

/// A responder owns the thumb from press through release. The exact
/// replacement slice may take several frames. Never let an older reply
/// move the thumb back while that image loads.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Scrub {
    grab: f32,
    ratio: f32,
    released: Option<u64>,
}

impl Scrub {
    fn start(y: f32, height: f32, thumb: f32, ratio: f32) -> Option<Self> {
        if height <= thumb {
            return None;
        }
        let off = y - ratio * (height - thumb);
        let grab = if (0.0..=thumb).contains(&off) {
            off
        } else {
            thumb / 2.
        };
        Some(
            Self {
                grab,
                ratio,
                released: None,
            }
            .at(y, height - thumb),
        )
    }

    fn at(mut self, y: f32, travel: f32) -> Self {
        if travel > 0. {
            self.ratio = ((y - self.grab) / travel).clamp(0., 1.);
        }
        self
    }

    fn settled(self, applied: u64, loading: bool) -> bool {
        self.released.is_some_and(|id| id <= applied) && !loading
    }
}

#[derive(Clone)]
pub struct Overview {
    pub image: (u32, u32, Arc<Vec<u8>>),
    pub viewport: (u32, u32),
    pub sheet_len: u32,
    pub window_rows: u32,
}

impl PartialEq for Overview {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.image.2, &other.image.2)
    }
}

impl Overview {
    fn scale_and_travel(&self, along: f32) -> (f32, f32) {
        let scale = along / self.window_rows.max(1) as f32;
        (
            scale,
            self.sheet_len.saturating_sub(self.window_rows) as f32 * scale,
        )
    }

    fn outline(&self, ratio: f32, along: f32) -> Option<(f32, f32)> {
        let (scale, travel) = self.scale_and_travel(along);
        let start = self.viewport.0 as f32 * scale - ratio * travel;
        let end = (start + self.viewport.1 as f32 * scale).min(along);
        let offset = start.max(0.);
        (end > offset).then_some((offset, end - offset))
    }

    fn render(
        self,
        fit: (f32, f32, f32),
        horizontal: bool,
        well_width: f32,
        drag: Signal<Option<Scrub>>,
        ready: Signal<bool>,
    ) -> impl IntoElement {
        let (sw, sh, _) = fit;
        let along = if horizontal { sw } else { sh };
        let (_, travel) = self.scale_and_travel(along);
        let length = along + travel;
        let shift = move || px(-drag.get().map_or(0., |d| d.ratio * travel));
        let (width, height, bytes) = self.image;
        let (w, h) = if horizontal {
            (length, sh)
        } else {
            (sw, length)
        };
        let strip = view()
            .absolute()
            .top_0()
            .left_0()
            .w(px(w))
            .h(px(h))
            .when(horizontal, |v| v.translate_x(shift))
            .when(!horizontal, |v| v.translate_y(shift))
            .child(
                image(ImageSrc::rgba(width, height, preview::Buffer(bytes)))
                    .w_full()
                    .h_full()
                    .object_fit(ResizeMode::Stretch)
                    .on_load(move |_: &Size<DevicePixels>| ready.set(true))
                    .on_error(move |err: &str| {
                        eprintln!("[shotori] scroll overview: {err}");
                        ready.set(false);
                    }),
            );
        view()
            .absolute()
            .pointer_events(PointerEvents::None)
            .left(px((well_width - sw) / 2.))
            .top_0()
            .w(px(sw))
            .h(px(sh))
            .overflow_hidden()
            .opacity(move || {
                if ready.get() && drag.get().is_some() {
                    1_f32
                } else {
                    0.
                }
            })
            .child(strip)
    }
}

pub enum PreviewCommand {
    Key(&'static str),
    Wheel(i32),
    Seek(f32, u64),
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
        let finished = signal(false);
        let busy = signal(false);
        let horizontal = signal(false);
        let locked = signal(false);
        let peeking = signal(false);
        let sample = preview::Mounted::new();
        let fit = signal((0f32, 0f32, 0f32));
        let camera = signal(Camera::default());
        let drag = signal(None::<Scrub>);
        let issued = signal(0u64);
        let applied = signal(0u64);
        let overview = signal(None::<Overview>);
        let ready = signal(false);
        effect(move || {
            if let Some(scrub) = drag.get()
                && scrub.settled(applied.get(), sample.loading())
            {
                drag.set(None);
            }
        });
        let (iw, ih) = preview_size(w, h);
        let (iw, ih) = (iw as f32, ih as f32);
        if let Some(rx) = rx {
            spawn(async move {
                // Each RGBA source has a fresh texture key. Keep the last
                // bitmap mounted across viewport and status-only updates.
                let mut previous = None;
                while let Ok(update) = rx.recv().await {
                    if !update.scrollable() {
                        drag.set(None);
                    }
                    if overview.get_untracked() != update.overview {
                        ready.set(false);
                        overview.set(update.overview);
                    }
                    camera.set(update.camera);
                    label.set(update.label);
                    status.set(update.status);
                    if update.finished != finished.get_untracked()
                        || update.paused != paused.get_untracked()
                        || update.horizontal != horizontal.get_untracked()
                        || update.locked != locked.get_untracked()
                        || update.peeking != peeking.get_untracked()
                    {
                        hint.set("");
                    }
                    paused.set(update.paused);
                    finished.set(update.finished);
                    busy.set(update.busy);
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
                    // A failed picker can remount the view mid-session.
                    // Continue numbering releases after its last reply.
                    issued.set(issued.get_untracked().max(update.seek_id));
                    applied.set(update.seek_id);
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
                            .bg(move || {
                                rgba(if paused.get() || finished.get() {
                                    c.hint_text
                                } else {
                                    c.accent
                                })
                            }),
                    )
                    .child(
                        text(move || {
                            if status_height == 0 && finished.get() {
                                status.get()
                            } else {
                                label.get()
                            }
                        })
                        .truncate()
                        .text_color(rgba(c.toolbar_text))
                        .text_size(px(capsule::LABEL)),
                    )
                    .child(
                        text(move || {
                            let key = hint.get();
                            if key.is_empty() || (status_height == 0 && finished.get()) {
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
        let thumb = move || (ih * camera.get().fraction).clamp(ih.min(MIN_THUMB as f32), ih);
        let ratio = move || drag.get().map_or_else(|| camera.get().ratio, |d| d.ratio);
        // A drag can start during a live fold or after a texture error.
        // Keep offering the worker a position until local sampling is ready.
        let fallback = tx.clone();
        let last_request = signal(None::<std::time::Instant>);
        let move_to = move |y: f32| {
            if let Some(d) = drag.get_untracked() {
                let d = d.at(y, ih - thumb());
                drag.set(Some(d));
                if !ready.get_untracked()
                    && last_request
                        .get_untracked()
                        .is_none_or(|t| t.elapsed().as_millis() >= 50)
                    && let Some(tx) = &fallback
                {
                    last_request.set(Some(std::time::Instant::now()));
                    if let Err(err) = tx.try_send(PreviewCommand::Seek(d.ratio, 0)) {
                        eprintln!("[shotori] scroll seek: {err}");
                    }
                }
            }
        };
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
                            .child(dynamic(move || {
                                overview.get().map(|strip| {
                                    strip.render(
                                        fit.get_untracked(),
                                        horizontal.get_untracked(),
                                        iw,
                                        drag,
                                        ready,
                                    )
                                })
                            }))
                            .child(
                                view()
                                    .w(move || px(fit.get().0))
                                    .h(move || px(fit.get().1))
                                    .overflow_hidden()
                                    .child(dynamic(move || {
                                        let (sw, sh, scale) = fit.get();
                                        let horizontal = horizontal.get();
                                        let along = if horizontal { sw } else { sh };
                                        let (o, n) = if let Some(d) = drag.get()
                                            && ready.get()
                                        {
                                            overview.get()?.outline(d.ratio, along)?
                                        } else {
                                            let (o, n) = camera.get().viewport?;
                                            (o as f32 * scale, n as f32 * scale)
                                        };
                                        if n + 1. >= along {
                                            return None;
                                        }
                                        // On a cold horizontal drag the first clipped border
                                        // stalled presentation (91 ms to submit on headless
                                        // Sway, versus 33 ms with four solid edges).
                                        let edge = || view().absolute().bg(rgba(c.accent));
                                        let mark = view()
                                            .absolute()
                                            .child(edge().top_0().w_full().h(px(1.)))
                                            .child(edge().bottom_0().w_full().h(px(1.)))
                                            .child(edge().left_0().h_full().w(px(1.)))
                                            .child(edge().right_0().h_full().w(px(1.)));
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
                            let send = scrub.clone();
                            let move_to = move_to.clone();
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
                                    drag.set(Scrub::start(e.location.y.0, ih, thumb(), ratio()));
                                })
                                .on_responder_move(move |e: &ResponderEvent| {
                                    move_to(e.location.y.0)
                                })
                                .on_responder_terminate(move |_: &ResponderEvent| drag.set(None))
                                .on_responder_release(move |e: &ResponderEvent| {
                                    let Some(d) = drag.get_untracked() else {
                                        return;
                                    };
                                    let mut d = d.at(e.location.y.0, ih - thumb());
                                    let id = issued.get_untracked().saturating_add(1);
                                    issued.set(id);
                                    d.released = Some(id);
                                    drag.set(Some(d));
                                    if let Some(tx) = &send
                                        && let Err(error) =
                                            tx.try_send(PreviewCommand::Seek(d.ratio, id))
                                    {
                                        eprintln!("[shotori] scroll seek: {error}");
                                        drag.set(None);
                                    }
                                })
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
                                        .top(move || px(ratio() * (ih - thumb())))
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
                    let pause = controls
                        .toggle(
                            paused,
                            Icon("pause", "scroll.action.pause"),
                            Icon("play", "scroll.action.resume"),
                        )
                        .disabled(move || finished.get());
                    let axis = controls
                        .toggle(
                            horizontal,
                            Icon("arrow-right", "scroll.action.axis_horizontal"),
                            Icon("arrow-down", "scroll.action.axis_vertical"),
                        )
                        .disabled(move || finished.get() || locked.get());
                    let follow = controls
                        .command(Icon("eye", "scroll.action.follow"))
                        .disabled(move || {
                            busy.get() || !peeking.get() || (dimensions == 0 && finished.get())
                        });
                    for (cmd, button) in [
                        ("space", pause),
                        ("axis", axis),
                        ("follow", follow),
                        ("pin", controls.command(Icon("pin", "toolbar.pin"))),
                        ("save", controls.command(Icon("save", "toolbar.save"))),
                        ("copy", controls.command(Icon("copy", "toolbar.copy"))),
                        (
                            "escape",
                            controls.command(Icon("x", "scroll.action.cancel")),
                        ),
                    ] {
                        let send = tx.clone();
                        let button = button.on_press(move || {
                            hint.set("");
                            if let Err(e) = send.try_send(PreviewCommand::Key(cmd)) {
                                eprintln!("[shotori] scroll command: {e}")
                            }
                        });
                        row = match cmd {
                            "pin" | "save" | "copy" | "escape" => {
                                row.child(button.disabled(move || busy.get()))
                            }
                            // Disabled styling overrides the button's opacity.
                            // Hide the whole slot so its glyph cannot bleed
                            // through the compact failure label.
                            _ if dimensions == 0 => row.child(
                                view()
                                    .size(px(side))
                                    .opacity(move || if finished.get() { 0_f32 } else { 1. })
                                    .child(button),
                            ),
                            _ => row.child(button),
                        };
                    }
                    // A command-only strip has no header. Reuse the three
                    // inactive slots without moving the four exit targets.
                    if dimensions == 0 {
                        let span = side * 3. + gap * 2.;
                        let inset = ((w - 2 * INSET) as f32 - side * 7. - gap * 6.) / 2.;
                        row = row.child(when(
                            move || finished.get(),
                            move || {
                                view()
                                    .absolute()
                                    .left(px(inset))
                                    .w(px(span))
                                    .h(px(BTN_SIZE))
                                    .justify_center()
                                    .pointer_events(PointerEvents::None)
                                    .when(animate, |v| {
                                        v.bind_motion(&motion().entering(capsule::enter()))
                                    })
                                    .child(
                                        text(move || status.get())
                                            .truncate()
                                            .text_size(px(capsule::HINT))
                                            .text_color(rgba(c.toolbar_text)),
                                    )
                            },
                        ));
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
    fn scrub_preserves_the_grab_point_and_reverses_without_easing() {
        assert_eq!(Scrub::start(4., 18., 18., 0.), None);
        let pressed = Scrub::start(114.25, 218., 18., 0.5).unwrap();
        assert_eq!((pressed.grab, pressed.ratio), (14.25, 0.5));
        let end = pressed.at(300., 200.);
        assert_eq!(end.ratio, 1.);
        assert_eq!(end.at(64.25, 200.).ratio, 0.25);
        assert_eq!(end.at(-10., 200.).ratio, 0.);
        let track = Scrub::start(59., 218., 18., 1.).unwrap();
        assert_eq!((track.grab, track.ratio), (9., 0.25));
    }

    #[test]
    fn scrub_clips_a_full_window_viewport_on_either_axis() {
        let mut overview = Overview {
            image: (1, 1, Arc::new(vec![0; 4])),
            viewport: (600, 400),
            sheet_len: 1000,
            window_rows: 400,
        };
        assert_eq!(overview.outline(0., 200.), None);
        assert_eq!(overview.outline(0.5, 200.), Some((150., 50.)));
        assert_eq!(overview.outline(1., 200.), Some((0., 200.)));
        overview.viewport = (0, 400);
        assert_eq!(overview.outline(0.5, 200.), Some((0., 50.)));
        assert_eq!(overview.outline(1., 200.), None);
    }

    #[test]
    fn scrub_waits_for_the_latest_release_and_its_texture() {
        let mut d = Scrub::start(80., 140., 40., 0.5).unwrap();
        assert!(!d.settled(1, false));
        d.released = Some(2);
        assert!(!d.settled(1, false));
        assert!(!d.settled(2, true));
        assert!(d.settled(2, false));
        let next = Scrub::start(80., 140., 40., d.ratio).unwrap();
        assert!(!next.settled(2, false));
    }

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

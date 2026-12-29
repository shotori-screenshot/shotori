//! Unified History browser for copied screenshots and floating pins.
//! Both tabs share the same bounded thumbnail decoder and card grid while
//! staying backed by separate private stores.
use super::*;
use model::{pin_history::PinHistoryEntry, screenshot_history::ScreenshotHistoryEntry};
use nsh_core::element::{AnyElement, ImageSrc};

enum Listing {
    Screenshots(ScreenshotHistoryStore, Vec<ScreenshotHistoryEntry>, bool),
    Pins(PinHistoryStore, Vec<PinHistoryEntry>),
}

impl Listing {
    fn read(tab: HistoryTab) -> Result<Self> {
        Ok(match tab {
            HistoryTab::Screenshots => {
                let store = ScreenshotHistoryStore::default_store()?;
                let entries = store.try_entries()?;
                let disabled = entries.is_empty() && !screenshot_history_enabled();
                Self::Screenshots(store, entries, disabled)
            }
            HistoryTab::Pins => {
                let store = PinHistoryStore::default_store()?;
                let entries = store.try_entries()?;
                Self::Pins(store, entries)
            }
        })
    }

    fn len(&self) -> usize {
        match self {
            Self::Screenshots(_, entries, _) => entries.len(),
            Self::Pins(_, entries) => entries.len(),
        }
    }
}

type Job = Box<dyn FnOnce() + Send>;

fn request<T: Send + 'static>(
    job: impl FnOnce() -> Result<T> + Send + 'static,
) -> (Job, async_channel::Receiver<Result<T>>) {
    let (tx, rx) = async_channel::bounded(1);
    let run = move || {
        // A newer request or a closed page drops the reply channel.
        if !tx.is_closed() {
            drop(tx.send_blocking(job()));
        }
    };
    (Box::new(run), rx)
}

// A store lock can outlive the window. Keep at most one reader per tab
// so a blocked screenshot writer cannot stall pins or grow a thread
// per refresh. The window never joins a worker waiting on another process.
fn worker() -> Result<async_channel::Sender<Job>> {
    let (tx, rx) = async_channel::bounded::<Job>(1);
    std::thread::Builder::new()
        .name("history-io".into())
        .spawn(move || {
            while let Ok(job) = rx.recv_blocking() {
                job();
            }
        })?;
    Ok(tx)
}

#[derive(Clone, Copy)]
struct Io(Stored<Option<async_channel::Sender<Job>>>);

impl Io {
    async fn run<T: Send + 'static>(
        self,
        job: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let queue = self.0.with(|slot| -> Result<_> {
            if let Some(tx) = slot
                && !tx.is_closed()
            {
                return Ok(tx.clone());
            }
            let tx = worker()?;
            *slot = Some(tx.clone());
            Ok(tx)
        })?;
        let (task, rx) = request(job);
        queue
            .send(task)
            .await
            .map_err(|_| anyhow::anyhow!("history worker stopped"))?;
        rx.recv().await?
    }
}

type Browser = Resource<Listing, ()>;

// The UI only carries a failure category. Decoder, OS and clipboard
// diagnostics can contain paths, and are useful in logs in their original form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    Read,
    Preview,
    Change,
    Open,
    Copy,
}

impl Failure {
    fn key(self) -> &'static str {
        match self {
            Self::Read => "history.item_failed",
            Self::Preview => "history.preview_failed",
            Self::Change => "history.change_failed",
            Self::Open => "common.open_target_failed",
            Self::Copy => "common.copy_failed",
        }
    }

    fn report(self, target: Signal<Option<Self>>, error: impl std::fmt::Display) {
        eprintln!("[shotori] history {self:?}: {error:#}");
        target.set(Some(self));
    }
}

fn count(list: Browser) -> Option<usize> {
    // NSH retains the last value through loading and errors, even when
    // the requested tab changed. Only Ready belongs to this request.
    match list.state() {
        ResourceState::Ready => list.with(|v| v.map(Listing::len)),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct Actions {
    io: Io,
    error: Signal<Option<Failure>>,
    busy: Signal<bool>,
    reload: Signal<usize>,
}

impl Actions {
    fn run<T: Send + 'static>(
        self,
        failure: Failure,
        work: impl FnOnce() -> Result<T> + Send + 'static,
        finish: impl FnOnce(T) + 'static,
    ) {
        if self.busy.get_untracked() {
            return;
        }
        self.busy.set(true);
        self.error.set(None);
        let version = self.reload.get_untracked();
        spawn(async move {
            let result = self.io.run(work).await;
            if self.reload.get_untracked() != version {
                return;
            }
            self.busy.set(false);
            match result {
                Ok(value) => finish(value),
                Err(e) => failure.report(self.error, e),
            }
        });
    }

    fn change(self, work: impl FnOnce() -> Result<()> + Send + 'static) {
        self.run(Failure::Change, work, move |()| {
            self.reload.update(|n| *n += 1)
        });
    }
}

const THUMB_MAX_SIDE: u32 = 320;

// Pin edits swap immutable PNGs. Cards can outlive the path they first
// displayed, so resolve the current revision if the original is gone.
#[derive(Clone)]
struct Source {
    path: PathBuf,
    pin: Option<(PinHistoryStore, String)>,
}

impl Source {
    fn resolve(&self) -> Result<PathBuf> {
        match &self.pin {
            Some((store, id)) => store.current_path(id),
            None => Ok(self.path.clone()),
        }
    }
}

fn thumbnail(source: &Source) -> Result<ImageSrc> {
    let image = match fs::history_png(&source.path) {
        Err(_) if source.pin.is_some() && !source.path.try_exists()? => {
            fs::history_png(&source.resolve()?)?
        }
        result => result?,
    };
    let thumb = if image.width() > THUMB_MAX_SIDE || image.height() > THUMB_MAX_SIDE {
        image.thumbnail(THUMB_MAX_SIDE, THUMB_MAX_SIDE)
    } else {
        image
    }
    .into_rgba8();
    Ok(ImageSrc::rgba(
        thumb.width(),
        thumb.height(),
        thumb.into_raw(),
    ))
}

fn screenshot_history_enabled() -> bool {
    Settings::load(settings::config_path().as_deref())
        .0
        .history()
        .enabled
}

fn spawn_thumbnails(
    sources: Vec<Source>,
    error: Signal<Option<Failure>>,
) -> async_channel::Receiver<Result<ImageSrc>> {
    // One sequential worker bounds memory even for histories of long captures.
    let (tx, rx) = async_channel::bounded(2);
    if let Err(e) = std::thread::Builder::new()
        .name("history-thumbnails".into())
        .spawn(move || {
            for source in sources {
                if tx.is_closed() {
                    break;
                }
                if tx.send_blocking(thumbnail(&source)).is_err() {
                    break;
                }
            }
        })
    {
        Failure::Preview.report(error, e);
    }
    rx
}

fn icon_action(
    icon_name: &'static str,
    label_key: &'static str,
    busy: Signal<bool>,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    icon_button(icon_name, i18n::t!(label_key).into_owned())
        .disabled(busy)
        .on_press(on_press)
}

fn history_card(
    p: &palette::SettingsSurfaces,
    source: Source,
    src: Signal<Option<ImageSrc>>,
    meta: String,
    label: Option<String>,
    actions: impl IntoElement,
    state: Actions,
) -> impl IntoElement {
    let mut card = view()
        .w(px(272.))
        .on_context_menu(move |_: &nsh_core::ContextMenuEvent| {
            use nsh_core::element::desktop::{MenuItem, popup_menu};
            let source = source.clone();
            drop(popup_menu(vec![
                MenuItem::new(i18n::t!("pin.history.reveal").into_owned()).on_select(move || {
                    let source = source.clone();
                    state.run(
                        Failure::Open,
                        move || source.resolve(),
                        move |path| {
                            let revision = state.reload.get_untracked();
                            let result = nsh_core::element::reveal_path(path);
                            spawn(async move {
                                if let Err(err) = result.await
                                    && state.reload.get_untracked() == revision
                                {
                                    Failure::Open.report(state.error, err);
                                }
                            });
                        },
                    );
                }),
            ]));
        })
        .rounded(px(14.))
        .bg(p.card_bg)
        .shadow(p.card_shadow.clone())
        .gap_2()
        .p_3()
        .child(
            view()
                .h(px(148.))
                .rounded(px(9.))
                .overflow_hidden()
                .bg(p.well_bg)
                .child(dynamic(move || {
                    src.get()
                        .map(|img| image(img).w_full().h_full().object_fit(ResizeMode::Contain))
                })),
        )
        .child(text(meta).text_sm().text_color(p.muted));
    if let Some(label) = label {
        card = card.child(text(label).text_color(p.sidebar_text));
    }
    card.child(actions)
}

fn cards(list: &Listing, p: &palette::SettingsSurfaces, state: Actions) -> impl IntoElement {
    let mut grid = view().flex_row().flex_wrap().gap_4().p_3();
    if list.len() == 0 {
        let (title, detail) = match list {
            Listing::Screenshots(_, _, true) => (
                i18n::t!("history.screenshots.disabled_title"),
                i18n::t!("history.screenshots.disabled_body"),
            ),
            Listing::Screenshots(_, _, false) => (
                i18n::t!("history.screenshots.empty_title"),
                i18n::t!("history.screenshots.empty_body"),
            ),
            Listing::Pins(..) => (
                i18n::t!("pin.history.empty_title"),
                i18n::t!("pin.history.empty_body"),
            ),
        };
        let mut empty = view()
            .items_center()
            .w_full()
            .py_4()
            .gap_2()
            .child(text(title.into_owned()).text_color(p.sidebar_text))
            .child(text(detail.into_owned()).text_color(p.muted));
        if matches!(list, Listing::Screenshots(_, _, true)) {
            empty = empty.child(view().pt_2().child(button(
                i18n::t!("history.screenshots.open_settings").into_owned(),
                || launcher::launch_detached_args(&["settings", "export"]),
            )));
        }
        return grid.child(empty);
    }

    let mut previews = Vec::new();
    let mut sources = Vec::new();
    for i in 0..list.len() {
        let (id, source, meta, label) = match list {
            Listing::Screenshots(store, entries, _) => {
                let row = &entries[i];
                (
                    &row.id,
                    Source {
                        path: store.png_path(row),
                        pin: None,
                    },
                    format!(
                        "{} × {}   {}",
                        row.width,
                        row.height,
                        row.formatted_timestamp()
                    ),
                    None,
                )
            }
            Listing::Pins(store, entries) => {
                let row = &entries[i];
                (
                    &row.id,
                    Source {
                        path: store.png_path(row),
                        pin: Some((store.clone(), row.id.clone())),
                    },
                    format!(
                        "{} × {}   {}",
                        row.width,
                        row.height,
                        row.formatted_timestamp()
                    ),
                    Some(row.label.clone().unwrap_or_default()),
                )
            }
        };
        let src = signal(None::<ImageSrc>);
        previews.push(src);
        sources.push(source.clone());
        let primary_id = id.clone();
        let pin_id = id.clone();
        let delete_id = id.clone();
        let pin = matches!(list, Listing::Pins(..));
        let primary = if pin {
            i18n::t!("common.pin")
        } else {
            i18n::t!("history.screenshots.annotate")
        };
        let mut actions = view().flex_row().gap_1().items_center().child(button(
            primary.into_owned(),
            move || {
                if pin {
                    launcher::launch_detached_args(&["pin", "--restore-id", &primary_id]);
                } else {
                    launcher::launch_detached_args(&["history", "--edit", &primary_id]);
                }
            },
        ));
        let load = {
            let id = id.clone();
            move || -> Result<_> {
                if pin {
                    let (entry, rgba) = PinHistoryStore::default_store()?.load_entry(&id)?;
                    Ok((entry.width, entry.height, rgba))
                } else {
                    let (entry, rgba) = ScreenshotHistoryStore::default_store()?.load_entry(&id)?;
                    Ok((entry.width, entry.height, rgba))
                }
            }
        };
        let copy = load.clone();
        actions = actions
            .child(icon_action("copy", "toolbar.copy", state.busy, move || {
                state.run(Failure::Read, copy.clone(), move |(w, h, rgba)| {
                    if let Err(e) = crate::copy(w, h, &rgba) {
                        Failure::Copy.report(state.error, e);
                    }
                });
            }))
            .child(icon_action("save", "toolbar.save", state.busy, move || {
                state.run(Failure::Read, load.clone(), move |(w, h, rgba)| {
                    if pin {
                        save_dialog::save_pin(w, h, &rgba);
                    } else {
                        save_dialog::save_as(w, h, &rgba);
                    }
                });
            }));
        if !pin {
            actions = actions.child(icon_action("pin", "common.pin", state.busy, move || {
                launcher::launch_detached_args(&["history", "--pin", &pin_id]);
            }));
        }
        actions = actions.child(icon_action(
            "trash",
            "native_shell.remove",
            state.busy,
            move || {
                let id = delete_id.clone();
                state.change(move || {
                    if pin {
                        PinHistoryStore::default_store()?.remove(&id)?;
                    } else {
                        ScreenshotHistoryStore::default_store()?.remove(&id)?;
                    }
                    Ok(())
                });
            },
        ));
        grid = grid.child(history_card(p, source, src, meta, label, actions, state));
    }

    let rx = spawn_thumbnails(sources, state.error);
    let revision = state.reload.get_untracked();
    spawn(async move {
        for target in previews {
            let next = rx.recv().await;
            if state.reload.get_untracked() != revision {
                return;
            }
            match next {
                Ok(Ok(img)) => target.set(Some(img)),
                Ok(Err(e)) => Failure::Preview.report(state.error, e),
                Err(_) => break,
            }
        }
    });
    grid
}

fn page(list: Browser, p: &palette::SettingsSurfaces, state: Actions) -> AnyElement {
    if list.state() == ResourceState::Ready
        && let Some(grid) = list.with(|rows| rows.map(|rows| cards(rows, p, state).into_element()))
    {
        return grid;
    }
    let status = view().w_full().items_center().py_4().gap_2();
    if list.state() == ResourceState::Errored {
        return status
            .child(text(i18n::t!("history.unavailable").into_owned()).text_color(p.sidebar_text))
            .child(text(i18n::t!("history.check_folder").into_owned()).text_color(p.muted))
            .child(
                view()
                    .pt_2()
                    .child(button(i18n::t!("history.retry").into_owned(), move || {
                        list.refetch()
                    })),
            )
            .into_element();
    }
    let title = i18n::t!("history.loading").into_owned();
    status
        .child(text(title.clone()).text_color(p.sidebar_text))
        .child(
            view()
                .w(px(180.))
                .child(download_track(signal(None), 4., title)),
        )
        .into_element()
}

pub(super) fn body(initial: HistoryTab) -> impl IntoElement {
    let active_tab = signal(initial);
    let reload = signal(0usize);
    let error = signal(None);
    let readers = [Io(stored(None)), Io(stored(None))];
    let busy = signal(false);
    let list: Browser = resource(
        move || Some((active_tab.get(), reload.get())),
        move |(tab, _), _| async move {
            readers[tab as usize]
                .run(move || Listing::read(tab))
                .await
                .map_err(|e| {
                    eprintln!("[shotori] {tab:?} history unavailable: {e:#}");
                })
        },
    );
    let refresh = move || {
        error.set(None);
        busy.set(false);
        reload.update(|n| *n += 1);
    };
    // Keep the active tab, outstanding reads and mutation state across a
    // system palette change. Rebuild only the themed view.
    dynamic(move || {
        crate::appearance::current();
        let p = palette::surfaces();
        let base = view().flex_1().px_4().pb_4().gap_3().bg(p.canvas_bg);

        // Keep a single background behind both labels. A new measurement is
        // a resize, not a user action. Never travel from an unknown region.
        let frames = signal([None::<Bounds<Points>>; 2]);
        let selected = move || frames.get()[active_tab.get() as usize];
        let slide = signal(false);
        let marker = view()
            .absolute()
            .pointer_events(PointerEvents::None)
            .left_0()
            .top(move || selected().map_or(px(0.), |f| f.origin.y))
            .w(move || selected().map_or(px(0.), |f| f.size.width))
            .h(move || selected().map_or(px(0.), |f| f.size.height))
            .rounded(px(capsule::CONTROL_RADIUS))
            .bg(p.selected_card_bg)
            .border_1()
            .border_color(p.primary.opacity(0.45))
            .opacity(move || if selected().is_some() { 1_f32 } else { 0. })
            .translate_x(move || selected().map_or(px(0.), |f| f.origin.x))
            .transition_transform()
            .duration(move || if slide.get() { capsule::SLIDE_MS } else { 0. });
        let tab_button = {
            let p = p.clone();
            move |tab: HistoryTab, label_key: &'static str| {
                let fg = p.sidebar_text;
                let muted = p.muted;
                let label = i18n::t!(label_key).into_owned();
                let active = move || active_tab.get() == tab;
                capsule::pressable(
                    panel_motion(),
                    text(label.clone())
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || if active() { fg } else { muted }),
                )
                .accessibility_label(label)
                .selected(active)
                .px_3()
                .py_1()
                .rounded(px(capsule::CONTROL_RADIUS))
                .hover(move |s| {
                    s.bg(move || {
                        if active() {
                            p.pill_hover.opacity(0.)
                        } else {
                            p.pill_hover
                        }
                    })
                })
                .focus_visible(move |s| s.outline(px(2.)).outline_color(p.primary))
                .on_layout(move |f: &Bounds<Points>| {
                    let slot = tab as usize;
                    if frames.get_untracked()[slot] != Some(*f) {
                        slide.set(false);
                        frames.update(|a| a[slot] = Some(*f));
                    }
                })
                .on_press(move || {
                    if active_tab.get_untracked() != tab {
                        slide.set(
                            panel_motion() && frames.get_untracked().iter().all(Option::is_some),
                        );
                        batch(|| {
                            active_tab.set(tab);
                            refresh();
                        });
                    }
                })
            }
        };

        let tabs = view()
            .flex_row()
            .items_center()
            .gap_1()
            .p_1()
            .rounded(px(10.))
            .bg(p.well_bg)
            .border_1()
            .border_color(p.hairline)
            .child(marker)
            .child(tab_button(
                HistoryTab::Screenshots,
                "history.tab.screenshots",
            ))
            .child(tab_button(HistoryTab::Pins, "history.tab.pins"));

        let heading = view()
            .flex_row()
            .flex_1()
            .items_center()
            .gap_3()
            .child(
                text(i18n::t!("history.title").into_owned())
                    .text_xl()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.sidebar_text),
            )
            .child(tabs);

        let state = move |tab: HistoryTab| Actions {
            io: readers[tab as usize],
            error,
            busy,
            reload,
        };
        let p_cards = p.clone();
        let previous = std::cell::Cell::new(initial);
        let body = dynamic(move || {
            let tab = active_tab.get();
            let from = previous.replace(tab);
            let p = p_cards.clone();
            // Only tab switches own the entrance. A reply replaces the contents
            // without replaying the page transition or moving the selected marker.
            page_frame(from as usize, tab as usize, panel_motion())
                .child(dynamic(move || page(list, &p, state(tab))))
        });

        // Measure after NSH reserves the native controls, including left-side layouts.
        let wide = signal(false);
        let quick_actions = move || {
            let is_pins = active_tab.get() == HistoryTab::Pins;
            let mut row = view().flex_row().flex_wrap().gap_2();
            if is_pins {
                row = row.child(button(
                    i18n::t!("pin.history.pin_clipboard").into_owned(),
                    || launcher::launch_detached_args(&["pin", "--clipboard"]),
                ));
            }
            row.child(
                button(i18n::t!("pin.history.refresh").into_owned(), refresh)
                    .disabled(move || list.loading() || busy.get()),
            )
        };

        let heading = heading
            .on_layout(move |frame: &Bounds<Points>| wide.set(frame.size.width.0 >= 620.))
            .child(
                text(move || {
                    let Some(count) = count(list) else {
                        return String::new();
                    };
                    match active_tab.get() {
                        HistoryTab::Screenshots => {
                            i18n::t!("history.screenshots.subtitle", count = count).into_owned()
                        }
                        HistoryTab::Pins => {
                            i18n::t!("pin.history.subtitle", count = count).into_owned()
                        }
                    }
                })
                .text_color(p.muted)
                .truncate()
                .flex_1(),
            )
            .child(dynamic(move || wide.get().then(quick_actions)));

        let actions = dynamic(move || {
            let tab = active_tab.get();
            let state = state(tab);
            let mut row = view()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(dynamic(move || (!wide.get()).then(quick_actions)));
            #[cfg(target_os = "linux")]
            if tab == HistoryTab::Pins {
                row = row.child(button(i18n::t!("pin.menu.unlock_all").into_owned(), || {
                    launcher::launch_detached_args(&["pin", "--unlock"])
                }));
            }
            if tab == HistoryTab::Screenshots {
                row = row.child(button(
                    i18n::t!("history.screenshots.open_settings").into_owned(),
                    || launcher::launch_detached_args(&["settings", "export"]),
                ));
            }
            row.child(button(
                i18n::t!("pin.history.open_folder").into_owned(),
                move || {
                    state.run(
                        Failure::Open,
                        move || {
                            let folder = match tab {
                                HistoryTab::Screenshots => {
                                    model::screenshot_history::default_history_dir()?
                                }
                                HistoryTab::Pins => model::pin_history::default_history_dir()?,
                            };
                            fs::private_dir(&folder)?;
                            Ok(folder)
                        },
                        open_path,
                    );
                },
            ))
            .child(
                button(i18n::t!("pin.history.clear_all").into_owned(), move || {
                    let (title, detail) = match tab {
                        HistoryTab::Screenshots => (
                            i18n::t!("history.tab.screenshots").into_owned(),
                            i18n::t!("history.screenshots.confirm_clear").into_owned(),
                        ),
                        HistoryTab::Pins => (
                            i18n::t!("pin.history.title").into_owned(),
                            i18n::t!("pin.history.confirm_clear").into_owned(),
                        ),
                    };
                    confirm_action(
                        title,
                        detail,
                        i18n::t!("pin.history.clear_all").into_owned(),
                        move || {
                            if active_tab.get_untracked() == tab {
                                state.change(move || match tab {
                                    HistoryTab::Screenshots => {
                                        ScreenshotHistoryStore::default_store()?.clear()
                                    }
                                    HistoryTab::Pins => PinHistoryStore::default_store()?.clear(),
                                });
                            }
                        },
                    );
                })
                .disabled(move || busy.get() || count(list).unwrap_or_default() == 0),
            )
        });

        base.child(header(heading))
            .child(actions)
            .child(
                text(move || {
                    error
                        .get()
                        .map(|e| i18n::t!(e.key()).into_owned())
                        .unwrap_or_default()
                })
                .text_color(p.sidebar_text),
            )
            .child(scroll().flex_1().child(body))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::pin_history::NewPinRecord;

    #[test]
    fn history_actions_display_localized_recovery_instead_of_backend_details() {
        for failure in [
            Failure::Read,
            Failure::Preview,
            Failure::Change,
            Failure::Open,
            Failure::Copy,
        ] {
            let key = failure.key();
            let en = i18n::t!(key, locale = "en");
            let zh = i18n::t!(key, locale = "zh-CN");
            assert_ne!(en, key);
            assert_ne!(zh, key);
            assert_ne!(zh, en);
            assert!(zh.contains('无') || zh.contains('失'));
        }
    }

    #[test]
    fn blocked_history_read_does_not_hold_the_other_tab_or_replay_stale_work() -> Result<()> {
        use std::{sync::mpsc, time::Duration};
        let shots = worker()?;
        let pins = worker()?;
        let (release, wait) = mpsc::channel();
        let (done, events) = mpsc::channel();
        let started = done.clone();
        let (job, first) = request(move || {
            started.send("locked")?;
            wait.recv()?;
            Ok(())
        });
        shots.send_blocking(job).unwrap();
        let timeout = Duration::from_secs(3);
        assert_eq!(events.recv_timeout(timeout)?, "locked");
        let stale = done.clone();
        let (job, canceled) = request(move || Ok(stale.send("stale")?));
        shots.send_blocking(job).unwrap();
        drop(canceled);
        let other = done.clone();
        let (job, active) = request(move || Ok(other.send("pins")?));
        pins.send_blocking(job).unwrap();
        assert_eq!(events.recv_timeout(timeout)?, "pins");
        active.recv_blocking()??;
        release.send(())?;
        first.recv_blocking()??;
        let (job, retry) = request(move || Ok(done.send("retry")?));
        shots.send_blocking(job).unwrap();
        assert_eq!(events.recv_timeout(timeout)?, "retry");
        retry.recv_blocking()??;
        Ok(())
    }

    #[test]
    fn existing_pin_card_follows_a_replaced_raster_until_deleted() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = PinHistoryStore::at(dir.path().to_owned());
        let rect = geometry::Bounds::default();
        let entry = store
            .record(
                NewPinRecord {
                    width: 1,
                    height: 1,
                    rgba: &[10; 4],
                    rect,
                    opacity: 100,
                    label: None,
                },
                2,
            )?
            .unwrap();
        let source = Source {
            path: store.png_path(&entry),
            pin: Some((store.clone(), entry.id.clone())),
        };
        assert!(store.update_entry(&entry.id, rect, 80, Some((2, 1, &[88; 8])))?);
        assert!(!source.path.exists());
        assert_eq!(source.resolve()?, store.png_path(&store.latest().unwrap()));
        assert!(thumbnail(&source).is_ok());
        store.clear()?;
        assert!(source.resolve().is_err());
        assert!(thumbnail(&source).is_err());
        Ok(())
    }
}

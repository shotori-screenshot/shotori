//! Unified History browser for copied screenshots and floating pins.
//! Both tabs share the same bounded thumbnail decoder and card grid while
//! staying backed by separate private stores.
use super::*;
use nsh_core::element::ImageSrc;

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
    error: Signal<String>,
) -> async_channel::Receiver<Result<ImageSrc, String>> {
    // One sequential worker bounds memory even for histories of long captures.
    let (tx, rx) = async_channel::bounded(2);
    if let Err(e) = std::thread::Builder::new()
        .name("history-thumbnails".into())
        .spawn(move || {
            for source in sources {
                if tx.is_closed() {
                    break;
                }
                if tx
                    .send_blocking(thumbnail(&source).map_err(|e| e.to_string()))
                    .is_err()
                {
                    break;
                }
            }
        })
    {
        error.set(e.to_string());
    }
    rx
}

fn icon_action(
    icon_name: &'static str,
    label_key: &'static str,
    on_press: impl Fn() + 'static,
) -> impl IntoElement {
    icon_button(icon_name, i18n::t!(label_key).into_owned()).on_press(on_press)
}

fn history_card(
    p: &palette::SettingsSurfaces,
    source: Source,
    src: Signal<Option<ImageSrc>>,
    meta: String,
    label: Option<String>,
    actions: impl IntoElement,
    error: Signal<String>,
) -> impl IntoElement {
    let mut card = view()
        .w(px(272.))
        .on_context_menu(move |_: &nsh_core::ContextMenuEvent| {
            use nsh_core::element::desktop::{MenuItem, popup_menu};
            let source = source.clone();
            drop(popup_menu(vec![
                MenuItem::new(i18n::t!("pin.history.reveal").into_owned()).on_select(move || {
                    let path = match source.resolve() {
                        Ok(path) => path,
                        Err(e) => return error.set(e.to_string()),
                    };
                    let result = nsh_core::element::reveal_path(path);
                    spawn(async move {
                        if let Err(err) = result.await {
                            error.set(err);
                        }
                    });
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

fn render_screenshots(
    store: &Rc<ScreenshotHistoryStore>,
    p: &palette::SettingsSurfaces,
    reload: Signal<usize>,
    error: Signal<String>,
    count: Signal<usize>,
) -> impl IntoElement {
    let entries = store.entries();
    let enabled = screenshot_history_enabled();
    count.set(entries.len());
    let mut cards = view().flex_row().flex_wrap().gap_4().p_3();
    if entries.is_empty() {
        let (title_key, body_key) = if enabled {
            (
                "history.screenshots.empty_title",
                "history.screenshots.empty_body",
            )
        } else {
            (
                "history.screenshots.disabled_title",
                "history.screenshots.disabled_body",
            )
        };
        let mut empty = view()
            .items_center()
            .w_full()
            .py_4()
            .gap_2()
            .child(text(i18n::t!(title_key).into_owned()).text_color(p.sidebar_text))
            .child(text(i18n::t!(body_key).into_owned()).text_color(p.muted));
        if !enabled {
            empty = empty.child(view().pt_2().child(button(
                i18n::t!("history.screenshots.open_settings").into_owned(),
                || launcher::launch_detached_args(&["settings", "export"]),
            )));
        }
        return cards.child(empty);
    }

    let sources: Vec<_> = entries
        .iter()
        .map(|item| Source {
            path: store.png_path(item),
            pin: None,
        })
        .collect();
    let rx = spawn_thumbnails(sources.clone(), error);
    let mut previews = Vec::new();
    for (item, source) in entries.into_iter().zip(sources) {
        let src = signal(None::<ImageSrc>);
        previews.push(src);
        let edit_id = item.id.clone();
        let copy_id = item.id.clone();
        let save_id = item.id.clone();
        let pin_id = item.id.clone();
        let delete_id = item.id.clone();
        let copy_store = store.clone();
        let save_store = store.clone();
        let remove_store = store.clone();

        let actions = view()
            .flex_row()
            .gap_1()
            .items_center()
            .child(button(
                i18n::t!("history.screenshots.annotate").into_owned(),
                move || launcher::launch_detached_args(&["history", "--edit", &edit_id]),
            ))
            .child(icon_action("copy", "toolbar.copy", move || {
                let res = copy_store
                    .load_entry(&copy_id)
                    .and_then(|(entry, rgba)| crate::copy(entry.width, entry.height, &rgba));
                if let Err(e) = res {
                    error.set(e.to_string());
                }
            }))
            .child(icon_action("save", "toolbar.save", move || {
                let res = save_store.load_entry(&save_id).map(|(entry, rgba)| {
                    save_dialog::save_as(entry.width, entry.height, &rgba);
                });
                if let Err(e) = res {
                    error.set(e.to_string());
                }
            }))
            .child(icon_action("pin", "common.pin", move || {
                launcher::launch_detached_args(&["history", "--pin", &pin_id]);
            }))
            .child(icon_action(
                "trash",
                "native_shell.remove",
                move || match remove_store.remove(&delete_id) {
                    Ok(_) => reload.update(|n| *n += 1),
                    Err(e) => error.set(e.to_string()),
                },
            ));

        let meta = format!(
            "{} × {}   {}",
            item.width,
            item.height,
            item.formatted_timestamp()
        );
        cards = cards.child(history_card(p, source, src, meta, None, actions, error));
    }
    spawn(async move {
        for target in previews {
            match rx.recv().await {
                Ok(Ok(img)) => target.set(Some(img)),
                Ok(Err(e)) => error.set(e),
                Err(_) => break,
            }
        }
    });
    cards
}

fn render_pins(
    store: &Rc<PinHistoryStore>,
    p: &palette::SettingsSurfaces,
    reload: Signal<usize>,
    error: Signal<String>,
    count: Signal<usize>,
) -> impl IntoElement {
    let entries = store.entries();
    count.set(entries.len());
    let mut cards = view().flex_row().flex_wrap().gap_4().p_3();
    if entries.is_empty() {
        return cards.child(
            view()
                .items_center()
                .w_full()
                .py_4()
                .gap_2()
                .child(
                    text(i18n::t!("pin.history.empty_title").into_owned())
                        .text_color(p.sidebar_text),
                )
                .child(text(i18n::t!("pin.history.empty_body").into_owned()).text_color(p.muted)),
        );
    }

    let sources: Vec<_> = entries
        .iter()
        .map(|item| Source {
            path: store.png_path(item),
            pin: Some((store.as_ref().clone(), item.id.clone())),
        })
        .collect();
    let rx = spawn_thumbnails(sources.clone(), error);
    let mut previews = Vec::new();
    for (item, source) in entries.into_iter().zip(sources) {
        let src = signal(None::<ImageSrc>);
        previews.push(src);
        let id = item.id.clone();
        let copy_id = id.clone();
        let save_id = id.clone();
        let delete_id = id.clone();
        let copy_store = store.clone();
        let save_store = store.clone();
        let remove = store.clone();

        let actions = view()
            .flex_row()
            .gap_1()
            .items_center()
            .child(button(i18n::t!("common.pin").into_owned(), move || {
                launcher::launch_detached_args(&["pin", "--restore-id", &id])
            }))
            .child(icon_action("copy", "toolbar.copy", move || {
                let res = copy_store
                    .load_entry(&copy_id)
                    .and_then(|(entry, rgba)| crate::copy(entry.width, entry.height, &rgba));
                if let Err(e) = res {
                    error.set(e.to_string());
                }
            }))
            .child(icon_action("save", "toolbar.save", move || {
                let res = save_store.load_entry(&save_id).map(|(entry, rgba)| {
                    save_dialog::save_pin(entry.width, entry.height, &rgba);
                });
                if let Err(e) = res {
                    error.set(e.to_string());
                }
            }))
            .child(icon_action(
                "trash",
                "native_shell.remove",
                move || match remove.remove(&delete_id) {
                    Ok(_) => reload.update(|n| *n += 1),
                    Err(e) => error.set(e.to_string()),
                },
            ));

        let meta = format!(
            "{} × {}   {}",
            item.width,
            item.height,
            item.formatted_timestamp()
        );
        cards = cards.child(history_card(
            p,
            source,
            src,
            meta,
            Some(item.label.unwrap_or_default()),
            actions,
            error,
        ));
    }
    spawn(async move {
        for target in previews {
            match rx.recv().await {
                Ok(Ok(img)) => target.set(Some(img)),
                Ok(Err(e)) => error.set(e),
                Err(_) => break,
            }
        }
    });
    cards
}

pub(super) fn body(initial: HistoryTab) -> impl IntoElement {
    let p = palette::surfaces();
    let active_tab = signal(initial);
    let reload = signal(0usize);
    let error = signal(String::new());
    let count = signal(0usize);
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
                    slide.set(panel_motion() && frames.get_untracked().iter().all(Option::is_some));
                    error.set(String::new());
                    active_tab.set(tab);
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

    let (screenshot_store, pin_store) = match (
        ScreenshotHistoryStore::default_store(),
        PinHistoryStore::default_store(),
    ) {
        (Ok(s), Ok(pins)) => (Rc::new(s), Rc::new(pins)),
        (Err(e), _) | (_, Err(e)) => {
            return base
                .child(header(heading))
                .child(text(e.to_string()).text_color(p.sidebar_text));
        }
    };

    let s_body = screenshot_store.clone();
    let p_body = pin_store.clone();
    let p_cards = p.clone();
    let previous = std::cell::Cell::new(initial);
    let body = dynamic(move || {
        reload.get();
        let tab = active_tab.get();
        let from = previous.replace(tab);
        let cards = match tab {
            HistoryTab::Screenshots => {
                render_screenshots(&s_body, &p_cards, reload, error, count).into_element()
            }
            HistoryTab::Pins => render_pins(&p_body, &p_cards, reload, error, count).into_element(),
        };
        page_frame(from as usize, tab as usize, panel_motion()).child(cards)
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
        row.child(button(
            i18n::t!("pin.history.refresh").into_owned(),
            move || reload.update(|v| *v += 1),
        ))
    };

    let heading = heading
        .on_layout(move |frame: &Bounds<Points>| wide.set(frame.size.width.0 >= 620.))
        .child(
            text(move || match active_tab.get() {
                HistoryTab::Screenshots => {
                    i18n::t!("history.screenshots.subtitle", count = count.get()).into_owned()
                }
                HistoryTab::Pins => {
                    i18n::t!("pin.history.subtitle", count = count.get()).into_owned()
                }
            })
            .text_color(p.muted)
            .truncate()
            .flex_1(),
        )
        .child(dynamic(move || wide.get().then(quick_actions)));

    let s_folder = screenshot_store.dir().to_owned();
    let p_folder = pin_store.dir().to_owned();
    let s_clear = screenshot_store.clone();
    let p_clear = pin_store.clone();

    let actions = dynamic(move || {
        let tab = active_tab.get();
        let folder = match tab {
            HistoryTab::Screenshots => s_folder.clone(),
            HistoryTab::Pins => p_folder.clone(),
        };
        let s_clear = s_clear.clone();
        let p_clear = p_clear.clone();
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
                if let Err(err) = fs::private_dir(&folder) {
                    eprintln!("[shotori] history dir: {err}");
                }
                open_path(folder.clone());
            },
        ))
        .child(button(
            i18n::t!("pin.history.clear_all").into_owned(),
            move || {
                let s_clear = s_clear.clone();
                let p_clear = p_clear.clone();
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
                        let res = match tab {
                            HistoryTab::Screenshots => s_clear.clear(),
                            HistoryTab::Pins => p_clear.clear(),
                        };
                        match res {
                            Ok(()) => reload.update(|v| *v += 1),
                            Err(e) => error.set(e.to_string()),
                        }
                    },
                );
            },
        ))
    });

    base.child(header(heading))
        .child(actions)
        .child(text(move || error.get()).text_color(p.sidebar_text))
        .child(scroll().flex_1().child(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use model::pin_history::NewPinRecord;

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

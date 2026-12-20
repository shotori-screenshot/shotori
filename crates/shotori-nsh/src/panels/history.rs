//! Pin history uses the original card geometry and the bounded PNG decoder.
use super::*;
use nsh_core::element::ImageSrc;
const THUMB_MAX_SIDE: u32 = 320;
fn thumbnail(path: &Path) -> Result<ImageSrc> {
    let image = fs::history_png(path)?;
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
pub(super) fn body() -> impl IntoElement {
    let p = palette::surfaces();
    let reload = signal(0usize);
    let error = signal(String::new());
    let count = signal(0usize);
    let base = view().flex_1().px_4().pb_4().gap_3().bg(p.canvas_bg);
    let heading = view().flex_row().flex_1().items_center().gap_3().child(
        text(i18n::t!("pin.history.title").into_owned())
            .text_xl()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(p.sidebar_text),
    );
    let store = match PinHistoryStore::default_store() {
        Ok(store) => Rc::new(store),
        Err(e) => {
            return base
                .child(header(heading))
                .child(text(e.to_string()).text_color(p.sidebar_text));
        }
    };
    let folder = store.dir().to_owned();
    let clear = store.clone();
    let body = dynamic(move || {
        reload.get();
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
                    .child(
                        text(i18n::t!("pin.history.empty_body").into_owned()).text_color(p.muted),
                    ),
            );
        }
        // One sequential worker bounds memory even for histories of long captures.
        let paths = entries
            .iter()
            .map(|item| store.png_path(item))
            .collect::<Vec<_>>();
        let (tx, rx) = async_channel::bounded(2);
        if let Err(e) = std::thread::Builder::new()
            .name("history-thumbnails".into())
            .spawn(move || {
                for path in paths {
                    if tx.is_closed() {
                        break;
                    }
                    if tx
                        .send_blocking(thumbnail(&path).map_err(|e| e.to_string()))
                        .is_err()
                    {
                        break;
                    }
                }
            })
        {
            error.set(e.to_string());
        }
        let mut previews = Vec::new();
        for item in entries {
            let path = store.png_path(&item);
            let src = signal(None::<ImageSrc>);
            previews.push(src);
            let id = item.id.clone();
            let copy_id = id.clone();
            let save_id = id.clone();
            let copy_store = store.clone();
            let save_store = store.clone();
            let remove = store.clone();
            let buttons = view()
                .flex_row()
                .gap_1()
                .items_center()
                .child(button(i18n::t!("common.pin").into_owned(), move || {
                    launcher::launch_detached_args(&["pin", "--restore-id", &id])
                }));
            let mut actions = buttons;
            for (icon, key) in [
                ("copy", "toolbar.copy"),
                ("save", "toolbar.save"),
                ("trash", "native_shell.remove"),
            ] {
                let copy_store = copy_store.clone();
                let save_store = save_store.clone();
                let remove = remove.clone();
                let copy_id = copy_id.clone();
                let save_id = save_id.clone();
                let delete_id = item.id.clone();
                let hover = p.pill_hover;
                actions = actions.child(
                    nsh_base::button()
                        .size(px(30.))
                        .rounded(px(7.))
                        .hover(move |s| s.bg(hover))
                        .items_center()
                        .justify_center()
                        .child(preferences::icon(icon, 16.))
                        .accessibility_label(i18n::t!(key).into_owned())
                        .on_press(move || {
                            let result = match icon {
                                "copy" => {
                                    copy_store.load_entry(&copy_id).and_then(|(entry, rgba)| {
                                        crate::copy(entry.width, entry.height, &rgba)
                                    })
                                }
                                "save" => save_store.load_entry(&save_id).map(|(entry, rgba)| {
                                    save_dialog::save_pin(entry.width, entry.height, &rgba);
                                }),
                                _ => remove
                                    .remove(&delete_id)
                                    .map(|_| reload.update(|n| *n += 1)),
                            };
                            if let Err(e) = result {
                                error.set(e.to_string())
                            }
                        }),
                );
            }
            cards = cards.child(
                view()
                    .w(px(272.))
                    .on_context_menu(move |_: &nsh_core::ContextMenuEvent| {
                        use nsh_core::element::desktop::{MenuItem, popup_menu};
                        let path = path.clone();
                        drop(popup_menu(vec![
                            MenuItem::new(i18n::t!("pin.history.reveal").into_owned()).on_select(
                                move || {
                                    let result = nsh_core::element::reveal_path(path.clone());
                                    spawn(async move {
                                        if let Err(err) = result.await {
                                            error.set(err);
                                        }
                                    });
                                },
                            ),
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
                                src.get().map(|img| {
                                    image(img).w_full().h_full().object_fit(ResizeMode::Contain)
                                })
                            })),
                    )
                    .child(
                        text(format!(
                            "{} × {}   {}",
                            item.width,
                            item.height,
                            item.formatted_timestamp()
                        ))
                        .text_sm()
                        .text_color(p.muted),
                    )
                    .child(text(item.label.unwrap_or_default()).text_color(p.sidebar_text))
                    .child(actions),
            );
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
    });
    // Measure after NSH reserves the native controls, including left-side layouts.
    let wide = signal(false);
    let quick_actions = move || {
        view()
            .flex_row()
            .flex_wrap()
            .gap_2()
            .child(button(
                i18n::t!("pin.history.pin_clipboard").into_owned(),
                || launcher::launch_detached_args(&["pin", "--clipboard"]),
            ))
            .child(button(
                i18n::t!("pin.history.refresh").into_owned(),
                move || reload.update(|v| *v += 1),
            ))
    };
    let heading = heading
        .on_layout(move |frame: &Bounds<Points>| wide.set(frame.size.width.0 >= 560.))
        .child(
            text(move || i18n::t!("pin.history.subtitle", count = count.get()).into_owned())
                .text_color(p.muted)
                .truncate()
                .flex_1(),
        )
        .child(dynamic(move || wide.get().then(quick_actions)));
    let actions = view()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(dynamic(move || (!wide.get()).then(quick_actions)));
    #[cfg(target_os = "linux")]
    let actions = actions.child(button(i18n::t!("pin.menu.unlock_all").into_owned(), || {
        launcher::launch_detached_args(&["pin", "--unlock"])
    }));
    base.child(header(heading))
        .child(
            actions
                .child(button(
                    i18n::t!("pin.history.open_folder").into_owned(),
                    move || open_path(folder.clone()),
                ))
                .child(button(
                    i18n::t!("pin.history.clear_all").into_owned(),
                    move || {
                        let clear = clear.clone();
                        confirm_action(
                            i18n::t!("pin.history.title").into_owned(),
                            i18n::t!("pin.history.confirm_clear").into_owned(),
                            i18n::t!("pin.history.clear_all").into_owned(),
                            move || match clear.clear() {
                                Ok(()) => reload.update(|v| *v += 1),
                                Err(e) => error.set(e.to_string()),
                            },
                        );
                    },
                )),
        )
        .child(text(move || error.get()).text_color(p.sidebar_text))
        .child(scroll().flex_1().child(body))
}

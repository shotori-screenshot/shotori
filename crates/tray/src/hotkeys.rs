//! NSH components run on the engine thread. Both RegisterHotKey and
//! Carbon registrations belong to the thread pumping native events.
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use nsh_core::{
    element::{effect, run_on_main_thread, spawn},
    prelude::*,
};
use std::{cell::RefCell, collections::BTreeMap};

type Bindings = BTreeMap<String, String>;

thread_local! {
    static REGISTRY: RefCell<Option<Registry>> = const { RefCell::new(None) };
}

struct Registry {
    manager: GlobalHotKeyManager,
    active: BTreeMap<u32, HotKey>,
}

pub(super) fn shutdown() {
    REGISTRY.with(|slot| drop(slot.take()));
}

fn native(chord: &str) -> Option<HotKey> {
    actions::tray_chord(chord)?
        .replace("ctrl-", "CmdOrCtrl-")
        .replace('-', "+")
        .parse()
        .ok()
}

impl Registry {
    fn sync(&mut self, bindings: Bindings) -> BTreeMap<u32, String> {
        reconcile(
            &mut self.active,
            bindings,
            |key| self.manager.register(key),
            |key| self.manager.unregister(key),
        )
    }
}

fn reconcile<E: std::fmt::Display>(
    active: &mut BTreeMap<u32, HotKey>,
    bindings: Bindings,
    mut register: impl FnMut(HotKey) -> Result<(), E>,
    mut unregister: impl FnMut(HotKey) -> Result<(), E>,
) -> BTreeMap<u32, String> {
    let mut routes = BTreeMap::new();
    for (action, chord) in bindings {
        if chord.is_empty() {
            continue;
        }
        let Some(key) = native(&chord) else {
            eprintln!("[shotori] unsupported shortcut {chord} for {action}");
            continue;
        };
        if let std::collections::btree_map::Entry::Vacant(entry) = active.entry(key.id()) {
            if let Err(err) = register(key) {
                eprintln!("[shotori] cannot register {chord} for {action}: {err}");
                continue;
            }
            entry.insert(key);
        }
        routes.insert(key.id(), action);
    }
    active.retain(|id, key| {
        if routes.contains_key(id) {
            return true;
        }
        if let Err(err) = unregister(*key) {
            eprintln!("[shotori] cannot unregister {key:?}: {err}");
            return true;
        }
        false
    });
    routes
}

pub(super) fn start(initial: Bindings) -> (Signal<Bindings>, Signal<Bindings>) {
    let bindings = signal(initial);
    let failed = signal(Bindings::new());
    let routes = signal(BTreeMap::<u32, String>::new());
    let (send, mut events) = tokio::sync::mpsc::unbounded_channel();
    GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
        if event.state == HotKeyState::Pressed && send.send(event.id).is_err() {
            eprintln!("[shotori] tray event receiver closed");
        }
    }));
    spawn(async move {
        while let Some(id) = events.recv().await {
            if let Some(action) = routes.get_untracked().get(&id) {
                super::invoke(action);
            }
        }
    });
    effect(move || {
        let next = bindings.get();
        let mut unavailable = next.clone();
        let update = run_on_main_thread(move || {
            REGISTRY.with(|slot| {
                let mut slot = slot.borrow_mut();
                if next.values().all(String::is_empty) {
                    drop(slot.take());
                    return Ok(BTreeMap::new());
                }
                if slot.is_none() {
                    let manager = GlobalHotKeyManager::new()?;
                    *slot = Some(Registry {
                        manager,
                        active: BTreeMap::new(),
                    });
                }
                Ok::<_, global_hotkey::Error>(
                    slot.as_mut().map(|r| r.sync(next)).unwrap_or_default(),
                )
            })
        });
        spawn(async move {
            match update.await {
                Ok(Ok(active)) => {
                    for action in active.values() {
                        unavailable.remove(action);
                    }
                    routes.set(active);
                }
                Ok(Err(err)) => eprintln!("[shotori] global shortcuts unavailable: {err}"),
                Err(err) => eprintln!("[shotori] shortcut update failed: {err:?}"),
            }
            unavailable.retain(|_, chord| !chord.is_empty());
            failed.set(unavailable);
        });
    });
    (bindings, failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opt_in_updates_retain_successful_keys_and_release_removed_ones() {
        let mut active = BTreeMap::new();
        let mut keys = actions::default_tray_keys();
        let none = reconcile::<&str>(&mut active, keys.clone(), |_| panic!(), |_| panic!());
        assert!(none.is_empty());
        let capture = native("ctrl-alt-a").unwrap();
        keys.insert("capture".into(), "ctrl-alt-a".into());
        keys.insert("pin_clipboard".into(), "f8".into());
        let routes = reconcile(
            &mut active,
            keys.clone(),
            |key| {
                if key == capture {
                    Ok(())
                } else {
                    Err("occupied")
                }
            },
            |_| panic!(),
        );
        assert_eq!(routes, BTreeMap::from([(capture.id(), "capture".into())]));
        keys.remove("pin_clipboard");
        assert_eq!(
            reconcile::<&str>(&mut active, keys, |_| panic!(), |_| panic!()),
            routes
        );
        let removed = reconcile::<&str>(
            &mut active,
            Bindings::new(),
            |_| panic!(),
            |key| {
                assert_eq!(key, capture);
                Ok(())
            },
        );
        assert!(active.is_empty() && removed.is_empty());
    }

    #[test]
    fn native_mapping_preserves_modifiers_and_rejects_unsafe_keys() {
        use global_hotkey::hotkey::{CMD_OR_CTRL, Code, Modifiers};
        assert_eq!(
            native("alt-ctrl-a"),
            Some(HotKey::new(Some(CMD_OR_CTRL | Modifiers::ALT), Code::KeyA))
        );
        assert!(native("f8").is_some());
        assert!(native("ctrl-shift-7").is_some());
        for key in ["", "a", "shift-x", "fn-x", "ctrl-oops", "f25"] {
            assert!(native(key).is_none());
        }
    }
}

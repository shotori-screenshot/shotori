//! Umbriel replaces the whole window_rule array on config-set. Append a
//! final output-specific rule in memory and preserve the original layer
//! (file vs runtime override) so a reload during capture still takes effect.

use std::fs::File;
use std::path::Path;
use std::time::{Duration, Instant};

use platform::effects::{EffectsScope, Restore};
use serde_json::{Value, json};

use crate::umbriel;

const KEY: &str = "window_rule";

pub(super) fn enter(scope: &EffectsScope) -> Option<Restore> {
    let path = umbriel::socket_path()?;
    // Two independent snapshots of this array cannot safely be undone
    // out of order. A second capture can still sample without an override.
    let lock_path = crate::ipc::endpoint("umbriel-effects")
        .ok()?
        .with_extension("lock");
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(lock_path)
        .ok()?;
    lock.try_lock().ok()?;
    let change = apply(&scope.output, &client(&path))?;
    println!(
        "[shotori] scroll: temporarily disabled Umbriel transparency and blur on {}",
        scope.output
    );
    Some(Box::new(move || {
        if !change.restore(&client(&path)) && !change.restore(&client(&path)) {
            eprintln!("[shotori] scroll: could not restore Umbriel window rules");
        }
        drop(lock);
    }))
}

fn client(path: &Path) -> impl Fn(&str, &[&str]) -> Option<Value> {
    let deadline = Instant::now() + Duration::from_millis(800);
    move |cmd, args| umbriel::request(path, cmd, args, deadline)
}

struct Rules {
    runtime: bool,
    entries: Vec<Value>,
}

fn rules(reply: Value) -> Option<Rules> {
    // Umbriel 1.1 omits the key entirely when no window rules are defined.
    // Any other error must leave the compositor untouched.
    if reply["err"] == "unknown config key: window_rule" {
        return Some(Rules {
            runtime: false,
            entries: Vec::new(),
        });
    }
    let result = reply.get("ok")?;
    Some(Rules {
        runtime: result.get("override")?.as_bool()?,
        entries: result.get("value")?.as_array()?.clone(),
    })
}

fn capture_rule(output: &str) -> Value {
    // match.output is a regular expression, including for MST names
    // containing dots. A region can be moved within the same output.
    let mut pattern = String::from("^");
    for ch in output.chars() {
        if r"\.^$|?*+()[]{}".contains(ch) {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('$');
    json!({
        "match":{"output":pattern}, "opacity":1.0, "blur":false,
        "blur_client_requests":false, "blur_popups":false, "backdrop_effect":"off"
    })
}

struct Change {
    applied: Vec<Value>,
    original_override: Option<String>,
}

type Call<'a> = dyn Fn(&str, &[&str]) -> Option<Value> + 'a;

fn apply(output: &str, call: &Call<'_>) -> Option<Change> {
    if output.is_empty() {
        return None;
    }
    let Rules {
        runtime,
        mut entries,
    } = rules(call("config-get", &[KEY])?)?;
    let extra = capture_rule(output);
    if !entries.iter().all(Value::is_object) || entries.last() == Some(&extra) {
        return None;
    }
    // Refuse any existing rule that cannot survive the JSON → TOML
    // conversion. A lossy snapshot could also defeat the restore check.
    let mut value = toml::Value::try_from(&entries).ok()?;
    if serde_json::to_value(&value).ok()?.as_array()? != &entries {
        return None;
    }
    let original_override = runtime.then(|| value.to_string());
    value
        .as_array_mut()?
        .push(toml::Value::try_from(&extra).ok()?);
    entries.push(extra);
    let change = Change {
        applied: entries,
        original_override,
    };
    let result = call("config-set", &[KEY, &value.to_string()]);
    if result.as_ref().is_some_and(|r| r.get("err").is_some()) {
        eprintln!("[shotori] scroll: Umbriel rejected temporary window rules");
        return None;
    }
    // A lost acknowledgement can still mean the write succeeded. Keep
    // the conditional undo armed instead of leaving a live override.
    Some(change)
}

impl Change {
    fn restore(&self, call: &Call<'_>) -> bool {
        let Some(now) = call("config-get", &[KEY]).and_then(rules) else {
            return false;
        };
        if !now.runtime || now.entries != self.applied {
            // A settings editor replaced or removed our override.
            return true;
        }
        let reply = match &self.original_override {
            Some(value) => call("config-set", &[KEY, value]),
            None => call("config-unset", &[KEY]),
        };
        reply.is_some_and(|v| v.get("ok").is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn decode(value: &str) -> Value {
        let table: toml::Table = toml::from_str(&format!("rules = {value}")).unwrap();
        serde_json::to_value(&table["rules"]).unwrap()
    }

    #[test]
    fn preserves_rule_order_and_restores_the_original_layer() {
        let existing = json!([
            {"match":{"app_id":r"^org\.app$"}, "opacity":0.55, "blur":true},
            {"match":{"title":"a \"quoted\" title"}, "default_floating_size_px":{"width":820}}
        ]);
        for runtime in [false, true] {
            let before = json!({"ok":{"override":runtime, "value":existing}});
            let current = RefCell::new(before.clone());
            let call = |cmd: &str, args: &[&str]| {
                assert_eq!(args[0], KEY);
                match cmd {
                    "config-get" => return Some(current.borrow().clone()),
                    "config-set" => {
                        *current.borrow_mut() =
                            json!({"ok":{"override":true, "value":decode(args[1])}})
                    }
                    "config-unset" => *current.borrow_mut() = before.clone(),
                    _ => panic!("unexpected command {cmd}"),
                }
                Some(json!({"ok":null}))
            };
            let change = apply("DP-2.1", &call).unwrap();
            assert_eq!(
                current.borrow()["ok"]["value"],
                json!([
                    existing[0], existing[1],
                    {"match":{"output":r"^DP-2\.1$"}, "opacity":1.0, "blur":false,
                     "blur_client_requests":false, "blur_popups":false, "backdrop_effect":"off"}
                ])
            );
            assert!(apply("DP-2.1", &call).is_none());
            assert!(change.restore(&call));
            assert_eq!(*current.borrow(), before);
        }
    }

    #[test]
    fn missing_key_and_lost_write_reply_still_allow_undo() {
        let change = apply("DP-1", &|cmd, _| match cmd {
            "config-get" => Some(json!({"err":"unknown config key: window_rule"})),
            "config-set" => None,
            _ => panic!("unexpected command {cmd}"),
        })
        .unwrap();
        assert!(!change.restore(&|_, _| None));
        let removed = std::cell::Cell::new(false);
        assert!(change.restore(&|cmd, _| match cmd {
            "config-get" => Some(json!({"ok":{"override":true, "value":[capture_rule("DP-1")]}})),
            "config-unset" => {
                removed.set(true);
                Some(json!({"ok":null}))
            }
            _ => panic!("unexpected command {cmd}"),
        }));
        assert!(removed.get());
    }

    #[test]
    fn leaves_external_changes_and_unreadable_rules_alone() {
        let change = Change {
            applied: vec![capture_rule("DP-1")],
            original_override: None,
        };
        for reply in [
            json!({"ok":{"override":false, "value":change.applied}}),
            json!({"ok":{"override":true, "value":[{"opacity":0.4}]}}),
        ] {
            assert!(change.restore(&|cmd, _| {
                assert_eq!(cmd, "config-get");
                Some(reply.clone())
            }));
        }
        for reply in [
            json!({"err":"permission denied"}),
            json!({"ok":{"value":[]}}),
            json!({"ok":{"override":true,"value":[null]}}),
            json!({"ok":{"override":false,"value":[{"opacity":null}]}}),
        ] {
            assert!(
                apply("DP-1", &|cmd, _| {
                    assert_eq!(cmd, "config-get");
                    Some(reply.clone())
                })
                .is_none()
            );
        }
        assert!(
            apply("DP-1", &|cmd, _| match cmd {
                "config-get" => Some(json!({"ok":{"override":false, "value":[]}})),
                "config-set" => Some(json!({"err":"invalid rule"})),
                _ => panic!("unexpected command {cmd}"),
            })
            .is_none()
        );
    }
}

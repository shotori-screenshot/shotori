//! Linux has no shared window tree. Try the advertised IPC endpoints in
//! priority order, stopping even on a successful empty snapshot.

use super::{CompositorSnapshot, hyprland, niri, sway, umbriel};
use platform::BackendError;
use std::time::Instant;

type Query = fn() -> Option<CompositorSnapshot>;

const PROVIDERS: [(&str, &str, Query); 4] = [
    ("NIRI_SOCKET", "niri (NIRI_SOCKET)", niri::query),
    ("SWAYSOCK", "sway / i3 IPC (SWAYSOCK)", sway::query),
    (
        "HYPRLAND_INSTANCE_SIGNATURE",
        "Hyprland (HYPRLAND_INSTANCE_SIGNATURE)",
        hyprland::query,
    ),
    ("UMBRIEL_SOCKET", "Umbriel (UMBRIEL_SOCKET)", umbriel::query),
];

fn advertised(
    has: impl Fn(&str) -> bool,
    on_umbriel: bool,
) -> impl Iterator<Item = (&'static str, Query)> {
    // Nested Umbriel inherits the host's SWAYSOCK. Even a successful
    // GET_TREE reply there would describe the wrong desktop.
    PROVIDERS
        .into_iter()
        .filter(move |(key, _, _)| !on_umbriel || *key == "UMBRIEL_SOCKET")
        .filter(move |(key, _, _)| has(key))
        .map(|(_, label, query)| (label, query))
}

fn available() -> impl Iterator<Item = (&'static str, Query)> {
    advertised(
        |key| match key {
            "UMBRIEL_SOCKET" => crate::umbriel::socket_path().is_some(),
            _ => std::env::var_os(key).is_some(),
        },
        crate::umbriel::current_desktop(),
    )
}

pub fn advertised_backend() -> Option<&'static str> {
    available().next().map(|(label, _)| label)
}

pub fn snapshot(deadline: Instant) -> anyhow::Result<CompositorSnapshot> {
    first_available(deadline, available().map(|(_, query)| query))
}

fn first_available(
    deadline: Instant,
    providers: impl IntoIterator<Item = Query>,
) -> anyhow::Result<CompositorSnapshot> {
    let mut attempted = false;
    for query in providers {
        if Instant::now() >= deadline {
            return Err(std::sync::mpsc::RecvTimeoutError::Timeout.into());
        }
        attempted = true;
        if let Some(snapshot) = query() {
            return Ok(snapshot);
        }
    }
    if attempted {
        anyhow::bail!("no window IPC provider returned a snapshot");
    }
    Err(BackendError::Unsupported("window discovery").into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostics_follow_query_priority_without_connecting() {
        assert_eq!(
            advertised(|_| true, false).next().unwrap().0,
            "niri (NIRI_SOCKET)"
        );
        assert_eq!(
            advertised(|k| k != "NIRI_SOCKET", false).next().unwrap().0,
            "sway / i3 IPC (SWAYSOCK)"
        );
        assert!(advertised(|_| false, false).next().is_none());
        assert_eq!(
            advertised(|k| k == "UMBRIEL_SOCKET", false)
                .next()
                .unwrap()
                .0,
            "Umbriel (UMBRIEL_SOCKET)"
        );
    }

    #[test]
    fn nested_umbriel_ignores_the_host_even_if_its_own_socket_is_missing() {
        let mut providers = advertised(|_| true, true);
        assert_eq!(providers.next().unwrap().0, "Umbriel (UMBRIEL_SOCKET)");
        assert!(providers.next().is_none());
        assert!(advertised(|k| k == "SWAYSOCK", true).next().is_none());
    }

    #[test]
    fn empty_desktop_is_a_success_and_stops_fallback() {
        let deadline = Instant::now() + std::time::Duration::from_secs(1);
        let providers: [Query; 3] = [
            || None,
            || Some(CompositorSnapshot::default()),
            || panic!("an empty desktop is authoritative"),
        ];
        assert_eq!(
            first_available(deadline, providers).unwrap(),
            CompositorSnapshot::default()
        );
        assert_eq!(
            first_available(deadline, []).unwrap_err().downcast_ref(),
            Some(&BackendError::Unsupported("window discovery"))
        );
        assert!(
            first_available(deadline, [providers[0]])
                .unwrap_err()
                .downcast_ref::<BackendError>()
                .is_none()
        );
        assert_eq!(
            first_available(Instant::now(), [providers[2]])
                .unwrap_err()
                .downcast_ref(),
            Some(&std::sync::mpsc::RecvTimeoutError::Timeout)
        );
    }
}

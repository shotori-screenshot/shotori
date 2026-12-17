//! Linux has no shared window tree. Try the advertised IPC endpoints in
//! priority order, stopping even on a successful empty snapshot.

use super::{CompositorSnapshot, hyprland, niri, sway};
use crate::platform::BackendError;
use std::time::Instant;

type Query = fn() -> Option<CompositorSnapshot>;

pub(super) fn snapshot(deadline: Instant) -> anyhow::Result<CompositorSnapshot> {
    let providers: [(&str, Query); 3] = [
        ("NIRI_SOCKET", niri::query),
        ("SWAYSOCK", sway::query),
        ("HYPRLAND_INSTANCE_SIGNATURE", hyprland::query),
    ];
    first_available(
        deadline,
        providers
            .into_iter()
            .filter(|(key, _)| std::env::var_os(key).is_some())
            .map(|(_, query)| query),
    )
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

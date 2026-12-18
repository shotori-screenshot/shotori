//! Notification protocol, escaping and lifetime belong to the Linux driver.
use platform::driver::{Notification, NotificationBackend};

impl NotificationBackend for crate::capture::Wayland {
    fn notify(&self, request: Notification<'_>) -> anyhow::Result<bool> {
        let Notification {
            summary,
            body,
            image,
            icon,
            action,
            timeout_secs,
        } = request;
        let timeout_ms = u32::from(timeout_secs) * 1000;
        let plain_timeout_ms = timeout_ms.min(3500);
        let mut n = notify_rust::Notification::new();
        n.appname("Shotori")
            .summary(&plain_summary(summary))
            .icon(platform::APP_ID)
            .hint(notify_rust::Hint::DesktopEntry(platform::APP_ID.into()))
            .body(&escape_markup(body))
            .timeout(notify_rust::Timeout::Milliseconds(plain_timeout_ms));

        if let Some(path) = icon {
            n.icon(&path.to_string_lossy());
        }
        if let Some(path) = image {
            n.image_path(&format!("file://{}", path.display()));
        }

        if let Some(label) = action {
            n.action("default", label)
                .timeout(notify_rust::Timeout::Milliseconds(timeout_ms));
        }
        let handle = n.show()?;
        let mut activated = false;
        if action.is_some() {
            // A watchdog bounds this child's lifetime: notification daemons
            // with persistent histories (quickshell, notification centers)
            // may never emit `NotificationClosed`, and `wait_for_action`
            // would then block forever — every screenshot would leave an
            // orphan process holding its fds and D-Bus connection (#23).
            // The 2s grace past `timeout_secs` lets a last-moment click win
            // the race, and any exit path reaps the thread with the process.
            let watchdog_secs = u64::from(timeout_secs) + 2;
            std::thread::Builder::new()
                .name("shotori-notify-watchdog".into())
                .spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(watchdog_secs));
                    std::process::exit(0);
                })?;

            handle.wait_for_action(|action| activated = action == "default");
        }
        Ok(activated)
    }
}
// The notification summary is plain text. Entity escaping belongs to the
// body only, otherwise "A & B" appears as "A &amp; B" on compliant daemons.
fn plain_summary(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Notification daemons may parse body markup, including OCR text and filenames.
fn escape_markup(text: &str) -> String {
    text.chars()
        .filter(|&c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    #[test]
    fn filenames_and_recognized_text_are_literal_notification_content() {
        assert_eq!(
            super::escape_markup("截图 <b>A&B</b>.png"),
            "截图 &lt;b&gt;A&amp;B&lt;/b&gt;.png"
        );
        assert_eq!(super::plain_summary("A & B\nC"), "A & B C");
        assert_eq!(super::escape_markup("a\u{1b}<b>"), "a&lt;b&gt;");
        assert_eq!(super::escape_markup("x > y\nA & B"), "x &gt; y\nA &amp; B");
    }
}

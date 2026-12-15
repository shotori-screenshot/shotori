//! # Clipboard: put pixels and text on the system clipboard
//!
//! Wayland uses the "resident offer" model: the data-source process must
//! stay alive for the clipboard to hold anything. Copy = hand the bytes
//! to a **background daemon** (a re-exec of ourselves with [`DAEMON_ARG`],
//! avoiding raw fork inside a multithreaded process) which connects to
//! the compositor and serves paste requests until someone else takes the
//! clipboard. N screenshots in a row are fine: each new daemon replaces
//! the previous one automatically.

// ── Public surface (platform-neutral) ────────────────────────────────

/// Decoded clipboard payload for `shotori pin --clipboard` / `Ctrl+V`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipboardData {
    Image { w: u32, h: u32, rgba: Vec<u8> },
    Text(String),
}

/// Put an image on the clipboard: the PNG bytes are handed to the
/// resident daemon, which serves `image/png` to paste targets — and when
/// `[export] clipboard_file_uri` is enabled, also saves the PNG to a
/// private runtime file and offers `text/uri-list` so X11/Xwayland
/// clients without `INCR` support can paste large screenshots. The raw
/// pixels are unused on Wayland (kept for a stable internal API).
pub fn copy_image(w: u32, h: u32, rgba: &[u8], png: &[u8]) -> anyhow::Result<()> {
    imp::copy_image(w, h, rgba, png)
}

/// Put plain text on the clipboard (the OCR output path).
pub fn copy_text(text: String) -> anyhow::Result<()> {
    imp::copy_text(text)
}

/// Read an image (`image/*`) or UTF-8 text (`text/plain*`) from the clipboard.
pub fn read_clipboard() -> anyhow::Result<ClipboardData> {
    imp::read_clipboard()
}

// ── Linux: resident daemon over zwlr_data_control ────────────────────

// main.rs dispatches the daemon child on these; re-exported at the
// crate surface so the internal `imp` split stays private.
#[cfg(target_os = "linux")]
pub use imp::{DAEMON_ARG, daemon_main};

#[cfg(target_os = "linux")]
mod imp {
    use std::io::{Read as _, Write as _};
    use std::os::fd::{AsFd as _, OwnedFd};
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::Arc;
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use anyhow::Context as _;
    use wayland_client::{
        Connection, Dispatch, QueueHandle, event_created_child,
        protocol::{wl_registry, wl_seat},
    };
    use wayland_protocols_wlr::data_control::v1::client::{
        zwlr_data_control_device_v1::{self, ZwlrDataControlDeviceV1},
        zwlr_data_control_manager_v1::{self, ZwlrDataControlManagerV1},
        zwlr_data_control_offer_v1::{self, ZwlrDataControlOfferV1},
        zwlr_data_control_source_v1::{self, ZwlrDataControlSourceV1},
    };

    /// The argv marker for daemon mode (main.rs dispatches on this)
    pub const DAEMON_ARG: &str = "--clipboard-daemon";
    /// Optional daemon flag (`argv[3]`) enabling `text/uri-list` file fallback
    const FILE_URI_ARG: &str = "--file-uri";
    /// Image MIME (accepted by GTK/Qt/browsers alike)
    const IMAGE_MIME: &str = "image/png";
    /// Text MIME (with charset suffix; GTK/Qt paste it correctly)
    const TEXT_MIME: &str = "text/plain;charset=utf-8";

    pub fn copy_image(_w: u32, _h: u32, _rgba: &[u8], png: &[u8]) -> anyhow::Result<()> {
        let offer_file_uri = crate::model::settings::current()
            .export()
            .clipboard_file_uri;
        // The daemon serves image/png over zwlr_data_control — only the
        // bytes cross the pipe
        spawn_daemon(IMAGE_MIME, png, offer_file_uri)
    }

    pub fn copy_text(text: String) -> anyhow::Result<()> {
        spawn_daemon(TEXT_MIME, text.as_bytes(), false)
    }

    /// Maximum bytes read from a clipboard offer (128 MiB) so a hostile or
    /// runaway clipboard owner cannot exhaust memory.
    const MAX_CLIPBOARD_READ: u64 = 128 * 1024 * 1024;

    const IMAGE_MIMES: &[&str] = &[
        "image/png",
        "image/webp",
        "image/jpeg",
        "image/bmp",
        "image/tiff",
    ];
    const TEXT_MIMES: &[&str] = &[
        "text/plain;charset=utf-8",
        "UTF8_STRING",
        "text/plain",
        "STRING",
    ];

    // Preference is ours, but receive must echo the owner's exact spelling.
    fn preferred_offer(offered: &[String]) -> Option<(&str, bool)> {
        [(IMAGE_MIMES, true), (TEXT_MIMES, false)]
            .into_iter()
            .find_map(|(preferences, image)| {
                preferences.iter().find_map(|want| {
                    offered
                        .iter()
                        .find(|name| name.eq_ignore_ascii_case(want))
                        .map(|name| (name.as_str(), image))
                })
            })
    }

    pub fn read_clipboard() -> anyhow::Result<super::ClipboardData> {
        let conn = Connection::connect_to_env().context(
            "cannot connect to the Wayland display (is WAYLAND_DISPLAY set?), cannot read clipboard",
        )?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());

        let mut reader = ClipReader::default();
        crate::platform::wayland_wait::roundtrip(&conn, &mut queue, &mut reader)?;

        let seat = reader
            .seat
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no wl_seat available"))?;
        let manager = reader.manager.take().ok_or_else(|| {
            anyhow::anyhow!(
                "compositor does not support zwlr_data_control_manager_v1, cannot read clipboard"
            )
        })?;

        let device = manager.get_data_device(&seat, &qh, ());
        crate::platform::wayland_wait::roundtrip(&conn, &mut queue, &mut reader)?;

        let cleanup = |reader: &mut ClipReader, device: ZwlrDataControlDeviceV1| {
            for (offer, _) in reader.offers.drain(..) {
                offer.destroy();
            }
            // The selection is another handle to one of the offers.
            reader.selection = None;
            device.destroy();
        };

        let Some(selection) = reader.selection.clone() else {
            cleanup(&mut reader, device);
            anyhow::bail!("clipboard is empty");
        };
        let offered_mimes: Vec<String> = reader
            .offers
            .iter()
            .find(|(o, _)| o == &selection)
            .map(|(_, m)| m.clone())
            .unwrap_or_default();

        let Some((mime, is_image)) = preferred_offer(&offered_mimes) else {
            cleanup(&mut reader, device);
            anyhow::bail!(
                "clipboard contains no supported image or text (offered: {})",
                if offered_mimes.is_empty() {
                    "none".to_owned()
                } else {
                    offered_mimes.join(", ")
                }
            );
        };

        let (mut pipe_reader, pipe_writer) =
            std::io::pipe().context("creating clipboard transfer pipe")?;
        selection.receive(mime.to_owned(), std::os::fd::AsFd::as_fd(&pipe_writer));
        // Flushing sends `receive` (and its duplicated write fd via SCM_RIGHTS)
        // to the compositor; dropping our local `pipe_writer` immediately after
        // ensures `read_to_end` reaches EOF once the clipboard owner finishes.
        conn.flush()
            .context("flushing Wayland clipboard receive request")?;
        drop(pipe_writer);

        let bytes = read_offer(&mut pipe_reader, Duration::from_secs(10))
            .context("reading clipboard bytes from owner")?;
        cleanup(&mut reader, device);
        drop(conn);

        anyhow::ensure!(
            (bytes.len() as u64) <= MAX_CLIPBOARD_READ,
            "clipboard data exceeds 128 MiB safety limit"
        );
        anyhow::ensure!(!bytes.is_empty(), "clipboard data is empty");

        if is_image {
            let rgba = image::load_from_memory(&bytes)
                .context("decoding image from clipboard")?
                .into_rgba8();
            let (w, h) = rgba.dimensions();
            anyhow::ensure!(w > 0 && h > 0, "clipboard image has zero dimensions");
            Ok(super::ClipboardData::Image {
                w,
                h,
                rgba: rgba.into_raw(),
            })
        } else {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            anyhow::ensure!(!text.trim().is_empty(), "clipboard text is blank");
            Ok(super::ClipboardData::Text(text))
        }
    }

    fn read_offer(pipe: &mut std::io::PipeReader, timeout: Duration) -> std::io::Result<Vec<u8>> {
        let deadline = Instant::now() + timeout;
        let mut bytes = Vec::new();
        let mut chunk = [0; 16384];
        while bytes.len() as u64 <= MAX_CLIPBOARD_READ {
            wait_pipe(
                pipe.as_fd(),
                rustix::event::PollFlags::IN,
                deadline.saturating_duration_since(Instant::now()),
            )?;
            match pipe.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => bytes.extend_from_slice(&chunk[..n]),
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            }
        }
        Ok(bytes)
    }

    #[derive(Default)]
    struct ClipReader {
        seat: Option<wl_seat::WlSeat>,
        manager: Option<ZwlrDataControlManagerV1>,
        offers: Vec<(ZwlrDataControlOfferV1, Vec<String>)>,
        selection: Option<ZwlrDataControlOfferV1>,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for ClipReader {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                match interface.as_str() {
                    "wl_seat" if state.seat.is_none() => {
                        state.seat = Some(registry.bind(name, version.min(7), qh, ()));
                    }
                    "zwlr_data_control_manager_v1" => {
                        state.manager = Some(registry.bind(name, version.min(2), qh, ()));
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<wl_seat::WlSeat, ()> for ClipReader {
        fn event(
            _: &mut Self,
            _: &wl_seat::WlSeat,
            _: wl_seat::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ZwlrDataControlManagerV1, ()> for ClipReader {
        fn event(
            _: &mut Self,
            _: &ZwlrDataControlManagerV1,
            _: zwlr_data_control_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ZwlrDataControlDeviceV1, ()> for ClipReader {
        fn event(
            state: &mut Self,
            _: &ZwlrDataControlDeviceV1,
            event: zwlr_data_control_device_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwlr_data_control_device_v1::Event::DataOffer { id } => {
                    state.offers.push((id, Vec::new()));
                }
                zwlr_data_control_device_v1::Event::Selection { id } => {
                    state.selection = id;
                }
                _ => {}
            }
        }

        event_created_child!(ClipReader, ZwlrDataControlDeviceV1, [
            zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
        ]);
    }

    impl Dispatch<ZwlrDataControlOfferV1, ()> for ClipReader {
        fn event(
            state: &mut Self,
            offer: &ZwlrDataControlOfferV1,
            event: zwlr_data_control_offer_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let zwlr_data_control_offer_v1::Event::Offer { mime_type } = event
                && let Some((_, mimes)) = state.offers.iter_mut().find(|(o, _)| o == offer)
            {
                mimes.push(mime_type);
            }
        }
    }

    /// Maximum number of temporary clipboard image files retained on disk.
    const FILE_URI_KEEP: usize = 20;
    const FILE_URI_PREFIX: &str = "shotori-clipboard-";

    /// Resolve a per-user private directory (`0700`) for `text/uri-list`
    /// clipboard copies. Prefers `$XDG_RUNTIME_DIR/shotori/clipboard` (tmpfs,
    /// per-user `0700`, cleared on logout), falling back to XDG cache before
    /// a dedicated directory under `$TMPDIR`.
    fn clipboard_file_dir() -> anyhow::Result<PathBuf> {
        let env_abs = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let dir = env_abs("XDG_RUNTIME_DIR")
            .map(|p| p.join(crate::APP_ID).join("clipboard"))
            .or_else(|| env_abs("XDG_CACHE_HOME").map(|p| p.join(crate::APP_ID).join("clipboard")))
            .or_else(|| {
                env_abs("HOME").map(|p| p.join(".cache").join(crate::APP_ID).join("clipboard"))
            })
            .unwrap_or_else(|| std::env::temp_dir().join("shotori-clipboard"));
        ensure_private_dir(&dir)?;
        Ok(dir)
    }

    fn ensure_private_dir(dir: &Path) -> anyhow::Result<()> {
        anyhow::ensure!(
            dir.is_absolute(),
            "clipboard file directory must be absolute: {}",
            dir.display()
        );
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .with_context(|| format!("creating clipboard file directory {}", dir.display()))?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .with_context(|| format!("securing clipboard file directory {}", dir.display()))?;
        Ok(())
    }

    /// Save the PNG into a private `0600` file under the user's runtime
    /// clipboard directory and return its `file://` URI.
    ///
    /// Every copy gets its own file: a target that keeps the URI — a chat
    /// client showing a sent message, for instance — must keep showing the
    /// image it was given, not the next screenshot. Old copies are pruned on
    /// each new one so the directory does not grow without bound.
    fn publish_image_file(png: &[u8]) -> anyhow::Result<String> {
        let dir = clipboard_file_dir()?;
        publish_image_file_in(&dir, png)
    }

    fn publish_image_file_in(dir: &Path, png: &[u8]) -> anyhow::Result<String> {
        anyhow::ensure!(
            dir.is_absolute(),
            "clipboard file directory must be absolute: {}",
            dir.display()
        );

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_millis())
            .unwrap_or_default();
        let pid = std::process::id();

        let (path, mut file) = create_unique_clipboard_file(dir, stamp, pid)?;
        if let Err(err) = file.write_all(png).and_then(|()| file.flush()) {
            if let Err(rm_err) = std::fs::remove_file(&path)
                && rm_err.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!(
                    "[shotori] failed cleaning up partial clipboard file {}: {rm_err}",
                    path.display()
                );
            }
            return Err(err).context("cannot write the clipboard image file");
        }
        prune_old_copies_keeping(dir, FILE_URI_KEEP);
        Ok(format!("file://{}", percent_encoded_path(&path)))
    }

    /// Create a fresh `0600` file with `O_CREAT | O_EXCL` so symlinks are never
    /// followed and rapid same-millisecond copies never collide.
    fn create_unique_clipboard_file(
        dir: &Path,
        stamp_ms: u128,
        pid: u32,
    ) -> anyhow::Result<(PathBuf, std::fs::File)> {
        for attempt in 0u32..64 {
            let name = if attempt == 0 {
                format!("{FILE_URI_PREFIX}{stamp_ms:016}-{pid}.png")
            } else {
                format!("{FILE_URI_PREFIX}{stamp_ms:016}-{pid}-{attempt}.png")
            };
            let path = dir.join(name);
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => return Ok((path, file)),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(err).with_context(|| {
                        format!("cannot create clipboard image file {}", path.display())
                    });
                }
            }
        }
        anyhow::bail!(
            "exhausted unique filenames in clipboard directory {}",
            dir.display()
        )
    }

    /// Keep only the newest `keep` clipboard files, dropping the rest: a chat
    /// client still pointing at a pruned path re-fetches its image from its own
    /// server, and bounding the count keeps tmpfs usage strictly capped. Names
    /// use zero-padded millisecond timestamps, making lexicographical order
    /// chronological.
    fn prune_old_copies_keeping(dir: &Path, keep: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut names: Vec<_> = entries
            .flatten()
            .map(|entry| entry.file_name())
            .filter(|name| {
                let name = name.to_string_lossy();
                name.starts_with(FILE_URI_PREFIX) && name.ends_with(".png")
            })
            .collect();
        names.sort();
        for name in names.into_iter().rev().skip(keep) {
            let path = dir.join(name);
            if let Err(err) = std::fs::remove_file(&path)
                && err.kind() != std::io::ErrorKind::NotFound
            {
                eprintln!(
                    "[shotori] failed pruning old clipboard file {}: {err}",
                    path.display()
                );
            }
        }
    }

    /// Percent-encode everything outside the URI-unreserved set directly from
    /// raw Unix path bytes so spaces, `#`/`?`/`%`, UTF-8, and non-UTF-8 paths
    /// all round-trip cleanly.
    fn percent_encoded_path(path: &Path) -> String {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let raw = path.as_os_str().as_bytes();
        let mut out = String::with_capacity(raw.len());
        for &byte in raw {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => {
                    out.push(byte as char);
                }
                _ => {
                    out.push('%');
                    out.push(HEX[(byte >> 4) as usize] as char);
                    out.push(HEX[(byte & 0x0F) as usize] as char);
                }
            }
        }
        out
    }

    fn spawn_daemon(mime: &str, data: &[u8], offer_file_uri: bool) -> anyhow::Result<()> {
        if data.is_empty() {
            anyhow::bail!("refusing to copy empty data");
        }
        let exe = std::env::current_exe().context("cannot locate own executable")?;
        let mut cmd = Command::new(exe);
        cmd.arg(DAEMON_ARG)
            .arg(mime) // the daemon decides what to offer based on this
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        if offer_file_uri {
            cmd.arg(FILE_URI_ARG);
        }
        // stderr inherited like the notify child: the daemon's
        // anyhow diagnostics ("no WAYLAND_DISPLAY", protocol
        // missing) must land somewhere — nulling them turned a
        // fixable environment problem into an unobservable one.
        let mut child = cmd.spawn().context("failed to spawn clipboard daemon")?;

        let result = handoff(&mut child, data);
        if result.is_err()
            && let Err(err) = child.kill()
        {
            eprintln!("[shotori] stopping failed clipboard daemon: {err}");
        }
        crate::reap_child(child);
        result
    }

    // stdout is a one-byte acknowledgement, never the clipboard payload.
    // EOF means the child failed before the compositor accepted the offer.
    fn handoff(child: &mut std::process::Child, data: &[u8]) -> anyhow::Result<()> {
        let stdin = child.stdin.take().context("missing clipboard input pipe")?;
        write_all_nonblock(stdin.into(), data, WRITE_STALL_TIMEOUT)
            .context("sending clipboard data")?;
        let mut stdout = child
            .stdout
            .take()
            .context("missing clipboard status pipe")?;
        wait_pipe(
            stdout.as_fd(),
            rustix::event::PollFlags::IN,
            Duration::from_secs(5),
        )
        .context("waiting for clipboard daemon startup")?;
        let mut status = [0];
        stdout
            .read_exact(&mut status)
            .context("clipboard daemon exited before offering data")?;
        anyhow::ensure!(status == [1], "invalid clipboard daemon acknowledgement");
        Ok(())
    }

    // ── The daemon itself ────────────────────────────────────────────

    /// Daemon entry point: `shotori --clipboard-daemon <MIME> [--file-uri]`
    /// Read stdin fully → connect to compositor, offer the data → serve paste
    /// requests until overridden
    pub fn daemon_main() -> anyhow::Result<()> {
        // args_os + lossy: the MIME comes from whatever the clipboard
        // offered (usually RFC-2045 ASCII, but a hostile target name
        // must not panic the daemon). MIME matching in the compositor
        // is byte-based, so lossy conversion only affects garbage names
        // that would never match anyway.
        let mime = std::env::args_os()
            .nth(2)
            .map(|a| a.to_string_lossy().into_owned())
            .unwrap_or_else(|| IMAGE_MIME.to_string());
        let offer_file_uri = std::env::args_os().skip(3).any(|arg| arg == FILE_URI_ARG);

        let mut payload = Vec::new();
        std::io::stdin()
            .read_to_end(&mut payload)
            .context("daemon failed to read stdin")?;
        if payload.is_empty() {
            anyhow::bail!("daemon received empty data, refusing to serve");
        }

        let conn = Connection::connect_to_env().context("daemon cannot connect to compositor")?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());

        // Offer list: the primary MIME first; text mode adds fallback MIMEs —
        // old xwayland apps only accept UTF8_STRING/STRING (bare text/plain
        // covers clients that ignore the charset suffix). Any hit in the list
        // gets the data written on paste.
        let mut mimes = vec![mime.clone()];
        if mime.starts_with("text/") {
            mimes.extend(["text/plain", "UTF8_STRING", "STRING"].map(String::from));
        }

        // Opt-in X11 compatibility (`[export] clipboard_file_uri = true`):
        // X11 clients behind Xwayland that do not implement INCR selection
        // transfers cannot read an `image/png` payload larger than ~256 KiB.
        // Offering `text/uri-list` pointing at a private per-user PNG lets
        // those clients paste large screenshots without touching INCR.
        // Intentionally omits `text/html` (which causes broken `file://` image
        // icons in web/rich-text editors) and stays opt-in so `wl-paste --type
        // text --watch cliphist store` is not polluted by default.
        let mut uri_list_payload = None;
        if mime == IMAGE_MIME && offer_file_uri {
            match publish_image_file(&payload) {
                Ok(uri) => {
                    mimes.push("text/uri-list".to_string());
                    // A CRLF-terminated list is what GTK, Qt and Chromium
                    // parse; a single bare entry is accepted as well.
                    uri_list_payload = Some(Arc::from(format!("{uri}\r\n").into_bytes()));
                }
                Err(err) => {
                    eprintln!("[shotori] clipboard file URI unavailable: {err:#}");
                }
            }
        }

        let mut app = Daemon {
            payload: Arc::from(payload),
            mimes: mimes.clone(),
            uri_list_payload,
            seat: None,
            manager: None,
            device: None,
            source: None,
            writers: Vec::new(),
            cancelled: false,
        };
        crate::platform::wayland_wait::roundtrip(&conn, &mut queue, &mut app)?;

        let seat = app
            .seat
            .clone()
            .ok_or_else(|| anyhow::anyhow!("no wl_seat"))?;
        let manager = app.manager.take().ok_or_else(|| {
            anyhow::anyhow!("compositor does not support zwlr_data_control_manager_v1")
        })?;

        let device = manager.get_data_device(&seat, &qh, ());
        let source = manager.create_data_source(&qh, ());
        for m in &mimes {
            source.offer(m.clone());
        }
        device.set_selection(Some(&source));
        app.device = Some(device);
        app.source = Some(source);
        crate::platform::wayland_wait::roundtrip(&conn, &mut queue, &mut app)?;
        anyhow::ensure!(!app.cancelled, "clipboard offer was immediately cancelled");
        std::io::stdout().write_all(&[1])?;
        std::io::stdout().flush()?;

        while !app.cancelled {
            queue.blocking_dispatch(&mut app)?;
        }

        // Destroy proxies and flush before waiting on in-flight paste writers
        // so the compositor sees our retirement immediately, while still
        // letting an active multi-MB paste finish instead of truncating on exit.
        if let Some(s) = app.source.take() {
            s.destroy();
        }
        if let Some(d) = app.device.take() {
            d.destroy();
        }
        if let Err(err) = conn.flush() {
            eprintln!("[shotori] clipboard daemon flush on exit: {err}");
        }
        for handle in app.writers.drain(..) {
            if handle.join().is_err() {
                eprintln!("[shotori] clipboard send worker panicked");
            }
        }
        Ok(())
    }

    /// Maximum time a clipboard paste writer waits for a full pipe buffer to
    /// drain before concluding the receiver stalled. Active INCR transfers
    /// drain 64 KiB chunks in milliseconds; 10 s is generous for slow clients
    /// while preventing a hung receiver from pinning a retiring daemon forever.
    const WRITE_STALL_TIMEOUT: Duration = Duration::from_secs(10);

    /// Write `data` completely to a compositor-provided pipe fd, handling both
    /// blocking and `O_NONBLOCK` pipes.
    ///
    /// wlroots' Xwayland selection bridge passes an `O_NONBLOCK` pipe fd in
    /// `zwlr_data_control_source_v1::Event::Send`. Standard `File::write_all`
    /// only retries `EINTR` and immediately fails with `WouldBlock` (`EAGAIN`)
    /// once the 64 KiB Linux pipe buffer fills — silently truncating every
    /// screenshot larger than 64 KiB pasted into an X11 client on Sway/wlroots.
    fn write_all_nonblock(
        fd: OwnedFd,
        mut data: &[u8],
        stall_timeout: Duration,
    ) -> std::io::Result<()> {
        let mut file = std::fs::File::from(fd); // fd closed on drop
        rustix::io::ioctl_fionbio(&file, true)?;
        while !data.is_empty() {
            match file.write(data) {
                Ok(0) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::WriteZero,
                        "clipboard pipe returned zero bytes written",
                    ));
                }
                Ok(n) => {
                    data = &data[n..];
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                    wait_pipe(file.as_fd(), rustix::event::PollFlags::OUT, stall_timeout)?;
                }
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    /// Hangup is also readiness: the next I/O sees EOF or EPIPE.
    fn wait_pipe(
        fd: std::os::fd::BorrowedFd<'_>,
        interest: rustix::event::PollFlags,
        stall_timeout: Duration,
    ) -> std::io::Result<()> {
        let deadline = Instant::now() + stall_timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "clipboard pipe stalled",
                ));
            }
            let ts = rustix::event::Timespec {
                tv_sec: remaining.as_secs() as _,
                tv_nsec: remaining.subsec_nanos() as _,
            };
            let mut fds = [rustix::event::PollFd::new(&fd, interest)];
            match rustix::event::poll(&mut fds, Some(&ts)) {
                Ok(0) => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "clipboard pipe stalled",
                    ));
                }
                Ok(_) => return Ok(()),
                Err(rustix::io::Errno::INTR) => continue,
                Err(err) => return Err(std::io::Error::from(err)),
            }
        }
    }
    struct Daemon {
        payload: Arc<[u8]>,
        /// Every MIME this daemon offers (a paste request matching any of them
        /// gets the data)
        mimes: Vec<String>,
        /// Optional CRLF-terminated `file://` URI list (`text/uri-list`)
        /// pointing at a private runtime PNG copy.
        uri_list_payload: Option<Arc<[u8]>>,
        seat: Option<wl_seat::WlSeat>,
        manager: Option<ZwlrDataControlManagerV1>,
        device: Option<ZwlrDataControlDeviceV1>,
        source: Option<ZwlrDataControlSourceV1>,
        writers: Vec<JoinHandle<()>>,
        cancelled: bool,
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for Daemon {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            if let wl_registry::Event::Global {
                name,
                interface,
                version,
            } = event
            {
                match interface.as_str() {
                    "wl_seat" if state.seat.is_none() => {
                        state.seat = Some(registry.bind(name, version.min(7), qh, ()))
                    }
                    "zwlr_data_control_manager_v1" => {
                        state.manager = Some(registry.bind(name, version.min(2), qh, ()))
                    }
                    _ => {}
                }
            }
        }
    }

    impl Dispatch<wl_seat::WlSeat, ()> for Daemon {
        fn event(
            _: &mut Self,
            _: &wl_seat::WlSeat,
            _: wl_seat::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ZwlrDataControlManagerV1, ()> for Daemon {
        fn event(
            _: &mut Self,
            _: &ZwlrDataControlManagerV1,
            _: zwlr_data_control_manager_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ZwlrDataControlDeviceV1, ()> for Daemon {
        fn event(
            _state: &mut Self,
            _: &ZwlrDataControlDeviceV1,
            event: zwlr_data_control_device_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            // We only write, never read; DataOffer/Selection notify "what's in
            // someone else's clipboard" — irrelevant. Note: after our
            // set_selection the compositor mirrors the new selection back to us;
            // that DataOffer event arrives too — destroy it politely as well.
            if let zwlr_data_control_device_v1::Event::DataOffer { id } = event {
                id.destroy();
            }
        }

        // The compositor creates offer objects on our behalf inside DataOffer
        // events; wayland-rs requires the parent interface to specialize
        // event_created_child (the default panics — a pitfall we hit: the
        // roundtrip after copying crashed immediately, wl-paste reported
        // "Nothing is copied")
        event_created_child!(Daemon, ZwlrDataControlDeviceV1, [
            zwlr_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ZwlrDataControlOfferV1, ()),
        ]);
    }

    impl Dispatch<ZwlrDataControlOfferV1, ()> for Daemon {
        fn event(
            _: &mut Self,
            _: &ZwlrDataControlOfferV1,
            _: zwlr_data_control_offer_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    impl Dispatch<ZwlrDataControlSourceV1, ()> for Daemon {
        fn event(
            state: &mut Self,
            _source: &ZwlrDataControlSourceV1,
            event: zwlr_data_control_source_v1::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                // Someone pastes: stream the data into the fd they provided on
                // a dedicated thread so slow/INCR receivers never block the
                // Wayland event loop and `O_NONBLOCK` pipes write to EOF.
                zwlr_data_control_source_v1::Event::Send { mime_type, fd } => {
                    state.writers.retain(|h| !h.is_finished());
                    let payload = match mime_type.as_str() {
                        "text/uri-list" => state.uri_list_payload.as_ref().map(Arc::clone),
                        m if state.mimes.iter().any(|offered| offered == m) => {
                            Some(Arc::clone(&state.payload))
                        }
                        _ => None,
                    };
                    if let Some(payload) = payload {
                        match std::thread::Builder::new()
                            .name("clipboard-send".into())
                            .spawn(move || {
                                if let Err(err) =
                                    write_all_nonblock(fd, &payload, WRITE_STALL_TIMEOUT)
                                    && err.kind() != std::io::ErrorKind::BrokenPipe
                                {
                                    eprintln!("[shotori] clipboard send aborted: {err}");
                                }
                            }) {
                            Ok(handle) => state.writers.push(handle),
                            Err(err) => {
                                eprintln!("[shotori] clipboard send thread spawn failed: {err}");
                            }
                        }
                    }
                    // MIME mismatch (or spawn error): `fd` drops and closes itself.
                }
                // The clipboard was taken over by someone else: retire
                zwlr_data_control_source_v1::Event::Cancelled => {
                    state.cancelled = true;
                }
                _ => {}
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn preserve_offer_spelling_and_image_priority() {
            let offers = ["Text/Plain".into(), "image/JPEG".into(), "IMAGE/PNG".into()];
            assert_eq!(preferred_offer(&offers), Some(("IMAGE/PNG", true)));
            assert_eq!(preferred_offer(&offers[..1]), Some(("Text/Plain", false)));
            assert_eq!(preferred_offer(&[]), None);
        }

        #[test]
        fn clipboard_offer_requires_eof_and_times_out_on_stalled_owner() {
            let (mut reader, mut writer) = std::io::pipe().unwrap();
            writer.write_all(b"partial").unwrap();
            let error = read_offer(&mut reader, Duration::from_millis(30)).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
            writer.write_all(b"complete").unwrap();
            drop(writer);
            assert_eq!(
                read_offer(&mut reader, Duration::from_secs(1)).unwrap(),
                b"complete"
            );
        }

        #[test]
        fn write_all_nonblock_streams_multi_buffer_payload_over_nonblocking_pipe() {
            let (mut reader, writer) = std::io::pipe().expect("pipe");
            rustix::io::ioctl_fionbio(&writer, true).expect("set O_NONBLOCK");

            // 512 KiB = 8x the default 64 KiB Linux pipe buffer, guaranteeing
            // repeated EAGAIN + poll(POLLOUT) cycles.
            let payload: Vec<u8> = (0..(512 * 1024))
                .map(|i| ((i * 31 + 17) & 0xFF) as u8)
                .collect();
            let expected_len = payload.len();

            let reader_thread = std::thread::spawn(move || {
                let mut out = Vec::with_capacity(expected_len);
                let mut buf = [0u8; 4096];
                loop {
                    let n = reader.read(&mut buf).expect("read chunk");
                    if n == 0 {
                        break;
                    }
                    out.extend_from_slice(&buf[..n]);
                    // Yield occasionally so the writer hits EAGAIN reliably.
                    if out.len() % (64 * 1024) == 0 {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
                out
            });

            let write_res =
                write_all_nonblock(OwnedFd::from(writer), &payload, Duration::from_secs(5));
            assert!(write_res.is_ok(), "unexpected write error: {write_res:?}");

            let received = reader_thread.join().expect("reader thread");
            assert_eq!(received.len(), payload.len());
            assert_eq!(received, payload);
        }

        #[test]
        fn write_all_nonblock_returns_broken_pipe_when_reader_closes_early() {
            let (mut reader, writer) = std::io::pipe().expect("pipe");
            rustix::io::ioctl_fionbio(&writer, true).expect("set O_NONBLOCK");

            let payload = vec![0xAB; 512 * 1024];
            let reader_thread = std::thread::spawn(move || {
                let mut buf = [0u8; 1024];
                reader
                    .read_exact(&mut buf)
                    .expect("read initial clipboard chunk");
                // Close read end while writer still has >500 KiB left.
                drop(reader);
            });

            let err = write_all_nonblock(OwnedFd::from(writer), &payload, Duration::from_secs(5))
                .expect_err("closing reader early must fail with BrokenPipe");
            reader_thread.join().expect("reader thread");
            assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);
        }

        #[test]
        fn write_all_nonblock_times_out_when_receiver_stalls() {
            let (_reader_kept_open, writer) = std::io::pipe().expect("pipe");
            rustix::io::ioctl_fionbio(&writer, true).expect("set O_NONBLOCK");

            // Larger than the 64 KiB pipe buffer so the writer blocks on EAGAIN.
            let payload = vec![0xCD; 256 * 1024];
            let err =
                write_all_nonblock(OwnedFd::from(writer), &payload, Duration::from_millis(60))
                    .expect_err("stalled receiver must time out");
            assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        }

        #[test]
        fn write_all_nonblock_handles_blocking_pipe_and_empty_payload() {
            let (mut reader, writer) = std::io::pipe().expect("pipe");
            let payload = b"hello blocking clipboard".to_vec();
            let write_res =
                write_all_nonblock(OwnedFd::from(writer), &payload, Duration::from_secs(2));
            assert!(write_res.is_ok());

            let mut out = Vec::new();
            reader.read_to_end(&mut out).expect("read");
            assert_eq!(out, payload);

            // Empty payload closes cleanly without writing.
            let (mut empty_reader, empty_writer) = std::io::pipe().expect("pipe");
            assert!(
                write_all_nonblock(OwnedFd::from(empty_writer), &[], Duration::from_secs(1))
                    .is_ok()
            );
            let mut empty_out = Vec::new();
            empty_reader.read_to_end(&mut empty_out).expect("read");
            assert!(empty_out.is_empty());
        }

        #[test]
        fn percent_encoded_path_handles_reserved_utf8_and_non_utf8_bytes() {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt as _;

            assert_eq!(
                percent_encoded_path(Path::new("/run/user/1000/shotori/a b#1?x%2.png")),
                "/run/user/1000/shotori/a%20b%231%3Fx%252.png"
            );
            assert_eq!(
                percent_encoded_path(Path::new("/tmp/截图_1-2.3~a.png")),
                "/tmp/%E6%88%AA%E5%9B%BE_1-2.3~a.png"
            );
            // Raw non-UTF-8 Unix bytes must encode verbatim, never as U+FFFD.
            let raw = Path::new(OsStr::from_bytes(b"/tmp/\xFF\xFE.png"));
            assert_eq!(percent_encoded_path(raw), "/tmp/%FF%FE.png");
        }

        #[test]
        fn publish_image_file_creates_private_unique_files_and_rejects_relative_dirs() {
            let err = publish_image_file_in(Path::new("relative/dir"), b"png")
                .expect_err("relative dir must fail");
            assert!(err.to_string().contains("absolute"));

            let dir = tempfile::tempdir().expect("tempdir");
            let sub = dir.path().join("my clipboard #1");
            ensure_private_dir(&sub).expect("create private dir");
            assert_eq!(
                std::fs::metadata(&sub).unwrap().permissions().mode() & 0o777,
                0o700
            );

            let uri1 = publish_image_file_in(&sub, b"\x89PNG-one").expect("first publish");
            let uri2 = publish_image_file_in(&sub, b"\x89PNG-two").expect("second publish");
            assert!(uri1.starts_with("file:///"), "unexpected URI: {uri1}");
            assert!(uri1.contains("my%20clipboard%20%231"));
            assert_ne!(uri1, uri2, "rapid copies must produce distinct files");

            let files: Vec<_> = std::fs::read_dir(&sub)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            assert_eq!(files.len(), 2);
            for path in &files {
                assert_eq!(
                    std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            }
            let mut contents: Vec<Vec<u8>> =
                files.iter().map(|p| std::fs::read(p).unwrap()).collect();
            contents.sort();
            assert_eq!(
                contents,
                vec![b"\x89PNG-one".to_vec(), b"\x89PNG-two".to_vec()]
            );
        }

        #[test]
        fn prune_old_copies_keeps_newest_and_preserves_unrelated_files() {
            let dir = tempfile::tempdir().expect("tempdir");
            let unrelated = dir.path().join("keep-me.png");
            std::fs::write(&unrelated, b"keep").unwrap();

            for stamp in 1u128..=5 {
                let path = dir
                    .path()
                    .join(format!("{FILE_URI_PREFIX}{stamp:016}-1.png"));
                std::fs::write(&path, stamp.to_le_bytes()).unwrap();
            }

            prune_old_copies_keeping(dir.path(), 2);

            for stamp in 1u128..=3 {
                let path = dir
                    .path()
                    .join(format!("{FILE_URI_PREFIX}{stamp:016}-1.png"));
                assert!(!path.exists(), "older file {stamp} should be pruned");
            }
            for stamp in 4u128..=5 {
                let path = dir
                    .path()
                    .join(format!("{FILE_URI_PREFIX}{stamp:016}-1.png"));
                assert!(path.exists(), "newest file {stamp} must be kept");
            }
            assert!(unrelated.exists(), "unrelated file must never be deleted");
        }
    }
}

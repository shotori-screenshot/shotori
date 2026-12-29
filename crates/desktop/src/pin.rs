//! Keep the scene independent of native session ownership.
mod scene;
use geometry::{Bounds, point, px, size};
use platform::{
    driver::Platform,
    ipc::{Channel, Listener, Stream},
};
use scene::Request;
pub use scene::{ControlCommand, Incoming, PinSpec, Prepared};
use std::{
    io::{Read, Write},
    time::Duration,
};
const TIMEOUT: Duration = Duration::from_secs(15);
const MAGIC: &[u8; 8] = b"SHTRPIN2";
const TAG_ADD: u8 = 0;
const TAG_UNLOCK_ALL: u8 = 1;
const TAG_TOGGLE_VISIBILITY: u8 = 2;
const TAG_CLOSE_ALL: u8 = 3;
const TAG_RESTORE_LAST: u8 = 4;

const MAX_BYTES: usize = 512 * 1024 * 1024;
const MAX_META_LEN: usize = 512;

const fn to_tag(cmd: ControlCommand) -> u8 {
    match cmd {
        ControlCommand::UnlockAll => TAG_UNLOCK_ALL,
        ControlCommand::ToggleVisibility => TAG_TOGGLE_VISIBILITY,
        ControlCommand::CloseAll => TAG_CLOSE_ALL,
        ControlCommand::RestoreLast => TAG_RESTORE_LAST,
    }
}

const fn from_tag(tag: u8) -> Option<ControlCommand> {
    match tag {
        TAG_UNLOCK_ALL => Some(ControlCommand::UnlockAll),
        TAG_TOGGLE_VISIBILITY => Some(ControlCommand::ToggleVisibility),
        TAG_CLOSE_ALL => Some(ControlCommand::CloseAll),
        TAG_RESTORE_LAST => Some(ControlCommand::RestoreLast),
        _ => None,
    }
}

/// Borrow the image through owner election and acknowledgement. If the
/// remote board rejects it, the sender still owns the original allocation.
pub fn prepare(spec: &PinSpec) -> anyhow::Result<Prepared> {
    prepare_with(spec, || crate::backend().connect_or_bind("pins", TIMEOUT))
}

fn prepare_with(
    spec: &PinSpec,
    open: impl FnOnce() -> anyhow::Result<Channel>,
) -> anyhow::Result<Prepared> {
    validate(spec)?;
    match open()? {
        Channel::LocalOnly => Ok(Prepared::Local),

        Channel::Owner(listener) => Ok(Prepared::Owner(Box::new(move || listen(listener)))),
        Channel::Peer(mut stream) => {
            write_spec(&mut stream, spec)?;
            let mut ack = [0];
            stream.read_exact(&mut ack)?;
            anyhow::ensure!(ack == [1], "pin owner could not add the image; try again");
            Ok(Prepared::Forwarded)
        }
    }
}

/// Only Wayland currently elects a shared pin-board owner. Local-only hosts
/// can still restore saved history without contacting another process.
pub const SUPPORTS_CONTROLS: bool = cfg!(target_os = "linux");

pub fn send_control(cmd: ControlCommand) -> anyhow::Result<bool> {
    send_control_with(cmd, SUPPORTS_CONTROLS, || {
        crate::backend().connect("pins", TIMEOUT)
    })
}

fn send_control_with(
    cmd: ControlCommand,
    supported: bool,
    connect: impl FnOnce() -> anyhow::Result<Option<Box<dyn Stream>>>,
) -> anyhow::Result<bool> {
    if !supported {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "this desktop does not support controlling another pin session",
        )
        .into());
    }
    control(cmd, connect()?)
}

fn control(cmd: ControlCommand, stream: Option<Box<dyn Stream>>) -> anyhow::Result<bool> {
    let Some(mut stream) = stream else {
        return Ok(false);
    };
    write_control(&mut stream, cmd)?;
    let mut ack = [0];
    stream.read_exact(&mut ack)?;
    match ack {
        [1] => Ok(true),
        [0] if cmd == ControlCommand::RestoreLast => Ok(false),
        [0] => anyhow::bail!("pin owner rejected command"),
        _ => anyhow::bail!("invalid pin acknowledgement"),
    }
}

fn listen(listener: Box<dyn Listener>) -> anyhow::Result<async_channel::Receiver<Request>> {
    let (tx, rx) = async_channel::bounded(4);
    std::thread::Builder::new()
        .name("shotori-pins".into())
        .spawn(move || {
            while !tx.is_closed() {
                let mut stream = match listener.try_accept() {
                    Ok(Some(stream)) => stream,
                    Ok(None) => {
                        std::thread::sleep(Duration::from_millis(40));
                        continue;
                    }
                    Err(error) => {
                        eprintln!("[shotori] pin listener failed: {error:#}");
                        break;
                    }
                };
                let result = (|| -> anyhow::Result<bool> {
                    let incoming = read_incoming(&mut stream)?;
                    let (reply, completed) = std::sync::mpsc::channel();
                    tx.try_send(Request { incoming, reply })?;
                    Ok(completed.recv_timeout(TIMEOUT)?.is_ok())
                })();
                // Only an explicit rejection lets RestoreLast fall back to
                // history. Closing without an ack signals an unknown outcome.
                let accepted = match result {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        eprintln!("[shotori] pin request failed: {error:#}");
                        continue;
                    }
                };
                if let Err(error) = stream.write_all(&[u8::from(accepted)]) {
                    eprintln!("[shotori] pin acknowledgement failed: {error}");
                }
            }
        })?;
    Ok(rx)
}

fn byte_len(w: u32, h: u32) -> anyhow::Result<usize> {
    let len = (w as usize)
        .checked_mul(h as usize)
        .and_then(|len| len.checked_mul(4));
    anyhow::ensure!(w > 0 && h > 0, "invalid pin dimensions");
    len.ok_or_else(|| anyhow::anyhow!("pin dimensions overflow"))
        .and_then(|len| {
            if len <= MAX_BYTES {
                Ok(len)
            } else {
                Err(anyhow::anyhow!("invalid pin dimensions"))
            }
        })
}

fn validate(spec: &PinSpec) -> anyhow::Result<()> {
    anyhow::ensure!(
        spec.rgba.len() == byte_len(spec.w, spec.h)?,
        "invalid pin pixels"
    );
    let [x, y, w, h] = geometry(spec);
    anyhow::ensure!(
        [x, y, w, h].iter().all(|n| n.is_finite())
            && w > 0.
            && h > 0.
            && x.abs() < 1e7
            && y.abs() < 1e7
            && w < 1e7
            && h < 1e7,
        "invalid pin geometry"
    );
    Ok(())
}

fn geometry(spec: &PinSpec) -> [f32; 4] {
    [
        spec.rect.origin.x.into(),
        spec.rect.origin.y.into(),
        spec.rect.size.width.into(),
        spec.rect.size.height.into(),
    ]
}

fn write_opt_str(writer: &mut impl Write, s: Option<&str>) -> anyhow::Result<()> {
    let value = s.unwrap_or("");
    let capped = &value.as_bytes()[..value.floor_char_boundary(MAX_META_LEN)];
    writer.write_all(&(capped.len() as u16).to_le_bytes())?;
    writer.write_all(capped)?;
    Ok(())
}

fn read_opt_str(reader: &mut impl Read) -> anyhow::Result<Option<String>> {
    let mut len_buf = [0u8; 2];
    reader.read_exact(&mut len_buf)?;
    let len = u16::from_le_bytes(len_buf) as usize;
    anyhow::ensure!(len <= MAX_META_LEN, "pin metadata exceeds maximum length");
    if len == 0 {
        return Ok(None);
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    let s = String::from_utf8(buf)?;
    Ok((!s.is_empty()).then_some(s))
}

fn write_control(writer: &mut impl Write, cmd: ControlCommand) -> anyhow::Result<()> {
    writer.write_all(MAGIC)?;
    writer.write_all(&[to_tag(cmd)])?;
    Ok(())
}

fn write_spec(writer: &mut impl Write, spec: &PinSpec) -> anyhow::Result<()> {
    validate(spec)?;
    writer.write_all(MAGIC)?;
    writer.write_all(&[TAG_ADD])?;
    writer.write_all(&spec.w.to_le_bytes())?;
    writer.write_all(&spec.h.to_le_bytes())?;
    for value in geometry(spec) {
        writer.write_all(&value.to_le_bytes())?;
    }
    writer.write_all(&[spec.opacity.unwrap_or(0)])?;
    write_opt_str(writer, spec.history_id.as_deref())?;
    write_opt_str(writer, spec.label.as_deref())?;
    writer.write_all(&spec.rgba)?;
    Ok(())
}

fn read_incoming(reader: &mut impl Read) -> anyhow::Result<Incoming> {
    let mut prefix = [0u8; 9];
    reader.read_exact(&mut prefix)?;
    anyhow::ensure!(&prefix[..8] == MAGIC, "incompatible pin protocol");
    let tag = prefix[8];
    if tag == TAG_ADD {
        let mut header = [0u8; 25];
        reader.read_exact(&mut header)?;
        let w = u32::from_le_bytes(header[0..4].try_into()?);
        let h = u32::from_le_bytes(header[4..8].try_into()?);
        let mut geom = [0.; 4];
        for (ix, value) in geom.iter_mut().enumerate() {
            *value = f32::from_le_bytes(header[8 + ix * 4..12 + ix * 4].try_into()?);
        }
        let raw_opacity = header[24];
        let opacity = (20..=100).contains(&raw_opacity).then_some(raw_opacity);
        let history_id = read_opt_str(reader)?;
        let label = read_opt_str(reader)?;
        let mut spec = PinSpec {
            w,
            h,
            rgba: vec![0; byte_len(w, h)?],
            rect: Bounds::new(
                point(px(geom[0]), px(geom[1])),
                size(px(geom[2]), px(geom[3])),
            ),
            opacity,
            history_id,
            label,
        };
        validate(&spec)?;
        reader.read_exact(&mut spec.rgba)?;
        Ok(Incoming::Add(spec))
    } else if let Some(cmd) = from_tag(tag) {
        Ok(Incoming::Control(cmd))
    } else {
        anyhow::bail!("unknown pin IPC command tag {tag}");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ControlCommand, Incoming, PinSpec, Prepared, read_incoming, write_control, write_spec,
    };
    use geometry::{Bounds, point, px, size};
    use std::io::Cursor;

    #[test]
    fn unsupported_control_is_distinct_from_an_idle_board() {
        for cmd in [
            ControlCommand::UnlockAll,
            ControlCommand::CloseAll,
            ControlCommand::ToggleVisibility,
        ] {
            let failure =
                super::send_control_with(cmd, false, || panic!("local only")).unwrap_err();
            assert_eq!(
                failure.downcast_ref::<std::io::Error>().unwrap().kind(),
                std::io::ErrorKind::Unsupported
            );
            assert!(!super::send_control_with(cmd, true, || Ok(None)).unwrap());
        }
    }

    fn spec() -> PinSpec {
        PinSpec {
            w: 2,
            h: 1,
            rgba: vec![1, 2, 3, 255, 4, 5, 6, 255],
            rect: Bounds::new(point(px(-12.5), px(20.)), size(px(1.6), px(0.8))),
            opacity: Some(85),
            history_id: Some("hist-01".into()),
            label: Some("note".into()),
        }
    }

    #[test]
    fn transport_preserves_pixels_metadata_and_control_commands() {
        let mut encoded = Vec::new();
        write_spec(&mut encoded, &spec()).unwrap();
        let Incoming::Add(decoded) = read_incoming(&mut Cursor::new(&encoded)).unwrap() else {
            panic!("expected Add")
        };
        assert_eq!(decoded.rgba, spec().rgba);
        assert_eq!(decoded.rect, spec().rect);
        assert_eq!((decoded.w, decoded.h), (2, 1));
        assert_eq!(decoded.opacity, Some(85));
        assert_eq!(decoded.history_id.as_deref(), Some("hist-01"));
        assert_eq!(decoded.label.as_deref(), Some("note"));
        assert!(read_incoming(&mut Cursor::new(&encoded[..encoded.len() - 1])).is_err());
        encoded[0] = 0;
        assert!(read_incoming(&mut Cursor::new(encoded)).is_err());

        for cmd in [
            ControlCommand::UnlockAll,
            ControlCommand::ToggleVisibility,
            ControlCommand::CloseAll,
            ControlCommand::RestoreLast,
        ] {
            let mut buf = Vec::new();
            write_control(&mut buf, cmd).unwrap();
            let Incoming::Control(back) = read_incoming(&mut Cursor::new(&buf)).unwrap() else {
                panic!("expected Control")
            };
            assert_eq!(back, cmd);
        }
    }

    #[test]
    fn rejects_invalid_dimensions_geometry_and_payloads() {
        let mut long = spec();
        long.label = Some("界".repeat(180));
        let mut buf = Vec::new();
        write_spec(&mut buf, &long).unwrap();
        let Incoming::Add(decoded) = read_incoming(&mut Cursor::new(buf)).unwrap() else {
            panic!("expected Add")
        };
        assert_eq!(decoded.label.unwrap(), "界".repeat(170));
        let mut invalid = spec();
        invalid.rgba.pop();
        assert!(write_spec(&mut Vec::new(), &invalid).is_err());
        let mut invalid = spec();
        invalid.rect.size.width = px(f32::NAN);
        assert!(write_spec(&mut Vec::new(), &invalid).is_err());
        let mut encoded = Vec::new();
        write_spec(&mut encoded, &spec()).unwrap();
        // Width starts at byte 9 (after 8-byte MAGIC + 1-byte TAG_ADD).
        encoded[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_incoming(&mut Cursor::new(encoded)).is_err());
    }

    #[test]
    fn no_transport_keeps_the_scene_local() {
        use platform::ipc::Channel;
        assert!(matches!(
            super::prepare_with(&spec(), || Ok(Channel::LocalOnly)).unwrap(),
            Prepared::Local
        ));
        assert!(!super::control(ControlCommand::CloseAll, None).unwrap());
        assert!(super::prepare_with(&spec(), || anyhow::bail!("disconnected")).is_err());
    }

    #[cfg(target_os = "linux")]
    fn prepare_at(spec: &PinSpec, socket: &std::path::Path) -> anyhow::Result<Prepared> {
        super::prepare_with(spec, || {
            wayland::ipc::bind_or_join_at(socket, super::TIMEOUT)
        })
    }

    #[cfg(target_os = "linux")]
    fn send_control_at(cmd: ControlCommand, socket: &std::path::Path) -> anyhow::Result<bool> {
        super::control(cmd, wayland::ipc::connect_at(socket, super::TIMEOUT)?)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn one_owner_receives_other_sessions_controls_and_acknowledges_acceptance() {
        let directory = tempfile::tempdir().unwrap();
        let socket = directory.path().join("pins.sock");

        // Before an owner exists, control commands report `Ok(false)` cleanly.
        assert!(!send_control_at(ControlCommand::UnlockAll, &socket).unwrap());

        let scene = prepare_at(&spec(), &socket)
            .unwrap()
            .into_scene()
            .unwrap()
            .unwrap();
        let requests = scene.requests.unwrap();
        let mut client = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "pin::tests::forward_from_a_separate_process",
                "--nocapture",
            ])
            .env("SHOTORI_TEST_PIN_SOCKET", &socket)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let request = requests.recv_blocking().unwrap();
        let Incoming::Add(received) = request.incoming else {
            panic!("expected Add")
        };
        assert_eq!(received.rgba, spec().rgba);
        assert!(
            client.try_wait().unwrap().is_none(),
            "sender must wait for scene acceptance"
        );
        request.reply.send(Ok(())).unwrap();
        assert!(client.wait().unwrap().success());

        // Control command over the same live owner socket.
        let sock_ctrl = socket.clone();
        let ctrl_client =
            std::thread::spawn(move || send_control_at(ControlCommand::UnlockAll, &sock_ctrl));
        let ctrl_req = requests.recv_blocking().unwrap();
        assert!(matches!(
            ctrl_req.incoming,
            Incoming::Control(ControlCommand::UnlockAll)
        ));
        ctrl_req.reply.send(Ok(())).unwrap();
        assert!(ctrl_client.join().unwrap().unwrap());

        for explicit in [true, false] {
            let destination = socket.clone();
            let client = std::thread::spawn(move || {
                send_control_at(ControlCommand::RestoreLast, &destination)
            });
            let reply = requests.recv_blocking().unwrap().reply;
            if explicit {
                reply.send(Err("empty".into())).unwrap();
                assert!(!client.join().unwrap().unwrap());
            } else {
                drop(reply);
                assert!(client.join().unwrap().is_err());
            }
        }

        // A failed insertion is surfaced, not reported as successful transfer.
        let destination = socket.clone();
        let client = std::thread::spawn(move || prepare_at(&spec(), &destination));
        requests
            .recv_blocking()
            .unwrap()
            .reply
            .send(Err("closing".into()))
            .unwrap();
        assert!(client.join().unwrap().is_err());
        drop(requests);
        for _ in 0..100 {
            if !socket.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!socket.exists(), "owner must remove its socket on shutdown");
        assert!(!send_control_at(ControlCommand::UnlockAll, &socket).unwrap());
        assert!(matches!(
            prepare_at(&spec(), &socket).unwrap(),
            Prepared::Owner(..)
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn forward_from_a_separate_process() {
        let Some(socket) = std::env::var_os("SHOTORI_TEST_PIN_SOCKET") else {
            return;
        };
        assert!(matches!(
            prepare_at(&spec(), std::path::Path::new(&socket)).unwrap(),
            Prepared::Forwarded
        ));
    }
}

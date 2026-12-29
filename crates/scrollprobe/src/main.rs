//! # scrollprobe — minimal screencopy / virtual-pointer repro tool
//!
//! Standalone diagnosis for the long-screenshot engine. Modes:
//! - `region [OUT [x y w h]]` — one capture_output_region, event trace
//! - `full [OUT]` — one capture_output, event trace
//! - `lib` — call the production capture_all_outputs
//! - `ptr [gx gy]` — logical desktop union +
//!   motion_absolute; verify with `grim -c`
//!
//! Born from the e2e chase where the engine timed out where grim
//! succeeded (the flush-after-dispatch deadlock + the v3 buffer_done
//! handshake).

use anyhow::{Context, Result, bail, ensure};
use std::time::Duration;
use wayland::capture::{PreparedBuffer, ShmLayout, record_name};
use wayland::diagnostics::{PointerSpace, dispatch_until, roundtrip};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1,
};

struct Out {
    output: wl_output::WlOutput,
    name: String,
    pos: (i32, i32),
    logical: Option<(i32, i32)>,
}

#[derive(Default)]
struct State {
    shm: Option<wl_shm::WlShm>,
    manager: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,
    outputs: Vec<Out>,
    xdg: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    vptr: Option<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1>,
    ready: bool,
    failed: bool,
    y_invert: bool,
    copied: bool,
    buffer: Option<PreparedBuffer>,
}

macro_rules! noop {
    ($($t:ty),* $(,)?) => { $(
        impl Dispatch<$t, ()> for State {
            fn event(_: &mut Self, _: &$t, _: <$t as Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
        }
    )* };
}
noop!(
    wl_shm::WlShm,
    wl_shm_pool::WlShmPool,
    wl_buffer::WlBuffer,
    zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
    zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
    zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
);

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        else {
            return;
        };
        match interface.as_str() {
            "wl_shm" => state.shm = Some(registry.bind(name, 1, qh, ())),
            "zwlr_screencopy_manager_v1" => {
                println!("probe: screencopy manager advertised v{version}");
                state.manager = Some(registry.bind(name, version.min(3), qh, ()));
            }
            "zwlr_virtual_pointer_manager_v1" => {
                state.vptr = Some(registry.bind(name, version.min(2), qh, ()));
            }
            "zxdg_output_manager_v1" => {
                state.xdg = Some(registry.bind(name, version.min(3), qh, ()));
            }
            "wl_output" => {
                let idx = state.outputs.len();
                state.outputs.push(Out {
                    output: registry.bind(name, version.min(4), qh, idx),
                    name: String::new(),
                    pos: (0, 0),
                    logical: None,
                });
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        e: wl_output::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.get_mut(*idx) else {
            return;
        };
        match e {
            wl_output::Event::Name { name } => record_name(&mut o.name, name, true),
            wl_output::Event::Geometry { x, y, .. } => o.pos = (x, y),
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for State {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        e: zxdg_output_v1::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.outputs.get_mut(*idx) else {
            return;
        };
        match e {
            zxdg_output_v1::Event::Name { name } => record_name(&mut o.name, name, false),
            zxdg_output_v1::Event::LogicalPosition { x, y } => o.pos = (x, y),
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                o.logical = Some((width, height));
            }
            _ => {}
        }
    }
}

impl State {
    fn handle_buffer(
        &mut self,
        qh: &QueueHandle<Self>,
        fmt: wl_shm::Format,
        w: i32,
        h: i32,
        stride: i32,
    ) {
        println!("probe: Buffer {w}x{h} stride {stride} fmt {fmt:?}");
        if self.buffer.is_some() || self.failed {
            return;
        }
        let layout = match ShmLayout::new(fmt, w, h, stride) {
            Ok(layout) => layout,
            Err(error) => {
                eprintln!("probe: skipped {error}");
                return;
            }
        };
        match layout.allocate(self.shm.as_ref(), qh) {
            Ok(buffer) => {
                self.buffer = Some(buffer);
                println!("probe: buffer created");
            }
            Err(error) => {
                eprintln!("probe: {error:#}");
                self.failed = true;
            }
        }
    }

    fn copy(&mut self, frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1) {
        if self.failed || self.copied {
            return;
        }
        if let Some(buffer) = &self.buffer {
            frame.copy(&buffer.proxy);
            self.copied = true;
        } else {
            eprintln!("probe: no supported SHM offer");
            self.failed = true;
        }
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for State {
    fn event(
        state: &mut Self,
        frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        e: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match e {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                match format.into_result() {
                    Ok(fmt) => {
                        state.handle_buffer(qh, fmt, width as i32, height as i32, stride as i32)
                    }
                    Err(raw) => eprintln!("probe: unknown format {raw:?}"),
                }
                // v1 and v2 do not send BufferDone.
                if frame.version() < 3 {
                    state.copy(frame);
                }
            }
            zwlr_screencopy_frame_v1::Event::Flags { flags } => {
                println!("probe: Flags {flags:?}");
                state.y_invert = flags
                    .into_result()
                    .is_ok_and(|f| f.contains(zwlr_screencopy_frame_v1::Flags::YInvert));
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                println!("probe: BufferDone — copying now");
                state.copy(frame);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                println!("probe: Ready");
                state.ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                println!("probe: Failed");
                state.failed = true;
            }
            other => println!("probe: other {other:?}"),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Command<'a> {
    Pointer(i32, i32),
    Capture {
        output: &'a str,
        region: Option<(i32, i32, i32, i32)>,
    },
}

fn parse<'a>(args: &[&'a str]) -> Result<Command<'a>> {
    const DEFAULT_OUTPUT: &str = "HDMI-A-1";
    const DEFAULT_REGION: (i32, i32, i32, i32) = (1000, 160, 900, 600);
    let (output, region) = match args {
        ["ptr"] => return Ok(Command::Pointer(1450, 460)),
        ["ptr", x, y] => return Ok(Command::Pointer(x.parse()?, y.parse()?)),
        ["full"] => (DEFAULT_OUTPUT, None),
        ["full", output] => (*output, None),
        [] | ["region"] => (DEFAULT_OUTPUT, Some(DEFAULT_REGION)),
        ["region", output] => (*output, Some(DEFAULT_REGION)),
        ["region", output, x, y, w, h] => {
            let (w, h) = (w.parse()?, h.parse()?);
            ensure!(w > 0 && h > 0, "region size must be positive");
            (*output, Some((x.parse()?, y.parse()?, w, h)))
        }
        _ => bail!("usage: scrollprobe lib | ptr [gx gy] | full [OUT] | region [OUT [x y w h]]"),
    };
    ensure!(!output.is_empty(), "empty output name");
    Ok(Command::Capture { output, region })
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    if args == ["lib"] {
        let caps = platform::capture::capture_with(&wayland::capture::BACKEND)
            .context("probe: lib capture FAILED")?;
        println!(
            "probe: lib capture OK: {}",
            caps.iter()
                .map(|c| format!("{} {}x{}", c.output_name, c.width, c.height))
                .collect::<Vec<_>>()
                .join(", ")
        );
        return Ok(());
    }

    let command = parse(&args)?;
    let conn = Connection::connect_to_env().context("connecting to Wayland")?;
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    conn.display().get_registry(&qh, ());
    let mut state = State::default();
    roundtrip(&conn, &mut queue, &mut state).context("Wayland registry")?;
    if let Some(xdg) = state.xdg.as_ref() {
        for (i, o) in state.outputs.iter().enumerate() {
            xdg.get_xdg_output(&o.output, &qh, i);
        }
    }
    roundtrip(&conn, &mut queue, &mut state).context("output geometry")?;

    let frame = match command {
        Command::Pointer(cx, cy) => {
            let space = PointerSpace::from_outputs(state.outputs.iter().filter_map(|o| {
                println!(
                    "probe: output {} pos {:?} logical {:?}",
                    o.name, o.pos, o.logical
                );
                let (w, h) = o.logical?;
                Some((o.pos.0, o.pos.1, w.try_into().ok()?, h.try_into().ok()?))
            }))
            .context("no usable logical output layout")?;
            let (fx, fy) = space
                .target(f64::from(cx), f64::from(cy))
                .context("pointer target outside desktop")?;
            println!(
                "probe: {space:?} → motion_absolute({fx},{fy},{},{})",
                space.width, space.height
            );
            let mgr = state.vptr.as_ref().context("no virtual pointer manager")?;
            let ptr = mgr.create_virtual_pointer(None, &qh, ());
            ptr.motion_absolute(1000, fx, fy, space.width, space.height);
            ptr.frame();
            roundtrip(&conn, &mut queue, &mut state).context("moving pointer")?;
            println!("probe: pointer motion sent (verify with grim -c)");
            return Ok(());
        }
        Command::Capture { output, region } => {
            let manager = state.manager.as_ref().context("no screencopy manager")?;
            let out = state
                .outputs
                .iter()
                .find(|o| o.name == output)
                .with_context(|| {
                    let names: Vec<_> = state.outputs.iter().map(|o| o.name.as_str()).collect();
                    format!("output {output} not found among {names:?}")
                })?;
            if let Some((x, y, w, h)) = region {
                println!("probe: mode=region region {x},{y} {w}x{h} on {output}");
                manager.capture_output_region(0, &out.output, x, y, w, h, &qh, ())
            } else {
                println!("probe: mode=full on {output}");
                manager.capture_output(0, &out.output, &qh, ())
            }
        }
    };

    let settled = dispatch_until(&conn, &mut queue, &mut state, Duration::from_secs(5), |s| {
        s.ready || s.failed
    });
    frame.destroy();
    ensure!(settled?, "probe: TIMEOUT (copy requested={})", state.copied);
    println!(
        "probe: done (ready={}, failed={}, y_invert={})",
        state.ready, state.failed, state.y_invert
    );
    ensure!(
        state.ready && !state.failed && state.copied,
        "probe: capture failed"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_do_not_slice_past_missing_arguments() {
        assert_eq!(parse(&[]).unwrap(), parse(&["region"]).unwrap());
        assert_eq!(
            parse(&["full", "HEADLESS-1"]).unwrap(),
            Command::Capture {
                output: "HEADLESS-1",
                region: None
            }
        );
        assert_eq!(parse(&["ptr", "-3", "4"]).unwrap(), Command::Pointer(-3, 4));
        assert_eq!(
            parse(&["region", "A", "3", "4", "5", "6"]).unwrap(),
            Command::Capture {
                output: "A",
                region: Some((3, 4, 5, 6))
            }
        );
    }

    #[test]
    fn malformed_regions_and_partial_targets_never_use_defaults() {
        for args in [
            &["ptr", "4"][..],
            &["ptr", "bad", "3"],
            &["region", "x", "2"],
            &["region", "x", "3", "4", "0", "1"],
            &["region", "x", "3", "4", "5", "-1"],
            &["other"],
        ] {
            assert!(parse(args).is_err(), "{args:?}");
        }
    }
}

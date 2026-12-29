//! Windowless recording from target selection through file delivery.
//! A CLI capture has no retry HUD. Save playable footage under a normal
//! filename when capture stops early or clipboard-only delivery fails.
use super::{TargetError, target_snapshot};
use anyhow::{Context, Result};
use cli::{RecordArgs, SelectionTarget};
use desktop::capture::{self, OutputInfo};
use desktop::windowsnap::{self, CompositorSnapshot};
use geometry::{Bounds, Pixels};
use record::RecordOutput;
use save_dialog::gif;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(windows)]
mod record_signal {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::System::Console::*;
    static STOP: AtomicBool = AtomicBool::new(false);
    unsafe extern "system" fn handle(signal: u32) -> i32 {
        if matches!(signal, CTRL_C_EVENT | CTRL_BREAK_EVENT) {
            STOP.store(true, Ordering::Relaxed);
            return 1;
        }
        0
    }
    pub fn install() {
        if unsafe { SetConsoleCtrlHandler(Some(handle), 1) } == 0 {
            eprintln!(
                "[shotori] console handler unavailable: {}",
                std::io::Error::last_os_error()
            );
        }
    }
    pub fn requested() -> bool {
        STOP.load(Ordering::Relaxed)
    }
}

#[cfg(unix)]
mod record_signal {
    use std::sync::atomic::{AtomicBool, Ordering};

    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;
    const SIG_IGN: usize = 1;
    const SIG_ERR: usize = usize::MAX;
    static STOP: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_signal(_: i32) {
        STOP.store(true, Ordering::Relaxed);
    }

    unsafe extern "C" {
        fn signal(sig: i32, handler: usize) -> usize;
        fn siginterrupt(sig: i32, flag: i32) -> i32;
    }

    fn install_one(sig: i32) {
        // Check previous disposition so backgrounded `SIG_IGN` stays ignored,
        // and request SA_RESTART via POSIX siginterrupt (zero struct-ABI risk).
        let handler = on_signal as *const () as usize;
        let prev = unsafe { signal(sig, handler) };
        if prev == SIG_IGN {
            unsafe {
                signal(sig, SIG_IGN);
            }
        } else if prev != SIG_ERR {
            unsafe {
                siginterrupt(sig, 0);
            }
        }
    }

    pub fn install() {
        STOP.store(false, Ordering::Relaxed);
        install_one(SIGINT);
        install_one(SIGTERM);
    }

    pub fn requested() -> bool {
        STOP.load(Ordering::Relaxed)
    }
}

fn default_record_filename() -> String {
    chrono::Local::now()
        .format("shotori_%Y-%m-%d_%H-%M-%S.mp4")
        .to_string()
}

fn resolve_record_path(path: Option<&Path>) -> RecordOutput {
    let dir = match path {
        Some(p) if p.is_dir() => p.to_path_buf(),
        Some(p) => return RecordOutput::Exact(p.to_path_buf()),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    RecordOutput::Generated(dir.join(default_record_filename()))
}

fn dominant_output(infos: &[OutputInfo], bounds: Bounds<Pixels>) -> Option<&OutputInfo> {
    let [x1, y1, x2, y2] = [bounds.left(), bounds.top(), bounds.right(), bounds.bottom()]
        .map(|edge| f64::from(f32::from(edge)));
    infos
        .iter()
        .filter_map(|o| {
            let ox1 = f64::from(o.logical_pos.0);
            let oy1 = f64::from(o.logical_pos.1);
            let ox2 = ox1 + f64::from(o.logical_size.0);
            let oy2 = oy1 + f64::from(o.logical_size.1);
            let iw = (x2.min(ox2) - x1.max(ox1)).max(0.);
            let ih = (y2.min(oy2) - y1.max(oy1)).max(0.);
            let area = iw * ih;
            (area > 0.).then_some((area, o))
        })
        .max_by(|(a, _), (b, _)| a.total_cmp(b))
        .map(|(_, o)| o)
}

fn resolve_record_target(
    infos: &[OutputInfo],
    explicit: Option<&SelectionTarget>,
    snapshot: &CompositorSnapshot,
) -> anyhow::Result<(String, platform::record::RecordRegion)> {
    let pick_output = |name: &str| -> Result<&OutputInfo, TargetError> {
        infos
            .iter()
            .find(|o| o.name == name)
            .ok_or_else(|| TargetError::UnknownOutput {
                requested: name.to_owned(),
                available: infos.iter().map(|o| o.name.clone()).collect(),
            })
    };
    let full_output = |info: &OutputInfo| {
        let region = platform::record::RecordRegion {
            x: 0,
            y: 0,
            width: info.logical_size.0,
            height: info.logical_size.1,
        };
        anyhow::ensure!(
            region.width >= platform::record::RecordRegion::MIN_DIM
                && region.height >= platform::record::RecordRegion::MIN_DIM,
            "output {} ({}x{}) is smaller than minimum recording size {}x{}",
            info.name,
            region.width,
            region.height,
            platform::record::RecordRegion::MIN_DIM,
            platform::record::RecordRegion::MIN_DIM
        );
        Ok((info.name.clone(), region))
    };

    let focused_output = || {
        snapshot
            .focused_output
            .as_deref()
            .and_then(|name| pick_output(name).ok())
            .or_else(|| {
                snapshot
                    .focused_window()
                    .and_then(|w| dominant_output(infos, model::windowsnap::bounds(w)))
            })
    };

    match explicit {
        None => full_output(
            focused_output()
                .or_else(|| infos.first())
                .ok_or(TargetError::NoOutputs)?,
        ),
        Some(SelectionTarget::Output(name)) => full_output(pick_output(name)?),
        Some(SelectionTarget::FocusedScreen) => {
            full_output(focused_output().ok_or(TargetError::NoFocusedScreen)?)
        }
        Some(SelectionTarget::AllScreens) => {
            let info = infos.first().ok_or(TargetError::NoOutputs)?;
            full_output(info)
        }
        Some(SelectionTarget::FocusedWindow) => {
            let bounds = snapshot
                .focused_window()
                .map(model::windowsnap::bounds)
                .ok_or(TargetError::NoFocusedWindow)?;
            let info = dominant_output(infos, bounds).ok_or(TargetError::NoFocusedWindow)?;
            let local_edge = |v: Pixels, origin: i32, extent: i32| {
                (f64::from(f32::from(v)) - f64::from(origin))
                    .round()
                    .clamp(0., f64::from(extent.max(0))) as i32
            };
            let (ox, oy) = info.logical_pos;
            let (width, height) = info.logical_size;
            let left = local_edge(bounds.left(), ox, width);
            let top = local_edge(bounds.top(), oy, height);
            let right = local_edge(bounds.right(), ox, width);
            let bottom = local_edge(bounds.bottom(), oy, height);
            let region = platform::record::RecordRegion {
                x: left,
                y: top,
                width: (right - left).max(0),
                height: (bottom - top).max(0),
            };
            anyhow::ensure!(
                region.width >= platform::record::RecordRegion::MIN_DIM
                    && region.height >= platform::record::RecordRegion::MIN_DIM,
                "focused window region ({}x{}) is smaller than minimum recording size {}x{}",
                region.width,
                region.height,
                platform::record::RecordRegion::MIN_DIM,
                platform::record::RecordRegion::MIN_DIM
            );
            Ok((info.name.clone(), region))
        }
        Some(SelectionTarget::Region(spec)) => {
            let [left, top, right, bottom] = spec.record_edges().map_err(anyhow::Error::msg)?;
            let width = i32::try_from(right - left)?;
            let height = i32::try_from(bottom - top)?;
            let min = platform::record::RecordRegion::MIN_DIM;
            anyhow::ensure!(
                width >= min && height >= min,
                "region ({width}x{height}) is smaller than minimum recording size {min}x{min}"
            );
            let mut overlapping = 0;
            for info in infos {
                let ox = i64::from(info.logical_pos.0);
                let oy = i64::from(info.logical_pos.1);
                let end_x = ox + i64::from(info.logical_size.0);
                let end_y = oy + i64::from(info.logical_size.1);
                if left >= ox && top >= oy && right <= end_x && bottom <= end_y {
                    return Ok((
                        info.name.clone(),
                        platform::record::RecordRegion {
                            x: i32::try_from(left - ox)?,
                            y: i32::try_from(top - oy)?,
                            width,
                            height,
                        },
                    ));
                }
                if left < end_x && right > ox && top < end_y && bottom > oy {
                    overlapping += 1;
                }
            }
            anyhow::ensure!(
                overlapping <= 1,
                "recording region spans multiple monitors; specify a single-output region"
            );
            Err(TargetError::OutOfBounds {
                region: *spec,
                desktop: None,
            }
            .into())
        }
    }
}

fn send_record_stop(stream: &mut dyn platform::ipc::Stream) -> i32 {
    match desktop::record::stop::request(stream) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("[shotori] record stop failed: {err}");
            1
        }
    }
}

/// `shotori record`: hardware video recording CLI without overlay windows.
pub fn run_record(args: &RecordArgs) -> i32 {
    use desktop::record::stop::{IO_TIMEOUT, StopChannel};
    use platform::driver::Platform as _;
    use platform::ipc::Channel;

    if args.stop {
        return match desktop::backend().connect("record", IO_TIMEOUT) {
            Ok(Some(mut stream)) => send_record_stop(&mut *stream),
            Ok(None) => {
                eprintln!("[shotori] no active recording session");
                0
            }
            Err(err) => {
                eprintln!("[shotori] record stop failed: {err:#}");
                1
            }
        };
    }

    // Using connect_or_bind directly eliminates the TOCTOU window where
    // another instance binds between connect() and connect_or_bind().
    let mut stop = match desktop::backend().connect_or_bind("record", IO_TIMEOUT) {
        Ok(Channel::Owner(listener)) => StopChannel::new(listener),
        Ok(Channel::LocalOnly) => StopChannel::default(),
        Ok(Channel::Peer(mut stream)) if args.toggle => {
            return send_record_stop(&mut *stream);
        }
        Ok(Channel::Peer(_)) => {
            eprintln!("[shotori] another recording session is already running");
            return 1;
        }
        Err(err) => {
            eprintln!("[shotori] record IPC error: {err:#}");
            return 1;
        }
    };

    let copy_only = args.clipboard && args.path.is_none();
    // A rejected clipboard-only request still needs a regular filename.
    let target = resolve_record_path(args.path.as_deref());
    let destination = target.path();
    if !copy_only
        && let Some(parent) = destination.parent()
        && !parent.as_os_str().is_empty()
        && !parent.is_dir()
    {
        eprintln!(
            "[shotori] output directory does not exist: {}",
            parent.display()
        );
        return 1;
    }

    let cfg = model::settings::current();
    let rec_cfg = cfg.record();
    let fps = args.fps.unwrap_or(rec_cfg.fps);
    let show_cursor = if args.no_cursor {
        false
    } else {
        rec_cfg.show_cursor
    };
    let max_duration = args.duration.or_else(|| {
        (rec_cfg.max_duration_secs > 0)
            .then(|| Duration::from_secs(u64::from(rec_cfg.max_duration_secs)))
    });

    record_signal::install();

    let recording_output = if copy_only || gif::is_gif(destination) {
        RecordOutput::Exact(save_dialog::temp_video_path())
    } else {
        target.clone()
    };
    #[cfg(target_os = "linux")]
    if args.portal {
        use desktop::record::portal::{self, Codec};
        let codec = match args.codec.unwrap_or(cli::PortalCodec::H264) {
            cli::PortalCodec::H264 => Codec::H264,
            cli::PortalCodec::Hevc => Codec::Hevc,
            cli::PortalCodec::Av1 => Codec::Av1,
        };
        if gif::is_gif(destination) && (args.system_audio || args.microphone || args.hdr) {
            eprintln!("[shotori] GIF cannot preserve audio or HDR");
            return 1;
        }
        let result = portal::record(
            &recording_output,
            portal::Options {
                fps,
                cursor: show_cursor,
                duration: max_duration,
                codec,
                hdr: args.hdr,
                microphone: args.microphone,
                system_audio: args.system_audio,
            },
            || stop.poll() || record_signal::requested(),
        );
        return match result {
            Ok(portal::Outcome::Finished(path)) => deliver(args, path, destination, None),
            Ok(portal::Outcome::Interrupted { path, reason }) => {
                deliver(args, path, destination, Some(&format!("{reason:#}")))
            }
            Err(err) => {
                eprintln!("[shotori] portal recording failed: {err:#}");
                1
            }
        };
    }
    let explicit = args.explicit_target();
    let snapshot = match &explicit {
        None => windowsnap::query_snapshot().unwrap_or_default(),
        Some(target) => match target_snapshot(target) {
            Ok(s) => s,
            Err(err) => {
                eprintln!("[shotori] {err:#}");
                return 1;
            }
        },
    };
    let infos = match capture::probe_outputs() {
        Ok(i) => i,
        Err(err) => {
            eprintln!("[shotori] failed to query outputs: {err:#}");
            return 1;
        }
    };
    let (output, region) = match resolve_record_target(&infos, explicit.as_ref(), &snapshot) {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("[shotori] {err:#}");
            return 1;
        }
    };

    let (controls, events, start) = record::prepare_with(
        record::RecordSpec {
            output: recording_output,
            max_duration,
        },
        move || {
            desktop::record::open(
                &output,
                region,
                show_cursor,
                fps,
                desktop::record::Host::Cli,
            )
        },
    );
    start();

    // Poll alongside signals and worker events. Keeping the owner here
    // also keeps accepted peers alive through the delivery below.
    let mut finish_sent = false;
    loop {
        if (stop.poll() || record_signal::requested()) && !finish_sent {
            finish_sent = true;
            controls.finish();
        }
        match events.try_recv() {
            Ok(record::RecordEvent::Finished {
                path,
                frames_written,
                bytes_written,
                duration,
            }) => {
                eprintln!(
                    "[shotori] recorded {} frames ({:.2}s, {} bytes)",
                    frames_written,
                    duration.as_secs_f32(),
                    bytes_written
                );
                return deliver(args, path, destination, None);
            }
            Ok(record::RecordEvent::Failed {
                reason,
                partial_path,
            }) => {
                if let Some(path) = partial_path {
                    return deliver(args, path, destination, Some(&reason));
                }
                eprintln!("[shotori] record failed: {reason}");
                return 1;
            }
            Ok(record::RecordEvent::Unverified { reason, path }) => {
                eprintln!(
                    "[shotori] record failed: {reason}. Unverified MP4 retained at {}",
                    path.display()
                );
                return 1;
            }
            Ok(record::RecordEvent::Cancelled) => return 0,
            Ok(record::RecordEvent::Phase(_) | record::RecordEvent::Stats(_)) => {}
            Err(err) if err.is_empty() => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => return 1,
        }
    }
}

fn deliver(
    args: &RecordArgs,
    source: PathBuf,
    destination: &Path,
    interruption: Option<&str>,
) -> i32 {
    if let Some(reason) = interruption {
        eprintln!("[shotori] recording stopped early: {reason}");
    }
    deliver_with(
        args,
        source,
        destination,
        interruption,
        save_dialog::copy_video,
    )
}

fn deliver_with(
    args: &RecordArgs,
    source: PathBuf,
    destination: &Path,
    interruption: Option<&str>,
    copy_temp: impl FnOnce(PathBuf) -> Result<PathBuf>,
) -> i32 {
    let copy_only = args.clipboard && args.path.is_none();
    if copy_only && interruption.is_none() {
        match copy_temp(source.clone()) {
            Ok(path) => {
                if !args.no_notify {
                    notification::video_copied(&path);
                }
                return 0;
            }
            Err(error) => eprintln!("[shotori] copy recording failed: {error:#}"),
        }
    }

    // Never treat a saved fallback as successful delivery of a requested
    // copy, conversion or uninterrupted capture.
    let mut fallback = copy_only;
    let saved = if gif::is_gif(destination) {
        let result = if interruption.is_some() {
            gif::export(&source, destination, gif::Publish::Unique)
        } else {
            gif::finish(source.clone(), destination)
        };
        result.or_else(|error| {
            eprintln!("[shotori] GIF export failed: {error:#}");
            fallback = true;
            save_mp4(&source, &destination.with_extension("mp4"))
        })
    } else if source == destination || source == destination.with_extension("recovered.mp4") {
        // Exact MP4 targets and native partial recoveries may already
        // be published. Both backends leave generated names for save_mp4.
        Ok(source.clone())
    } else {
        save_mp4(&source, destination)
    };
    let path = match saved {
        Ok(path) => path,
        Err(error) => {
            eprintln!(
                "[shotori] saving recording to {} failed: {error:#}. MP4 retained at {}",
                destination.display(),
                source.display()
            );
            return 1;
        }
    };

    if interruption.is_some() {
        eprintln!("[shotori] partial recording at {}", path.display());
        if !args.no_notify {
            notification::video_partial(&path);
        }
        return 1;
    }
    eprintln!("[shotori] recording saved at {}", path.display());
    if args.clipboard && !fallback {
        if let Err(error) = clipboard::copy_file(&path) {
            eprintln!("[shotori] copy recording failed: {error:#}");
            return 1;
        }
        if !args.no_notify {
            notification::video_copied(&path);
        }
    } else if !args.no_notify {
        notification::video_saved(&path);
    }
    i32::from(fallback)
}

fn save_mp4(source: &Path, destination: &Path) -> Result<PathBuf> {
    let target = std::path::absolute(destination)?;
    system::clipboard_files::move_file_unique_with_progress(
        target.parent().context("missing output directory")?,
        source,
        &target
            .file_name()
            .context("missing recording name")?
            .to_string_lossy(),
        '_',
        |_, _| {},
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cli::RegionSpec;
    use desktop::capture::Transform;
    use std::fs;

    #[test]
    fn record_stop_requires_orderly_eof_after_sending() {
        use std::io::{self, ErrorKind, Read, Write};
        struct Peer(Result<usize, ErrorKind>);
        impl Write for Peer {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                assert_eq!(bytes, b"stop\n");
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        impl Read for Peer {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                self.0.map_err(Into::into)
            }
        }
        assert_eq!(send_record_stop(&mut Peer(Ok(0))), 0);
        assert_eq!(
            send_record_stop(&mut Peer(Err(ErrorKind::ConnectionReset))),
            1
        );
    }

    fn output(name: &str, logical_pos: (i32, i32)) -> OutputInfo {
        OutputInfo {
            identity: platform::capture::OutputIdentity::Native,
            name: name.into(),
            description: String::new(),
            make: String::new(),
            model: String::new(),
            logical_pos,
            physical_size: (1920, 1080),
            logical_size: (1920, 1080),
            native_scale: 1.0,
            transform: Transform::Normal,
            refresh_mhz: None,
        }
    }

    #[test]
    fn record_region_checks_wide_edges_before_output_local_conversion() {
        let mut output = output("left", (-1920, -1080));
        let resolve = |info: &OutputInfo, raw: &str| {
            let target = SelectionTarget::Region(raw.parse().unwrap());
            resolve_record_target(
                std::slice::from_ref(info),
                Some(&target),
                &CompositorSnapshot::default(),
            )
        };
        for raw in [
            "-2000000000,0,4000000000,100",
            "0,-2000000000,100,4000000000",
            "1e30,0,100,100",
        ] {
            assert!(resolve(&output, raw).is_err());
        }
        let (_, region) = resolve(&output, "-1919.5,-1078.5,80.25,160.25").unwrap();
        assert_eq!(
            (region.x, region.y, region.width, region.height),
            (1, 2, 80, 160)
        );
        output.logical_pos = (i32::MAX - 511, i32::MAX - 511);
        let (_, region) = resolve(&output, "2147483136,2147483136,100,100").unwrap();
        assert_eq!(
            (region.x, region.y, region.width, region.height),
            (0, 0, 100, 100)
        );
        output.logical_pos = (i32::MIN, i32::MIN);
        let (_, region) = resolve(&output, "-2147483648,-2147483648,100,100").unwrap();
        assert_eq!(
            (region.x, region.y, region.width, region.height),
            (0, 0, 100, 100)
        );
    }

    #[test]
    fn resolve_record_target_handles_implicit_strict_cross_monitor_and_min_dim() {
        let outs = [output("DP-1", (0, 0)), output("DP-2", (1920, 0))];
        let empty = CompositorSnapshot::default();
        // Implicit default falls back to first output when focus metadata is absent.
        let (name, _) = resolve_record_target(&outs, None, &empty).unwrap();
        assert_eq!(name, "DP-1");
        // Explicit --screen refuses to substitute an unfocused display.
        assert!(
            resolve_record_target(&outs, Some(&SelectionTarget::FocusedScreen), &empty).is_err()
        );
        // Cross-monitor region is rejected instead of silently clamped.
        let span = SelectionTarget::Region(RegionSpec {
            x: 1800.,
            y: 100.,
            width: 300.,
            height: 200.,
        });
        assert!(resolve_record_target(&outs, Some(&span), &empty).is_err());
        // Region below MIN_DIM is rejected early.
        let tiny = SelectionTarget::Region(RegionSpec {
            x: 10.,
            y: 10.,
            width: 8.,
            height: 8.,
        });
        assert!(resolve_record_target(&outs, Some(&tiny), &empty).is_err());
        // Valid single-output region translates into output-local coordinates.
        let ok = SelectionTarget::Region(RegionSpec {
            x: 2000.,
            y: 100.,
            width: 640.,
            height: 480.,
        });
        let (out_name, rect) = resolve_record_target(&outs, Some(&ok), &empty).unwrap();
        assert_eq!(out_name, "DP-2");
        assert_eq!(
            (rect.x, rect.y, rect.width, rect.height),
            (80, 100, 640, 480)
        );
    }

    #[test]
    fn resolve_record_path_keeps_explicit_file_and_appends_name_for_dir() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("custom.mp4");
        assert!(
            matches!(resolve_record_path(Some(&file)), record::RecordOutput::Exact(path) if path == file)
        );
        let cwd = std::env::current_dir().unwrap();
        for directory in [None, Some(dir.path())] {
            let record::RecordOutput::Generated(path) = resolve_record_path(directory) else {
                panic!("expected a generated recording name");
            };
            assert_eq!(path.parent(), Some(directory.unwrap_or(&cwd)));
            assert!(path.extension().is_some_and(|e| e == "mp4"));
        }
    }

    #[test]
    fn cli_generated_recordings_publish_once_without_replacing_existing_files() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let args = RecordArgs {
            path: Some(dir.path().to_owned()),
            no_notify: true,
            ..Default::default()
        };
        let output = resolve_record_path(args.path.as_deref());
        let target = output.path();
        let stem = target.file_stem().unwrap().to_string_lossy();
        let source = dir.path().join(".shotori-part-staged.mp4");
        fs::write(target, b"previous")?;
        for index in 1..=2 {
            fs::write(&source, [index])?;
            assert_eq!(deliver(&args, source.clone(), target, None), 0);
            assert!(!source.exists());
            assert_eq!(fs::read(target)?, b"previous");
            let saved = dir.path().join(format!("{stem}_{index}.mp4"));
            assert_eq!(fs::read(&saved)?, [index]);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                assert_eq!(fs::metadata(saved)?.permissions().mode() & 0o777, 0o600);
            }
        }
        Ok(())
    }

    #[test]
    fn cli_copy_failure_saves_the_recording_without_replacing_a_file() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join(".staged.mp4");
        let output = resolve_record_path(Some(dir.path()));
        let destination = output.path();
        fs::write(destination, b"previous")?;
        let args = RecordArgs {
            clipboard: true,
            no_notify: true,
            ..Default::default()
        };
        for (index, reason) in [None, Some("write failed")].into_iter().enumerate() {
            fs::write(&source, b"footage")?;
            let code = deliver_with(&args, source.clone(), destination, reason, |path| {
                assert!(reason.is_none(), "an interruption goes straight to Save");
                assert_eq!(path, source);
                anyhow::bail!("cannot stage file")
            });
            assert_eq!(code, 1);
            assert!(!source.exists());
            assert_eq!(fs::read(destination)?, b"previous");
            let name = destination.file_stem().unwrap().to_string_lossy();
            let file = dir.path().join(format!("{name}_{}.mp4", index + 1));
            assert_eq!(fs::read(file)?, b"footage");
        }
        Ok(())
    }

    #[test]
    fn cli_fallback_save_failure_keeps_the_only_source() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join(".staged.mp4");
        let target = dir.path().join("missing/out.mp4");
        fs::write(&source, b"footage")?;
        let args = RecordArgs {
            path: Some(target.clone()),
            no_notify: true,
            ..Default::default()
        };
        assert_eq!(
            deliver(&args, source.clone(), &target, Some("write failed")),
            1
        );
        assert_eq!(fs::read(source)?, b"footage");
        Ok(())
    }

    #[test]
    fn failed_cli_gif_export_saves_mp4_beside_the_requested_target() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join(".staged.mp4");
        let target = dir.path().join("clip.gif");
        fs::write(&source, b"invalid for conversion")?;
        fs::write(&target, b"previous")?;
        fs::write(dir.path().join("clip.mp4"), b"unrelated")?;
        let args = RecordArgs {
            path: Some(target.clone()),
            no_notify: true,
            ..Default::default()
        };
        let code = deliver(&args, source.clone(), &target, Some("encoder stopped"));
        assert_eq!(code, 1);
        assert!(!source.exists());
        assert_eq!(
            fs::read(dir.path().join("clip_1.mp4"))?,
            b"invalid for conversion"
        );
        assert_eq!(fs::read(dir.path().join("clip.mp4"))?, b"unrelated");
        assert_eq!(fs::read(target)?, b"previous");
        Ok(())
    }

    #[test]
    fn interrupted_cli_gif_uses_a_unique_destination() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let source = dir.path().join(".staged.mp4");
        let target = dir.path().join("clip.gif");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x64:rate=30",
                "-frames:v",
                "2",
                "-c:v",
                "mpeg4",
            ])
            .arg(&source)
            .status();
        if matches!(&status, Err(error) if error.kind() == std::io::ErrorKind::NotFound) {
            return Ok(());
        }
        assert!(status?.success());
        fs::write(&target, b"previous")?;
        let args = RecordArgs {
            path: Some(target.clone()),
            no_notify: true,
            ..Default::default()
        };
        assert_eq!(
            deliver(&args, source.clone(), &target, Some("encoder stopped")),
            1
        );
        assert!(!source.exists());
        assert_eq!(fs::read(target)?, b"previous");
        assert!(fs::read(dir.path().join("clip_1.gif"))?.starts_with(b"GIF89a"));
        Ok(())
    }
}

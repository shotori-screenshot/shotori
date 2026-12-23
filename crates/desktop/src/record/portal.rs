//! Opt-in Linux CLI capture for compositors without Wayland screencopy.
//! The portal owns source selection. GStreamer negotiates only DMA-BUF
//! video input and VA surfaces, and timestamps all tracks on one clock.
use anyhow::{Context, Result, ensure};
use ashpd::desktop::{
    PersistMode,
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};
use std::{
    io::{Read, Seek, SeekFrom, Write},
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant},
};
use system::{DirectoryBackend, System};

#[derive(Clone, Copy, Debug, Default)]
pub enum Codec {
    #[default]
    H264,
    Hevc,
    Av1,
}

pub struct Options {
    pub fps: u32,
    pub cursor: bool,
    pub duration: Option<Duration>,
    pub codec: Codec,
    pub hdr: bool,
    pub microphone: bool,
    pub system_audio: bool,
}

impl Options {
    fn pipeline(&self, node: u32) -> Result<Vec<String>> {
        ensure!(
            !self.hdr || !matches!(self.codec, Codec::H264),
            "HDR requires HEVC or AV1"
        );
        let (encoder, parser) = match self.codec {
            Codec::H264 => ("vah264enc", "h264parse"),
            Codec::Hevc => ("vah265enc", "h265parse"),
            Codec::Av1 => ("vaav1enc hierarchical-level=1", "av1parse"),
        };
        // Reject an SDR source instead of merely labelling its output HDR.
        let color = if self.hdr {
            ",colorimetry=bt2100-pq"
        } else {
            ""
        };
        let format = if self.hdr { "P010_10LE" } else { "NV12" };
        // A two-buffer pool stalls when the portal retains one slot and the
        // converter holds the other. Queue VA surfaces after conversion so
        // encoder latency cannot pin every compositor DMA-BUF. Some portals
        // deliver a corrupt zero-PTS buffer during the initial state change.
        let mut graph = format!(
            "pipewiresrc fd=0 path={node} min-buffers=6 max-buffers=8 keepalive-time=500 resend-last=true ! \
            video/x-raw(memory:DMABuf){color} ! identity drop-buffer-flags=corrupted ! vapostproc ! \
            video/x-raw(memory:VAMemory),format={format}{color} ! queue max-size-buffers=3 leaky=downstream ! \
            videorate max-rate={} drop-only=true ! {encoder} ! {parser} ! queue ! mux.video_0 \
            mp4mux name=mux fragment-duration=1000 ! fdsink fd=1 sync=false",
            self.fps
        );
        // PipeWire-Pulse resolves the monitor explicitly. A missing monitor
        // must fail rather than silently recording the default microphone.
        for (index, device) in [
            self.system_audio.then_some("@DEFAULT_MONITOR@"),
            self.microphone.then_some("@DEFAULT_SOURCE@"),
        ]
        .into_iter()
        .flatten()
        .enumerate()
        {
            graph.push_str(&format!(
                " pulsesrc device={device} provide-clock=false ! audioconvert ! audioresample ! \
                audio/x-raw,rate=48000,channels=2 ! fdkaacenc ! aacparse ! queue ! mux.audio_{index}"));
        }
        Ok(graph.split_ascii_whitespace().map(str::to_owned).collect())
    }
}

fn cache_path() -> Result<PathBuf> {
    let dir = System::cache()
        .context("missing cache directory")?
        .join("portal");
    System::private_dir(&dir)?;
    Ok(dir.join("restore-token"))
}

fn update_token(path: &Path, token: Option<&str>) -> Result<()> {
    if let Some(token) = token {
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().context("invalid token path")?)?;
        file.write_all(token.as_bytes())?;
        file.persist(path)?;
    } else if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e.into());
    }
    Ok(())
}

fn wait_for_eos(
    child: &mut Child,
    output: &std::fs::File,
    duration: Option<Duration>,
    mut stop: impl FnMut() -> bool,
) -> Result<()> {
    let start = Instant::now();
    let mut closing = None::<Instant>;
    let mut health = Instant::now();
    let mut size = 0;
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "GStreamer exited with {status}");
            return Ok(());
        }
        // A broken portal can leave gst-launch waiting for a clock that
        // never advances. Keepalive frames should yield regular fragments.
        if health.elapsed() >= Duration::from_secs(10) {
            let bytes = output.metadata()?.len();
            ensure!(bytes > size, "portal stopped producing MP4 data");
            size = bytes;
            health = Instant::now();
        }
        if let Some(sent) = closing {
            ensure!(
                sent.elapsed() < Duration::from_secs(5),
                "timed out finalizing portal recording"
            );
        } else if stop() || duration.is_some_and(|d| start.elapsed() >= d) {
            // gst-launch -e translates SIGINT to EOS and drains the muxer.
            nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(child.id() as i32),
                nix::sys::signal::Signal::SIGINT,
            )?;
            closing = Some(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

// SIGINT before the first frame may produce just the initialization boxes.
// Never publish that over a previous recording.
fn verify_fragment(file: &mut std::fs::File) -> Result<()> {
    let len = file.metadata()?.len();
    let mut offset = 0;
    let mut fragment = false;
    while len - offset >= 8 {
        file.seek(SeekFrom::Start(offset))?;
        let mut size = [0; 4];
        let mut kind = [0; 4];
        file.read_exact(&mut size)?;
        file.read_exact(&mut kind)?;
        let mut n = u64::from(u32::from_be_bytes(size));
        if n == 1 {
            let mut extended = [0; 8];
            file.read_exact(&mut extended)?;
            n = u64::from_be_bytes(extended);
        }
        ensure!((8..=len - offset).contains(&n), "invalid MP4 box size");
        if &kind == b"moof" {
            fragment = true;
        }
        if fragment && &kind == b"mdat" && n > 8 {
            return Ok(());
        }
        offset += n;
    }
    anyhow::bail!("portal recording contains no media fragment")
}

pub fn record(path: &Path, options: Options, mut stop: impl FnMut() -> bool) -> Result<()> {
    let graph = options.pipeline(0)?;
    for name in graph.iter().filter(|arg| {
        arg.starts_with("va")
            || matches!(
                arg.as_str(),
                "pipewiresrc" | "pulsesrc" | "fdkaacenc" | "mp4mux"
            )
    }) {
        let status = Command::new("gst-inspect-1.0")
            .arg(name)
            .stdout(std::process::Stdio::null())
            .status()
            .context("checking GStreamer plugins")?;
        ensure!(status.success(), "GStreamer element unavailable: {name}");
    }
    let cache = cache_path()
        .inspect_err(|e| eprintln!("[shotori] portal token cache: {e}"))
        .ok();
    let token = cache
        .as_ref()
        .and_then(|path| match System::open_history(path) {
            Ok(file) => {
                let mut token = String::new();
                match file.take(4096).read_to_string(&mut token) {
                    Ok(1..=4095) => Some(token),
                    Ok(_) => None,
                    Err(e) => {
                        eprintln!("[shotori] reading portal token: {e}");
                        None
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => {
                eprintln!("[shotori] opening portal token: {e}");
                None
            }
        });
    let open = async {
        let portal = Screencast::new().await?;
        let session = portal.create_session(Default::default()).await?;
        let mut select = SelectSourcesOptions::default()
            .set_sources(SourceType::MONITOR | SourceType::WINDOW)
            .set_multiple(false)
            .set_cursor_mode(if options.cursor {
                CursorMode::EMBEDDED
            } else {
                CursorMode::HIDDEN
            });
        if portal.version() >= 4 {
            select = select
                .set_persist_mode(PersistMode::ExplicitlyRevoked)
                .set_restore_token(token.as_deref());
        }
        portal.select_sources(&session, select).await?.response()?;
        let streams = portal
            .start(&session, None, Default::default())
            .await?
            .response()?;
        let node = streams
            .streams()
            .first()
            .context("no portal stream")?
            .pipe_wire_node_id();
        let remote = portal
            .open_pipe_wire_remote(&session, Default::default())
            .await?;
        if let Some(path) = cache
            && let Err(e) = update_token(&path, streams.restore_token())
        {
            eprintln!("[shotori] updating portal token: {e}");
        }
        Ok::<_, anyhow::Error>((session, remote, node))
    };
    let cancellation = async {
        while !stop() {
            async_io::Timer::after(Duration::from_millis(50)).await;
        }
        anyhow::bail!("stopped during portal selection")
    };
    let (session, remote, node) = async_io::block_on(futures_lite::future::or(open, cancellation))?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let output = tempfile::NamedTempFile::new_in(parent)?;
    // Stdio transfers the restricted remote without a globally inheritable
    // descriptor. Neither portal tokens nor filenames enter the graph.
    let mut command = Command::new("gst-launch-1.0");
    let parent_pid = nix::unistd::getpid();
    // SAFETY: only async-signal-safe Linux syscalls run after fork. Ensure
    // capture cannot continue if the parent is killed during recording.
    unsafe {
        command.pre_exec(move || {
            nix::sys::prctl::set_pdeathsig(nix::sys::signal::Signal::SIGKILL)?;
            if nix::unistd::getppid() != parent_pid {
                return Err(std::io::Error::from_raw_os_error(nix::libc::ECHILD));
            }
            Ok(())
        });
    }
    let mut child = command
        .args(["-q", "-e"])
        .args(options.pipeline(node)?)
        .process_group(0)
        .stdin(remote)
        .stdout(output.reopen()?)
        .spawn()
        .context("starting GStreamer")?;
    let result = wait_for_eos(&mut child, output.as_file(), options.duration, stop);
    if result.is_err() && child.try_wait()?.is_none() {
        child.kill()?;
        child.wait()?;
    }
    if let Err(e) = async_io::block_on(session.close()) {
        eprintln!("[shotori] closing portal: {e}");
    }
    result?;
    verify_fragment(&mut output.reopen()?)?;
    output.as_file().sync_all()?;
    output.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn options() -> Options {
        Options {
            fps: 60,
            cursor: true,
            duration: None,
            codec: Codec::H264,
            hdr: false,
            microphone: false,
            system_audio: false,
        }
    }
    #[test]
    fn portal_audio_is_opt_in_and_hdr_requires_ten_bit_codec() {
        let mut o = options();
        let graph = o.pipeline(37).unwrap().join(" ");
        assert!(graph.contains("path=37") && graph.contains("memory:DMABuf"));
        assert!(!graph.contains("pulsesrc"));
        o.hdr = true;
        assert!(o.pipeline(0).is_err());
        o.codec = Codec::Hevc;
        o.system_audio = true;
        o.microphone = true;
        let graph = o.pipeline(8).unwrap().join(" ");
        assert!(graph.contains("P010_10LE,colorimetry=bt2100-pq"));
        assert!(graph.contains("mux.audio_0") && graph.contains("mux.audio_1"));
    }
    #[test]
    fn reject_header_only_or_truncated_output() {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"\0\0\0\x08moov").unwrap();
        assert!(verify_fragment(&mut file).is_err());
        file.write_all(b"\0\0\0\x08moof\0\0\0\x09mdat").unwrap();
        assert!(verify_fragment(&mut file).is_err());
        file.write_all(b"x").unwrap();
        verify_fragment(&mut file).unwrap();
    }
    #[test]
    fn token_is_replaced_and_revoked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        update_token(&path, Some("a")).unwrap();
        update_token(&path, Some("b")).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"b");
        update_token(&path, None).unwrap();
        assert!(!path.exists());
    }
}

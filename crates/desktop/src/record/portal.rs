//! Opt-in Linux CLI capture for compositors without Wayland screencopy.
//! The portal owns source selection. GStreamer negotiates only DMA-BUF
//! video input and VA surfaces, and timestamps all tracks on one clock.
use anyhow::{Context, Result, ensure};
use ashpd::desktop::{
    PersistMode,
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
};
use record::RecordOutput;
use std::{
    io::{Read, Write},
    os::unix::fs::FileExt,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, Instant},
};
use system::{DirectoryBackend, System};
use tempfile::NamedTempFile;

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

fn stop_child(child: &mut Child) -> std::io::Result<()> {
    if child.try_wait()?.is_none() {
        child.kill()?;
        child.wait()?;
    }
    Ok(())
}

// GStreamer's fragmented mp4mux writes one track per fragment and can
// start with AAC. Walk bounded box headers so a large mdat is never
// buffered and an audio-only prefix cannot pass as a recovered video.
#[derive(Clone, Copy)]
struct Boxes<'a> {
    file: &'a std::fs::File,
    start: u64,
    end: u64,
}

impl Boxes<'_> {
    fn field<const N: usize>(&self, offset: u64) -> Result<[u8; N]> {
        ensure!(
            offset + N as u64 <= self.end - self.start,
            "truncated MP4 field"
        );
        let mut bytes = [0; N];
        self.file.read_exact_at(&mut bytes, self.start + offset)?;
        Ok(bytes)
    }

    fn word(&self, offset: u64) -> Result<u32> {
        Ok(u32::from_be_bytes(self.field(offset)?))
    }

    fn next(&mut self) -> Result<Option<([u8; 4], Self)>> {
        if self.start == self.end {
            return Ok(None);
        }
        let kind = self.field(4)?;
        let (header, size) = match self.word(0)? {
            1 => (16, u64::from_be_bytes(self.field(8)?)),
            n => (8, u64::from(n)),
        };
        // This pipeline always knows the exact size of each fragment.
        // A zero size extending to EOF cannot establish a complete tail.
        ensure!(
            (header..=self.end - self.start).contains(&size),
            "invalid MP4 box size"
        );
        let payload = Self {
            file: self.file,
            start: self.start + header,
            end: self.start + size,
        };
        self.start = payload.end;
        Ok(Some((kind, payload)))
    }

    fn child(mut self, name: &[u8; 4]) -> Result<Self> {
        while let Some((kind, payload)) = self.next()? {
            if &kind == name {
                return Ok(payload);
            }
        }
        anyhow::bail!("missing MP4 box {}", String::from_utf8_lossy(name))
    }

    fn video_track(mut self) -> Result<u32> {
        while let Some((kind, track)) = self.next()? {
            if &kind != b"trak" || &track.child(b"mdia")?.child(b"hdlr")?.field(8)? != b"vide" {
                continue;
            }
            let tkhd = track.child(b"tkhd")?;
            // Version one widens both creation and modification times.
            let id = match tkhd.field::<1>(0)?[0] {
                0 => tkhd.word(12)?,
                1 => tkhd.word(20)?,
                _ => anyhow::bail!("unknown MP4 track header version"),
            };
            ensure!(id != 0, "invalid MP4 video track id");
            return Ok(id);
        }
        anyhow::bail!("missing MP4 video track")
    }

    fn has_video(mut self, video_id: u32) -> Result<bool> {
        let mut samples = false;
        let mut video = false;
        while let Some((kind, track)) = self.next()? {
            if &kind == b"traf" && track.child(b"trun")?.word(4)? > 0 {
                samples = true;
                video |= track.child(b"tfhd")?.word(4)? == video_id;
            }
        }
        ensure!(samples, "empty MP4 fragment");
        Ok(video)
    }
}

// Only advance the recovery offset after a complete moof/mdat pair.
// Check through EOF, including any trailing movie fragment index (mfra).
fn verify_fragments(file: &std::fs::File, media_end: &mut u64) -> Result<()> {
    let mut boxes = Boxes {
        file,
        start: 0,
        end: file.metadata()?.len(),
    };
    let mut ftyp = false;
    let mut video_id = None;
    let mut pending = None;
    while let Some((kind, payload)) = boxes.next()? {
        match &kind {
            b"ftyp" => {
                ensure!(
                    !ftyp && payload.end - payload.start >= 8,
                    "invalid MP4 file type"
                );
                ftyp = true;
            }
            b"moov" => {
                ensure!(ftyp && video_id.is_none(), "invalid MP4 initialization");
                video_id = Some(payload.video_track()?);
            }
            b"moof" => {
                ensure!(pending.is_none(), "missing MP4 media data");
                pending = Some(payload.has_video(video_id.context("missing MP4 initialization")?)?);
            }
            b"mdat" => {
                let video = pending.take().context("orphan MP4 media data")?;
                ensure!(payload.end > payload.start, "empty MP4 media data");
                if video || *media_end > 0 {
                    *media_end = payload.end;
                }
            }
            _ => {}
        }
    }
    ensure!(pending.is_none(), "missing final MP4 media data");
    ensure!(
        *media_end > 0,
        "portal recording contains no video fragment"
    );
    Ok(())
}

fn temporary_output(parent: &Path) -> Result<NamedTempFile> {
    Ok(tempfile::Builder::new()
        .prefix(".shotori-part-")
        .suffix(".mp4")
        .tempfile_in(parent)?)
}

/// Only a synced prefix with a video track can enter CLI delivery.
/// Keep unverified bytes out of the save and GIF conversion paths.
#[derive(Debug)]
pub enum Outcome {
    Finished(PathBuf),
    Interrupted {
        path: PathBuf,
        reason: anyhow::Error,
    },
}

fn retain(mut output: NamedTempFile, error: anyhow::Error, status: &str) -> Result<Outcome> {
    // Keeping the same inode needs no additional space for a rename or
    // directory entry when the volume has just run out of free blocks.
    output.disable_cleanup(true);
    Err(error.context(format!(
        "{status} MP4 retained at {}",
        output.path().display()
    )))
}

fn finish(
    mut output: NamedTempFile,
    target: &RecordOutput,
    mut result: Result<()>,
) -> Result<Outcome> {
    let file = output.as_file();
    let mut media_end = 0;
    if let Err(error) = verify_fragments(file, &mut media_end) {
        // A failed read is not proof of a broken tail. Preserve those bytes.
        if error.is::<std::io::Error>() {
            return retain(output, error, "unverified");
        }
        let reason = match result {
            Ok(()) => error,
            Err(process) => process.context(error),
        };
        if media_end == 0 {
            return Err(reason);
        }
        result = Err(reason);
        if let Err(error) = file
            .set_len(media_end)
            .context("trimming incomplete MP4 fragment")
        {
            return retain(output, error, "unverified");
        }
    }
    if let Err(error) = file.sync_all().context("syncing portal recording") {
        return retain(output, error, "unverified");
    }
    if let Err(reason) = result {
        output.disable_cleanup(true);
        return Ok(Outcome::Interrupted {
            path: output.path().to_owned(),
            reason,
        });
    }
    let RecordOutput::Exact(path) = target else {
        output.disable_cleanup(true);
        return Ok(Outcome::Finished(output.path().to_owned()));
    };
    let published = match system::replacement_metadata(path) {
        Ok(Some(_)) => output.persist(path),
        Ok(None) => output.persist_noclobber(path),
        Err(error) => return retain(output, error.into(), "complete"),
    };
    match published {
        Ok(_) => Ok(Outcome::Finished(path.clone())),
        Err(error) => retain(error.file, error.error.into(), "complete"),
    }
}

pub fn record(
    target: &RecordOutput,
    options: Options,
    mut stop: impl FnMut() -> bool,
) -> Result<Outcome> {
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
    let parent = target
        .path()
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let output = temporary_output(parent)?;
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
    let stopped = if result.is_err() {
        stop_child(&mut child)
    } else {
        Ok(())
    };
    if let Err(e) = async_io::block_on(session.close()) {
        eprintln!("[shotori] closing portal: {e}");
    }
    // Never scan or truncate while GStreamer could still be writing.
    if let Err(error) = stopped {
        return retain(output, error.into(), "unverified");
    }
    finish(output, target, result)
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

    fn atom(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        [&((payload.len() + 8) as u32).to_be_bytes(), kind, payload].concat()
    }

    fn header(version: u8) -> Vec<u8> {
        let mut tkhd = vec![0; if version == 0 { 12 } else { 20 }];
        tkhd[0] = version;
        tkhd.extend(7u32.to_be_bytes());
        let mdia = atom(b"mdia", &atom(b"hdlr", b"\0\0\0\0\0\0\0\0vide"));
        let trak = atom(b"trak", &[atom(b"tkhd", &tkhd), mdia].concat());
        [atom(b"ftyp", b"mp42\0\0\0\0"), atom(b"moov", &trak)].concat()
    }

    fn fragment(track: u8) -> Vec<u8> {
        let tfhd = atom(b"tfhd", &[0, 0, 0, 0, 0, 0, 0, track]);
        let trun = atom(b"trun", &1u64.to_be_bytes());
        let moof = atom(b"moof", &atom(b"traf", &[tfhd, trun].concat()));
        [moof, atom(b"mdat", b"data")].concat()
    }

    #[test]
    fn reject_header_only_or_truncated_output() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let target = RecordOutput::Exact(dir.path().join("target.mp4"));
        let stream = [header(0), fragment(5), fragment(7)].concat();
        // The first fragment can be audio. Simulate a failure at every
        // boundary through the first video sample, including partial headers.
        for len in 0..stream.len() {
            let mut output = temporary_output(dir.path())?;
            output.write_all(&stream[..len])?;
            assert!(finish(output, &target, Ok(())).is_err());
            assert_eq!(dir.path().read_dir()?.count(), 0);
        }
        Ok(())
    }

    #[test]
    fn portal_retains_complete_video_prefix_without_publishing_a_failed_capture() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let target = RecordOutput::Exact(dir.path().join("existing.mp4"));
        std::fs::write(target.path(), b"original")?;
        let prefix = [header(1), fragment(5), fragment(7), fragment(7)].concat();
        let next = fragment(7);
        let mut empty_media = next[..next.len() - 12].to_vec();
        empty_media.extend(atom(b"mdat", &[]));
        for tail in [
            empty_media.as_slice(),
            &next[..4],
            &next[..next.len() - 1],
            &next[..next.len() - 12],
            b"\0\0\0\x08moof",
            b"\0\0\0\x09mfra",
            b"\0\0\0\x01mdat\0\0\0\0\0\0\0\x08",
            b"\0\0\0\x01mfra\xff\xff\xff\xff\xff\xff\xff\xff",
            b"",
        ] {
            let mut output = temporary_output(dir.path())?;
            let retained = output.path().to_owned();
            output.write_all(&prefix)?;
            output.write_all(tail)?;
            let status = if tail.is_empty() {
                Err(anyhow::anyhow!("pipeline failed"))
            } else {
                Ok(())
            };
            let Outcome::Interrupted { path, reason } = finish(output, &target, status)? else {
                anyhow::bail!("interrupted recording published");
            };
            assert_eq!(path, retained);
            if tail.is_empty() {
                assert_eq!(reason.to_string(), "pipeline failed");
            }
            assert_eq!(std::fs::read(&retained)?, prefix);
            assert_eq!(std::fs::read(target.path())?, b"original");
        }
        Ok(())
    }

    #[test]
    fn portal_keeps_unverified_bytes_if_repair_fails() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let target = RecordOutput::Exact(dir.path().join("target.mp4"));
        let mut output = temporary_output(dir.path())?;
        let bytes = [header(0), fragment(7), vec![1]].concat();
        output.write_all(&bytes)?;
        let temp = output.into_temp_path();
        let retained = temp.to_path_buf();
        let readonly = NamedTempFile::from_parts(std::fs::File::open(&temp)?, temp);
        let error = finish(readonly, &target, Ok(())).unwrap_err().to_string();
        assert!(error.contains("unverified MP4"));
        assert_eq!(std::fs::read(retained)?, bytes);
        assert!(!target.path().exists());
        Ok(())
    }

    #[test]
    fn portal_publishes_complete_files_and_retains_them_on_rename_failure() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let target = RecordOutput::Exact(dir.path().join("target.mp4"));
        let stream = [
            header(1),
            atom(b"free", &[]),
            fragment(7),
            b"\0\0\0\x01mfra\0\0\0\0\0\0\0\x11x".to_vec(),
        ]
        .concat();
        let mut output = temporary_output(dir.path())?;
        output.write_all(&stream)?;
        assert!(matches!(
            finish(output, &target, Ok(()))?,
            Outcome::Finished(path) if path == target.path()
        ));
        assert_eq!(std::fs::read(target.path())?, stream);
        let mut output = temporary_output(dir.path())?;
        let retained = output.path().to_owned();
        output.write_all(&stream)?;
        let error = finish(output, &RecordOutput::Exact(dir.path().to_owned()), Ok(()))
            .unwrap_err()
            .to_string();
        assert!(error.contains("complete MP4"));
        assert_eq!(std::fs::read(retained)?, stream);
        Ok(())
    }

    #[test]
    fn portal_keeps_complete_mp4_when_explicit_target_is_read_only() -> Result<()> {
        use std::{fs, os::unix::fs::PermissionsExt};
        let dir = tempfile::tempdir()?;
        let target = RecordOutput::Exact(dir.path().join("existing.mp4"));
        fs::write(target.path(), b"previous")?;
        fs::set_permissions(target.path(), fs::Permissions::from_mode(0o444))?;
        let mut output = temporary_output(dir.path())?;
        let retained = output.path().to_owned();
        let stream = [header(0), fragment(7)].concat();
        output.write_all(&stream)?;
        let error = finish(output, &target, Ok(())).unwrap_err();
        assert!(error.to_string().contains(&retained.display().to_string()));
        assert_eq!(fs::read(target.path())?, b"previous");
        assert_eq!(fs::read(retained)?, stream);
        Ok(())
    }

    #[test]
    fn portal_defers_generated_names_until_cli_delivery() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let target = RecordOutput::Generated(dir.path().join("existing.mp4"));
        let mut output = temporary_output(dir.path())?;
        let staged = output.path().to_owned();
        let stream = [header(0), fragment(7)].concat();
        output.write_all(&stream)?;
        std::fs::write(target.path(), b"previous")?;
        assert!(matches!(
            finish(output, &target, Ok(()))?,
            Outcome::Finished(path) if path == staged
        ));
        assert_eq!(std::fs::read(staged)?, stream);
        assert_eq!(std::fs::read(target.path())?, b"previous");
        Ok(())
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

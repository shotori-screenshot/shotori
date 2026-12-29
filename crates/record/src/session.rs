//! Recording session worker managing lifecycle, pause/resume keyframe gating,
//! max-duration limits, crash-safe `.part` files, and atomic final rename.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use async_channel::{Receiver, Sender};

use crate::clock::VfrClock;
use crate::mux::{Fmp4Muxer, MuxConfig};
use crate::{Cmd, PacketSource, RecordEvent, RecordOutput, RecordPhase, RecordSpec, RecordStats};

const POLL_TIMEOUT: Duration = Duration::from_millis(50);
const STATS_INTERVAL: Duration = Duration::from_millis(100);
// A static screen is legitimate once the file has a sample. Until then
// even an uncapped session needs a bound on a silent capture source.
const FIRST_PACKET_TIMEOUT: Duration = Duration::from_secs(5);

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn open_part_file(output_path: &Path) -> anyhow::Result<(PathBuf, File)> {
    let parent = match output_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let stem = output_path
        .file_name()
        .map(|s| s.to_string_lossy())
        .unwrap_or_else(|| "recording.mp4".into());
    let pid = std::process::id();

    for _ in 0..16 {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        // A failed publication may leave this as the only playable file.
        let candidate = parent.join(format!(".{stem}.shotori-part-{pid}-{seq}.mp4"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(err).with_context(|| {
                    format!("creating temporary recording file {}", candidate.display())
                });
            }
        }
    }
    bail!("could not allocate a unique temporary recording file")
}

fn remove_quietly(path: &Path) {
    if let Err(err) = fs::remove_file(path)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!(
            "[shotori] failed to remove temp recording {}: {err}",
            path.display()
        );
    }
}

// A partial capture must never replace a successful recording, including
// when another writer claims the destination during this session. Linking
// the sibling does not need enough free space for a second copy.
fn publish_partial(part: PathBuf, output: &Path) -> PathBuf {
    for candidate in [output.to_path_buf(), output.with_extension("recovered.mp4")] {
        match fs::hard_link(&part, &candidate) {
            Ok(()) => {
                remove_quietly(&part);
                return candidate;
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                eprintln!(
                    "[shotori] publishing partial recording {}: {err}",
                    candidate.display()
                );
                break;
            }
        }
    }
    part
}

fn seal(file: &File, checkpoint: u64) -> anyhow::Result<()> {
    let size = file.metadata().context("checking recording size")?.len();
    ensure!(
        size >= checkpoint,
        "recording truncated to {size} bytes before the last complete fragment at {checkpoint}"
    );
    if size > checkpoint {
        file.set_len(checkpoint)
            .context("trimming incomplete recording fragment")?;
    }
    file.sync_all().context("syncing recording file")
}

fn finalize(
    mut muxer: Fmp4Muxer<BufWriter<impl Write + Into<File>>>,
    part: PathBuf,
    output: &RecordOutput,
    active: anyhow::Result<Duration>,
) -> RecordEvent {
    let result = match active {
        Ok(duration) => {
            let end = (duration.as_nanos() * u128::from(crate::clock::TIMESCALE) / 1_000_000_000)
                .min(u128::from(u64::MAX)) as u64;
            muxer.finish_at(Some(end))
        }
        Err(error) => {
            // A disconnected capture source can still leave a valid pending
            // GOP. Retrying a failed file write could duplicate a partial box.
            if !muxer.is_poisoned()
                && let Err(flush) = muxer.flush_partial()
            {
                Err(error.context(format!("flushing interrupted recording failed: {flush:#}")))
            } else {
                Err(error)
            }
        }
    };
    let checkpoint = muxer.flushed_bytes();
    // A normal BufWriter drop retries a failed flush, potentially appending
    // the incomplete tail after we trim it. Detach the file without retrying.
    let (writer, _) = muxer.into_inner().into_parts();
    let file = writer.into();
    if let Err(error) = &result
        && checkpoint == 0
    {
        drop(file);
        remove_quietly(&part);
        return RecordEvent::Failed {
            reason: format!("{error:#}"),
            partial_path: None,
        };
    }

    let sealed = seal(&file, checkpoint);
    drop(file);
    if let Err(error) = sealed {
        // Preserve the only copy for manual recovery. A partial_path would
        // let the editor auto-export or consume unverified bytes as a GIF.
        let reason = match result {
            Ok(_) => format!("{error:#}"),
            Err(cause) => format!("{cause:#}. {error:#}"),
        };
        return RecordEvent::Unverified { reason, path: part };
    }
    let summary = match result {
        Ok(summary) => summary,
        Err(error) => {
            return RecordEvent::Failed {
                reason: format!("{error:#}"),
                partial_path: Some(publish_partial(part, output.path())),
            };
        }
    };
    let path = match output {
        RecordOutput::Generated(_) => part,
        RecordOutput::Exact(path) => {
            if let Err(err) = platform::system::rename_export(&part, path) {
                return RecordEvent::Failed {
                    reason: format!("moving recording to {}: {err}", path.display()),
                    partial_path: Some(part),
                };
            }
            path.clone()
        }
    };
    RecordEvent::Finished {
        path,
        frames_written: summary.frames_written,
        bytes_written: summary.bytes_written,
        duration: Duration::from_nanos(
            (u128::from(summary.duration_ticks) * 1_000_000_000
                / u128::from(crate::clock::TIMESCALE)) as u64,
        ),
    }
}

pub(crate) fn run<S: PacketSource>(
    mut source: S,
    spec: &RecordSpec,
    ev_tx: &Sender<RecordEvent>,
    cmd_rx: &Receiver<Cmd>,
) -> RecordEvent {
    let config = source.config();
    let mux_cfg = MuxConfig::new(config.width, config.height, config.max_fps.max(1));
    let (part_path, file) = match open_part_file(spec.output.path()) {
        Ok(pair) => pair,
        Err(err) => {
            return RecordEvent::Failed {
                reason: format!("{err:#}"),
                partial_path: None,
            };
        }
    };

    let mut muxer = match Fmp4Muxer::new(BufWriter::new(file), mux_cfg) {
        Ok(m) => m,
        Err(err) => {
            remove_quietly(&part_path);
            return RecordEvent::Failed {
                reason: format!("{err:#}"),
                partial_path: None,
            };
        }
    };

    if !config.sps.is_empty()
        && !config.pps.is_empty()
        && let Err(err) = muxer.set_parameter_sets(config.sps.clone(), config.pps.clone())
    {
        drop(muxer);
        remove_quietly(&part_path);
        return RecordEvent::Failed {
            reason: format!("{err:#}"),
            partial_path: None,
        };
    }

    let frame_interval_ns = 1_000_000_000u64.div_ceil(u64::from(config.max_fps.max(1)));
    let mut clock = VfrClock::new();
    let mut phase = RecordPhase::Recording;
    let mut resume_min_pts = None;
    let mut last_sample: Option<(u64, Instant)> = None;
    let mut pause_wall: Option<Instant> = None;
    let mut pending_paused_ns: u64 = 0;
    let mut last_stats_emit = Instant::now();
    let mut recording_wall = Duration::ZERO;
    let mut recording_since: Option<Instant> = Some(Instant::now());

    drop(ev_tx.try_send(RecordEvent::Phase(phase)));

    let active_wall = |base: Duration, since: Option<Instant>| {
        base.saturating_add(since.map_or(Duration::ZERO, |t| t.elapsed()))
    };
    loop {
        if ev_tx.is_closed() {
            drop(muxer);
            remove_quietly(&part_path);
            return RecordEvent::Cancelled;
        }

        let mut finish_requested = false;
        while phase != RecordPhase::Finalizing
            && let Ok(cmd) = cmd_rx.try_recv()
        {
            match cmd {
                Cmd::Pause => {
                    if phase == RecordPhase::Recording {
                        phase = RecordPhase::Paused;
                        if let Some(since) = recording_since.take() {
                            recording_wall = recording_wall.saturating_add(since.elapsed());
                        }
                        pause_wall = Some(Instant::now());
                        clock.pause(last_sample.map_or(0, |(pts, _)| pts));
                        drop(ev_tx.try_send(RecordEvent::Phase(phase)));
                    }
                }
                Cmd::Resume => {
                    if phase == RecordPhase::Paused {
                        phase = RecordPhase::Recording;
                        let now = Instant::now();
                        recording_since = Some(now);
                        let elapsed_ns = |since| {
                            now.duration_since(since)
                                .as_nanos()
                                .min(u128::from(u64::MAX)) as u64
                        };
                        // A second pause may precede the first resumed IDR. Only
                        // paused time is removed from the output timeline.
                        pending_paused_ns = pending_paused_ns
                            .saturating_add(pause_wall.take().map_or(0, elapsed_ns));
                        // Include idle time *before* Pause when rejecting queued
                        // packets. Receipt follows sampling, so this is a lower
                        // bound in the source clock, independent of its epoch.
                        resume_min_pts = Some(last_sample.map_or(0, |(pts, received)| {
                            pts.saturating_add(elapsed_ns(received))
                        }));
                        source.request_keyframe();
                        drop(ev_tx.try_send(RecordEvent::Phase(phase)));
                    }
                }
                Cmd::Finish => {
                    finish_requested = true;
                    break;
                }
                Cmd::Cancel => {
                    drop(muxer);
                    remove_quietly(&part_path);
                    return RecordEvent::Cancelled;
                }
            }
        }

        // Check before every poll, including after an empty poll or a packet
        // rejected by the resume gate. Drain can still yield the first IDR.
        let active = active_wall(recording_wall, recording_since);
        let elapsed = clock.elapsed().max(active);
        let mut limit = spec.max_duration.unwrap_or(Duration::MAX);
        if muxer.frames_written() == 0 {
            limit = limit.min(FIRST_PACKET_TIMEOUT);
        }
        let remaining = limit.saturating_sub(elapsed);
        if phase != RecordPhase::Finalizing && (finish_requested || remaining.is_zero()) {
            phase = RecordPhase::Finalizing;
            recording_wall = elapsed.min(limit);
            recording_since = None;
            drop(ev_tx.try_send(RecordEvent::Phase(phase)));
        }

        let next = if phase == RecordPhase::Finalizing {
            source.drain_packet()
        } else if phase == RecordPhase::Paused {
            std::thread::sleep(POLL_TIMEOUT);
            continue;
        } else {
            if last_stats_emit.elapsed() >= STATS_INTERVAL {
                drop(ev_tx.try_send(RecordEvent::Stats(RecordStats {
                    elapsed,
                    frames_written: muxer.frames_written(),
                    bytes_written: muxer.bytes_written(),
                })));
                last_stats_emit = Instant::now();
            }
            source.next_packet(POLL_TIMEOUT.min(remaining))
        };
        let packet = match next {
            Ok(None) if phase == RecordPhase::Finalizing => {
                return finalize(muxer, part_path, &spec.output, Ok(recording_wall));
            }
            Ok(Some(pkt)) => pkt,
            Ok(None) => continue,
            Err(err) => {
                return finalize(muxer, part_path, &spec.output, Err(err));
            }
        };

        if let Some(min_pts) = resume_min_pts {
            if !packet.keyframe {
                continue;
            }
            if packet.pts_ns < min_pts {
                // This frame was already in flight before or during the pause;
                // re-request an IDR because encoding it consumed the flag.
                source.request_keyframe();
                continue;
            }
            let min_step = frame_interval_ns;
            let resume_at = match last_sample {
                Some((prev, _)) => {
                    let by_wall = prev.saturating_add(pending_paused_ns);
                    let max_resume = packet.pts_ns.saturating_sub(min_step).max(prev);
                    by_wall.clamp(prev, max_resume)
                }
                None => packet.pts_ns,
            };
            pending_paused_ns = 0;
            clock.resume(resume_at);
            clock.clear_keyframe_request();
            resume_min_pts = None;
        } else if clock.is_paused() {
            // A stop while paused may still have samples submitted before
            // the pause. Preserve their original spacing through drain.
            let resume_at = last_sample.map_or(packet.pts_ns, |(pts, _)| pts);
            pending_paused_ns = 0;
            clock.resume(resume_at);
            clock.clear_keyframe_request();
        }

        let Some(pts_ticks) = clock.map_pts(packet.pts_ns) else {
            continue;
        };
        if spec
            .max_duration
            .is_some_and(|limit| clock.elapsed() > limit)
        {
            // The encoder can have several submissions beyond the cap.
            continue;
        }
        if last_sample.is_none_or(|(pts, _)| packet.pts_ns > pts) {
            last_sample = Some((packet.pts_ns, Instant::now()));
        }

        if let Err(err) = muxer.write_sample(&packet.data, pts_ticks) {
            return finalize(muxer, part_path, &spec.output, Err(err));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prepare_with;
    use platform::record::{EncodedPacket, VideoCodec, VideoConfig};
    use std::collections::VecDeque;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    const SPS: &[u8] = &[0x67, 0x42, 0xC0, 0x1E, 0xD9];
    const PPS: &[u8] = &[0x68, 0xCE, 0x3C, 0x80];

    fn idr(pts_ns: u64) -> EncodedPacket {
        let mut data = Vec::new();
        data.extend_from_slice(&[0, 0, 0, 1]);
        data.extend_from_slice(SPS);
        data.extend_from_slice(&[0, 0, 0, 1]);
        data.extend_from_slice(PPS);
        data.extend_from_slice(&[0, 0, 0, 1, 0x65, 0x88, 0x84]);
        EncodedPacket {
            pts_ns,
            keyframe: true,
            data,
        }
    }

    fn pframe(pts_ns: u64) -> EncodedPacket {
        EncodedPacket {
            pts_ns,
            keyframe: false,
            data: vec![0, 0, 0, 1, 0x41, 0x9A, 0x22],
        }
    }

    struct ScriptedSource {
        cfg: VideoConfig,
        items: VecDeque<anyhow::Result<EncodedPacket>>,
        keyframe_requests: Arc<AtomicUsize>,
        tail: VecDeque<anyhow::Result<EncodedPacket>>,
    }

    impl ScriptedSource {
        fn new(items: Vec<anyhow::Result<EncodedPacket>>) -> (Self, Arc<AtomicUsize>) {
            let kf = Arc::new(AtomicUsize::new(0));
            (
                Self {
                    cfg: VideoConfig {
                        codec: VideoCodec::H264,
                        width: 64,
                        height: 64,
                        max_fps: 30,
                        sps: SPS.to_vec(),
                        pps: PPS.to_vec(),
                    },
                    items: items.into(),
                    keyframe_requests: kf.clone(),
                    tail: VecDeque::new(),
                },
                kf,
            )
        }
    }

    impl PacketSource for ScriptedSource {
        fn drain_packet(&mut self) -> anyhow::Result<Option<EncodedPacket>> {
            self.tail.pop_front().transpose()
        }
        fn config(&self) -> VideoConfig {
            self.cfg.clone()
        }
        fn request_keyframe(&mut self) {
            self.keyframe_requests.fetch_add(1, Ordering::SeqCst);
        }
        fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>> {
            match self.items.pop_front() {
                Some(Ok(pkt)) => Ok(Some(pkt)),
                Some(Err(err)) => Err(err),
                None => {
                    std::thread::sleep(timeout.min(Duration::from_millis(5)));
                    Ok(None)
                }
            }
        }
    }

    #[test]
    fn finish_drains_delayed_samples_and_recovers_on_drain_failure() {
        for fail in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("drain.mp4");
            let (mut source, _) = ScriptedSource::new(vec![]);
            source.tail.extend([Ok(idr(0)), Ok(pframe(33_000_000))]);
            if fail {
                source.tail.push_back(Err(anyhow::anyhow!("drain failed")));
            }
            let (tx, rx) = async_channel::unbounded();
            let (events, _keep) = async_channel::unbounded();
            tx.try_send(Cmd::Finish).unwrap();
            let result = run(
                source,
                &RecordSpec {
                    output: RecordOutput::Exact(path.clone()),
                    max_duration: None,
                },
                &events,
                &rx,
            );
            if fail {
                assert!(
                    matches!(result, RecordEvent::Failed { partial_path: Some(p), .. } if p == path)
                );
            } else {
                assert!(matches!(
                    result,
                    RecordEvent::Finished {
                        frames_written: 2,
                        ..
                    }
                ));
            }
            assert!(path.exists() && no_leftover_parts(dir.path()));
        }
    }

    fn no_leftover_parts(dir: &Path) -> bool {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(Result::ok)
            .all(|e| !e.file_name().to_string_lossy().contains("shotori-part"))
    }

    #[test]
    fn write_and_finish_failures_keep_only_complete_recording_fragments() {
        // Inject a short write followed by ENOSPC precisely inside a moof or
        // an mdat without changing the process-wide file limit for other tests.
        struct Quota {
            file: File,
            left: usize,
        }

        impl Write for Quota {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                if self.left == 0 {
                    return Err(std::io::ErrorKind::StorageFull.into());
                }
                let n = self.file.write(&bytes[..self.left.min(bytes.len())])?;
                self.left -= n;
                Ok(n)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                self.file.flush()
            }
        }

        impl From<Quota> for File {
            fn from(value: Quota) -> File {
                value.file
            }
        }

        let config = MuxConfig::new(64, 64, 30);
        let packet = idr(0);
        let mut reference = Fmp4Muxer::new(Vec::new(), config).unwrap();
        reference.write_sample(&packet.data, 0).unwrap();
        reference.write_sample(&packet.data, 3000).unwrap();
        let first = reference.flushed_bytes() as usize;
        reference.finish().unwrap();
        let bytes = reference.into_inner();
        assert!(first > 0 && first + 8 < bytes.len());

        // Capacity 1 fails during write_all, 8192 during BufWriter::flush.
        for capacity in [1, 8192] {
            for left in [first - 1, first, first + 4, bytes.len() - 1] {
                for finish in [true, false] {
                    let dir = tempfile::tempdir().unwrap();
                    let output = dir.path().join("clip.mp4");
                    let (part, file) = open_part_file(&output).unwrap();
                    let sink = BufWriter::with_capacity(capacity, Quota { file, left });
                    let mut muxer = Fmp4Muxer::new(sink, config).unwrap();
                    muxer.write_sample(&packet.data, 0).unwrap();
                    let stop = muxer.write_sample(&packet.data, 3000).and_then(|()| {
                        if !finish {
                            muxer.write_sample(&packet.data, 6000)?;
                        }
                        Ok(Duration::from_millis(67))
                    });
                    let event = finalize(muxer, part, &RecordOutput::Exact(output.clone()), stop);
                    let RecordEvent::Failed { partial_path, .. } = event else {
                        panic!("a short write reported success: {event:?}");
                    };
                    if left < first {
                        assert_eq!(partial_path, None);
                        assert!(!output.exists());
                    } else {
                        assert_eq!(partial_path.as_ref(), Some(&output));
                        assert_eq!(fs::read(output).unwrap(), &bytes[..first]);
                    }
                    assert!(no_leftover_parts(dir.path()));
                }
            }
        }
    }

    #[test]
    fn interrupted_capture_never_replaces_previous_recordings() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("clip.mp4");
        let recovered = dir.path().join("clip.recovered.mp4");
        fs::write(&output, b"original").unwrap();
        for collision in [false, true] {
            let (part, file) = open_part_file(&output).unwrap();
            let mut muxer =
                Fmp4Muxer::new(BufWriter::new(file), MuxConfig::new(64, 64, 30)).unwrap();
            muxer.write_sample(&idr(0).data, 0).unwrap();
            let event = finalize(
                muxer,
                part.clone(),
                &RecordOutput::Exact(output.clone()),
                Err(anyhow::anyhow!("capture stopped")),
            );
            let RecordEvent::Failed {
                partial_path: Some(path),
                ..
            } = event
            else {
                panic!("missing partial recording: {event:?}");
            };
            assert_eq!(path.extension().unwrap(), "mp4");
            assert!(fs::read(&path).unwrap().windows(4).any(|w| w == b"mdat"));
            assert_eq!(fs::read(&output).unwrap(), b"original");
            if collision {
                assert_eq!(path, part);
                assert_eq!(fs::read(&recovered).unwrap(), b"previous recovery");
            } else {
                assert_eq!(path, recovered);
                fs::write(&recovered, b"previous recovery").unwrap();
            }
        }
    }

    #[test]
    fn a_shortened_recording_is_never_zero_filled_or_offered_for_export() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("clip.mp4");
        let (part, file) = open_part_file(&output).unwrap();
        let handle = file.try_clone().unwrap();
        let mut muxer = Fmp4Muxer::new(BufWriter::new(file), MuxConfig::new(64, 64, 30)).unwrap();
        muxer.write_sample(&idr(0).data, 0).unwrap();
        muxer.flush_partial().unwrap();
        let shortened = muxer.flushed_bytes() - 1;
        handle.set_len(shortened).unwrap();
        drop(handle);

        let event = finalize(
            muxer,
            part.clone(),
            &RecordOutput::Exact(output.clone()),
            Ok(Duration::from_secs(1)),
        );
        let RecordEvent::Unverified { path, reason } = event else {
            panic!("unverified recording offered for export: {event:?}");
        };
        assert_eq!(path, part);
        assert!(reason.contains("truncated"));
        assert_eq!(fs::metadata(&part).unwrap().len(), shortened);
        assert!(!output.exists());
    }

    #[test]
    fn exact_mp4_refuses_read_only_target_and_keeps_sealed_recording() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let output = RecordOutput::Exact(dir.path().join("clip.mp4"));
        let (part, file) = open_part_file(output.path())?;
        let mut muxer = Fmp4Muxer::new(BufWriter::new(file), MuxConfig::new(64, 64, 30))?;
        muxer.write_sample(&idr(0).data, 0)?;
        // The destination can become read-only after the recording starts.
        fs::write(output.path(), b"previous")?;
        let original = output.path().metadata()?.permissions();
        let mut read_only = original.clone();
        read_only.set_readonly(true);
        fs::set_permissions(output.path(), read_only)?;
        let event = finalize(muxer, part.clone(), &output, Ok(Duration::from_secs(1)));
        fs::set_permissions(output.path(), original)?;
        assert!(matches!(
            event,
            RecordEvent::Failed { partial_path: Some(path), .. } if path == part
        ));
        assert_eq!(fs::read(output.path())?, b"previous");
        assert!(fs::read(part)?.windows(4).any(|w| w == b"mdat"));
        Ok(())
    }

    #[test]
    fn generated_recording_stays_staged_after_a_late_collision() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let output = RecordOutput::Generated(dir.path().join("clip.mp4"));
        let (part, file) = open_part_file(output.path())?;
        let mut muxer = Fmp4Muxer::new(BufWriter::new(file), MuxConfig::new(64, 64, 30))?;
        muxer.write_sample(&idr(0).data, 0)?;
        fs::write(output.path(), b"previous")?;
        let event = finalize(muxer, part.clone(), &output, Ok(Duration::from_secs(1)));
        assert!(matches!(event, RecordEvent::Finished { path, .. } if path == part));
        assert_eq!(fs::read(output.path())?, b"previous");
        assert!(fs::read(part)?.windows(4).any(|w| w == b"mdat"));
        Ok(())
    }

    #[test]
    fn happy_path_writes_output_atomically_without_part_files() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("out.mp4");
        let (src, _) = ScriptedSource::new(vec![
            Ok(idr(0)),
            Ok(pframe(33_333_333)),
            Ok(pframe(66_666_666)),
        ]);
        let (controls, events, start) = prepare_with(
            RecordSpec {
                output: RecordOutput::Exact(output.clone()),
                max_duration: None,
            },
            move || Ok(src),
        );
        start();
        std::thread::sleep(Duration::from_millis(30));
        controls.finish();

        let mut finished = None;
        while let Ok(ev) = events.recv_blocking() {
            if let RecordEvent::Finished {
                path,
                frames_written,
                ..
            } = ev
            {
                finished = Some((path, frames_written));
                break;
            }
        }
        assert_eq!(finished, Some((output.clone(), 3)));
        assert!(output.exists());
        assert!(no_leftover_parts(dir.path()));
    }

    #[test]
    fn pause_and_resume_requests_keyframe_and_drops_pre_idr_frames() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("paused.mp4");
        let kf = Arc::new(AtomicUsize::new(0));
        let kf_clone = kf.clone();
        let (pkt_tx, pkt_rx) = async_channel::unbounded();

        struct ChanSource {
            rx: Receiver<EncodedPacket>,
            kf: Arc<AtomicUsize>,
        }
        impl PacketSource for ChanSource {
            fn config(&self) -> VideoConfig {
                VideoConfig {
                    codec: VideoCodec::H264,
                    width: 64,
                    height: 64,
                    max_fps: 30,
                    sps: SPS.to_vec(),
                    pps: PPS.to_vec(),
                }
            }
            fn request_keyframe(&mut self) {
                self.kf.fetch_add(1, Ordering::SeqCst);
            }
            fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>> {
                match self.rx.try_recv() {
                    Ok(pkt) => Ok(Some(pkt)),
                    Err(_) => {
                        std::thread::sleep(timeout.min(Duration::from_millis(2)));
                        Ok(None)
                    }
                }
            }
        }

        let (controls, events, start) = prepare_with(
            RecordSpec {
                output: RecordOutput::Exact(output.clone()),
                max_duration: None,
            },
            move || {
                Ok(ChanSource {
                    rx: pkt_rx,
                    kf: kf_clone,
                })
            },
        );
        start();

        pkt_tx.send_blocking(idr(0)).unwrap();
        pkt_tx.send_blocking(pframe(33_333_333)).unwrap();
        std::thread::sleep(Duration::from_millis(20));

        controls.pause();
        std::thread::sleep(Duration::from_millis(20));
        pkt_tx.send_blocking(pframe(500_000_000)).unwrap(); // dropped while paused
        std::thread::sleep(Duration::from_millis(20));

        controls.resume();
        std::thread::sleep(Duration::from_millis(20));
        pkt_tx.send_blocking(pframe(1_000_000_000)).unwrap(); // dropped: waiting for IDR
        pkt_tx.send_blocking(idr(1_033_333_333)).unwrap(); // accepted
        std::thread::sleep(Duration::from_millis(20));
        controls.finish();

        let mut frames = 0;
        while let Ok(ev) = events.recv_blocking() {
            if let RecordEvent::Finished { frames_written, .. } = ev {
                frames = frames_written;
                break;
            }
        }
        assert_eq!(kf.load(Ordering::SeqCst), 1);
        assert_eq!(frames, 3);
        assert!(no_leftover_parts(dir.path()));
    }

    #[test]
    fn cancel_removes_temp_part_file() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("cancelled.mp4");
        let (src, _) = ScriptedSource::new(vec![Ok(idr(0)), Ok(pframe(33_333_333))]);
        let (controls, events, start) = prepare_with(
            RecordSpec {
                output: RecordOutput::Exact(output.clone()),
                max_duration: None,
            },
            move || Ok(src),
        );
        start();
        std::thread::sleep(Duration::from_millis(20));
        controls.cancel();

        let mut cancelled = false;
        while let Ok(ev) = events.recv_blocking() {
            if matches!(ev, RecordEvent::Cancelled) {
                cancelled = true;
                break;
            }
        }
        assert!(cancelled);
        assert!(!output.exists());
        assert!(no_leftover_parts(dir.path()));
    }

    #[test]
    fn resume_rejects_an_in_flight_idr_after_a_static_interval() {
        struct IdleSource {
            source: ScriptedSource,
            commands: async_channel::Sender<Cmd>,
            idle: bool,
        }
        impl PacketSource for IdleSource {
            fn config(&self) -> VideoConfig {
                self.source.config()
            }
            fn request_keyframe(&mut self) {
                self.source.request_keyframe();
            }
            fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>> {
                if self.idle {
                    self.idle = false;
                    // The outstanding IDR was sampled during the idle gap. Even
                    // an immediate Pause + Resume must reject that request.
                    std::thread::sleep(Duration::from_millis(30));
                    self.commands.try_send(Cmd::Pause).unwrap();
                    self.commands.try_send(Cmd::Resume).unwrap();
                    return Ok(None);
                }
                let packet = self.source.next_packet(timeout)?;
                if self.source.items.is_empty() {
                    self.commands.try_send(Cmd::Finish).unwrap();
                } else if self.source.items.len() == 2 {
                    self.idle = true;
                }
                Ok(packet)
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("idle-resume.mp4");
        let mut stale = idr(15_000_000);
        stale.data.extend_from_slice(b"stale");
        let (source, requests) =
            ScriptedSource::new(vec![Ok(idr(0)), Ok(stale), Ok(idr(1_000_000_000))]);
        let (commands, rx) = async_channel::unbounded();
        let (events, _keep) = async_channel::unbounded();
        let result = run(
            IdleSource {
                source,
                commands,
                idle: false,
            },
            &RecordSpec {
                output: RecordOutput::Exact(path.clone()),
                max_duration: None,
            },
            &events,
            &rx,
        );
        assert!(
            matches!(
                result,
                RecordEvent::Finished {
                    frames_written: 2,
                    ..
                }
            ),
            "{result:?}"
        );
        assert!(!fs::read(path).unwrap().windows(5).any(|w| w == b"stale"));
        assert_eq!(requests.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn resume_before_first_sample_still_waits_for_an_idr() {
        let dir = tempfile::tempdir().unwrap();
        let (mut source, _) = ScriptedSource::new(vec![]);
        source
            .tail
            .extend([Ok(pframe(500_000_000)), Ok(idr(1_000_000_000))]);
        let (commands, rx) = async_channel::unbounded();
        for cmd in [
            Cmd::Pause,
            Cmd::Resume,
            Cmd::Pause,
            Cmd::Resume,
            Cmd::Finish,
        ] {
            commands.try_send(cmd).unwrap();
        }
        let (events, _keep) = async_channel::unbounded();
        let result = run(
            source,
            &RecordSpec {
                output: RecordOutput::Exact(dir.path().join("early.mp4")),
                max_duration: None,
            },
            &events,
            &rx,
        );
        assert!(
            matches!(
                result,
                RecordEvent::Finished {
                    frames_written: 1,
                    ..
                }
            ),
            "{result:?}"
        );
    }

    #[test]
    fn stop_while_paused_preserves_pre_pause_encoder_spacing() {
        struct Delayed(ScriptedSource, async_channel::Sender<Cmd>);
        impl PacketSource for Delayed {
            fn config(&self) -> VideoConfig {
                self.0.config()
            }
            fn request_keyframe(&mut self) {
                panic!("unexpected resume");
            }
            fn next_packet(&mut self, _: Duration) -> anyhow::Result<Option<EncodedPacket>> {
                self.1.try_send(Cmd::Pause).unwrap();
                self.1.try_send(Cmd::Finish).unwrap();
                Ok(Some(idr(0)))
            }
            fn drain_packet(&mut self) -> anyhow::Result<Option<EncodedPacket>> {
                self.0.drain_packet()
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let (mut source, _) = ScriptedSource::new(vec![]);
        source.tail.push_back(Ok(pframe(500_000_000)));
        let (tx, rx) = async_channel::unbounded();
        let (events, _keep) = async_channel::unbounded();
        let result = run(
            Delayed(source, tx),
            &RecordSpec {
                output: RecordOutput::Exact(dir.path().join("paused-tail.mp4")),
                max_duration: None,
            },
            &events,
            &rx,
        );
        assert!(
            matches!(result, RecordEvent::Finished{frames_written:2,duration,..} if duration>=Duration::from_millis(500))
        );
    }

    #[test]
    fn max_duration_finalizes_automatically() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("capped.mp4");
        let (mut src, _) = ScriptedSource::new(vec![
            Ok(idr(0)),
            Ok(pframe(500_000_000)),
            Ok(pframe(1_000_000_000)),
        ]);
        src.tail.push_back(Ok(pframe(1_500_000_000)));
        let (_controls, events, start) = prepare_with(
            RecordSpec {
                output: RecordOutput::Exact(output.clone()),
                max_duration: Some(Duration::from_secs(1)),
            },
            move || Ok(src),
        );
        start();

        let mut frames = 0;
        while let Ok(ev) = events.recv_blocking() {
            if let RecordEvent::Finished { frames_written, .. } = ev {
                frames = frames_written;
                break;
            }
        }
        assert_eq!(frames, 3);
        assert!(output.exists());
        assert!(no_leftover_parts(dir.path()));
    }

    #[test]
    fn duration_limit_before_first_packet_drains_or_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        for delayed in [false, true] {
            let path = dir.path().join(format!("delayed-{delayed}.mp4"));
            let (mut source, _) = ScriptedSource::new(Vec::new());
            if delayed {
                source.tail.push_back(Ok(idr(0)));
            }
            let (control, events, start) = prepare_with(
                RecordSpec {
                    output: RecordOutput::Exact(path.clone()),
                    max_duration: Some(Duration::from_millis(30)),
                },
                move || Ok(source),
            );
            start();
            let mut finalizing = 0;
            let deadline = Instant::now() + Duration::from_secs(2);
            let event = loop {
                if Instant::now() >= deadline {
                    control.cancel();
                    panic!("worker still waiting for the first packet");
                }
                match events.try_recv() {
                    Ok(RecordEvent::Phase(RecordPhase::Finalizing)) => finalizing += 1,
                    Ok(RecordEvent::Phase(_) | RecordEvent::Stats(_)) => {}
                    Ok(event) => break event,
                    Err(async_channel::TryRecvError::Empty) => {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    Err(async_channel::TryRecvError::Closed) => panic!("missing terminal event"),
                }
            };
            assert_eq!(finalizing, 1);
            if delayed {
                assert!(matches!(
                    event,
                    RecordEvent::Finished {
                        frames_written: 1,
                        ..
                    }
                ));
            } else {
                assert!(matches!(
                    event,
                    RecordEvent::Failed {
                        partial_path: None,
                        ..
                    }
                ));
            }
            assert_eq!(path.exists(), delayed);
            assert!(no_leftover_parts(dir.path()));
        }
    }

    #[test]
    fn duration_limit_applies_while_rejecting_packets_after_resume() {
        struct WaitingForIdr {
            commands: Sender<Cmd>,
            first: bool,
            stale_idr: bool,
            started: Instant,
        }
        impl PacketSource for WaitingForIdr {
            fn config(&self) -> VideoConfig {
                ScriptedSource::new(Vec::new()).0.cfg
            }
            fn request_keyframe(&mut self) {}
            fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>> {
                if std::mem::take(&mut self.first) {
                    self.commands.try_send(Cmd::Pause)?;
                    self.commands.try_send(Cmd::Resume)?;
                    return Ok(Some(idr(0)));
                }
                ensure!(
                    self.started.elapsed() < Duration::from_secs(1),
                    "polling beyond the cap"
                );
                std::thread::sleep(timeout.min(Duration::from_millis(2)));
                Ok(Some(if self.stale_idr {
                    idr(0)
                } else {
                    pframe(100_000_000)
                }))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        for stale_idr in [true, false] {
            let (commands, rx) = async_channel::unbounded();
            let (events, _keep) = async_channel::unbounded();
            let result = run(
                WaitingForIdr {
                    commands,
                    first: true,
                    stale_idr,
                    started: Instant::now(),
                },
                &RecordSpec {
                    output: RecordOutput::Exact(
                        dir.path().join(format!("waiting-{stale_idr}.mp4")),
                    ),
                    max_duration: Some(Duration::from_millis(40)),
                },
                &events,
                &rx,
            );
            assert!(
                matches!(
                    result,
                    RecordEvent::Finished {
                        frames_written: 1,
                        ..
                    }
                ),
                "{result:?}"
            );
        }
    }

    #[test]
    fn max_duration_finalizes_on_static_screen_after_first_frame() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("static_capped.mp4");
        let (src, _) = ScriptedSource::new(vec![Ok(idr(0))]);
        let (_controls, events, start) = prepare_with(
            RecordSpec {
                output: RecordOutput::Exact(output.clone()),
                max_duration: Some(Duration::from_millis(120)),
            },
            move || Ok(src),
        );
        start();

        let mut frames = 0;
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            match events.try_recv() {
                Ok(RecordEvent::Finished {
                    frames_written,
                    duration,
                    ..
                }) => {
                    assert!(duration >= Duration::from_millis(120));
                    frames = frames_written;
                    break;
                }
                Ok(_) => {}
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        assert_eq!(frames, 1);
        assert!(output.exists());
        assert!(no_leftover_parts(dir.path()));
    }

    #[test]
    fn failure_preserves_partial_when_frames_exist_and_cleans_up_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        let partial_out = dir.path().join("partial.mp4");
        let (src, _) = ScriptedSource::new(vec![
            Ok(idr(0)),
            Ok(pframe(33_333_333)),
            Err(anyhow::anyhow!("compositor disconnected")),
        ]);
        let (_controls, events, start) = prepare_with(
            RecordSpec {
                output: RecordOutput::Exact(partial_out.clone()),
                max_duration: None,
            },
            move || Ok(src),
        );
        start();
        let mut got_partial = None;
        while let Ok(ev) = events.recv_blocking() {
            if let RecordEvent::Failed { partial_path, .. } = ev {
                got_partial = partial_path;
                break;
            }
        }
        assert_eq!(got_partial, Some(partial_out.clone()));
        assert!(partial_out.exists());
        assert!(no_leftover_parts(dir.path()));

        let empty_out = dir.path().join("empty.mp4");
        let (empty_src, _) = ScriptedSource::new(vec![Err(anyhow::anyhow!("immediate error"))]);
        let (_controls, events, start) = prepare_with(
            RecordSpec {
                output: RecordOutput::Exact(empty_out.clone()),
                max_duration: None,
            },
            move || Ok(empty_src),
        );
        start();
        let mut got_empty_partial = Some(PathBuf::from("sentinel"));
        while let Ok(ev) = events.recv_blocking() {
            if let RecordEvent::Failed { partial_path, .. } = ev {
                got_empty_partial = partial_path;
                break;
            }
        }
        assert_eq!(got_empty_partial, None);
        assert!(!empty_out.exists());
        assert!(no_leftover_parts(dir.path()));
    }

    #[test]
    fn source_is_dropped_before_terminal_event_is_sent() {
        use std::sync::atomic::AtomicBool;

        struct DropTrackedSource {
            dropped: Arc<AtomicBool>,
            fail_immediately: bool,
        }

        impl PacketSource for DropTrackedSource {
            fn config(&self) -> VideoConfig {
                VideoConfig {
                    codec: VideoCodec::H264,
                    width: 64,
                    height: 64,
                    max_fps: 30,
                    sps: SPS.to_vec(),
                    pps: PPS.to_vec(),
                }
            }

            fn request_keyframe(&mut self) {}

            fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>> {
                if self.fail_immediately {
                    anyhow::bail!("source error");
                }
                std::thread::sleep(timeout.min(Duration::from_millis(5)));
                Ok(None)
            }
        }

        impl Drop for DropTrackedSource {
            fn drop(&mut self) {
                self.dropped.store(true, Ordering::Release);
            }
        }

        let dir = tempfile::tempdir().unwrap();

        for (name, action) in [
            ("finish", Some("finish")),
            ("cancel", Some("cancel")),
            ("error", None),
        ] {
            let dropped = Arc::new(AtomicBool::new(false));
            let dropped_in_src = dropped.clone();
            let fail_immediately = action.is_none();
            let (controls, events, start) = prepare_with(
                RecordSpec {
                    output: RecordOutput::Exact(dir.path().join(format!("{name}.mp4"))),
                    max_duration: None,
                },
                move || {
                    Ok(DropTrackedSource {
                        dropped: dropped_in_src,
                        fail_immediately,
                    })
                },
            );
            start();
            match action {
                Some("finish") => controls.finish(),
                Some("cancel") => controls.cancel(),
                _ => {}
            }
            let terminal = loop {
                match events.recv_blocking().expect("terminal event") {
                    ev @ (RecordEvent::Finished { .. }
                    | RecordEvent::Failed { .. }
                    | RecordEvent::Unverified { .. }
                    | RecordEvent::Cancelled) => break ev,
                    RecordEvent::Phase(_) | RecordEvent::Stats(_) => {}
                }
            };
            assert!(
                dropped.load(Ordering::Acquire),
                "source must be dropped before terminal event ({name}: {terminal:?})"
            );
        }
    }

    #[test]
    fn paused_session_does_not_poll_source() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("pause_no_poll.mp4");
        let polls = Arc::new(AtomicUsize::new(0));
        let polls_src = polls.clone();

        struct CountingSource {
            polls: Arc<AtomicUsize>,
        }
        impl PacketSource for CountingSource {
            fn config(&self) -> VideoConfig {
                VideoConfig {
                    codec: VideoCodec::H264,
                    width: 64,
                    height: 64,
                    max_fps: 30,
                    sps: SPS.to_vec(),
                    pps: PPS.to_vec(),
                }
            }
            fn request_keyframe(&mut self) {}
            fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>> {
                self.polls.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(timeout.min(Duration::from_millis(5)));
                Ok(None)
            }
        }

        let (controls, events, start) = prepare_with(
            RecordSpec {
                output: RecordOutput::Exact(output),
                max_duration: Some(Duration::from_millis(60)),
            },
            move || Ok(CountingSource { polls: polls_src }),
        );
        controls.pause();
        start();
        while let Ok(ev) = events.recv_blocking() {
            if matches!(ev, RecordEvent::Phase(RecordPhase::Paused)) {
                break;
            }
        }
        let after_pause = polls.load(Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(120));
        let after_wait = polls.load(Ordering::SeqCst);
        assert!(
            events.is_empty() && !events.is_closed(),
            "pause used the first-packet budget"
        );
        controls.cancel();
        assert!(matches!(events.recv_blocking(), Ok(RecordEvent::Cancelled)));
        assert_eq!(
            after_wait, after_pause,
            "paused session must not poll source"
        );
    }

    #[test]
    fn dropped_event_receiver_cancels_and_removes_part_file() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("orphan.mp4");
        let (src, _) = ScriptedSource::new(vec![Ok(idr(0))]);
        let (_controls, events, start) = prepare_with(
            RecordSpec {
                output: RecordOutput::Exact(output.clone()),
                max_duration: None,
            },
            move || Ok(src),
        );
        start();
        std::thread::sleep(Duration::from_millis(20));
        drop(events);
        std::thread::sleep(Duration::from_millis(120));
        assert!(!output.exists());
        assert!(no_leftover_parts(dir.path()));
    }

    #[test]
    fn pause_resume_drops_stale_pre_pause_idr_and_subtracts_paused_time() {
        let dir = tempfile::tempdir().unwrap();
        let output = dir.path().join("stale_resume.mp4");
        let kf = Arc::new(AtomicUsize::new(0));
        let kf_clone = kf.clone();
        let (pkt_tx, pkt_rx) = async_channel::unbounded();

        struct ChanSource {
            rx: Receiver<EncodedPacket>,
            kf: Arc<AtomicUsize>,
        }
        impl PacketSource for ChanSource {
            fn config(&self) -> VideoConfig {
                VideoConfig {
                    codec: VideoCodec::H264,
                    width: 64,
                    height: 64,
                    max_fps: 30,
                    sps: SPS.to_vec(),
                    pps: PPS.to_vec(),
                }
            }
            fn request_keyframe(&mut self) {
                self.kf.fetch_add(1, Ordering::SeqCst);
            }
            fn next_packet(&mut self, timeout: Duration) -> anyhow::Result<Option<EncodedPacket>> {
                match self.rx.try_recv() {
                    Ok(pkt) => Ok(Some(pkt)),
                    Err(_) => {
                        std::thread::sleep(timeout.min(Duration::from_millis(2)));
                        Ok(None)
                    }
                }
            }
        }

        let (controls, events, start) = prepare_with(
            RecordSpec {
                output: RecordOutput::Exact(output),
                max_duration: None,
            },
            move || {
                Ok(ChanSource {
                    rx: pkt_rx,
                    kf: kf_clone,
                })
            },
        );
        start();

        pkt_tx.send_blocking(idr(0)).unwrap();
        pkt_tx.send_blocking(pframe(378_000_000)).unwrap();
        std::thread::sleep(Duration::from_millis(20));

        controls.pause();
        while let Ok(ev) = events.recv_blocking() {
            if matches!(ev, RecordEvent::Phase(RecordPhase::Paused)) {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(150));

        controls.resume();
        while let Ok(ev) = events.recv_blocking() {
            if matches!(ev, RecordEvent::Phase(RecordPhase::Recording)) {
                break;
            }
        }
        // Stale pre-pause frame (< 378ms + ~150ms) encoded as IDR must be dropped
        // and trigger a fresh keyframe request.
        pkt_tx.send_blocking(idr(420_000_000)).unwrap();
        pkt_tx.send_blocking(idr(600_000_000)).unwrap();
        pkt_tx.send_blocking(pframe(700_000_000)).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        controls.finish();

        let mut finished = None;
        while let Ok(ev) = events.recv_blocking() {
            if let RecordEvent::Finished {
                frames_written,
                duration,
                ..
            } = ev
            {
                finished = Some((frames_written, duration));
                break;
            }
        }
        let (frames, duration) = finished.expect("recording should finish");
        assert_eq!(kf.load(Ordering::SeqCst), 2);
        assert_eq!(frames, 4);
        // Raw timeline spans 0..700ms plus the final 100ms frame duration = 800ms;
        // subtracting the ~150ms pause lands around 650ms.
        assert!(
            duration < Duration::from_millis(700) && duration > Duration::from_millis(500),
            "paused interval must be subtracted (got {duration:?})"
        );
        assert!(no_leftover_parts(dir.path()));
    }
}

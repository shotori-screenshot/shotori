//! Monotonic variable-frame-rate (VFR) clock mapping nanoseconds to 90 kHz ticks
//! while subtracting paused intervals.

use std::time::Duration;

/// Standard MPEG/MP4 video timescale used for H.264 timestamps.
pub const TIMESCALE: u32 = 90_000;

const NANOS_PER_SEC: u128 = 1_000_000_000;

/// Maps source monotonic timestamps (nanoseconds) onto a contiguous, strictly
/// increasing 90 kHz media timeline.
#[derive(Debug, Default)]
pub struct VfrClock {
    origin_ns: Option<u64>,
    paused_since_ns: Option<u64>,
    total_paused_ns: u64,
    last_ticks: Option<u64>,
    last_media_ns: u64,
    needs_keyframe: bool,
}

impl VfrClock {
    pub fn new() -> Self {
        Self::default()
    }

    /// Enter the paused state at `now_ns`. Subsequent calls while already paused
    /// are no-ops.
    pub fn pause(&mut self, now_ns: u64) {
        if self.paused_since_ns.is_none() {
            self.paused_since_ns = Some(now_ns);
        }
    }

    /// Leave the paused state at `now_ns`, accumulating the paused duration and
    /// flagging that the next encoded frame should be an IDR keyframe.
    pub fn resume(&mut self, now_ns: u64) {
        if let Some(since) = self.paused_since_ns.take() {
            // Only accumulate paused time once a media origin exists; otherwise
            // pausing before frame 0 would subtract system uptime from future PTS.
            if self.origin_ns.is_some() {
                self.total_paused_ns = self
                    .total_paused_ns
                    .saturating_add(now_ns.saturating_sub(since));
            }
            self.needs_keyframe = true;
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused_since_ns.is_some()
    }

    /// Consume and return whether an IDR keyframe is required (e.g., after resume).
    pub fn take_keyframe_request(&mut self) -> bool {
        std::mem::take(&mut self.needs_keyframe)
    }

    /// Clear any pending keyframe request after an IDR has already been consumed.
    pub fn clear_keyframe_request(&mut self) {
        self.needs_keyframe = false;
    }

    /// Recorded (non-paused) media duration observed so far.
    pub fn elapsed(&self) -> Duration {
        Duration::from_nanos(self.last_media_ns)
    }

    /// Convert a raw monotonic nanosecond timestamp to a strictly increasing
    /// 90 kHz PTS tick. Returns `None` while paused.
    pub fn map_pts(&mut self, raw_pts_ns: u64) -> Option<u64> {
        if self.paused_since_ns.is_some() {
            return None;
        }
        let origin = *self.origin_ns.get_or_insert(raw_pts_ns);
        let media_ns = raw_pts_ns
            .saturating_sub(origin)
            .saturating_sub(self.total_paused_ns);
        let raw_ticks = ((u128::from(media_ns) * u128::from(TIMESCALE) + NANOS_PER_SEC / 2)
            / NANOS_PER_SEC) as u64;
        let ticks = match self.last_ticks {
            Some(prev) if raw_ticks <= prev => prev.saturating_add(1),
            _ => raw_ticks,
        };
        self.last_ticks = Some(ticks);
        self.last_media_ns = self.last_media_ns.max(media_ns);
        Some(ticks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_vfr_timestamps_to_90khz_ticks() {
        let mut clock = VfrClock::new();
        assert_eq!(clock.map_pts(1_000_000_000), Some(0));
        assert_eq!(clock.map_pts(2_000_000_000), Some(90_000));
        assert_eq!(clock.map_pts(2_500_000_000), Some(135_000));
        assert_eq!(clock.elapsed(), Duration::from_millis(1500));
    }

    #[test]
    fn clamps_duplicate_and_backward_timestamps() {
        let mut clock = VfrClock::new();
        assert_eq!(clock.map_pts(5_000_000_000), Some(0));
        assert_eq!(clock.map_pts(5_000_000_000), Some(1));
        assert_eq!(clock.map_pts(4_000_000_000), Some(2));
    }

    #[test]
    fn pause_and_resume_subtract_duration_and_request_keyframe() {
        let mut clock = VfrClock::new();
        assert_eq!(clock.map_pts(0), Some(0));
        assert_eq!(clock.map_pts(1_000_000_000), Some(90_000));

        clock.pause(1_000_000_000);
        assert!(clock.is_paused());
        assert_eq!(clock.map_pts(2_000_000_000), None);
        assert!(!clock.take_keyframe_request());

        clock.resume(4_000_000_000);
        assert!(!clock.is_paused());
        assert!(clock.take_keyframe_request());
        assert!(!clock.take_keyframe_request());

        // 4.5 s wall minus 3 s paused = 1.5 s media.
        assert_eq!(clock.map_pts(4_500_000_000), Some(135_000));

        // Second pause/resume cycle accumulates cleanly.
        clock.pause(5_000_000_000);
        clock.pause(6_000_000_000); // ignored while already paused
        clock.resume(7_000_000_000);
        assert!(clock.take_keyframe_request());
        // 8 s wall minus (3 + 2) s paused = 3 s media.
        assert_eq!(clock.map_pts(8_000_000_000), Some(270_000));
        assert_eq!(clock.elapsed(), Duration::from_secs(3));
    }

    #[test]
    fn pause_before_first_frame_drops_until_resumed() {
        let mut clock = VfrClock::new();
        clock.pause(0);
        assert_eq!(clock.map_pts(500), None);
        clock.resume(10_000_000_000);
        assert!(clock.take_keyframe_request());
        assert_eq!(clock.map_pts(10_000_002_000), Some(0));
        assert_eq!(clock.map_pts(11_000_002_000), Some(90_000));
        assert_eq!(clock.map_pts(12_000_002_000), Some(180_000));
        assert_eq!(clock.elapsed(), Duration::from_secs(2));
    }

    #[test]
    fn map_pts_rounds_to_nearest_tick() {
        let mut clock = VfrClock::new();
        assert_eq!(clock.map_pts(0), Some(0));
        // 16_666_666 ns at 90 kHz = 1499.99994 ticks -> rounds to 1500.
        assert_eq!(clock.map_pts(16_666_666), Some(1500));
        assert_eq!(clock.map_pts(33_333_333), Some(3000));
    }
}

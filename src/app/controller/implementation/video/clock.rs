use std::time::{Duration, Instant};

use crate::platform::playback::{Phase, PlaybackStatus};

const PROJECTION_MS: f64 = 550.0;
const SYNC_TOLERANCE_MS: u64 = 260;
const SEEK_NOTICE_DELAY: Duration = Duration::from_millis(150);

/// Display time between decoder samples. The worker still owns playback and seeking.
pub(super) struct Playhead {
    anchor: Instant,
    correction_ms: f64,
    seek_id: u64,
    seek_preview: Option<(u64, Instant, i64)>,
    frozen_ms: Option<i64>,
    resume_floor_ms: Option<i64>,
}

impl Playhead {
    pub fn new(now: Instant) -> Self {
        Self {
            anchor: now,
            correction_ms: 0.0,
            seek_id: 0,
            seek_preview: None,
            frozen_ms: None,
            resume_floor_ms: None,
        }
    }

    pub fn sample(
        &mut self,
        previous: PlaybackStatus,
        next: PlaybackStatus,
        rate: f32,
        now: Instant,
    ) {
        if let Some((id, _, target)) = self.seek_preview {
            if next.completed_seek == id
                || matches!(next.phase, Phase::MissingEngine | Phase::Failed)
            {
                self.anchor = now;
                self.correction_ms = 0.0;
                self.seek_preview = None;
                if next.phase == Phase::Paused {
                    self.frozen_ms = Some(target);
                }
            }
            return;
        }
        if previous.phase == next.phase
            && previous.elapsed_ms == next.elapsed_ms
            && previous.buffering == next.buffering
        {
            return;
        }
        let shown = self.position(previous, rate, now);
        self.anchor = now;
        self.correction_ms = if previous.phase == Phase::Paused
            && next.phase == Phase::Playing
            && shown >= next.elapsed_ms
        {
            (shown - next.elapsed_ms) as f64
        } else if previous.phase == Phase::Playing
            && next.phase == Phase::Playing
            && !previous.buffering
            && !next.buffering
            && next.elapsed_ms >= previous.elapsed_ms
            && shown.abs_diff(next.elapsed_ms) <= SYNC_TOLERANCE_MS
        {
            // Blend small timestamp differences without moving the marker backwards.
            (shown - next.elapsed_ms) as f64
        } else {
            0.0
        };
        if next.phase == Phase::Paused {
            self.frozen_ms = Some(if previous.phase == Phase::Paused {
                shown.max(next.elapsed_ms)
            } else {
                shown
            });
            self.resume_floor_ms = None;
        } else if previous.phase == Phase::Paused && next.phase == Phase::Playing {
            self.frozen_ms = None;
            self.resume_floor_ms = Some(shown);
        } else if self
            .resume_floor_ms
            .is_some_and(|floor| next.elapsed_ms >= floor)
        {
            self.resume_floor_ms = None;
        }
    }

    pub fn seek(&mut self, elapsed_ms: i64, now: Instant) -> u64 {
        self.seek_id = self.seek_id.wrapping_add(1);
        let started = self.seek_preview.map_or(now, |(_, started, _)| started);
        self.seek_preview = Some((self.seek_id, started, elapsed_ms));
        self.frozen_ms = None;
        self.resume_floor_ms = None;
        self.seek_id
    }

    pub fn seeking(&self) -> bool {
        self.seek_preview.is_some()
    }

    pub fn show_seeking(&self, now: Instant) -> bool {
        self.seek_preview
            .is_some_and(|(_, started, _)| now.duration_since(started) >= SEEK_NOTICE_DELAY)
    }

    pub fn change_rate(&mut self, status: PlaybackStatus, old_rate: f32, now: Instant) {
        if self.seek_preview.is_none() {
            self.correction_ms = (self.position(status, old_rate, now) - status.elapsed_ms) as f64;
            self.anchor = now;
        }
    }

    pub fn position(&self, status: PlaybackStatus, rate: f32, now: Instant) -> i64 {
        let elapsed = if let Some((_, _, target)) = self.seek_preview {
            target
        } else if status.phase == Phase::Paused {
            self.frozen_ms.unwrap_or(status.elapsed_ms)
        } else if status.phase == Phase::Playing && !status.buffering {
            let age = (now.duration_since(self.anchor).as_secs_f64() * 1000.0).min(PROJECTION_MS);
            let offset = age * f64::from(rate) + self.correction_ms * (1.0 - age / PROJECTION_MS);
            status
                .elapsed_ms
                .saturating_add(offset.max(self.correction_ms).round() as i64)
        } else {
            status.elapsed_ms
        };
        let elapsed = if status.phase == Phase::Playing {
            self.resume_floor_ms
                .map_or(elapsed, |floor| elapsed.max(floor))
        } else {
            elapsed
        };
        elapsed.clamp(
            0,
            if status.duration_ms > 0 {
                status.duration_ms
            } else {
                i64::MAX
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn paused_seek_and_frame_step_keep_the_new_position() {
        let now = Instant::now();
        let mut clock = Playhead::new(now);
        let paused = PlaybackStatus {
            elapsed_ms: 1000,
            duration_ms: 5000,
            ..PlaybackStatus::new(Phase::Paused)
        };
        let id = clock.seek(3000, now);
        let completed = PlaybackStatus {
            completed_seek: id,
            elapsed_ms: 2800,
            ..paused
        };
        clock.sample(paused, completed, 1.0, now);
        assert_eq!(clock.position(completed, 1.0, now), 3000);
        let stepped = PlaybackStatus {
            elapsed_ms: 3040,
            ..completed
        };
        clock.sample(completed, stepped, 1.0, now);
        assert_eq!(clock.position(stepped, 1.0, now), 3040);
    }

    #[test]
    fn interpolates_at_playback_rate_and_stops_projecting_stale_samples() {
        let now = Instant::now();
        let clock = Playhead::new(now);
        let status = PlaybackStatus {
            elapsed_ms: 1_000,
            duration_ms: 3_000,
            ..PlaybackStatus::new(Phase::Playing)
        };
        assert_eq!(
            clock.position(status, 2.0, now + Duration::from_millis(16)),
            1_032
        );
        assert_eq!(
            clock.position(status, 2.0, now + Duration::from_secs(8)),
            2_100
        );
        assert_eq!(
            clock.position(
                PlaybackStatus {
                    duration_ms: 1_600,
                    ..status
                },
                2.0,
                now + Duration::from_secs(1)
            ),
            1_600
        );
        assert_eq!(
            clock.position(
                PlaybackStatus {
                    phase: Phase::Paused,
                    ..status
                },
                2.0,
                now + Duration::from_secs(1)
            ),
            1_000
        );
    }

    #[test]
    fn reconciles_small_clock_errors_and_snaps_to_a_confirmed_seek() {
        let now = Instant::now();
        let mut clock = Playhead::new(now);
        let status = PlaybackStatus {
            elapsed_ms: 1_000,
            duration_ms: 4_000,
            ..PlaybackStatus::new(Phase::Playing)
        };
        let sample_time = now + Duration::from_millis(250);
        let sample = PlaybackStatus {
            elapsed_ms: 1_200,
            ..status
        };
        clock.sample(status, sample, 1.0, sample_time);
        assert_eq!(clock.position(sample, 1.0, sample_time), 1_250);
        assert!(clock.position(sample, 1.0, sample_time + Duration::from_millis(16)) > 1_250);

        let first = clock.seek(800, sample_time);
        let latest = clock.seek(500, sample_time);
        let stale = PlaybackStatus {
            elapsed_ms: 510,
            completed_seek: first,
            ..sample
        };
        clock.sample(sample, stale, 1.0, sample_time + Duration::from_millis(20));
        assert_eq!(
            clock.position(stale, 1.0, sample_time + Duration::from_secs(1)),
            500
        );
        let confirmed = PlaybackStatus {
            elapsed_ms: 510,
            completed_seek: latest,
            ..sample
        };
        let confirmed_at = sample_time + Duration::from_millis(50);
        clock.sample(stale, confirmed, 1.0, confirmed_at);
        assert_eq!(clock.position(confirmed, 1.0, confirmed_at), 510);
    }

    #[test]
    fn freezes_the_playhead_during_rebuffering() {
        let now = Instant::now();
        let clock = Playhead::new(now);
        let status = PlaybackStatus {
            elapsed_ms: 1_000,
            buffering: true,
            ..PlaybackStatus::new(Phase::Playing)
        };
        assert_eq!(
            clock.position(status, 1.0, now + Duration::from_secs(1)),
            1_000
        );
    }

    #[test]
    fn pause_keeps_the_shown_position_and_ignores_late_samples() {
        let now = Instant::now();
        let mut clock = Playhead::new(now);
        let playing = PlaybackStatus {
            elapsed_ms: 1_000,
            duration_ms: 5_000,
            ..PlaybackStatus::new(Phase::Playing)
        };
        let pause_time = now + Duration::from_millis(300);
        let paused = PlaybackStatus {
            phase: Phase::Paused,
            elapsed_ms: 1_250,
            ..playing
        };
        let shown = clock.position(playing, 1.0, pause_time);
        clock.sample(playing, paused, 1.0, pause_time);
        assert_eq!(clock.position(paused, 1.0, pause_time), shown);

        let late = PlaybackStatus {
            elapsed_ms: shown - 80,
            ..paused
        };
        clock.sample(paused, late, 1.0, pause_time + Duration::from_millis(80));
        assert_eq!(
            clock.position(late, 1.0, pause_time + Duration::from_millis(180)),
            shown
        );
    }

    #[test]
    fn resume_does_not_move_back_until_playback_catches_the_frozen_position() {
        let now = Instant::now();
        let mut clock = Playhead::new(now);
        let playing = PlaybackStatus {
            elapsed_ms: 1_000,
            duration_ms: 5_000,
            ..PlaybackStatus::new(Phase::Playing)
        };
        let pause_time = now + Duration::from_millis(300);
        let paused = PlaybackStatus {
            phase: Phase::Paused,
            elapsed_ms: 1_250,
            ..playing
        };
        let frozen = clock.position(playing, 1.0, pause_time);
        clock.sample(playing, paused, 1.0, pause_time);
        let resumed = PlaybackStatus {
            phase: Phase::Playing,
            elapsed_ms: frozen - 120,
            ..paused
        };
        let resume_time = pause_time + Duration::from_millis(100);
        clock.sample(paused, resumed, 1.0, resume_time);
        assert!(clock.position(resumed, 1.0, resume_time + Duration::from_millis(10)) >= frozen);

        let caught_up = PlaybackStatus {
            elapsed_ms: frozen + 40,
            ..resumed
        };
        clock.sample(
            resumed,
            caught_up,
            1.0,
            resume_time + Duration::from_millis(200),
        );
        assert!(clock.position(caught_up, 1.0, resume_time + Duration::from_millis(200)) >= frozen);
    }
}

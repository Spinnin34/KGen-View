use std::time::{Duration, Instant};

// LibVLC 3 postpones another seek for up to 125 ms while buffering.
const SEEK_INTERVAL: Duration = Duration::from_millis(125);
const REPEAT_QUIET: Duration = Duration::from_millis(42);
const SEEK_TIMEOUT: Duration = Duration::from_secs(3);
const PAUSED_OUTPUT_GRACE: Duration = Duration::from_millis(180);

#[derive(Clone, Copy)]
pub(super) struct Seek {
    pub id: u64,
    pub position_ms: i64,
    pub requested_at: Instant,
}

#[derive(Clone, Copy)]
pub(super) struct Output {
    pub buffering: bool,
    pub buffer_epoch: Option<u64>,
    pub displayed: Option<i32>,
}

#[derive(Default)]
pub(super) struct Seeks {
    pending: Option<(Seek, Instant)>,
    active: Option<ActiveSeek>,
    next_dispatch: Option<Instant>,
    pub completed: u64,
}

struct ActiveSeek {
    request: Seek,
    sent_at: Instant,
    before: Output,
    buffer_ready_at: Option<Instant>,
}

impl Seeks {
    pub fn queue(&mut self, request: Seek) {
        let repeating = self.pending.is_some()
            || self.active.is_some()
            || self
                .next_dispatch
                .is_some_and(|earliest| request.requested_at < earliest);
        let ready_at = request.requested_at
            + if repeating {
                REPEAT_QUIET
            } else {
                Duration::ZERO
            };
        self.pending = Some((request, ready_at));
    }

    pub fn busy(&self) -> bool {
        self.active.is_some() || self.pending.is_some()
    }

    pub fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn holds_audio(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|seek| seek.before.displayed.is_some())
    }

    pub fn expire_pending(&mut self, now: Instant) {
        if let Some((request, _)) = self.pending
            && now.duration_since(request.requested_at) >= SEEK_TIMEOUT
        {
            self.completed = request.id;
            self.pending = None;
            self.active = None;
        }
    }

    pub fn finish(&mut self) {
        if let Some((request, _)) = self.pending.take() {
            self.completed = request.id;
            self.active = None;
        } else {
            self.finish_active();
        }
    }

    pub fn finish_active(&mut self) {
        if let Some(active) = self.active.take() {
            self.completed = active.request.id;
        }
    }

    pub fn dispatch(&mut self, now: Instant, output: Output) -> Option<Seek> {
        let (request, ready_at) = self.pending?;
        if now < ready_at || self.next_dispatch.is_some_and(|earliest| now < earliest) {
            return None;
        }
        self.pending = None;
        self.active = Some(ActiveSeek {
            request,
            sent_at: now,
            before: output,
            buffer_ready_at: None,
        });
        self.next_dispatch = Some(now + SEEK_INTERVAL);
        Some(request)
    }

    pub fn observe(&mut self, now: Instant, output: Output, elapsed_ms: i64, paused: bool) {
        let Some(active) = &mut self.active else {
            return;
        };
        let new_buffer = match active.before.buffer_epoch.zip(output.buffer_epoch) {
            Some((before, after)) => before != after,
            None => elapsed_ms.abs_diff(active.request.position_ms) < 300,
        };
        if new_buffer
            && output.buffering
            && let Some(displayed) = output.displayed
        {
            active.before.displayed = Some(displayed);
        }
        let new_picture = match active.before.displayed {
            Some(before) => output.displayed.is_some_and(|after| before != after),
            None => true,
        };
        if new_buffer && !output.buffering {
            active.buffer_ready_at.get_or_insert(now);
        } else {
            active.buffer_ready_at = None;
        }
        // The decoder can retain the final statistics sample until it gets
        // another packet, even when the paused frame is already on screen.
        let stage = match active.buffer_ready_at {
            Some(_) if new_picture => Some("video_seek_ready"),
            Some(ready_at) if paused && now.duration_since(ready_at) >= PAUSED_OUTPUT_GRACE => {
                Some("video_seek_buffered")
            }
            _ if now.duration_since(active.sent_at) >= SEEK_TIMEOUT => Some("video_seek_timeout"),
            _ => None,
        };
        if let Some(stage) = stage {
            crate::diagnostics::elapsed(stage, now.duration_since(active.request.requested_at));
            self.completed = active.request.id;
            self.active = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: u64, requested_at: Instant) -> Seek {
        Seek {
            id,
            position_ms: id as i64 * 1_000,
            requested_at,
        }
    }

    fn output(epoch: u64, buffering: bool, frames: i32) -> Output {
        Output {
            buffering,
            buffer_epoch: Some(epoch),
            displayed: Some(frames),
        }
    }

    #[test]
    fn skips_intermediate_requests_in_a_burst() {
        let now = Instant::now();
        let before = output(0, false, 5);
        let mut seeks = Seeks::default();
        seeks.queue(request(1, now));
        assert_eq!(
            seeks.dispatch(now, before).map(|seek| seek.position_ms),
            Some(1_000)
        );
        for id in 2..6 {
            let at = now + Duration::from_millis(id * 25);
            seeks.queue(request(id, at));
            assert!(seeks.dispatch(at, before).is_none());
        }
        assert_eq!(
            seeks
                .dispatch(now + Duration::from_millis(167), before)
                .map(|seek| seek.position_ms),
            Some(5_000)
        );
    }

    #[test]
    fn waits_for_new_output_even_if_the_timestamp_has_already_jumped() {
        let now = Instant::now();
        let mut seeks = Seeks::default();
        seeks.queue(request(1, now));
        seeks.dispatch(now, output(1, false, 10));
        seeks.observe(now, output(1, false, 11), 1_000, false);
        seeks.observe(now, output(2, true, 11), 1_000, false);
        seeks.observe(now, output(2, false, 11), 1_000, false);
        assert_eq!(seeks.completed, 0);
        seeks.observe(now, output(2, false, 12), 1_000, false);
        assert_eq!(seeks.completed, 1);
        assert!(!seeks.busy());
    }

    #[test]
    fn releases_a_seek_if_the_decoder_never_reports_completion() {
        let now = Instant::now();
        let before = output(1, false, 10);
        let mut seeks = Seeks::default();
        seeks.queue(request(1, now));
        seeks.dispatch(now, before);
        seeks.observe(now + SEEK_TIMEOUT, before, 0, false);
        assert_eq!(seeks.completed, 1);
    }

    #[test]
    fn releases_a_paused_seek_when_libvlc_has_buffered_but_keeps_its_old_counter() {
        let now = Instant::now();
        let mut seeks = Seeks::default();
        seeks.queue(request(1, now));
        seeks.dispatch(now, output(1, false, 10));
        seeks.observe(now, output(2, false, 10), 1_000, true);
        assert_eq!(seeks.completed, 0);
        seeks.observe(now + PAUSED_OUTPUT_GRACE, output(2, false, 10), 1_000, true);
        assert_eq!(seeks.completed, 1);
    }
}

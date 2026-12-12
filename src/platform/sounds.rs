//! Button Sounds 1.0.2 by Josh Comeau. MIT notice in resources/button-sounds/LICENSE. Capture layers a soft click with two tones.
use windows::{
    Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
    core::PCWSTR,
};

pub enum Sound {
    Capture,
    Click,
    Enable,
    Disable,
    Grab,
    Release,
    TickUp,
    TickDown,
}

pub fn play(sound: Sound) {
    let wave: &'static [u8] = match sound {
        Sound::Capture => include_bytes!("../../resources/button-sounds/capture-pop.wav"),
        Sound::Click => include_bytes!("../../resources/button-sounds/hi75-soft.wav"),
        Sound::Disable => include_bytes!("../../resources/button-sounds/synth-off.wav"),
        Sound::Grab => include_bytes!("../../resources/button-sounds/grab.wav"),
        Sound::Release => include_bytes!("../../resources/button-sounds/release.wav"),
        Sound::TickUp => include_bytes!("../../resources/button-sounds/tick-up.wav"),
        Sound::TickDown => include_bytes!("../../resources/button-sounds/tick-down.wav"),
        Sound::Enable => include_bytes!("../../resources/button-sounds/synth-on.wav"),
    };
    // SND_MEMORY takes a WAV address. Static storage outlives asynchronous playback.
    unsafe {
        let _ = PlaySoundW(
            PCWSTR(wave.as_ptr().cast()),
            None,
            SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
        );
    }
}

/// One pulse per physical step, with a quiet interval for fast sweeps.
#[derive(Default)]
pub struct DragFeedback {
    last: Option<(i32, std::time::Instant)>,
}
impl DragFeedback {
    pub fn begin(&mut self, position: i32) {
        self.last = Some((position, std::time::Instant::now()));
        play(Sound::Grab);
    }
    pub fn motion(&mut self, position: i32, step: u32, now: std::time::Instant) {
        if let Some((previous, at)) = self.last
            && pulse_due(
                previous.abs_diff(position),
                step,
                now.saturating_duration_since(at),
            )
        {
            self.last = Some((position, now));
            play(if position > previous {
                Sound::TickUp
            } else {
                Sound::TickDown
            });
        }
    }
    pub fn end(&mut self, commit: bool) {
        if self.last.take().is_some() && commit {
            play(Sound::Release);
        }
    }
}

fn pulse_due(distance: u32, step: u32, elapsed: std::time::Duration) -> bool {
    distance >= step && elapsed >= std::time::Duration::from_millis(72)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drag_feedback_limits_fast_sweeps_and_ignores_jitter() {
        let elapsed = std::time::Duration::from_millis(80);
        assert!(!pulse_due(1, 8, elapsed));
        assert!(!pulse_due(26, 8, elapsed / 2));
        assert!(pulse_due(8, 8, elapsed));
    }
}

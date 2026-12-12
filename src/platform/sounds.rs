//! Button Sounds 1.0.2 by Josh Comeau. MIT notice embedded in each WAV.
use windows::{
    Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT},
    core::PCWSTR,
};

pub enum Sound {
    Capture,
    Click,
    Enable,
}

pub fn play(sound: Sound) {
    let wave: &'static [u8] = match sound {
        Sound::Capture => include_bytes!("../../resources/button-sounds/camera-latch.wav"),
        Sound::Click => include_bytes!("../../resources/button-sounds/hi75-soft.wav"),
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

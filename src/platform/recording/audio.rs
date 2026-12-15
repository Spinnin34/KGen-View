//! Mixes what the PC plays and the microphone into one track. Every packet is
//! placed by its hardware timestamp, so silence and device changes keep the sync.
use std::{
    collections::VecDeque,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Media::Audio::*,
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
            Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
        },
    },
    core::Result,
};

use super::{
    Shared,
    writer::{CHANNELS, SAMPLE_RATE, Sink},
};

const POLL: Duration = Duration::from_millis(20);
/// Late enough for every device to deliver its packets, never audible.
const LATENCY: i64 = SAMPLE_RATE as i64 * 15 / 100;
const BLOCK: i64 = SAMPLE_RATE as i64 / 50;
/// Smaller timestamp differences are jitter and must not cut the sound.
const JITTER: i64 = BLOCK;
const DEVICE_BUFFER_100NS: i64 = 5_000_000;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;

/// The clock that WASAPI uses for its packets, in units of 100 ns.
pub(super) fn now_100ns() -> i64 {
    let (mut ticks, mut frequency) = (0, 0);
    unsafe {
        let _ = QueryPerformanceCounter(&mut ticks);
        let _ = QueryPerformanceFrequency(&mut frequency);
    }
    (i128::from(ticks) * 10_000_000 / i128::from(frequency.max(1))) as i64
}

fn frames_since(start: i64, time: i64) -> i64 {
    (i128::from(time - start) * i128::from(SAMPLE_RATE) / 10_000_000) as i64
}

/// Samples waiting to be mixed. `end` is the timeline position after the last one.
#[derive(Default)]
struct Timeline {
    samples: VecDeque<f32>,
    end: i64,
}

impl Timeline {
    fn start(&self) -> i64 {
        self.end - (self.samples.len() / CHANNELS) as i64
    }

    fn push(&mut self, at: Option<i64>, mixed: i64, frames: usize, data: Option<&[f32]>) {
        let mut at = match at {
            Some(at) if (at - self.end).abs() > JITTER => at,
            _ => self.end,
        };
        if self.samples.is_empty() {
            self.end = at.max(mixed);
        }
        // Drop what overlaps and fill a real gap with silence.
        let skip = (self.end - at).clamp(0, frames as i64);
        at += skip;
        if skip == frames as i64 {
            return;
        }
        let gap = (at - self.end).max(0) as usize;
        self.samples
            .extend(std::iter::repeat_n(0.0, gap * CHANNELS));
        let skip = skip as usize * CHANNELS;
        match data {
            Some(data) => self.samples.extend(&data[skip..]),
            None => self
                .samples
                .extend(std::iter::repeat_n(0.0, frames * CHANNELS - skip)),
        }
        self.end = at + frames as i64 - (skip / CHANNELS) as i64;
    }

    fn mix_into(&mut self, position: i64, block: &mut [f32]) {
        let lead = (self.start() - position).max(0) as usize * CHANNELS;
        let Some(target) = block.get_mut(lead..) else {
            return;
        };
        let count = target.len().min(self.samples.len());
        for (out, sample) in target.iter_mut().zip(self.samples.drain(..count)) {
            *out += sample;
        }
    }
}

/// Two loud sources can exceed full scale. Bend the peaks instead of clipping.
fn soft_limit(value: f32) -> i16 {
    const KNEE: f32 = 0.8;
    let level = value.abs();
    let limited = if level <= KNEE {
        level
    } else {
        KNEE + (1.0 - KNEE) * ((level - KNEE) / (1.0 - KNEE)).tanh()
    };
    (limited.copysign(value) * f32::from(i16::MAX)) as i16
}

struct Device {
    client: IAudioClient,
    packets: IAudioCaptureClient,
    id: String,
}

fn default_device(devices: &IMMDeviceEnumerator, microphone: bool) -> Result<(IMMDevice, String)> {
    let flow = if microphone { eCapture } else { eRender };
    unsafe {
        let device = devices.GetDefaultAudioEndpoint(flow, eConsole)?;
        let raw = device.GetId()?;
        let id = raw.to_string().unwrap_or_default();
        CoTaskMemFree(Some(raw.0.cast()));
        Ok((device, id))
    }
}

impl Device {
    fn open(devices: &IMMDeviceEnumerator, microphone: bool) -> Result<Self> {
        let (device, id) = default_device(devices, microphone)?;
        let block = (CHANNELS * size_of::<f32>()) as u16;
        let format = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * u32::from(block),
            nBlockAlign: block,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let loopback = if microphone {
            0
        } else {
            AUDCLNT_STREAMFLAGS_LOOPBACK
        };
        unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
                    | loopback,
                DEVICE_BUFFER_100NS,
                0,
                &format,
                None,
            )?;
            let packets = client.GetService()?;
            client.Start()?;
            Ok(Self {
                client,
                packets,
                id,
            })
        }
    }

    fn read(&self, started: i64, mixed: i64, timeline: &mut Timeline) -> Result<()> {
        unsafe {
            while self.packets.GetNextPacketSize()? > 0 {
                let mut data = std::ptr::null_mut();
                let (mut frames, mut flags, mut time) = (0, 0, 0);
                self.packets.GetBuffer(
                    &mut data,
                    &mut frames,
                    &mut flags,
                    None,
                    Some(&mut time),
                )?;
                let at = (flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0)
                    .then(|| frames_since(started, time as i64));
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
                let samples = (!silent).then(|| {
                    // The requested format is 32-bit float, which WASAPI aligns.
                    std::slice::from_raw_parts(data.cast::<f32>(), frames as usize * CHANNELS)
                });
                timeline.push(at, mixed, frames as usize, samples);
                self.packets.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

struct Source {
    microphone: bool,
    device: Option<Device>,
    timeline: Timeline,
    check_at: Instant,
}

impl Source {
    fn new(microphone: bool) -> Self {
        Self {
            microphone,
            device: None,
            timeline: Timeline::default(),
            check_at: Instant::now(),
        }
    }

    fn update(&mut self, devices: &IMMDeviceEnumerator, shared: &Shared, started: i64, mixed: i64) {
        if !shared.wants(self.microphone) {
            // A muted microphone is closed, not only silenced.
            if self.device.take().is_some() {
                self.timeline.samples.clear();
            }
            self.check_at = Instant::now();
            return;
        }
        if self.check_at <= Instant::now() {
            self.check_at = Instant::now() + Duration::from_secs(1);
            // Follow headphones that are plugged in or removed while recording.
            let current = default_device(devices, self.microphone).map(|(_, id)| id);
            let same = matches!((&self.device, &current), (Some(open), Ok(id)) if open.id == *id);
            if !same {
                self.device = None;
                self.device = Device::open(devices, self.microphone).ok();
            }
            if self.microphone {
                shared.report_microphone(self.device.is_some());
            }
        }
        if let Some(device) = &self.device
            && device.read(started, mixed, &mut self.timeline).is_err()
        {
            self.device = None;
        }
    }
}

/// Runs until the video ends and covers exactly the same time as the video. The
/// sound is kept in memory until the encoder that arrives in `sinks` is ready.
pub(super) fn record(shared: &Arc<Shared>, sinks: &Receiver<Sink>, started: i64) -> Result<()> {
    let devices: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let mut sources = [Source::new(false), Source::new(true)];
    let mut sink = None;
    let mut mixed = 0i64;
    let mut block = vec![0.0f32; BLOCK as usize * CHANNELS];
    let mut output = vec![0i16; block.len()];
    loop {
        let ended = shared.ended_at();
        for source in &mut sources {
            source.update(&devices, shared, started, mixed);
        }
        if sink.is_none() {
            match sinks.try_recv() {
                Ok(ready) => sink = Some(ready),
                Err(TryRecvError::Empty) => {
                    std::thread::sleep(POLL);
                    continue;
                }
                // The video failed before the encoder was ready.
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        }
        let Some(sink) = &sink else { continue };
        let now = frames_since(started, now_100ns());
        let end = ended.map(|time| frames_since(started, time));
        let ready = (now - LATENCY).min(end.unwrap_or(i64::MAX));
        while mixed + BLOCK <= ready || (Some(ready) == end && mixed < ready) {
            let frames = (ready - mixed).min(BLOCK);
            let length = frames as usize * CHANNELS;
            block[..length].fill(0.0);
            for source in &mut sources {
                source.timeline.mix_into(mixed, &mut block[..length]);
            }
            for (out, &value) in output.iter_mut().zip(&block[..length]) {
                *out = soft_limit(value);
            }
            sink.write_audio(&output[..length], mixed)?;
            mixed += frames;
        }
        if end.is_some_and(|end| mixed >= end) {
            return Ok(());
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixed(timeline: &mut Timeline, position: i64, frames: usize) -> Vec<f32> {
        let mut block = vec![0.0; frames * CHANNELS];
        timeline.mix_into(position, &mut block);
        block.into_iter().step_by(CHANNELS).collect()
    }

    #[test]
    fn late_start_and_gaps_become_silence_without_moving_the_sound() {
        let mut timeline = Timeline::default();
        let sound = vec![1.0; 2000 * CHANNELS];
        timeline.push(Some(3000), 0, 2000, Some(&sound));
        assert_eq!(mixed(&mut timeline, 0, 2000), vec![0.0; 2000]);
        let second = mixed(&mut timeline, 2000, 2000);
        assert!(second[..1000].iter().all(|v| *v == 0.0));
        assert!(second[1000..].iter().all(|v| *v == 1.0));
        // Jitter continues the sound, a real pause keeps its length.
        timeline.push(Some(5010), 4000, 2000, Some(&sound));
        assert_eq!(timeline.end, 7000);
        timeline.push(Some(10_000), 4000, 2000, Some(&sound));
        let rest = mixed(&mut timeline, 4000, 8000);
        assert!(rest[..3000].iter().all(|v| *v == 1.0));
        assert!(rest[3000..6000].iter().all(|v| *v == 0.0));
        assert!(rest[6000..].iter().all(|v| *v == 1.0));
    }

    #[test]
    fn packets_before_the_recording_or_already_mixed_are_trimmed() {
        let mut timeline = Timeline::default();
        let sound: Vec<f32> = (0..3000).flat_map(|v| [v as f32; CHANNELS]).collect();
        timeline.push(Some(-2000), 0, 3000, Some(&sound));
        assert_eq!((timeline.start(), timeline.end), (0, 1000));
        assert_eq!(mixed(&mut timeline, 0, 1)[0], 2000.0);
        timeline.push(Some(-5000), 1, 3000, Some(&sound));
        assert_eq!(timeline.end, 1000);
    }

    #[test]
    fn limiter_keeps_normal_levels_and_never_wraps() {
        assert_eq!(soft_limit(0.5), 16383);
        assert_eq!(soft_limit(-0.5), -16383);
        assert!(soft_limit(0.9) > soft_limit(0.8));
        assert!(soft_limit(9.0) > 32_000 && soft_limit(-9.0) < -32_000);
    }
}

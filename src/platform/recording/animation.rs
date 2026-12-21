//! Short silent clips as animated GIF. The GPU scales every image and a worker
//! compresses only the pixels that changed.
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::{
        atomic::Ordering::Relaxed,
        mpsc::{Receiver, TrySendError, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};

use gif::{Encoder, EncodingError, Frame, Repeat};
use windows::Win32::{
    Foundation::WAIT_OBJECT_0,
    System::{
        Power::{ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState},
        Threading::WaitForSingleObject,
    },
};

use super::{RECONNECT_INTERVAL, START_TIMEOUT, Shared, Target, desktop::Desktop};
use crate::settings::RecordingSettings;

/// Images that wait for the compressor. The next ones are skipped.
const QUEUE: usize = 4;
/// Speed of the color search, from 1 to 30. Low values cannot follow the screen.
const COLOR_SEARCH_SPEED: i32 = 20;

/// Opaque RGBA pixels with their time from the start.
type Image = (Vec<u8>, Duration);

pub(super) fn record(
    shared: &Shared,
    target: Target,
    settings: RecordingSettings,
    path: &Path,
) -> Result<(), String> {
    let describe = |error| format!("No se pudo preparar la grabación de la pantalla: {error}");
    let mut desktop =
        Desktop::open(target.monitor, target.region, settings.cursor).map_err(describe)?;
    let deadline = Instant::now() + START_TIMEOUT;
    while !desktop.is_ready() {
        let connected = desktop.is_connected()
            || match desktop.connect(|area| settings.gif_size(area)) {
                Ok(()) => true,
                Err(error) if Instant::now() >= deadline => return Err(describe(error)),
                Err(_) => {
                    thread::sleep(Duration::from_millis(25));
                    false
                }
            };
        if connected {
            let _ = desktop.poll(50);
        }
        if Instant::now() >= deadline && !desktop.is_ready() {
            return Err("Windows no entregó ninguna imagen de la pantalla.".into());
        }
    }
    let size = settings.gif_size(desktop.area_size());
    let file = File::create(path).map_err(|error| format!("No se pudo crear el GIF: {error}"))?;
    unsafe {
        let _ = SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
    }
    let (images, queue) = sync_channel(QUEUE);
    let (captured, written) = thread::scope(|scope| {
        let writer = scope.spawn(move || write(BufWriter::new(file), size, queue));
        let captured = capture(shared, &mut desktop, size, |image| images.try_send(image));
        // An empty image closes the clip and gives the last one its duration.
        if let Ok(end) = captured {
            let _ = images.send((Vec::new(), end));
        }
        drop(images);
        (captured, writer.join())
    });
    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    written
        .map_err(|_| "La grabación se interrumpió.".to_owned())?
        .map_err(|error| format!("No se pudo guardar el GIF: {error}"))?;
    captured
        .map(|_| ())
        .map_err(|error| format!("La grabación se detuvo: {error}"))
}

/// Returns the length of the clip.
fn capture(
    shared: &Shared,
    desktop: &mut Desktop,
    size: (u32, u32),
    mut send: impl FnMut(Image) -> Result<(), TrySendError<Image>>,
) -> windows::core::Result<Duration> {
    let interval = Duration::from_secs(1) / RecordingSettings::GIF_FPS;
    let origin = Instant::now();
    let mut next = Duration::ZERO;
    let mut reconnect_at = origin;
    let mut unsent = true;
    loop {
        if !desktop.is_connected() && reconnect_at <= Instant::now() {
            reconnect_at = Instant::now() + RECONNECT_INTERVAL;
            // The lock screen and UAC refuse access until they close.
            let _ = desktop.connect(|_| size);
        }
        let _ = desktop.poll(0);
        if desktop.is_ready() && (unsent || desktop.changed()) {
            let time = origin.elapsed();
            match send((desktop.read(size)?, time)) {
                Ok(()) => {
                    unsent = false;
                    shared.frames.fetch_add(1, Relaxed);
                }
                // The last image of a movement has to arrive, even if it is late.
                Err(TrySendError::Full(_)) => {
                    unsent = true;
                    shared.skipped.fetch_add(1, Relaxed);
                }
                // The writer reports its own error.
                Err(TrySendError::Disconnected(_)) => return Ok(time),
            }
        }
        let elapsed = origin.elapsed();
        if elapsed >= RecordingSettings::GIF_LIMIT {
            return Ok(elapsed);
        }
        next = (next + interval).max(elapsed);
        let wait = (next - elapsed).as_millis() as u32;
        if unsafe { WaitForSingleObject(shared.stop.0, wait) } == WAIT_OBJECT_0 {
            return Ok(origin.elapsed());
        }
    }
}

fn write(
    output: impl Write,
    (width, height): (u32, u32),
    images: Receiver<Image>,
) -> Result<(), EncodingError> {
    // `gif_size` keeps both sides far below the limit of the format.
    let mut encoder = Encoder::new(output, width as u16, height as u16, &[])?;
    encoder.set_repeat(Repeat::Infinite)?;
    let mut last: Vec<u8> = Vec::new();
    let mut held: Option<(Frame<'static>, u64)> = None;
    for (pixels, time) in images {
        let end = pixels.is_empty();
        let frame = if end {
            None
        } else {
            let frame = difference(&last, &pixels, width as usize);
            last = pixels;
            if frame.is_none() {
                continue;
            }
            frame
        };
        let time = time.as_millis() as u64 / 10;
        if let Some((mut previous, since)) = held.take() {
            // Browsers slow down frames of less than two hundredths.
            previous.delay = (time.saturating_sub(since)).clamp(2, u16::MAX.into()) as u16;
            encoder.write_frame(&previous)?;
        }
        held = frame.map(|frame| (frame, time));
    }
    // Only after a failed capture: the last image has no known duration.
    if let Some((mut frame, _)) = held {
        frame.delay = 100 / RecordingSettings::GIF_FPS as u16;
        encoder.write_frame(&frame)?;
    }
    encoder.into_inner()?.flush()?;
    Ok(())
}

/// The rectangle that changed, where equal pixels are transparent.
fn difference(last: &[u8], pixels: &[u8], width: usize) -> Option<Frame<'static>> {
    let height = pixels.len() / 4 / width;
    let (mut left, mut right, mut top, mut bottom) = (width, 0, height, 0);
    let stride = width * 4;
    let same = |at: usize| last.get(at..at + 4) == Some(&pixels[at..at + 4]);
    for (y, row) in pixels.chunks_exact(stride).enumerate() {
        if last.get(y * stride..(y + 1) * stride) == Some(row) {
            continue;
        }
        (top, bottom) = (top.min(y), y + 1);
        let start = y * stride;
        if let Some(x) = (0..width).find(|x| !same(start + x * 4)) {
            left = left.min(x);
        }
        if let Some(x) = (0..width).rfind(|x| !same(start + x * 4)) {
            right = right.max(x + 1);
        }
    }
    if left >= right {
        return None;
    }
    let mut changed = Vec::with_capacity((right - left) * (bottom - top) * 4);
    for y in top..bottom {
        for x in left..right {
            let at = y * stride + x * 4;
            if same(at) {
                changed.extend([0; 4]);
            } else {
                changed.extend(&pixels[at..at + 4]);
            }
        }
    }
    let (columns, rows) = ((right - left) as u16, (bottom - top) as u16);
    let mut frame = Frame::from_rgba_speed(columns, rows, &mut changed, COLOR_SEARCH_SPEED);
    (frame.left, frame.top) = (left as u16, top as u16);
    Some(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(square: usize) -> Vec<u8> {
        (0..32 * 16)
            .flat_map(|at| {
                let (x, y) = (at % 32, at / 32);
                if (square..square + 4).contains(&x) && y < 4 {
                    [250, 20, 20, 255]
                } else {
                    [x as u8 * 4, y as u8 * 4, 60, 255]
                }
            })
            .collect()
    }

    #[test]
    fn clips_keep_their_timing_and_store_only_the_changes() {
        let (send, images) = sync_channel(8);
        for (pixels, time) in [
            (picture(0), 0),
            (picture(0), 100),
            (picture(8), 250),
            (Vec::new(), 1250),
        ] {
            send.send((pixels, Duration::from_millis(time))).unwrap();
        }
        drop(send);
        let mut bytes = Vec::new();
        write(&mut bytes, (32, 16), images).unwrap();

        let mut options = gif::DecodeOptions::new();
        options.set_color_output(gif::ColorOutput::RGBA);
        let mut decoder = options.read_info(bytes.as_slice()).unwrap();
        let first = decoder.read_next_frame().unwrap().unwrap().clone();
        let second = decoder.read_next_frame().unwrap().unwrap().clone();
        assert!(decoder.read_next_frame().unwrap().is_none());
        assert_eq!((first.width, first.height, first.delay), (32, 16, 25));
        assert_eq!((second.width, second.height, second.delay), (12, 4, 100));
        let mut shown = first.buffer.to_vec();
        for (at, pixel) in second.buffer.as_chunks::<4>().0.iter().enumerate() {
            if pixel[3] != 0 {
                let target = (at / 12 * 32 + at % 12) * 4;
                shown[target..target + 4].copy_from_slice(pixel);
            }
        }
        // The palette is approximate, but no pixel of the old square can stay.
        let total: usize = shown
            .iter()
            .zip(picture(8))
            .map(|(&shown, wanted)| usize::from(shown.abs_diff(wanted)))
            .sum();
        assert!(total / shown.len() <= 8, "{}", total / shown.len());
        assert!(shown[0] < 100 && shown[8 * 4] > 200);
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn the_desktop_becomes_a_clip() {
        use windows::Win32::{
            Foundation::{HWND, POINT},
            Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
        };
        let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        let path = std::env::temp_dir().join(format!("kgen-clip-{}.gif", std::process::id()));
        let settings = RecordingSettings {
            gif: true,
            ..RecordingSettings::load()
        };
        let target = Target {
            monitor,
            region: None,
        };
        let recording =
            super::super::Recording::start(target, settings, path.clone(), HWND::default(), 0)
                .unwrap();
        thread::sleep(Duration::from_secs(2));
        recording.finish().unwrap();
        let clip = image::open(&path).unwrap().to_rgb8();
        let bright = clip.pixels().filter(|pixel| pixel.0 != [0; 3]).count();
        std::fs::remove_file(&path).unwrap();
        assert!(clip.width().max(clip.height()) <= 960);
        assert!(bright > 0);
    }
}

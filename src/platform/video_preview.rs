//! A separate, on-demand Media Foundation reader for timeline thumbnails.
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::{
            Com::{
                COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
                StructuredStorage::{
                    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
                },
            },
            Variant::VT_I8,
        },
    },
    core::{GUID, PCWSTR, Result},
};

pub struct Frame {
    pub position_ms: i64,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

pub fn quantized_position_ms(position_ms: i64) -> i64 {
    (position_ms.max(0) / 1000) * 1000
}

struct Completion {
    id: u64,
    position_ms: i64,
    frame: Option<Frame>,
}

pub struct Preview {
    wake: SyncSender<()>,
    pending: Arc<Mutex<Option<(u64, i64)>>>,
    sequence: Arc<AtomicU64>,
    result: Arc<Mutex<Option<Completion>>>,
    decoding: bool,
    requested: Option<(u64, i64)>,
    retry_after: Option<(i64, Instant)>,
}

impl Preview {
    pub fn new(path: PathBuf) -> std::io::Result<Self> {
        let (wake, receiver) = mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(None));
        let sequence = Arc::new(AtomicU64::new(0));
        let result = Arc::new(Mutex::new(None));
        let (requests, latest, output) = (pending.clone(), sequence.clone(), result.clone());
        let worker_path = path;
        thread::Builder::new()
            .name("video-preview".into())
            .spawn(move || {
                let Ok(()) = receiver.recv() else { return };
                // Media Foundation and its COM objects live exclusively on this worker.
                if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_err() {
                    return;
                }
                if unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.is_err() {
                    unsafe { CoUninitialize() };
                    return;
                }
                let mut reader = None;
                loop {
                    let request = requests.lock().unwrap_or_else(|e| e.into_inner()).take();
                    if let Some((id, position)) = request {
                        if reader.is_none() {
                            reader = Reader::open(&worker_path)
                                .inspect_err(|error| eprintln!("Opening timeline preview: {error}"))
                                .ok();
                        }
                        let frame_result = reader
                            .as_ref()
                            .map(|reader| reader.frame(position, id, &latest));
                        let frame = match frame_result {
                            Some(Ok(frame)) => frame,
                            Some(Err(error)) => {
                                eprintln!("Decoding timeline preview: {error}");
                                reader = None;
                                None
                            }
                            None => None,
                        };
                        if latest.load(Ordering::Acquire) == id {
                            *output.lock().unwrap_or_else(|e| e.into_inner()) = Some(Completion {
                                id,
                                position_ms: position,
                                frame,
                            });
                        }
                    }
                    if receiver.recv().is_err() {
                        break;
                    }
                }
                drop(reader);
                let _ = unsafe { MFShutdown() };
                unsafe { CoUninitialize() };
            })?;
        Ok(Self {
            wake,
            pending,
            sequence,
            result,
            decoding: false,
            requested: None,
            retry_after: None,
        })
    }

    pub fn request(&mut self, position_ms: i64) {
        // The panel samples the newest pointer position on every tick. Let one
        // decode finish instead of restarting it on every mouse move.
        if self.decoding {
            return;
        }
        let position = quantized_position_ms(position_ms);
        if self
            .requested
            .is_some_and(|(_, requested)| requested == position)
        {
            return;
        }
        let now = Instant::now();
        if self
            .retry_after
            .is_some_and(|(failed, deadline)| failed == position && now < deadline)
        {
            return;
        }
        self.retry_after = None;
        let id = self.sequence.fetch_add(1, Ordering::AcqRel) + 1;
        self.decoding = true;
        self.requested = Some((id, position));
        *self.pending.lock().unwrap_or_else(|e| e.into_inner()) = Some((id, position));
        let _ = self.wake.try_send(());
    }

    pub fn leave(&mut self) {
        if self.requested.take().is_some() {
            self.sequence.fetch_add(1, Ordering::AcqRel);
            self.decoding = false;
        }
    }

    pub fn take(&mut self) -> Option<Frame> {
        let Completion {
            id,
            position_ms,
            frame,
        } = self
            .result
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()?;
        if self.requested != Some((id, position_ms)) {
            return None;
        }
        self.decoding = false;
        if frame.is_none() {
            self.requested = None;
            self.retry_after = Some((position_ms, Instant::now() + Duration::from_secs(1)));
        }
        frame
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.sequence.fetch_add(1, Ordering::AcqRel);
    }
}

struct Reader {
    source: IMFSourceReader,
    width: u32,
    height: u32,
    stride: i32,
}

impl Reader {
    fn open(path: &std::path::Path) -> Result<Self> {
        Self::with_scaling(path, true).or_else(|_| Self::with_scaling(path, false))
    }

    fn with_scaling(path: &std::path::Path, resize: bool) -> Result<Self> {
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 1)?;
            let attrs = attrs.ok_or_else(windows::core::Error::from_thread)?;
            let processing = if resize {
                MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING
            } else {
                MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING
            };
            attrs.SetUINT32(&processing, 1)?;
            let mut path = super::explorer::shell_path_units(path);
            path.push(0);
            let source = MFCreateSourceReaderFromURL(PCWSTR(path.as_ptr()), &attrs)?;
            let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            source.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            source.SetStreamSelection(video, true)?;
            let format = MFCreateMediaType()?;
            format.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            format.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            if resize {
                // Scale in the decoder pipeline instead of copying a full RGB frame per sample.
                let native = source.GetNativeMediaType(video, 0)?;
                let size = native.GetUINT64(&MF_MT_FRAME_SIZE)?;
                let (w, h) = (size >> 32, size & 0xffff_ffff);
                if w > 0 && h > 0 {
                    let scale = (192.0 / w as f64).min(108.0 / h as f64);
                    let even = |v: u64| ((v as f64 * scale).round() as u64).max(2) & !1;
                    format.SetUINT64(&MF_MT_FRAME_SIZE, (even(w) << 32) | even(h))?;
                }
            }
            source.SetCurrentMediaType(video, None, &format)?;
            let actual = source.GetCurrentMediaType(video)?;
            let size = actual.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (width, height) = ((size >> 32) as u32, size as u32);
            let stride = actual
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map_or(width.saturating_mul(4) as i32, |v| v as i32);
            if width == 0
                || height == 0
                || width > 8192
                || height > 8192
                || u64::from(stride.unsigned_abs()) * u64::from(height) > 64 * 1024 * 1024
                || stride.unsigned_abs() < width.saturating_mul(4)
            {
                return Err(windows::core::Error::from_thread());
            }
            Ok(Self {
                source,
                width,
                height,
                stride,
            })
        }
    }

    fn frame(&self, ms: i64, id: u64, latest: &AtomicU64) -> Result<Option<Frame>> {
        unsafe {
            let position = PROPVARIANT {
                Anonymous: PROPVARIANT_0 {
                    Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                        vt: VT_I8,
                        Anonymous: PROPVARIANT_0_0_0 {
                            hVal: ms.saturating_mul(10_000),
                        },
                        ..Default::default()
                    }),
                },
            };
            self.source.SetCurrentPosition(&GUID::zeroed(), &position)?;
            // Long GOPs can require hundreds of frames after a seek (e.g. 16 s at 60 fps).
            // New pointer positions still cancel the old request after each sample.
            let deadline = Instant::now() + Duration::from_secs(4);
            let video = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
            for _ in 0..1200 {
                if latest.load(Ordering::Acquire) != id || Instant::now() >= deadline {
                    return Ok(None);
                }
                let (mut flags, mut timestamp, mut sample) = (0, 0, None);
                self.source.ReadSample(
                    video,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut timestamp),
                    Some(&mut sample),
                )?;
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
                if timestamp < ms.saturating_mul(10_000) {
                    continue;
                }
                let Some(sample) = sample else { continue };
                let buffer = sample.ConvertToContiguousBuffer()?;
                let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut ptr, None, Some(&mut len))?;
                let stride = self.stride.unsigned_abs() as usize;
                let needed = stride * self.height as usize;
                let pixels = if !ptr.is_null() && len as usize >= needed {
                    let source = std::slice::from_raw_parts(ptr, needed);
                    let mut pixels = vec![0; self.width as usize * self.height as usize * 4];
                    for y in 0..self.height as usize {
                        let source_y = if self.stride < 0 {
                            self.height as usize - 1 - y
                        } else {
                            y
                        };
                        let row = self.width as usize * 4;
                        pixels[y * row..(y + 1) * row]
                            .copy_from_slice(&source[source_y * stride..source_y * stride + row]);
                    }
                    for pixel in pixels.as_chunks_mut::<4>().0 {
                        pixel[3] = 255;
                    }
                    Some(pixels)
                } else {
                    None
                };
                buffer.Unlock()?;
                let Some(pixels) = pixels else {
                    return Ok(None);
                };
                let Some(image) = image::RgbaImage::from_raw(self.width, self.height, pixels)
                else {
                    return Ok(None);
                };
                let image = image::imageops::thumbnail(&image, 192, 108);
                return Ok(Some(Frame {
                    position_ms: ms,
                    width: image.width(),
                    height: image.height(),
                    pixels: image.into_raw(),
                }));
            }
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_timestamps_are_quantized_to_the_requested_second() {
        assert_eq!(quantized_position_ms(16_900), 16_000);
        assert_eq!(quantized_position_ms(999), 0);
        assert_eq!(quantized_position_ms(-1), 0);
    }

    #[test]
    #[ignore = "requires KGEN_VIDEO_PREVIEW_TEST_PATH to point to a supported video"]
    fn decodes_a_thumbnail_for_the_requested_timeline_position() {
        let path = std::env::var_os("KGEN_VIDEO_PREVIEW_TEST_PATH")
            .map(PathBuf::from)
            .expect("set KGEN_VIDEO_PREVIEW_TEST_PATH to a supported video");
        let mut preview = Preview::new(
            path.canonicalize()
                .expect("resolve the test video as the viewer does"),
        )
        .expect("start video preview worker");
        preview.request(10_000);
        // Rapid motion must not cancel the only in-flight thumbnail.
        preview.request(20_000);

        let deadline = Instant::now() + Duration::from_secs(12);
        while Instant::now() < deadline {
            if let Some(frame) = preview.take() {
                assert!(frame.width > 0);
                assert!(frame.height > 0);
                assert_eq!(frame.position_ms, 10_000);
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        panic!("the preview worker did not decode a frame within 12 seconds");
    }
}

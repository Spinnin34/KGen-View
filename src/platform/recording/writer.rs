//! MP4 output. Media Foundation picks the hardware encoder of the same adapter
//! that duplicates the desktop, so frames never leave the GPU.
use std::path::Path;

use windows::{
    Win32::{
        Graphics::Direct3D11::{D3D11_BIND_RENDER_TARGET, ID3D11Device, ID3D11Texture2D},
        Media::MediaFoundation::*,
        System::Com::CoTaskMemFree,
    },
    core::{Error, GUID, HSTRING, Interface, Result},
};

pub(super) const SAMPLE_RATE: u32 = 48_000;
pub(super) const CHANNELS: usize = 2;
const AAC_BYTES_PER_SECOND: u32 = 24_000;
const MAX_QUEUED_FRAMES: u32 = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Format {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub quality: usize,
    pub hevc: bool,
}

/// Whether Windows offers a hardware encoder for the codec. Without one the
/// processor compresses every frame, which competes with a game for the CPU.
pub(super) fn has_hardware_encoder(hevc: bool) -> bool {
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: if hevc {
            MFVideoFormat_HEVC
        } else {
            MFVideoFormat_H264
        },
    };
    let mut found = std::ptr::null_mut();
    let mut count = 0u32;
    unsafe {
        let listed = MFTEnumEx(
            MFT_CATEGORY_VIDEO_ENCODER,
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
            None,
            Some(&output),
            &mut found,
            &mut count,
        );
        if !found.is_null() {
            // The array and every activation object belong to the caller.
            for activate in std::slice::from_raw_parts_mut(found, count as usize) {
                drop(activate.take());
            }
            CoTaskMemFree(Some(found.cast_const().cast()));
        }
        // An unanswered query keeps the requested settings.
        listed.is_err() || count > 0
    }
}

/// Thread-safe for `WriteSample`: the sink writer locks every stream itself.
#[derive(Clone)]
pub(super) struct Sink(IMFSinkWriter);
unsafe impl Send for Sink {}

/// Shares the capture device with the encoder.
#[derive(Clone)]
pub(super) struct Gpu(IMFDXGIDeviceManager);
// The manager and the protected device behind it are free-threaded.
unsafe impl Send for Gpu {}

impl Gpu {
    pub(super) fn new(device: &ID3D11Device) -> Result<Self> {
        unsafe {
            let mut token = 0;
            let mut manager = None;
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager: IMFDXGIDeviceManager = manager.ok_or_else(Error::empty)?;
            manager.ResetDevice(device, token)?;
            Ok(Self(manager))
        }
    }
}

/// Reuses a bounded number of encoder textures.
pub(super) struct FramePool {
    frames: IMFVideoSampleAllocatorEx,
    _gpu: Gpu,
}

pub(super) struct Writer {
    sink: Sink,
    format: Format,
}

const VIDEO_STREAM: u32 = 0;
const AUDIO_STREAM: u32 = 1;

fn pair(high: u32, low: u32) -> u64 {
    u64::from(high) << 32 | u64::from(low)
}

fn attributes(capacity: u32) -> Result<IMFAttributes> {
    let mut attributes = None;
    unsafe { MFCreateAttributes(&mut attributes, capacity)? };
    attributes.ok_or_else(Error::empty)
}

fn video_type(format: &Format, subtype: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(format.width, format.height))?;
        kind.SetUINT64(&MF_MT_FRAME_RATE, pair(format.fps, 1))?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(kind)
    }
}

fn audio_type(subtype: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        kind.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        kind.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, SAMPLE_RATE)?;
        kind.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
        Ok(kind)
    }
}

impl FramePool {
    pub(super) fn new(gpu: &Gpu, format: &Format, limit: u32) -> Result<Self> {
        unsafe {
            let mut raw = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut raw)?;
            let frames = IMFVideoSampleAllocatorEx::from_raw(raw);
            frames.SetDirectXManager(&gpu.0)?;
            let usage = attributes(1)?;
            usage.SetUINT32(&MF_SA_D3D11_BINDFLAGS, D3D11_BIND_RENDER_TARGET.0 as u32)?;
            let input = video_type(format, &MFVideoFormat_NV12)?;
            frames.InitializeSampleAllocatorEx(1, limit, &usage, &input)?;
            Ok(Self {
                frames,
                _gpu: gpu.clone(),
            })
        }
    }

    pub(super) fn steady(gpu: &Gpu, format: &Format) -> Result<Self> {
        Self::new(gpu, format, MAX_QUEUED_FRAMES)
    }

    /// Returns no frame while the encoder still owns the whole pool.
    pub(super) fn frame(&self) -> Result<Option<Frame>> {
        let sample = match unsafe { self.frames.AllocateSample() } {
            Ok(sample) => sample,
            Err(error) if error.code() == MF_E_SAMPLEALLOCATOR_EMPTY => return Ok(None),
            Err(error) => return Err(error),
        };
        unsafe {
            let buffer = sample.GetBufferByIndex(0)?;
            // The sink writer rejects the empty length of a new GPU buffer.
            buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
            let buffer: IMFDXGIBuffer = buffer.cast()?;
            let mut raw = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            Ok(Some(Frame {
                texture: ID3D11Texture2D::from_raw(raw),
                slice: buffer.GetSubresourceIndex()?,
                sample,
            }))
        }
    }
}

impl Writer {
    /// Tries the requested encoder first and ends with the most compatible one.
    pub(super) fn open(path: &Path, gpu: &Gpu, wanted: Format) -> Result<Self> {
        let h264 = Format {
            hevc: false,
            ..wanted
        };
        let mut attempts = vec![
            (h264, true, true),
            (h264, true, false),
            (h264, false, false),
        ];
        if wanted.hevc {
            attempts.insert(0, (wanted, true, true));
        }
        let mut failure = Error::empty();
        for (format, hardware, tuned) in attempts {
            match Self::connect(path, gpu, format, hardware, tuned) {
                Ok(writer) => return Ok(writer),
                Err(error) => {
                    eprintln!(
                        "KGen View could not use an encoder (HEVC: {}, hardware: {hardware}): {error}",
                        format.hevc
                    );
                    failure = error;
                }
            }
        }
        Err(failure)
    }

    fn connect(
        path: &Path,
        gpu: &Gpu,
        format: Format,
        hardware: bool,
        tuned: bool,
    ) -> Result<Self> {
        unsafe {
            let options = attributes(4)?;
            options.SetUINT32(
                &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
                u32::from(hardware),
            )?;
            options.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, &gpu.0)?;
            // The bounded frame pool limits the queue. Throttling would block the
            // capture thread whenever one stream runs ahead of the other.
            options.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
            let sink = MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &options)?;

            let codec = if format.hevc {
                &MFVideoFormat_HEVC
            } else {
                &MFVideoFormat_H264
            };
            let bitrate = crate::settings::RecordingSettings::encoder_bitrate(
                format.quality,
                format.fps,
                format.hevc,
                format.width,
                format.height,
            );
            let output = video_type(&format, codec)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, bitrate)?;
            if !format.hevc {
                output.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
            }
            let video = sink.AddStream(&output)?;
            let input = video_type(&format, &MFVideoFormat_NV12)?;
            let tuning = attributes(4)?;
            tuning.SetUINT32(&CODECAPI_AVEncMPVGOPSize, format.fps * 2)?;
            tuning.SetUINT32(
                &CODECAPI_AVEncCommonRateControlMode,
                eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32,
            )?;
            tuning.SetUINT32(&CODECAPI_AVEncCommonMeanBitRate, bitrate)?;
            tuning.SetUINT32(&CODECAPI_AVEncCommonMaxBitRate, bitrate.saturating_mul(2))?;
            sink.SetInputMediaType(video, &input, tuned.then_some(&tuning))?;

            let encoded = audio_type(&MFAudioFormat_AAC)?;
            encoded.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AAC_BYTES_PER_SECOND)?;
            let audio = sink.AddStream(&encoded)?;
            let pcm = audio_type(&MFAudioFormat_PCM)?;
            let block = CHANNELS as u32 * 2;
            pcm.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block)?;
            pcm.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, SAMPLE_RATE * block)?;
            sink.SetInputMediaType(audio, &pcm, None)?;
            debug_assert_eq!((video, audio), (VIDEO_STREAM, AUDIO_STREAM));

            sink.BeginWriting()?;
            Ok(Self {
                sink: Sink(sink),
                format,
            })
        }
    }

    pub(super) fn sink(&self) -> Sink {
        self.sink.clone()
    }

    pub(super) fn write(&self, frame: Frame, index: u64, end: u64) -> Result<()> {
        let at = |index: u64| (index * 10_000_000 / u64::from(self.format.fps)) as i64;
        unsafe {
            frame.sample.SetSampleTime(at(index))?;
            frame.sample.SetSampleDuration(at(end) - at(index))?;
            self.sink.0.WriteSample(VIDEO_STREAM, &frame.sample)
        }
    }

    pub(super) fn finish(self) -> Result<()> {
        unsafe { self.sink.0.Finalize() }
    }
}

pub(super) struct Frame {
    pub texture: ID3D11Texture2D,
    pub slice: u32,
    sample: IMFSample,
}

impl Sink {
    /// Writes interleaved stereo samples that start at `position` (in frames).
    pub(super) fn write_audio(&self, samples: &[i16], position: i64) -> Result<()> {
        let bytes = size_of_val(samples);
        let time = |frames: i64| frames * 10_000_000 / i64::from(SAMPLE_RATE);
        let frames = (samples.len() / CHANNELS) as i64;
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(samples.as_ptr().cast::<u8>(), data, bytes);
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time(position))?;
            sample.SetSampleDuration(time(position + frames) - time(position))?;
            self.0.WriteSample(AUDIO_STREAM, &sample)
        }
    }
}

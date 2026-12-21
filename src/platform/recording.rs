//! Hardware-accelerated screen recorder. It runs only between start and stop;
//! nothing here stays resident while no video is being recorded.
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WAIT_OBJECT_0, WPARAM},
        Graphics::Gdi::HMONITOR,
        Media::MediaFoundation::{MF_VERSION, MFSTARTUP_LITE, MFShutdown, MFStartup},
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
            Power::{
                ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
            },
            Threading::{
                AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW,
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW,
                GetCurrentThread, INFINITE, SetEvent, SetThreadInformation, SetThreadPriority,
                SetWaitableTimer, THREAD_POWER_THROTTLING_CURRENT_VERSION,
                THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
                THREAD_PRIORITY_HIGHEST, TIMER_ALL_ACCESS, ThreadPowerThrottling,
                WaitForMultipleObjects,
            },
        },
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
    core::{PCWSTR, Result as WinResult, w},
};

use crate::settings::RecordingSettings;

mod animation;
mod audio;
mod desktop;
mod writer;

use desktop::Desktop;
use writer::{Format, Frame, FramePool, Gpu, Sink, Writer};

/// Posted to the host when the recording in `wParam` has closed its file.
pub(crate) const WM_RECORDING_FINISHED: u32 = WM_APP + 76;

const RECONNECT_INTERVAL: Duration = Duration::from_millis(200);
const START_TIMEOUT: Duration = Duration::from_secs(3);

/// Desktop rectangle that a region covers in the video.
pub(crate) fn recorded_area(monitor: RECT, region: Option<RECT>) -> RECT {
    let area = desktop::fit_area(monitor, region);
    RECT {
        left: monitor.left + area.left,
        top: monitor.top + area.top,
        right: monitor.left + area.right,
        bottom: monitor.top + area.bottom,
    }
}

struct KernelHandle(HANDLE);
unsafe impl Send for KernelHandle {}
unsafe impl Sync for KernelHandle {}

impl Drop for KernelHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// Keeps a recording thread on time while a game takes the foreground.
///
/// KGen View is a background process during a game, so Windows 11 may run its
/// threads on efficiency cores at a low clock (EcoQoS) and the video stutters.
/// Multimedia scheduling gives these short, periodic threads their slot at the
/// right moment without taking more processor time from the game.
struct ThreadBoost(Option<HANDLE>);

impl ThreadBoost {
    fn new(task: PCWSTR) -> Self {
        let throttling = THREAD_POWER_THROTTLING_STATE {
            Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: 0,
        };
        unsafe {
            // Only Windows 10 1709 and later know this class; older ones ignore it.
            let _ = SetThreadInformation(
                GetCurrentThread(),
                ThreadPowerThrottling,
                (&raw const throttling).cast(),
                size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
            );
            let mut index = 0;
            let scheduled = AvSetMmThreadCharacteristicsW(task, &mut index).ok();
            if scheduled.is_none() {
                // Without the multimedia service, keep the previous fixed priority.
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            }
            Self(scheduled)
        }
    }
}

impl Drop for ThreadBoost {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            let _ = unsafe { AvRevertMmThreadCharacteristics(handle) };
        }
    }
}

/// State shared by the interface, the video thread and the audio thread.
pub(crate) struct Shared {
    stop: KernelHandle,
    microphone: AtomicBool,
    system: AtomicBool,
    microphone_available: AtomicBool,
    /// Time of the last video frame, or 0 while recording.
    ended: AtomicI64,
    frames: AtomicU64,
    skipped: AtomicU64,
}

impl Shared {
    fn wants(&self, microphone: bool) -> bool {
        if microphone {
            self.microphone.load(Relaxed)
        } else {
            self.system.load(Relaxed)
        }
    }

    fn ended_at(&self) -> Option<i64> {
        Some(self.ended.load(Relaxed)).filter(|time| *time != 0)
    }

    fn report_microphone(&self, available: bool) {
        self.microphone_available.store(available, Relaxed);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Target {
    pub monitor: HMONITOR,
    /// Desktop coordinates. The whole monitor when absent.
    pub region: Option<RECT>,
}
unsafe impl Send for Target {}

pub(crate) struct Recording {
    shared: Arc<Shared>,
    thread: JoinHandle<Result<PathBuf, String>>,
}

impl Recording {
    /// Returns at once. `host` receives `WM_RECORDING_FINISHED` with `id`.
    pub(crate) fn start(
        target: Target,
        settings: RecordingSettings,
        path: PathBuf,
        host: HWND,
        id: usize,
    ) -> Result<Self, String> {
        let stop = unsafe { CreateEventW(None, true, false, None) }.map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared {
            stop: KernelHandle(stop),
            microphone: AtomicBool::new(settings.microphone),
            system: AtomicBool::new(settings.system_audio),
            microphone_available: AtomicBool::new(true),
            ended: AtomicI64::new(0),
            frames: AtomicU64::new(0),
            skipped: AtomicU64::new(0),
        });
        let worker = shared.clone();
        let host = host.0 as usize;
        let thread = thread::Builder::new()
            .name("screen-recording".into())
            .spawn(move || {
                let result = run(&worker, target, settings, &path);
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(host as *mut _)),
                        WM_RECORDING_FINISHED,
                        WPARAM(id),
                        LPARAM(0),
                    );
                }
                result.map(|()| path)
            })
            .map_err(|error| format!("No se pudo iniciar la grabación: {error}"))?;
        Ok(Self { shared, thread })
    }

    pub(crate) fn stop(&self) {
        let _ = unsafe { SetEvent(self.shared.stop.0) };
    }

    pub(crate) fn set_microphone(&self, enabled: bool) {
        self.shared.microphone.store(enabled, Relaxed);
    }

    pub(crate) fn set_system_audio(&self, enabled: bool) {
        self.shared.system.store(enabled, Relaxed);
    }

    /// False when Windows has no microphone or denies access to it.
    pub(crate) fn microphone_available(&self) -> bool {
        self.shared.microphone_available.load(Relaxed)
    }

    /// Waits until the file is complete.
    pub(crate) fn finish(self) -> Result<PathBuf, String> {
        self.stop();
        self.thread
            .join()
            .unwrap_or_else(|_| Err("La grabación se interrumpió.".into()))
    }
}

/// Keeps Media Foundation and COM alive for the worker, also on early returns.
struct Runtime;

impl Runtime {
    fn start() -> WinResult<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_LITE) {
                CoUninitialize();
                return Err(error);
            }
        }
        Ok(Self)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

fn run(
    shared: &Arc<Shared>,
    target: Target,
    settings: RecordingSettings,
    path: &Path,
) -> Result<(), String> {
    let result = (|| {
        let _runtime = Runtime::start()
            .map_err(|error| format!("No se pudo iniciar Media Foundation para grabar: {error}"))?;
        if settings.gif {
            animation::record(shared, target, settings, path)
        } else {
            record(shared, target, settings, path)
        }
    })();
    // Without a single frame there is no video to keep.
    if shared.frames.load(Relaxed) == 0 {
        let _ = fs::remove_file(path);
    }
    result
}

fn record(
    shared: &Arc<Shared>,
    target: Target,
    settings: RecordingSettings,
    path: &Path,
) -> Result<(), String> {
    let probe = std::env::var_os("KGEN_RECORDING_TIMINGS").map(|_| Instant::now());
    let mark = |stage: &str| {
        if let Some(begin) = probe {
            eprintln!("{stage}: {:.1} ms", begin.elapsed().as_secs_f64() * 1000.0);
        }
    };
    let describe = |error| format!("No se pudo preparar la grabación de la pantalla: {error}");
    let settings = RecordingSettings {
        hevc: settings.hevc && writer::has_hardware_encoder(true),
        ..settings
    };
    let hardware = settings.hevc || writer::has_hardware_encoder(false);
    let settings = if hardware {
        settings
    } else {
        eprintln!("KGen View found no hardware encoder and records a lighter video.");
        settings.for_software_encoder()
    };
    mark("encoder check");
    let mut desktop =
        Desktop::open(target.monitor, target.region, settings.cursor).map_err(describe)?;
    mark("device");
    // A recording that is still closing can hold the monitor for a moment.
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match desktop.connect(|area| settings.output_size(area)) {
            Ok(()) => break,
            Err(error) if Instant::now() >= deadline => return Err(describe(error)),
            Err(_) => thread::sleep(Duration::from_millis(25)),
        }
    }
    mark("duplication");
    let (width, height) = settings.output_size(desktop.area_size());
    let format = Format {
        width,
        height,
        fps: settings.fps,
        quality: settings.quality,
        hevc: settings.hevc,
    };
    let gpu = Gpu::new(desktop.device()).map_err(describe)?;
    // Encoders need up to half a second to start. The recording does not wait
    // for them: frames and sound queue up and reach the file once it is ready.
    let opening = {
        let (path, gpu) = (path.to_owned(), gpu.clone());
        in_background("recording-encoder", move || {
            Writer::open(&path, &gpu, format)
        })?
    };
    while !desktop.is_ready() {
        if desktop.poll(50).is_err() {
            let _ = desktop.connect(|_| (width, height));
        }
        if Instant::now() >= deadline {
            let _ = opening.join();
            return Err("Windows no entregó ninguna imagen de la pantalla.".into());
        }
    }
    mark("first image");

    let boost = ThreadBoost::new(w!("Capture"));
    unsafe {
        let _ = SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
    }
    let origin = audio::now_100ns();
    let (send_sink, sinks) = mpsc::channel();
    let sound = {
        let shared = shared.clone();
        in_background("recording-audio", move || {
            let _boost = ThreadBoost::new(w!("Audio"));
            audio::record(&shared, &sinks, origin)
        })?
    };
    let mut encoder = Encoder::Opening(opening);
    let captured = capture(
        shared,
        &mut desktop,
        &gpu,
        format,
        &mut encoder,
        &send_sink,
        origin,
    );
    mark("stopped");
    // After an error the encoder may still be opening and using the device.
    let _ = encoder.advance(true);
    drop(boost);
    unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    // Free the monitor before the file is closed, so another recording can start.
    drop(desktop);
    drop(send_sink);
    if shared.ended.load(Relaxed) == 0 {
        shared.ended.store(origin.max(1), Relaxed);
    }
    let heard = sound
        .join()
        .map_err(|_| "El audio de la grabación se interrumpió.".to_owned())
        .and_then(|result| result.map_err(|error| error.to_string()));
    let finished = match encoder {
        Encoder::Ready(writer) => writer.finish(),
        _ => Ok(()),
    };
    mark("finished");
    captured.map_err(|error| {
        let kept = if finished.is_ok() && shared.frames.load(Relaxed) > 0 {
            format!("\n\nEl vídeo hasta ese momento está en {}", path.display())
        } else {
            String::new()
        };
        format!("La grabación se detuvo: {error}{kept}")
    })?;
    finished.map_err(|error| format!("No se pudo cerrar el vídeo: {error}"))?;
    heard.map_err(|error| format!("El vídeo se guardó, pero falló el audio: {error}"))
}

fn in_background<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> WinResult<T> + Send + 'static,
) -> Result<JoinHandle<WinResult<T>>, String> {
    thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
            let result = work();
            unsafe { CoUninitialize() };
            result
        })
        .map_err(|error| format!("No se pudo iniciar la grabación: {error}"))
}

enum Encoder {
    Opening(JoinHandle<WinResult<Writer>>),
    Ready(Writer),
    Failed,
}

impl Encoder {
    /// Takes the encoder once it is open, or waits for it.
    fn advance(&mut self, wait: bool) -> WinResult<bool> {
        if !matches!(self, Self::Opening(thread) if wait || thread.is_finished()) {
            return Ok(false);
        }
        if let Self::Opening(thread) = std::mem::replace(self, Self::Failed) {
            let writer = thread
                .join()
                .unwrap_or_else(|_| Err(windows::Win32::Foundation::E_UNEXPECTED.into()))?;
            *self = Self::Ready(writer);
        }
        Ok(true)
    }
}

/// Frames kept while the encoder opens.
struct Backlog {
    pool: FramePool,
    /// Large screens keep fewer frames to bound the memory.
    stride: u64,
}

const BACKLOG_BYTES: u64 = 192 << 20;

/// Pool size and frame interval that cover one second within the memory limit.
fn backlog_plan(width: u32, height: u32, fps: u32) -> (u32, u64) {
    let frame = u64::from(width) * u64::from(height) * 3 / 2;
    let count = (BACKLOG_BYTES / frame.max(1)).clamp(4, u64::from(fps));
    (count as u32, u64::from(fps).div_ceil(count))
}

/// Keep sampling at regular intervals when the GPU or encoder falls behind.
/// Measure missed deadlines in half-second windows, ignoring intentional holds.
struct Cadence {
    fps: u64,
    step: u64,
    since: u64,
    missed: u64,
    clean: u32,
}

impl Cadence {
    fn new(fps: u32) -> Self {
        Self {
            fps: fps.into(),
            step: 1,
            since: 0,
            missed: 0,
            clean: 0,
        }
    }

    fn observe(&mut self, next: u64, missed: u64) {
        self.missed += missed;
        let elapsed = next - self.since;
        if elapsed < self.fps / 2 {
            return;
        }
        if self.missed * 5 >= elapsed {
            self.step = (self.step * 2).min(self.fps / 15);
            self.clean = 0;
        } else if self.missed == 0 {
            self.clean += 1;
            if self.clean == 6 {
                self.step = (self.step / 2).max(1);
                self.clean = 0;
            }
        } else {
            self.clean = 0;
        }
        self.since = next;
        self.missed = 0;
    }
}

fn capture(
    shared: &Shared,
    desktop: &mut Desktop,
    gpu: &Gpu,
    format: Format,
    encoder: &mut Encoder,
    sinks: &mpsc::Sender<Sink>,
    origin: i64,
) -> WinResult<()> {
    let timer = KernelHandle(unsafe {
        CreateWaitableTimerExW(
            None,
            PCWSTR::null(),
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
            TIMER_ALL_ACCESS.0,
        )
        .or_else(|_| CreateWaitableTimerExW(None, PCWSTR::null(), 0, TIMER_ALL_ACCESS.0))?
    });
    let time_of = |index: u64| origin + (index * 10_000_000 / u64::from(format.fps)) as i64;
    let pool = FramePool::steady(gpu, &format)?;
    let (count, stride) = backlog_plan(format.width, format.height, format.fps);
    let mut backlog = Some(Backlog {
        pool: FramePool::new(gpu, &format, count)?,
        stride,
    });
    let mut frames = VecDeque::with_capacity(count as usize);
    let mut cadence = Cadence::new(format.fps);
    let mut index = 0u64;
    let mut reconnect_at = Instant::now();
    loop {
        if encoder.advance(false)? {
            backlog = None;
            if let Encoder::Ready(writer) = &*encoder {
                let _ = sinks.send(writer.sink());
                flush(shared, writer, &mut frames, None)?;
            }
        }
        if !desktop.is_connected() && reconnect_at <= Instant::now() {
            reconnect_at = Instant::now() + RECONNECT_INTERVAL;
            // The lock screen and UAC refuse access until they close.
            let _ = desktop.connect(|_| (format.width, format.height));
        }
        let _ = desktop.poll(0);
        // Keep a short heartbeat on a static desktop. Poll at full speed so
        // motion never waits for the next heartbeat.
        let changed = desktop.changed()
            || frames
                .back()
                .is_none_or(|(_, last)| index - last >= u64::from(format.fps) / 10);
        let mut missed = 0;
        if desktop.is_ready() && changed {
            let source = backlog.as_ref().map_or(&pool, |backlog| &backlog.pool);
            if let Some(frame) = source.frame()? {
                desktop.render(&frame)?;
                frames.push_back((frame, index));
                if let Encoder::Ready(writer) = &*encoder {
                    flush(shared, writer, &mut frames, None)?;
                }
            } else {
                missed = cadence.step;
            }
        }

        let elapsed = (audio::now_100ns() - origin).max(0) as u64;
        let due = (elapsed * u64::from(format.fps) / 10_000_000 + 1).max(index + 1);
        let step = backlog.as_ref().map_or(cadence.step, |b| b.stride);
        let next = index + step;
        missed += due.saturating_sub(next);
        index = due.max(next);
        shared.skipped.fetch_add(missed, Relaxed);
        if backlog.is_none() {
            cadence.observe(index, missed);
        } else {
            cadence.since = index;
        }
        let wait = -(time_of(index) - audio::now_100ns()).max(1);
        let handles = [shared.stop.0, timer.0];
        let signal = unsafe {
            SetWaitableTimer(timer.0, &wait, 0, None, None, false)?;
            WaitForMultipleObjects(&handles, false, INFINITE)
        };
        if signal == WAIT_OBJECT_0 {
            // Stop can interrupt a long stride. Round only to the next
            // nominal frame boundary, not the next scheduled capture.
            let elapsed = (audio::now_100ns() - origin).max(0) as u64;
            let end = (elapsed * u64::from(format.fps))
                .div_ceil(10_000_000)
                .max(due);
            shared.ended.store(time_of(end), Relaxed);
            let opened = encoder.advance(true)?;
            if let Encoder::Ready(writer) = &*encoder {
                if opened {
                    let _ = sinks.send(writer.sink());
                }
                flush(shared, writer, &mut frames, Some(end))?;
            }
            return Ok(());
        }
        if signal.0 != WAIT_OBJECT_0.0 + 1 {
            return Err(windows::core::Error::from_thread());
        }
    }
}

/// Hold the newest sample until its actual duration is known. A missed
/// deadline extends the previous image without shifting the audio.
fn flush(
    shared: &Shared,
    writer: &Writer,
    frames: &mut VecDeque<(Frame, u64)>,
    end: Option<u64>,
) -> WinResult<()> {
    while let Some(until) = frames.get(1).map(|(_, index)| *index).or(end)
        && let Some((frame, index)) = frames.pop_front()
    {
        writer.write(frame, index, until)?;
        shared.frames.fetch_add(1, Relaxed);
    }
    Ok(())
}

/// Developer probe: records the main monitor and reports time, CPU and memory.
pub(crate) fn benchmark(seconds: u64, path: PathBuf) -> Result<(), String> {
    use windows::Win32::{
        Foundation::{FILETIME, POINT},
        Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let cpu_ms = || {
        let mut times = [FILETIME::default(); 4];
        let [created, exited, kernel, user] = &mut times;
        let _ = unsafe { GetProcessTimes(GetCurrentProcess(), created, exited, kernel, user) };
        let value = |time: &FILETIME| {
            (u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)) as f64 / 10_000.0
        };
        value(&times[2]) + value(&times[3])
    };
    let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    let target = Target {
        monitor,
        region: None,
    };
    let recording = Recording::start(target, RecordingSettings::load(), path, HWND::default(), 0)?;
    thread::sleep(Duration::from_secs(1));
    let (cpu, at) = (cpu_ms(), Instant::now());
    thread::sleep(Duration::from_secs(seconds));
    let usage = (cpu_ms() - cpu) / (at.elapsed().as_secs_f64() * 10.0);
    let memory = crate::diagnostics::process_memory_snapshot()?;
    let shared = recording.shared.clone();
    let closing = Instant::now();
    let path = recording.finish()?;
    println!(
        "{{\"frames\":{},\"skipped\":{},\"one_core_cpu_percent\":{usage:.2},\"private_bytes\":{},\"finish_ms\":{:.1},\"microphone\":{},\"path\":{:?}}}",
        shared.frames.load(Relaxed),
        shared.skipped.load(Relaxed),
        memory.private_bytes,
        closing.elapsed().as_secs_f64() * 1000.0,
        shared.microphone_available.load(Relaxed),
        path
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cadence_recovers_gradually_without_exceeding_the_requested_rate() {
        for fps in [30, 60, 120] {
            let mut cadence = Cadence::new(fps);
            let window = u64::from(fps / 2);
            cadence.observe(window, 1);
            assert_eq!(cadence.step, 1);
            for i in 2..=5 {
                cadence.observe(i * window, window / 2);
            }
            assert_eq!(cadence.fps / cadence.step, 15);
            for i in 6..=10 {
                cadence.observe(i * window, 0);
            }
            assert_eq!(cadence.fps / cadence.step, 15);
            cadence.observe(11 * window, 0);
            assert_eq!(cadence.fps / cadence.step, 30);
            for i in 12..=30 {
                cadence.observe(i * window, 0);
            }
            assert_eq!(cadence.step, 1);
        }
    }

    #[test]
    fn startup_backlog_covers_a_second_within_its_memory_limit() {
        assert_eq!(backlog_plan(1280, 720, 60), (60, 1));
        for (width, height, fps) in [(1920, 1080, 60), (3840, 2160, 120), (7680, 4320, 60)] {
            let (count, stride) = backlog_plan(width, height, fps);
            assert!(u64::from(count) * stride >= u64::from(fps));
            assert!(
                u64::from(count) * u64::from(width * height) * 3 / 2 <= BACKLOG_BYTES || count == 4
            );
        }
    }

    /// Covers the lock screen, UAC and resolution changes: the monitor is lost
    /// in the middle of a video that keeps its size.
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn recording_survives_losing_the_monitor() -> Result<(), Box<dyn std::error::Error>> {
        use windows::Win32::{
            Foundation::POINT,
            Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint},
        };
        let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        let path = std::env::temp_dir().join(format!("kgen-recording-{}.mp4", std::process::id()));
        let _runtime = Runtime::start()?;
        let mut desktop = Desktop::open(monitor, None, true)?;
        desktop.connect(|_| (1280, 1280))?;
        let format = Format {
            width: 1280,
            height: 1280,
            fps: 30,
            quality: 1,
            hevc: false,
        };
        let gpu = Gpu::new(desktop.device())?;
        let pool = FramePool::steady(&gpu, &format)?;
        let writer = Writer::open(&path, &gpu, format)?;
        let sink = writer.sink();
        let mut written = 0;
        for index in 0..60u64 {
            if index % 20 == 10 {
                // A second duplication takes the place of the first one, with a
                // canvas whose proportions no longer match the video.
                desktop.forget();
                desktop.connect(|_| (format.width, format.height))?;
            }
            let _ = desktop.poll(20);
            if desktop.is_ready()
                && let Some(frame) = pool.frame()?
            {
                desktop.render(&frame)?;
                writer.write(frame, index, index + 1)?;
                written += 1;
            }
        }
        sink.write_audio(&[0; 96_000 * 2], 0)?;
        drop(sink);
        writer.finish()?;
        let size = fs::metadata(&path)?.len();
        fs::remove_file(&path)?;
        assert!(
            written >= 30 && size > 10_000,
            "{written} frames, {size} bytes"
        );
        Ok(())
    }
}

//! Opt-in local measurements. No file paths, image metadata, or network traffic.
use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

pub(crate) struct ProcessMemorySnapshot {
    pub(crate) private_bytes: usize,
    pub(crate) peak_private_bytes: usize,
    pub(crate) peak_working_set_bytes: usize,
}

pub(crate) fn process_memory_snapshot() -> Result<ProcessMemorySnapshot, String> {
    use windows::Win32::System::{
        ProcessStatus::{
            GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
        },
        Threading::GetCurrentProcess,
    };

    let mut memory = PROCESS_MEMORY_COUNTERS_EX::default();
    memory.cb = std::mem::size_of_val(&memory) as u32;
    unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&mut memory as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(),
            std::mem::size_of_val(&memory) as u32,
        )
    }
    .map_err(|error| error.to_string())?;
    Ok(ProcessMemorySnapshot {
        private_bytes: memory.PrivateUsage,
        peak_private_bytes: memory.PeakPagefileUsage,
        peak_working_set_bytes: memory.PeakWorkingSetSize,
    })
}

pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("KGEN_PERF").is_some_and(|value| value != "0"))
}

/// Writes in another thread: a slow console or file must not change the times.
fn report(line: String) {
    use std::{
        io::Write,
        sync::mpsc::{Sender, channel},
    };
    static LINES: OnceLock<Option<Sender<String>>> = OnceLock::new();
    let lines = LINES.get_or_init(|| {
        let (sender, receiver) = channel::<String>();
        std::thread::Builder::new()
            .name("kgen-perf".into())
            .spawn(move || {
                for line in receiver {
                    let _ = std::io::stderr().write_all(line.as_bytes());
                }
            })
            .ok()
            .map(|_| sender)
    });
    if let Some(lines) = lines {
        let _ = lines.send(line);
    }
}

pub fn elapsed(stage: &str, duration: Duration) {
    if enabled() {
        report(format!(
            "KGEN_PERF stage={stage} ms={:.3} cpu_bytes={} cpu_peak={}\n",
            duration.as_secs_f64() * 1000.0,
            crate::resources::cpu_budget().used(),
            crate::resources::cpu_budget().peak()
        ));
    }
}

pub fn event(name: &str) {
    if enabled() {
        report(format!(
            "KGEN_PERF event={name} cpu_bytes={} cpu_peak={}\n",
            crate::resources::cpu_budget().used(),
            crate::resources::cpu_budget().peak()
        ));
    }
}

pub struct Span {
    stage: &'static str,
    start: Instant,
}
impl Span {
    pub fn new(stage: &'static str) -> Self {
        Self {
            stage,
            start: Instant::now(),
        }
    }
}
impl Drop for Span {
    fn drop(&mut self) {
        elapsed(self.stage, self.start.elapsed());
    }
}

pub struct Accumulator {
    stage: &'static str,
    duration: Duration,
}

impl Accumulator {
    pub fn new(stage: &'static str) -> Self {
        Self {
            stage,
            duration: Duration::ZERO,
        }
    }

    pub fn add(&mut self, duration: Duration) {
        self.duration = self.duration.saturating_add(duration);
    }
}

impl Drop for Accumulator {
    fn drop(&mut self) {
        elapsed(self.stage, self.duration);
    }
}

/// Developer-only CLI probe; each invocation measures a fresh process.
pub fn benchmark_cli() -> Option<Result<(), String>> {
    let arguments: Vec<_> = std::env::args_os().collect();
    let mode = arguments.get(1)?.to_str()?;
    if !matches!(
        mode,
        "--benchmark-image"
            | "--benchmark-fast-preview"
            | "--benchmark-catalog"
            | "--benchmark-video"
            | "--benchmark-archive"
            | "--benchmark-capture"
            | "--benchmark-record"
    ) {
        return None;
    }
    Some((|| {
        if mode == "--benchmark-record" {
            let path = arguments.get(2).ok_or("Specify the output file.")?;
            let seconds = arguments
                .get(3)
                .and_then(|value| value.to_str()?.parse().ok())
                .unwrap_or(5);
            return crate::platform::recording::benchmark(seconds, path.into());
        }
        if mode == "--benchmark-capture" {
            let backend = arguments
                .get(2)
                .and_then(|value| value.to_str())
                .ok_or("Specify a capture backend: dxgi or bitblt.")?;
            return crate::platform::screenshot::benchmark_capture(backend);
        }
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
        let path = arguments
            .get(2)
            .map(std::path::PathBuf::from)
            .ok_or("Falta la ruta del archivo o catálogo.")?;
        if mode == "--benchmark-video" {
            return crate::platform::playback::benchmark_video(&path);
        }
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
            .ok()
            .map_err(|e| e.to_string())?;
        let start = Instant::now();
        let result = (|| {
            if mode == "--benchmark-fast-preview" {
                let preview =
                    crate::imaging::ImageDocument::decode_fast_preview(&path, &|| false, None)
                        .map_err(|error| error.to_string())?;
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                if let Some(preview) = preview {
                    println!(
                        "{{\"elapsed_ms\":{elapsed_ms:.3},\"available\":true,\"width\":{},\"height\":{},\"pixel_bytes\":{}}}",
                        preview.width,
                        preview.height,
                        preview.pixels.len()
                    );
                } else {
                    println!(
                        "{{\"elapsed_ms\":{elapsed_ms:.3},\"available\":false,\"width\":0,\"height\":0,\"pixel_bytes\":0}}"
                    );
                }
                return Ok(());
            }
            if mode == "--benchmark-archive" {
                let member_name = arguments
                    .iter()
                    .skip(3)
                    .find(|value| value.as_os_str() != "--original")
                    .and_then(|value| value.to_str());
                let original = arguments.iter().any(|value| value == "--original");
                let (document, member_count, member_bytes, index, extraction, decode) =
                    crate::app::benchmark_archive(&path, member_name, original)?;
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                let frame = document.current_frame();
                let memory = process_memory_snapshot()?;
                println!(
                    "{{\"elapsed_ms\":{elapsed_ms:.3},\"archive_index_ms\":{:.3},\"archive_extract_ms\":{:.3},\"decode_ms\":{:.3},\"member_count\":{member_count},\"member_bytes\":{member_bytes},\"width\":{},\"height\":{},\"original_width\":{},\"original_height\":{},\"pixel_bytes\":{},\"private_bytes\":{},\"peak_private_bytes\":{},\"peak_working_set_bytes\":{},\"managed_peak_bytes\":{}}}",
                    index.as_secs_f64() * 1000.0,
                    extraction.as_secs_f64() * 1000.0,
                    decode.as_secs_f64() * 1000.0,
                    frame.width,
                    frame.height,
                    document.original_size.0,
                    document.original_size.1,
                    frame.pixels.len(),
                    memory.private_bytes,
                    memory.peak_private_bytes,
                    memory.peak_working_set_bytes,
                    crate::resources::cpu_budget().peak()
                );
                return Ok(());
            }
            let (
                width,
                height,
                original_width,
                original_height,
                pixel_bytes,
                files,
                milliseconds,
                memory,
            ) = if mode == "--benchmark-image" {
                let request = if arguments.iter().any(|arg| arg == "--original") {
                    crate::imaging::DecodeRequest::original(0)
                } else {
                    crate::imaging::DecodeRequest::preview((1920, 1080))
                };
                let document =
                    crate::imaging::ImageDocument::decode_request(&path, &|| false, None, &request)
                        .map_err(|e| e.to_string())?;
                let frame = document.current_frame();
                let milliseconds = start.elapsed().as_secs_f64() * 1000.0;
                let memory = process_memory_snapshot()?;
                (
                    frame.width,
                    frame.height,
                    document.original_size.0,
                    document.original_size.1,
                    frame.pixels.len(),
                    0,
                    milliseconds,
                    memory,
                )
            } else {
                let catalog = crate::catalog::FolderCatalog::scan_cancellable(
                    &path,
                    0,
                    Default::default(),
                    &|| false,
                );
                let milliseconds = start.elapsed().as_secs_f64() * 1000.0;
                let memory = process_memory_snapshot()?;
                (0, 0, 0, 0, 0, catalog.files.len(), milliseconds, memory)
            };
            println!(
                "{{\"elapsed_ms\":{milliseconds:.3},\"width\":{width},\"height\":{height},\"original_width\":{original_width},\"original_height\":{original_height},\"pixel_bytes\":{pixel_bytes},\"files\":{files},\"private_bytes\":{},\"peak_private_bytes\":{},\"peak_working_set_bytes\":{},\"managed_peak_bytes\":{}}}",
                memory.private_bytes,
                memory.peak_private_bytes,
                memory.peak_working_set_bytes,
                crate::resources::cpu_budget().peak()
            );
            Ok(())
        })();
        unsafe {
            CoUninitialize();
        }
        result
    })())
}

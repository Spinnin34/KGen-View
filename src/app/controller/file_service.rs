//! Serialized explicit file operations. Requests are never silently replaced.
use crate::{
    imaging::{DecodeRequest, DocumentId, EditOperation, ExportFormat, Histogram, ImageDocument},
    mailbox::Mailbox,
    platform::clipboard::PreparedImage,
};
use std::{
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
    UI::WindowsAndMessaging::PostMessageW,
};

pub(super) enum FileTask {
    InstallModels,
    Save {
        document: ImageDocument,
        path: PathBuf,
        format: ExportFormat,
    },
    ExportCopy {
        document: ImageDocument,
        path: PathBuf,
        format: ExportFormat,
    },
    Copy(ImageDocument),
    Histogram {
        document: ImageDocument,
        region: Option<(u32, u32, u32, u32)>,
    },
    EditImage {
        document: ImageDocument,
        operation: EditOperation,
    },
    Delete(PathBuf),
    Rename {
        id: DocumentId,
        from: PathBuf,
        to: PathBuf,
    },
}

pub(super) enum FileResult {
    Models(Result<(), String>),
    Saved {
        id: DocumentId,
        revision: u64,
        result: Result<Box<ImageDocument>, String>,
    },
    Exported {
        path: PathBuf,
        result: Result<(), String>,
    },
    Copied(Result<PreparedImage, String>),
    Histogram {
        id: DocumentId,
        revision: u64,
        result: Result<Box<Histogram>, String>,
    },
    Edited {
        id: DocumentId,
        revision: u64,
        result: Result<Box<ImageDocument>, String>,
    },
    Renamed {
        id: DocumentId,
        path: PathBuf,
        result: Result<(), String>,
    },
    Deleted {
        path: PathBuf,
        result: Result<bool, String>,
    },
}

pub(super) struct FileService {
    pending: Arc<(Mutex<Option<FileTask>>, Condvar)>,
    stopping: Arc<AtomicBool>,
    results: Arc<Mailbox<FileResult>>,
    worker: Option<JoinHandle<()>>,
    busy: AtomicBool,
}

impl FileService {
    pub fn new() -> Self {
        let pending = Arc::new((Mutex::new(None), Condvar::new()));
        let stopping = Arc::new(AtomicBool::new(false));
        let results = Arc::new(Mailbox::default());
        Self {
            pending,
            stopping,
            results,
            worker: None,
            busy: AtomicBool::new(false),
        }
    }
    pub fn start(&mut self, hwnd: HWND) {
        let (pending, stopping, results) = (
            self.pending.clone(),
            self.stopping.clone(),
            self.results.clone(),
        );
        let hwnd = hwnd.0 as usize;
        self.worker = Some(
            thread::Builder::new()
                .name("kgen-file-operations".into())
                .spawn(move || {
                    let initialized =
                        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
                    loop {
                        let task = {
                            let mut slot = pending.0.lock().unwrap_or_else(|e| e.into_inner());
                            while slot.is_none() && !stopping.load(Ordering::Acquire) {
                                slot = pending.1.wait(slot).unwrap_or_else(|e| e.into_inner());
                            }
                            if stopping.load(Ordering::Acquire) {
                                break;
                            }
                            slot.take().expect("file task")
                        };
                        let result = match task {
                            FileTask::Save {
                                mut document,
                                path,
                                format,
                            } => {
                                let (id, revision) = (document.id, document.revision);
                                let result = if initialized {
                                    document
                                        .save_as_format(&path, &format)
                                        .map(|()| Box::new(document))
                                        .map_err(|e| e.to_string())
                                } else {
                                    Err("No se pudo inicializar Windows Imaging Component.".into())
                                };
                                FileResult::Saved {
                                    id,
                                    revision,
                                    result,
                                }
                            }
                            FileTask::ExportCopy {
                                document,
                                path,
                                format,
                            } => {
                                let result = if initialized {
                                    document
                                        .export_copy_as_new(&path, &format)
                                        .map_err(|error| error.to_string())
                                } else {
                                    Err("No se pudo inicializar Windows Imaging Component.".into())
                                };
                                FileResult::Exported { path, result }
                            }
                            FileTask::Copy(document) => {
                                let result = document
                                    .render_view(
                                        DecodeRequest::original(document.frame_index),
                                        &|| stopping.load(Ordering::Acquire),
                                        None,
                                    )
                                    .and_then(|document| {
                                        let frame = document.current_frame();
                                        PreparedImage::new(frame.width, frame.height, &frame.pixels)
                                            .map_err(crate::imaging::ImageError)
                                    })
                                    .map_err(|e| e.to_string());
                                FileResult::Copied(result)
                            }
                            FileTask::Histogram { document, region } => FileResult::Histogram {
                                id: document.id,
                                revision: document.revision,
                                result: document
                                    .histogram(region, &|| stopping.load(Ordering::Acquire))
                                    .map(Box::new)
                                    .map_err(|error| error.to_string()),
                            },
                            FileTask::InstallModels => FileResult::Models(
                                crate::imaging::upscale::install_all(&|| {
                                    stopping.load(Ordering::Acquire)
                                })
                                .map_err(|e| e.to_string()),
                            ),
                            FileTask::EditImage {
                                mut document,
                                operation,
                            } => {
                                let (id, revision) = (document.id, document.revision);
                                document.apply_edit(operation);
                                if let EditOperation::Resize {
                                    options:
                                        crate::imaging::ResizeOptions {
                                            ai: Some(engine), ..
                                        },
                                    ..
                                } = operation
                                {
                                    let result = generate(&document, engine).map(Box::new);
                                    FileResult::Saved {
                                        id,
                                        revision,
                                        result,
                                    }
                                } else {
                                    let mut request = DecodeRequest::preview((1920, 1080));
                                    request.page = document.frame_index;
                                    let result = document
                                        .render_view(
                                            request,
                                            &|| stopping.load(Ordering::Acquire),
                                            None,
                                        )
                                        .map(Box::new)
                                        .map_err(|error| error.to_string());
                                    FileResult::Edited {
                                        id,
                                        revision,
                                        result,
                                    }
                                }
                            }
                            FileTask::Rename { id, from, to } => {
                                let from = crate::imaging::wide_path(&from);
                                let wide_to = crate::imaging::wide_path(&to);
                                let result = unsafe {
                                    windows::Win32::Storage::FileSystem::MoveFileExW(
                                        windows::core::PCWSTR(from.as_ptr()),
                                        windows::core::PCWSTR(wide_to.as_ptr()),
                                        windows::Win32::Storage::FileSystem::MOVE_FILE_FLAGS(0),
                                    )
                                }
                                .map_err(|e| e.to_string());
                                FileResult::Renamed {
                                    id,
                                    path: to,
                                    result,
                                }
                            }
                            FileTask::Delete(path) => {
                                let mut from = crate::imaging::wide_path(&path);
                                from.push(0);
                                use windows::Win32::UI::Shell::{
                                    FO_DELETE, FOF_ALLOWUNDO, FOF_NOERRORUI, SHFILEOPSTRUCTW,
                                    SHFileOperationW,
                                };
                                let mut operation = SHFILEOPSTRUCTW {
                                    wFunc: FO_DELETE,
                                    pFrom: windows::core::PCWSTR(from.as_ptr()),
                                    fFlags: (FOF_ALLOWUNDO.0 | FOF_NOERRORUI.0) as u16,
                                    ..Default::default()
                                };
                                let code = unsafe { SHFileOperationW(&mut operation) };
                                let result = if operation.fAnyOperationsAborted.as_bool() {
                                    Ok(false)
                                } else if code == 0 {
                                    Ok(true)
                                } else {
                                    Err(std::io::Error::from_raw_os_error(code).to_string())
                                };
                                FileResult::Deleted { path, result }
                            }
                        };
                        if !stopping.load(Ordering::Acquire) && results.publish(result) {
                            let _ = unsafe {
                                PostMessageW(
                                    Some(HWND(hwnd as *mut _)),
                                    super::WM_FILE_DONE,
                                    WPARAM(0),
                                    LPARAM(0),
                                )
                            };
                        }
                    }
                    if initialized {
                        unsafe {
                            CoUninitialize();
                        }
                    }
                })
                .expect("start file worker"),
        );
    }
    pub fn submit(&self, task: FileTask) -> bool {
        if self
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return false;
        }
        let mut slot = self.pending.0.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() || self.stopping.load(Ordering::Acquire) {
            self.busy.store(false, Ordering::Release);
            return false;
        }
        *slot = Some(task);
        self.pending.1.notify_one();
        true
    }
    pub fn take(&self) -> Option<FileResult> {
        let result = self.results.take();
        if result.is_some() {
            self.busy.store(false, Ordering::Release);
        }
        result
    }
    pub fn shutdown(&mut self) {
        self.stopping.store(true, Ordering::Release);
        self.results.close();
        self.pending
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.pending.1.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl Drop for FileService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn next_output(source: &std::path::Path, model: &str, scale: u32) -> Result<PathBuf, String> {
    let stem = source.file_stem().ok_or("Nombre de archivo no válido")?;
    let name = model
        .trim_end_matches(".onnx")
        .trim_start_matches("KGen-")
        .trim_end_matches("_x4")
        .trim_end_matches("_x2");
    for i in 1..=99999 {
        let mut file = stem.to_owned();
        file.push(format!("_{name}_{scale}x_{i:03}.png"));
        let path = source.with_file_name(file);
        if !path.try_exists().map_err(|e| e.to_string())? {
            return Ok(path);
        }
    }
    Err("No hay nombres disponibles".into())
}
fn generate(
    doc: &ImageDocument,
    engine: crate::imaging::upscale::Engine,
) -> Result<ImageDocument, String> {
    if !doc.path.is_file() {
        return Err("Guarda primero la imagen en una carpeta local.".into());
    }
    let path = next_output(&doc.path, engine.model, engine.scale)?;
    let format = ExportFormat {
        backend: crate::imaging::ExportBackend::Builtin(image::ImageFormat::Png),
        name: "PNG".into(),
        extensions: vec!["png".into()],
    };
    doc.export_copy_as_new(&path, &format)
        .map_err(|e| e.to_string())?;
    ImageDocument::decode_request(
        &path,
        &|| false,
        None,
        &DecodeRequest::preview((1920, 1080)),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "Uses optional DirectML weights"]
    fn generated_copies_are_unique() {
        use crate::imaging::{ResampleFilter, ResizeOptions, upscale::Engine};
        let init =
            unsafe { CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) }
                .is_ok();
        let folder = std::env::temp_dir().join(format!(
            "kgen-copy-{}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        std::fs::create_dir(&folder).unwrap();
        let source = folder.join("Foto 1.png");
        image::RgbImage::from_pixel(32, 24, image::Rgb([25, 40, 67]))
            .save(&source)
            .unwrap();
        let original = std::fs::read(&source).unwrap();
        for (i, k) in [(1, 2), (2, 2), (1, 4)] {
            let mut doc = ImageDocument::decode_request(
                &source,
                &|| false,
                None,
                &DecodeRequest::original(0),
            )
            .unwrap();
            let engine = Engine {
                model: "KGen-Portrait_x4",
                scale: k,
                tile: 128,
                tta: false,
            };
            let size = (32 * k, 24 * k);
            doc.apply_edit(EditOperation::Resize {
                size,
                options: ResizeOptions {
                    ai: Some(engine),
                    filter: ResampleFilter::Lanczos,
                    linear_light: false,
                    sharpen: false,
                    dpi: None,
                },
            });
            let generated = generate(&doc, engine).unwrap();
            assert_eq!(
                generated.path,
                folder
                    .join(format!("Foto 1_Portrait_{k}x_{i:03}.png"))
                    .canonicalize()
                    .unwrap()
            );
            assert_eq!(generated.original_size, size);
            assert!(!generated.dirty);
        }
        assert_eq!(std::fs::read(&source).unwrap(), original);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 4);
        std::fs::remove_dir_all(folder).unwrap();
        if init {
            unsafe {
                CoUninitialize();
            }
        }
    }

    use super::*;
    #[test]
    fn save_worker_preserves_resolution_and_rejects_overlapping_commands() {
        let initialized =
            unsafe { CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED) }
                .is_ok();
        let source =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/kgen-view-logo.png");
        let output =
            std::env::temp_dir().join(format!("kgen-save-worker-{}.png", std::process::id()));
        let document = ImageDocument::decode_request(
            &source,
            &|| false,
            None,
            &DecodeRequest::preview((16, 16)),
        )
        .unwrap();
        let size = document.original_size;
        let id = document.id;
        let format = ExportFormat {
            backend: crate::imaging::ExportBackend::Wic(
                windows::Win32::Graphics::Imaging::GUID_ContainerFormatPng,
            ),
            name: "PNG".into(),
            extensions: vec!["png".into()],
        };
        let mut worker = FileService::new();
        worker.start(HWND::default());
        assert!(worker.submit(FileTask::Save {
            document: document.clone(),
            path: output.clone(),
            format
        }));
        assert!(!worker.submit(FileTask::Copy(document)));
        let start = std::time::Instant::now();
        let result = loop {
            if let Some(result) = worker.take() {
                break result;
            }
            assert!(start.elapsed() < std::time::Duration::from_secs(5));
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        match result {
            FileResult::Saved {
                result: Ok(saved), ..
            } => {
                assert_eq!(saved.id, id);
                assert!(!saved.dirty);
                assert_eq!(saved.original_size, size);
            }
            _ => panic!("save failed"),
        }
        let exported =
            ImageDocument::decode_request(&output, &|| false, None, &DecodeRequest::original(0))
                .unwrap();
        assert_eq!(exported.original_size, size);
        worker.shutdown();
        std::fs::remove_file(output).unwrap();
        if initialized {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

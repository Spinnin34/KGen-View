//! Background PDF loading, rendering, text search, and form editing.
//!
//! PDFium is initialized once on the worker thread and kept process-wide. The UI only receives
//! owned page pixels and document summaries, so it never calls into PDFium or waits on disk I/O.

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
};

use pdfium_render::prelude::{
    PdfDocument, PdfDocumentMetadataTagType, PdfFormFieldCommon, PdfFormFieldType,
    PdfPageAnnotationCommon, PdfPageIndex, PdfPageRenderRotation, PdfRenderConfig,
    PdfSearchOptions, Pdfium, PdfiumError, PdfiumInternalError,
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::PostMessageW,
};

const WM_PDF_DONE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 19;
pub(crate) const MAX_PAGE_WIDTH: u32 = 4096;
pub(crate) const MAX_PAGE_HEIGHT: u32 = 8192;
const MAX_PENDING_RESULTS: usize = 32;
const MAX_PDF_BYTES: u64 = 512 * 1024 * 1024;
const MAX_DOCUMENT_PAGES: usize = 20_000;
const MAX_PAGE_POINTS: f32 = 250_000.0;
const MAX_INTERACTIVE_ELEMENTS: usize = 20_000;
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
const MAX_QUERY_BYTES: usize = 4096;
const MAX_METADATA_BYTES: usize = 4096;
const MAX_FIELD_BYTES: usize = 4096;

static PDFIUM: OnceLock<Pdfium> = OnceLock::new();

#[derive(Clone, Debug)]
pub(crate) struct PageSize {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug)]
pub(crate) struct PdfBookmark {
    pub title: String,
    pub page: usize,
}

#[derive(Clone, Debug)]
pub(crate) struct PdfField {
    pub page: usize,
    pub annotation: usize,
    pub name: String,
    pub value: String,
    pub kind: PdfFieldKind,
    pub bounds: (f32, f32, f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PdfFieldKind {
    Text,
    CheckBox,
}

#[derive(Clone, Debug)]
pub(crate) struct PdfLink {
    pub page: usize,
    pub bounds: (f32, f32, f32, f32),
    pub uri: String,
}

pub(crate) type PdfBounds = (f32, f32, f32, f32);

#[derive(Clone, Debug)]
pub(crate) struct PdfTextChar {
    pub value: char,
    pub bounds: Option<PdfBounds>,
}

#[derive(Clone, Debug)]
pub(crate) struct PdfSearchMatch {
    pub page: usize,
    pub bounds: Vec<PdfBounds>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct PdfMetadata {
    pub title: String,
    pub author: String,
    pub subject: String,
    pub keywords: String,
    pub creator: String,
    pub producer: String,
    pub created: String,
    pub modified: String,
}

#[derive(Clone, Debug)]
pub(crate) struct PdfOpenInfo {
    pub path: PathBuf,
    pub file_size: u64,
    pub pages: Vec<PageSize>,
    pub bookmarks: Vec<PdfBookmark>,
    pub fields: Vec<PdfField>,
    pub links: Vec<PdfLink>,
    pub metadata: PdfMetadata,
}

#[derive(Debug)]
pub(crate) enum PdfResult {
    Opened {
        generation: u64,
        result: Result<Box<PdfOpenInfo>, String>,
        needs_password: bool,
    },
    Rendered {
        generation: u64,
        page: usize,
        rotation: u16,
        requested_width: u32,
        result: Result<(u32, u32, Vec<u8>), String>,
    },
    Text {
        generation: u64,
        page: usize,
        result: Result<String, String>,
    },
    TextGeometry {
        generation: u64,
        page: usize,
        result: Result<Vec<PdfTextChar>, String>,
    },
    Search {
        generation: u64,
        query: String,
        result: Result<Option<PdfSearchMatch>, String>,
    },
    FieldChanged {
        generation: u64,
        result: Result<PdfField, String>,
    },
    Saved {
        generation: u64,
        path: PathBuf,
        result: Result<(), String>,
    },
    Printed {
        generation: u64,
        result: Result<(), String>,
    },
}

enum PdfCommand {
    Open {
        generation: u64,
        path: PathBuf,
        password: Option<String>,
    },
    Render {
        generation: u64,
        page: usize,
        width: u32,
        rotation: u16,
    },
    Text {
        generation: u64,
        page: usize,
    },
    TextGeometry {
        generation: u64,
        page: usize,
    },
    Search {
        generation: u64,
        query: String,
        start_page: usize,
    },
    SetField {
        generation: u64,
        page: usize,
        annotation: usize,
        value: String,
    },
    Save {
        generation: u64,
        path: PathBuf,
    },
    Print {
        generation: u64,
        hdc: usize,
        from_page: u16,
        to_page: u16,
    },
    Close,
    Stop,
}

#[derive(Default)]
struct PdfResults(Mutex<VecDeque<PdfResult>>);

impl PdfResults {
    fn publish(&self, result: PdfResult) {
        let mut results = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if let PdfResult::Rendered {
            generation, page, ..
        } = &result
            && let Some(index) = results.iter().position(|queued| {
                matches!(queued, PdfResult::Rendered { generation: queued_generation, page: queued_page, .. }
                    if queued_generation == generation && queued_page == page)
            })
        {
            results.remove(index);
        }
        if results.len() >= MAX_PENDING_RESULTS
            && let Some(index) = results
                .iter()
                .position(|queued| matches!(queued, PdfResult::Rendered { .. }))
        {
            results.remove(index);
        }
        results.push_back(result);
    }

    fn take_all(&self) -> Vec<PdfResult> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .drain(..)
            .collect()
    }
}

pub(crate) struct PdfService {
    sender: Option<Sender<PdfCommand>>,
    worker: Option<JoinHandle<()>>,
    latest_generation: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
    results: Arc<PdfResults>,
}

impl PdfService {
    pub fn new(alive: Arc<AtomicBool>) -> Self {
        Self {
            sender: None,
            worker: None,
            latest_generation: Arc::new(AtomicU64::new(0)),
            alive,
            results: Arc::new(PdfResults::default()),
        }
    }

    pub fn start(&mut self, hwnd: HWND) {
        if self.worker.is_some() {
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let (latest_generation, alive, results) = (
            self.latest_generation.clone(),
            self.alive.clone(),
            self.results.clone(),
        );
        let hwnd = hwnd.0 as usize;
        match thread::Builder::new()
            .name("kgen-pdfium".into())
            .spawn(move || {
                let mut document: Option<PdfDocument<'static>> = None;
                while alive.load(Ordering::Acquire) {
                    let Ok(command) = receiver.recv() else { break };
                    match command {
                        PdfCommand::Open {
                            generation,
                            path,
                            password,
                        } => {
                            if latest_generation.load(Ordering::Acquire) != generation {
                                continue;
                            }
                            let result = open_document(&path, password.as_deref());
                            match result {
                                Ok((opened, info)) => {
                                    document = Some(opened);
                                    publish_result(
                                        hwnd,
                                        &results,
                                        PdfResult::Opened {
                                            generation,
                                            result: Ok(Box::new(info)),
                                            needs_password: false,
                                        },
                                    );
                                }
                                Err((error, needs_password)) => {
                                    document = None;
                                    publish_result(
                                        hwnd,
                                        &results,
                                        PdfResult::Opened {
                                            generation,
                                            result: Err(error),
                                            needs_password,
                                        },
                                    );
                                }
                            }
                        }
                        PdfCommand::Render {
                            generation,
                            page,
                            width,
                            rotation,
                        } => {
                            if latest_generation.load(Ordering::Acquire) != generation {
                                continue;
                            }
                            if document.is_none() {
                                continue;
                            }
                            let result = document
                                .as_ref()
                                .ok_or_else(|| "No hay un PDF abierto.".to_owned())
                                .and_then(|document| render_page(document, page, width, rotation));
                            if latest_generation.load(Ordering::Acquire) == generation {
                                publish_result(
                                    hwnd,
                                    &results,
                                    PdfResult::Rendered {
                                        generation,
                                        page,
                                        rotation,
                                        requested_width: width,
                                        result,
                                    },
                                );
                            }
                        }
                        PdfCommand::TextGeometry { generation, page } => {
                            if latest_generation.load(Ordering::Acquire) != generation {
                                continue;
                            }
                            let result = document
                                .as_ref()
                                .ok_or_else(|| "No hay un PDF abierto.".to_owned())
                                .and_then(|document| page_text_geometry(document, page));
                            if latest_generation.load(Ordering::Acquire) == generation {
                                publish_result(
                                    hwnd,
                                    &results,
                                    PdfResult::TextGeometry {
                                        generation,
                                        page,
                                        result,
                                    },
                                );
                            }
                        }
                        PdfCommand::Text { generation, page } => {
                            if latest_generation.load(Ordering::Acquire) != generation {
                                continue;
                            }
                            let result = document
                                .as_ref()
                                .ok_or_else(|| "No hay un PDF abierto.".to_owned())
                                .and_then(|document| page_text(document, page));
                            publish_result(
                                hwnd,
                                &results,
                                PdfResult::Text {
                                    generation,
                                    page,
                                    result,
                                },
                            );
                        }
                        PdfCommand::Search {
                            generation,
                            query,
                            start_page,
                        } => {
                            if latest_generation.load(Ordering::Acquire) != generation {
                                continue;
                            }
                            let result = document
                                .as_ref()
                                .ok_or_else(|| "No hay un PDF abierto.".to_owned())
                                .and_then(|document| {
                                    search_document(
                                        document,
                                        &query,
                                        start_page,
                                        &latest_generation,
                                        generation,
                                    )
                                });
                            publish_result(
                                hwnd,
                                &results,
                                PdfResult::Search {
                                    generation,
                                    query,
                                    result,
                                },
                            );
                        }
                        PdfCommand::SetField {
                            generation,
                            page,
                            annotation,
                            value,
                        } => {
                            if latest_generation.load(Ordering::Acquire) != generation {
                                continue;
                            }
                            let result = document
                                .as_mut()
                                .ok_or_else(|| "No hay un PDF abierto.".to_owned())
                                .and_then(|document| {
                                    set_field_value(document, page, annotation, &value)
                                });
                            publish_result(
                                hwnd,
                                &results,
                                PdfResult::FieldChanged { generation, result },
                            );
                        }
                        PdfCommand::Save { generation, path } => {
                            if latest_generation.load(Ordering::Acquire) != generation {
                                continue;
                            }
                            let result = document
                                .as_ref()
                                .ok_or_else(|| "No hay un PDF abierto.".to_owned())
                                .and_then(|document| {
                                    document
                                        .save_to_file(&path)
                                        .map_err(|error| error.to_string())
                                });
                            publish_result(
                                hwnd,
                                &results,
                                PdfResult::Saved {
                                    generation,
                                    path,
                                    result,
                                },
                            );
                        }
                        PdfCommand::Print {
                            generation,
                            hdc,
                            from_page,
                            to_page,
                        } => {
                            let result = document
                                .as_ref()
                                .ok_or_else(|| "No hay un PDF abierto.".to_owned())
                                .and_then(|document| {
                                    print_document(
                                        document,
                                        hdc,
                                        from_page,
                                        to_page,
                                        &latest_generation,
                                        generation,
                                    )
                                });
                            publish_result(
                                hwnd,
                                &results,
                                PdfResult::Printed { generation, result },
                            );
                        }
                        PdfCommand::Close => {
                            document = None;
                        }
                        PdfCommand::Stop => break,
                    }
                }
            }) {
            Ok(worker) => {
                self.sender = Some(sender);
                self.worker = Some(worker);
            }
            Err(error) => eprintln!("KGen View could not start the PDF worker: {error}"),
        }
    }

    pub fn open(&self, generation: u64, path: PathBuf, password: Option<String>) {
        self.latest_generation.store(generation, Ordering::Release);
        self.send(PdfCommand::Open {
            generation,
            path,
            password,
        });
    }

    pub fn render(&self, generation: u64, page: usize, width: u32, rotation: u16) {
        self.send(PdfCommand::Render {
            generation,
            page,
            width: width.clamp(64, MAX_PAGE_WIDTH),
            rotation,
        });
    }

    pub fn text(&self, generation: u64, page: usize) {
        self.send(PdfCommand::Text { generation, page });
    }

    pub fn text_geometry(&self, generation: u64, page: usize) {
        self.send(PdfCommand::TextGeometry { generation, page });
    }

    pub fn search(&self, generation: u64, query: String, start_page: usize) {
        self.send(PdfCommand::Search {
            generation,
            query,
            start_page,
        });
    }

    pub fn set_field(&self, generation: u64, page: usize, annotation: usize, value: String) {
        self.send(PdfCommand::SetField {
            generation,
            page,
            annotation,
            value,
        });
    }

    pub fn save(&self, generation: u64, path: PathBuf) {
        self.send(PdfCommand::Save { generation, path });
    }

    pub fn print(&self, generation: u64, hdc: usize, from_page: u16, to_page: u16) {
        self.send(PdfCommand::Print {
            generation,
            hdc,
            from_page,
            to_page,
        });
    }

    pub fn close(&self, generation: u64) {
        self.latest_generation.store(generation, Ordering::Release);
        self.send(PdfCommand::Close);
    }

    pub fn take_results(&self) -> Vec<PdfResult> {
        self.results.take_all()
    }

    fn send(&self, command: PdfCommand) {
        if let Some(sender) = &self.sender
            && let Err(error) = sender.send(command)
        {
            eprintln!("KGen View could not queue PDF work: {error}");
        }
    }

    pub fn shutdown(&mut self) {
        self.latest_generation.fetch_add(1, Ordering::AcqRel);
        if let Some(sender) = self.sender.take() {
            let _ = sender.send(PdfCommand::Stop);
        }
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            eprintln!("KGen View PDF worker did not stop cleanly.");
        }
    }
}

fn publish_result(hwnd: usize, results: &PdfResults, result: PdfResult) {
    results.publish(result);
    unsafe {
        let _ = PostMessageW(
            Some(HWND(hwnd as *mut _)),
            WM_PDF_DONE,
            WPARAM(0),
            LPARAM(0),
        );
    }
}

fn engine() -> Result<&'static Pdfium, String> {
    if let Some(pdfium) = PDFIUM.get() {
        return Ok(pdfium);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let exe_directory = exe
        .parent()
        .ok_or_else(|| "No se pudo determinar la carpeta de la aplicación.".to_owned())?;
    let portable_directory = exe_directory.join("pdfium");
    let development_directory = exe_directory
        .parent()
        .map(|target| target.join("pdfium-deps").join("pdfium"));
    let directory = if portable_directory.join("pdfium.dll").is_file() {
        portable_directory
    } else if let Some(directory) =
        development_directory.filter(|path| path.join("pdfium.dll").is_file())
    {
        directory
    } else {
        portable_directory
    };
    let library_path = Pdfium::pdfium_platform_library_name_at_path(&directory);
    if !library_path.is_file() {
        return Err("Falta PDFium. Reinstala KGen View o usa el ZIP portable completo.".into());
    }
    let bindings = Pdfium::bind_to_library(&library_path)
        .map_err(|error| format!("No se pudo cargar PDFium: {error}"))?;
    let _ = PDFIUM.set(Pdfium::new(bindings));
    PDFIUM
        .get()
        .ok_or_else(|| "No se pudo inicializar el motor PDFium.".to_owned())
}

fn open_document(
    path: &Path,
    password: Option<&str>,
) -> Result<(PdfDocument<'static>, PdfOpenInfo), (String, bool)> {
    let file_size = std::fs::metadata(path)
        .map_err(|error| (error.to_string(), false))?
        .len();
    if file_size > MAX_PDF_BYTES {
        return Err((
            "El PDF supera el límite de tamaño de 512 MiB.".into(),
            false,
        ));
    }
    let pdfium = engine().map_err(|error| (error, false))?;
    let document = pdfium.load_pdf_from_file(path, password).map_err(|error| {
        let needs_password = matches!(
            error,
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError)
        );
        (error.to_string(), needs_password)
    })?;
    let pages = document.pages();
    if pages.is_empty() {
        return Err(("El documento PDF no contiene páginas.".into(), false));
    }
    if pages.len() as usize > MAX_DOCUMENT_PAGES {
        return Err(("El PDF supera el límite de 20 000 páginas.".into(), false));
    }
    let mut page_sizes = Vec::with_capacity(pages.len() as usize);
    for index in pages.as_range() {
        let size = pages
            .page_size(index)
            .map_err(|error| (error.to_string(), false))?;
        let width = size.width().value;
        let height = size.height().value;
        if !width.is_finite()
            || !height.is_finite()
            || width <= 0.0
            || height <= 0.0
            || width > MAX_PAGE_POINTS
            || height > MAX_PAGE_POINTS
        {
            return Err((
                "El PDF contiene una página con dimensiones no válidas.".into(),
                false,
            ));
        }
        page_sizes.push(PageSize { width, height });
    }
    let metadata = metadata(&document);
    let bookmarks = document
        .bookmarks()
        .iter()
        .filter_map(|bookmark| {
            let title = bookmark.title()?;
            let page = bookmark.destination()?.page_index().ok()?;
            Some(PdfBookmark {
                title: limit_string(title, MAX_METADATA_BYTES),
                page: page.max(0) as usize,
            })
        })
        .take(2000)
        .collect();
    let (fields, links) = collect_interactive_info(&document);
    Ok((
        document,
        PdfOpenInfo {
            path: path.to_path_buf(),
            file_size,
            pages: page_sizes,
            bookmarks,
            fields,
            links,
            metadata,
        },
    ))
}

fn metadata(document: &PdfDocument<'_>) -> PdfMetadata {
    let value = |tag| {
        document
            .metadata()
            .get(tag)
            .map(|tag| tag.value().to_owned())
            .unwrap_or_default()
    };
    PdfMetadata {
        title: limit_string(value(PdfDocumentMetadataTagType::Title), MAX_METADATA_BYTES),
        author: limit_string(
            value(PdfDocumentMetadataTagType::Author),
            MAX_METADATA_BYTES,
        ),
        subject: limit_string(
            value(PdfDocumentMetadataTagType::Subject),
            MAX_METADATA_BYTES,
        ),
        keywords: limit_string(
            value(PdfDocumentMetadataTagType::Keywords),
            MAX_METADATA_BYTES,
        ),
        creator: limit_string(
            value(PdfDocumentMetadataTagType::Creator),
            MAX_METADATA_BYTES,
        ),
        producer: limit_string(
            value(PdfDocumentMetadataTagType::Producer),
            MAX_METADATA_BYTES,
        ),
        created: limit_string(
            value(PdfDocumentMetadataTagType::CreationDate),
            MAX_METADATA_BYTES,
        ),
        modified: limit_string(
            value(PdfDocumentMetadataTagType::ModificationDate),
            MAX_METADATA_BYTES,
        ),
    }
}

fn limit_string(mut value: String, max_bytes: usize) -> String {
    if value.len() > max_bytes {
        let mut end = max_bytes;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
    }
    value
}

fn collect_interactive_info(document: &PdfDocument<'_>) -> (Vec<PdfField>, Vec<PdfLink>) {
    let mut fields = Vec::new();
    let mut links = Vec::new();
    for page_index in document.pages().as_range() {
        if fields.len() + links.len() >= MAX_INTERACTIVE_ELEMENTS {
            break;
        }
        let Ok(page) = document.pages().get(page_index) else {
            continue;
        };
        for link in page.links().iter() {
            if fields.len() + links.len() >= MAX_INTERACTIVE_ELEMENTS {
                break;
            }
            let Some(uri) = link
                .action()
                .and_then(|action| action.as_uri_action().and_then(|uri| uri.uri().ok()))
            else {
                continue;
            };
            let Ok(rect) = link.rect() else { continue };
            links.push(PdfLink {
                page: page_index as usize,
                bounds: (
                    rect.left().value,
                    rect.bottom().value,
                    rect.right().value,
                    rect.top().value,
                ),
                uri: limit_string(uri, MAX_METADATA_BYTES),
            });
        }
        let Ok(mut page) = document.pages().get(page_index) else {
            continue;
        };
        let annotation_count = page.annotations().len();
        for annotation_index in 0..annotation_count {
            if fields.len() + links.len() >= MAX_INTERACTIVE_ELEMENTS {
                break;
            }
            let Ok(mut annotation) = page.annotations_mut().get(annotation_index) else {
                continue;
            };
            let Some(field) = annotation.as_form_field_mut() else {
                continue;
            };
            let Some(name) = field.name().filter(|name| !name.is_empty()) else {
                continue;
            };
            let (kind, value) = match field.field_type() {
                PdfFormFieldType::Text => {
                    let Some(text) = field.as_text_field() else {
                        continue;
                    };
                    (PdfFieldKind::Text, text.value().unwrap_or_default())
                }
                PdfFormFieldType::Checkbox => {
                    let Some(checkbox) = field.as_checkbox_field() else {
                        continue;
                    };
                    (
                        PdfFieldKind::CheckBox,
                        checkbox.is_checked().unwrap_or(false).to_string(),
                    )
                }
                _ => continue,
            };
            let Ok(rect) = annotation.bounds() else {
                continue;
            };
            fields.push(PdfField {
                page: page_index as usize,
                annotation: annotation_index,
                name: limit_string(name, MAX_FIELD_BYTES),
                value: limit_string(value, MAX_FIELD_BYTES),
                kind,
                bounds: (
                    rect.left().value,
                    rect.bottom().value,
                    rect.right().value,
                    rect.top().value,
                ),
            });
        }
    }
    (fields, links)
}

fn render_page(
    document: &PdfDocument<'_>,
    page_index: usize,
    width: u32,
    rotation: u16,
) -> Result<(u32, u32, Vec<u8>), String> {
    let index = PdfPageIndex::try_from(page_index).map_err(|error| error.to_string())?;
    let page = document
        .pages()
        .get(index)
        .map_err(|error| error.to_string())?;
    let rotate = match (rotation / 90) % 4 {
        1 => PdfPageRenderRotation::Degrees90,
        2 => PdfPageRenderRotation::Degrees180,
        3 => PdfPageRenderRotation::Degrees270,
        _ => PdfPageRenderRotation::None,
    };
    let config = PdfRenderConfig::new()
        .set_target_width(width.clamp(64, MAX_PAGE_WIDTH) as i32)
        .set_maximum_width(MAX_PAGE_WIDTH as i32)
        .set_maximum_height(MAX_PAGE_HEIGHT as i32)
        .rotate(rotate, true);
    let bitmap = page
        .render_with_config(&config)
        .map_err(|error| error.to_string())?;
    let width = bitmap.width() as u32;
    let height = bitmap.height() as u32;
    if width == 0
        || height == 0
        || width > MAX_PAGE_WIDTH
        || height > MAX_PAGE_HEIGHT
        || (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4)
            > 128 * 1024 * 1024
    {
        return Err("El tamaño renderizado de la página supera el límite de memoria.".into());
    }
    Ok((width, height, bitmap.as_rgba_bytes()))
}

fn page_text(document: &PdfDocument<'_>, page_index: usize) -> Result<String, String> {
    let index = PdfPageIndex::try_from(page_index).map_err(|error| error.to_string())?;
    let page = document
        .pages()
        .get(index)
        .map_err(|error| error.to_string())?;
    let text = page.text().map_err(|error| error.to_string())?;
    Ok(limit_string(text.all(), MAX_TEXT_BYTES))
}

fn page_text_geometry(
    document: &PdfDocument<'_>,
    page_index: usize,
) -> Result<Vec<PdfTextChar>, String> {
    let index = PdfPageIndex::try_from(page_index).map_err(|error| error.to_string())?;
    let page = document
        .pages()
        .get(index)
        .map_err(|error| error.to_string())?;
    let text = page.text().map_err(|error| error.to_string())?;
    let chars = text.chars();
    if chars.len() > MAX_TEXT_BYTES / std::mem::size_of::<PdfTextChar>() {
        return Err("El texto de la página supera el límite de memoria.".into());
    }
    Ok(chars
        .iter()
        .map(|ch| {
            let bounds = ch.loose_bounds().ok().map(|rect| {
                (
                    rect.left().value,
                    rect.bottom().value,
                    rect.right().value,
                    rect.top().value,
                )
            });
            PdfTextChar {
                value: ch.unicode_char().unwrap_or('\u{fffd}'),
                bounds,
            }
        })
        .collect())
}

fn search_document(
    document: &PdfDocument<'_>,
    query: &str,
    start_page: usize,
    latest_generation: &AtomicU64,
    generation: u64,
) -> Result<Option<PdfSearchMatch>, String> {
    if query.trim().is_empty() {
        return Err("Escribe el texto que quieres buscar.".into());
    }
    if query.len() > MAX_QUERY_BYTES {
        return Err("La búsqueda supera el límite de 4096 bytes.".into());
    }
    let count = document.pages().len().max(0) as usize;
    for offset in 0..count {
        if latest_generation.load(Ordering::Acquire) != generation {
            return Ok(None);
        }
        let index = (start_page + offset) % count;
        let page_index = index as PdfPageIndex;
        let page = document
            .pages()
            .get(page_index)
            .map_err(|error| error.to_string())?;
        let text = page.text().map_err(|error| error.to_string())?;
        let search = text
            .search(query, &PdfSearchOptions::default())
            .map_err(|error| error.to_string())?;
        if let Some(segments) = search.find_next() {
            let bounds = segments
                .iter()
                .take(256)
                .map(|segment| {
                    let bounds = segment.bounds();
                    (
                        bounds.left().value,
                        bounds.bottom().value,
                        bounds.right().value,
                        bounds.top().value,
                    )
                })
                .collect();
            return Ok(Some(PdfSearchMatch {
                page: index,
                bounds,
            }));
        }
    }
    Ok(None)
}

fn set_field_value(
    document: &mut PdfDocument<'_>,
    page_index: usize,
    annotation_index: usize,
    value: &str,
) -> Result<PdfField, String> {
    if value.len() > 32_768 || value.contains('\0') {
        return Err("El valor del campo no es válido.".into());
    }
    let index = PdfPageIndex::try_from(page_index).map_err(|error| error.to_string())?;
    let mut page = document
        .pages_mut()
        .get(index)
        .map_err(|error| error.to_string())?;
    let mut annotation = page
        .annotations_mut()
        .get(annotation_index)
        .map_err(|error| error.to_string())?;
    let bounds = annotation.bounds().map_err(|error| error.to_string())?;
    let field = annotation
        .as_form_field_mut()
        .ok_or_else(|| "El campo del formulario ya no está disponible.".to_owned())?;
    let name = field
        .name()
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "El campo del formulario no tiene nombre.".to_owned())?;
    match field.field_type() {
        PdfFormFieldType::Text => field
            .as_text_field_mut()
            .ok_or_else(|| "El campo de texto ya no está disponible.".to_owned())?
            .set_value(value)
            .map_err(|error| error.to_string())?,
        PdfFormFieldType::Checkbox => field
            .as_checkbox_field_mut()
            .ok_or_else(|| "La casilla ya no está disponible.".to_owned())?
            .set_checked(value == "true")
            .map_err(|error| error.to_string())?,
        _ => return Err("Este tipo de campo no se puede editar.".into()),
    }
    let value = match field.field_type() {
        PdfFormFieldType::Text => field
            .as_text_field()
            .and_then(|field| field.value())
            .unwrap_or_default(),
        PdfFormFieldType::Checkbox => field
            .as_checkbox_field()
            .and_then(|field| field.is_checked().ok())
            .unwrap_or(false)
            .to_string(),
        _ => String::new(),
    };
    Ok(PdfField {
        page: page_index,
        annotation: annotation_index,
        name,
        value: limit_string(value, MAX_FIELD_BYTES),
        kind: if field.field_type() == PdfFormFieldType::Text {
            PdfFieldKind::Text
        } else {
            PdfFieldKind::CheckBox
        },
        bounds: (
            bounds.left().value,
            bounds.bottom().value,
            bounds.right().value,
            bounds.top().value,
        ),
    })
}

fn print_document(
    document: &PdfDocument<'_>,
    hdc_value: usize,
    from_page: u16,
    to_page: u16,
    latest_generation: &AtomicU64,
    generation: u64,
) -> Result<(), String> {
    use std::ffi::c_void;
    use windows::Win32::{
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HDC,
            HORZRES, LOGPIXELSX, LOGPIXELSY, SRCCOPY, StretchDIBits, VERTRES,
        },
        Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage},
    };

    struct PrinterDc(HDC);
    impl Drop for PrinterDc {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }
    struct PrinterJob(HDC, bool);
    impl Drop for PrinterJob {
        fn drop(&mut self) {
            if self.1 {
                unsafe {
                    let _ = AbortDoc(self.0);
                }
            }
        }
    }

    let dc = PrinterDc(HDC(hdc_value as *mut c_void));
    let hdc = dc.0;
    let page_count = document.pages().len().max(0) as usize;
    let first = usize::from(from_page.saturating_sub(1)).min(page_count);
    let last = usize::from(to_page).min(page_count).max(first);
    let dpi_x = unsafe { GetDeviceCaps(Some(hdc), LOGPIXELSX) }.max(72) as u32;
    let dpi_y = unsafe { GetDeviceCaps(Some(hdc), LOGPIXELSY) }.max(72) as u32;
    let printable_width = unsafe { GetDeviceCaps(Some(hdc), HORZRES) }.max(1);
    let printable_height = unsafe { GetDeviceCaps(Some(hdc), VERTRES) }.max(1);
    let title = document
        .metadata()
        .get(PdfDocumentMetadataTagType::Title)
        .map(|tag| tag.value().to_owned())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "KGen View PDF".into());
    let title = title
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    let document_info = DOCINFOW {
        cbSize: std::mem::size_of::<DOCINFOW>() as i32,
        lpszDocName: windows::core::PCWSTR(title.as_ptr()),
        ..Default::default()
    };
    if unsafe { StartDocW(hdc, &document_info) } <= 0 {
        return Err("Windows could not start the print job.".into());
    }
    let mut job = PrinterJob(hdc, true);
    for page_index in first..last {
        if latest_generation.load(Ordering::Acquire) != generation {
            return Err("The print job was canceled because the document changed.".into());
        }
        if unsafe { StartPage(hdc) } <= 0 {
            return Err("Windows could not start a printed page.".into());
        }
        let size = document
            .pages()
            .page_size(page_index as PdfPageIndex)
            .map_err(|error| error.to_string())?;
        let requested_width = (size.width().value * dpi_x as f32 / 72.0).ceil().max(64.0) as u32;
        let (width, height, mut pixels) =
            render_page(document, page_index, requested_width.min(MAX_PAGE_WIDTH), 0)?;
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let scale =
            (printable_width as f32 / width as f32).min(printable_height as f32 / height as f32);
        let output_width = (width as f32 * scale).round().max(1.0) as i32;
        let output_height = (height as f32 * scale).round().max(1.0) as i32;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: pixels.len().min(u32::MAX as usize) as u32,
                ..Default::default()
            },
            ..Default::default()
        };
        let x = (printable_width - output_width) / 2;
        let y = (printable_height - output_height) / 2;
        let copied = unsafe {
            StretchDIBits(
                hdc,
                x,
                y,
                output_width,
                output_height,
                0,
                0,
                width as i32,
                height as i32,
                Some(pixels.as_ptr().cast()),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            )
        };
        if copied == 0 || unsafe { EndPage(hdc) } <= 0 {
            return Err("Windows could not render a page to the printer.".into());
        }
        let _ = dpi_y;
    }
    if unsafe { EndDoc(hdc) } <= 0 {
        return Err("Windows could not finish the print job.".into());
    }
    job.1 = false;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::limit_string;

    #[test]
    fn string_limits_stop_at_a_utf8_boundary() {
        assert_eq!(limit_string("aéz".into(), 2), "a");
        assert_eq!(limit_string("aéz".into(), 3), "aé");
    }
}

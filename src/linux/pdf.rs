use std::{
    path::{Path, PathBuf},
    sync::{OnceLock, mpsc},
    thread,
};

use pdfium_render::prelude::{PdfDocument, PdfPageIndex, PdfRenderConfig, Pdfium};

use crate::catalog::FolderCatalog;
use eframe::egui;

const MAX_PDF_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PDF_PAGES: usize = 20_000;
const MAX_PAGE_WIDTH: u32 = 4096;
const MAX_PAGE_HEIGHT: u32 = 8192;
const MAX_PAGE_PIXELS: u64 = 24 * 1024 * 1024;
const MAX_PAGE_POINTS: f32 = 250_000.0;
const MAX_SEARCH_BYTES: usize = 4096;

static PDFIUM: OnceLock<Pdfium> = OnceLock::new();

pub(super) enum PdfEvent {
    Opened {
        generation: u64,
        path: PathBuf,
        page_count: usize,
        page: usize,
        image: PdfPageImage,
        catalog: FolderCatalog,
    },
    Rendered {
        generation: u64,
        page: usize,
        image: PdfPageImage,
    },
    SearchResult {
        generation: u64,
        result: Option<usize>,
    },
    Failed {
        generation: u64,
        message: String,
    },
}

#[derive(Debug)]
pub(super) struct PdfPageImage {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

enum PdfCommand {
    Open {
        generation: u64,
        path: PathBuf,
    },
    Render {
        generation: u64,
        page: usize,
        width: u32,
    },
    Search {
        generation: u64,
        query: String,
        start_page: usize,
    },
    Stop,
}

pub(super) struct PdfWorker {
    sender: mpsc::Sender<PdfCommand>,
}

impl PdfWorker {
    pub fn new(events: mpsc::Sender<PdfEvent>, repaint: egui::Context) -> Result<Self, String> {
        let (sender, receiver) = mpsc::channel();
        thread::Builder::new()
            .name("kgen-linux-pdf".into())
            .spawn(move || run_worker(receiver, events, repaint))
            .map_err(|error| format!("No se pudo iniciar el lector PDF: {error}"))?;
        Ok(Self { sender })
    }

    pub fn open(&self, generation: u64, path: PathBuf) -> Result<(), String> {
        self.sender
            .send(PdfCommand::Open { generation, path })
            .map_err(|error| format!("El lector PDF no está disponible: {error}"))
    }

    pub fn render(&self, generation: u64, page: usize, width: u32) -> Result<(), String> {
        self.sender
            .send(PdfCommand::Render {
                generation,
                page,
                width: width.clamp(64, MAX_PAGE_WIDTH),
            })
            .map_err(|error| format!("El lector PDF no está disponible: {error}"))
    }

    pub fn search(&self, generation: u64, query: String, start_page: usize) -> Result<(), String> {
        if query.trim().is_empty() || query.len() > MAX_SEARCH_BYTES {
            return Err("Escribe una búsqueda de hasta 4096 bytes.".to_owned());
        }
        self.sender
            .send(PdfCommand::Search {
                generation,
                query,
                start_page,
            })
            .map_err(|error| format!("El lector PDF no está disponible: {error}"))
    }
}

impl Drop for PdfWorker {
    fn drop(&mut self) {
        let _ = self.sender.send(PdfCommand::Stop);
    }
}

fn run_worker(
    receiver: mpsc::Receiver<PdfCommand>,
    events: mpsc::Sender<PdfEvent>,
    repaint: egui::Context,
) {
    let mut document: Option<(PathBuf, PdfDocument<'static>, usize)> = None;
    while let Ok(command) = receiver.recv() {
        match command {
            PdfCommand::Open { generation, path } => {
                match open_pdf(&path).and_then(|(opened, count)| {
                    render_page(&opened, 0, MAX_PAGE_WIDTH).map(|image| (opened, count, image))
                }) {
                    Ok((opened, count, image)) => {
                        let catalog = FolderCatalog::scan_cancellable(&path, 0, &|| false);
                        document = Some((path.clone(), opened, count));
                        let _ = events.send(PdfEvent::Opened {
                            generation,
                            path,
                            page_count: count,
                            page: 0,
                            image,
                            catalog,
                        });
                        repaint.request_repaint();
                    }
                    Err(message) => {
                        document = None;
                        let _ = events.send(PdfEvent::Failed {
                            generation,
                            message,
                        });
                        repaint.request_repaint();
                    }
                }
            }
            PdfCommand::Render {
                generation,
                page,
                width,
            } => {
                let Some((_, opened, page_count)) = document.as_ref() else {
                    let _ = events.send(PdfEvent::Failed {
                        generation,
                        message: "No hay un PDF abierto.".to_owned(),
                    });
                    continue;
                };
                if page >= *page_count {
                    continue;
                }
                match render_page(opened, page, width) {
                    Ok(image) => {
                        let _ = events.send(PdfEvent::Rendered {
                            generation,
                            page,
                            image,
                        });
                        repaint.request_repaint();
                    }
                    Err(message) => {
                        let _ = events.send(PdfEvent::Failed {
                            generation,
                            message,
                        });
                        repaint.request_repaint();
                    }
                }
            }
            PdfCommand::Search {
                generation,
                query,
                start_page,
            } => {
                let result = document
                    .as_ref()
                    .map(|(_, opened, _)| find_text(opened, &query, start_page))
                    .unwrap_or(Ok(None));
                match result {
                    Ok(result) => {
                        let _ = events.send(PdfEvent::SearchResult { generation, result });
                        repaint.request_repaint();
                    }
                    Err(message) => {
                        let _ = events.send(PdfEvent::Failed {
                            generation,
                            message,
                        });
                        repaint.request_repaint();
                    }
                }
            }
            PdfCommand::Stop => break,
        }
    }
}

fn pdfium() -> Result<&'static Pdfium, String> {
    if let Some(pdfium) = PDFIUM.get() {
        return Ok(pdfium);
    }
    let path = pdfium_library_path()?;
    let bindings = Pdfium::bind_to_library(path)
        .map_err(|error| format!("No se pudo cargar el motor PDFium: {error}"))?;
    let _ = PDFIUM.set(Pdfium::new(bindings));
    PDFIUM
        .get()
        .ok_or_else(|| "No se pudo inicializar el motor PDFium.".to_owned())
}

fn pdfium_library_path() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("KGEN_PDFIUM_LIBRARY") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!(
            "No existe la biblioteca PDFium indicada: {}",
            path.display()
        ));
    }
    let installed = Path::new("/usr/lib/kgen-view/libpdfium.so");
    if installed.is_file() {
        return Ok(installed.to_path_buf());
    }
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let portable = executable
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("libpdfium.so");
    if portable.is_file() {
        return Ok(portable);
    }
    Err("Falta PDFium. Reinstala KGen View para restaurar el motor PDF.".to_owned())
}

fn open_pdf(path: &Path) -> Result<(PdfDocument<'static>, usize), String> {
    let size = std::fs::metadata(path)
        .map_err(|error| format!("No se pudo leer el PDF: {error}"))?
        .len();
    if size > MAX_PDF_BYTES {
        return Err("El PDF supera el límite de tamaño de 512 MiB.".to_owned());
    }
    let document = pdfium()?
        .load_pdf_from_file(path, None)
        .map_err(|error| format!("No se pudo abrir el PDF: {error}"))?;
    let page_count = document.pages().len().max(0) as usize;
    if page_count == 0 {
        return Err("El PDF no contiene páginas.".to_owned());
    }
    if page_count > MAX_PDF_PAGES {
        return Err("El PDF supera el límite de 20 000 páginas.".to_owned());
    }
    Ok((document, page_count))
}

fn render_page(
    document: &PdfDocument<'_>,
    index: usize,
    requested_width: u32,
) -> Result<PdfPageImage, String> {
    let pages = document.pages();
    let page_index = index as PdfPageIndex;
    let page = pages
        .get(page_index)
        .map_err(|error| format!("No se pudo abrir la página {}: {error}", index + 1))?;
    let size = pages
        .page_size(page_index)
        .map_err(|error| format!("No se pudo leer el tamaño de página: {error}"))?;
    let (width, height) =
        target_dimensions(size.width().value, size.height().value, requested_width)?;
    let bitmap = page
        .render_with_config(
            &PdfRenderConfig::new()
                .set_target_width(width as i32)
                .set_maximum_height(height as i32),
        )
        .map_err(|error| format!("No se pudo representar la página: {error}"))?
        .as_image()
        .map_err(|error| format!("No se pudo crear la imagen de la página: {error}"))?
        .into_rgba8();
    Ok(PdfPageImage {
        width: bitmap.width() as usize,
        height: bitmap.height() as usize,
        rgba: bitmap.into_raw(),
    })
}

fn target_dimensions(
    point_width: f32,
    point_height: f32,
    requested_width: u32,
) -> Result<(u32, u32), String> {
    if !point_width.is_finite()
        || !point_height.is_finite()
        || point_width <= 0.0
        || point_height <= 0.0
        || point_width > MAX_PAGE_POINTS
        || point_height > MAX_PAGE_POINTS
    {
        return Err("El PDF contiene una página con dimensiones no válidas.".to_owned());
    }
    let requested_width = f64::from(requested_width.clamp(64, MAX_PAGE_WIDTH));
    let requested_height = requested_width * f64::from(point_height) / f64::from(point_width);
    let pixels = requested_width * requested_height;
    let scale = (f64::from(MAX_PAGE_WIDTH) / requested_width)
        .min(f64::from(MAX_PAGE_HEIGHT) / requested_height)
        .min((MAX_PAGE_PIXELS as f64 / pixels).sqrt());
    let width = (requested_width * scale).floor().max(1.0) as u32;
    let height = (requested_height * scale).floor().max(1.0) as u32;
    Ok((width, height))
}

fn find_text(
    document: &PdfDocument<'_>,
    query: &str,
    start_page: usize,
) -> Result<Option<usize>, String> {
    let pages = document.pages();
    let count = pages.len().max(0) as usize;
    let query = query.to_lowercase();
    for offset in 0..count {
        let index = (start_page + offset) % count;
        let page = pages
            .get(index as PdfPageIndex)
            .map_err(|error| format!("No se pudo buscar en la página {}: {error}", index + 1))?;
        let text = page
            .text()
            .map_err(|error| format!("No se pudo extraer texto del PDF: {error}"))?
            .all();
        if text.to_lowercase().contains(&query) {
            return Ok(Some(index));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::{MAX_PAGE_HEIGHT, MAX_PAGE_PIXELS, MAX_PAGE_WIDTH, target_dimensions};

    #[test]
    fn pdf_render_targets_stay_within_memory_and_side_limits() {
        let (width, height) = target_dimensions(612.0, 792.0, 4096).expect("valid page size");
        assert!(width <= MAX_PAGE_WIDTH);
        assert!(height <= MAX_PAGE_HEIGHT);
        assert!(u64::from(width) * u64::from(height) <= MAX_PAGE_PIXELS);
    }

    #[test]
    fn invalid_pdf_page_sizes_are_rejected() {
        assert!(target_dimensions(f32::NAN, 792.0, 1024).is_err());
        assert!(target_dimensions(0.0, 792.0, 1024).is_err());
    }
}

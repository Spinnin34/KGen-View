//! The only thread that talks to PDFium.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, File},
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, TryRecvError},
    },
    time::{Duration, Instant},
};

use pdfium_render::prelude::{
    PdfAction, PdfBitmap, PdfBitmapFormat, PdfBookmark as Bookmark, PdfColor, PdfDestination,
    PdfDestinationViewSettings, PdfDocument, PdfDocumentMetadataTagType, PdfFormFieldCommon,
    PdfFormFieldOptions, PdfPage, PdfPageAnnotationCommon, PdfPageAnnotationType, PdfPageIndex,
    PdfPageObjectCommon, PdfPageObjectType, PdfPageObjectsCommon, PdfPageRenderRotation, PdfPoints,
    PdfQuadPoints, PdfRect, PdfRenderConfig, Pdfium, PdfiumError, PdfiumInternalError,
};

use super::{
    LinkTarget, MARK_COLORS, MAX_RASTER_PIXELS, PageColors, PageDetails, PageRect, PageSize,
    PdfBookmark, PdfCommand, PdfEvent, PdfField, PdfFieldKind, PdfLink, PdfMark, PdfMatch,
    PdfMetadata, PdfOpenInfo, PdfTarget, PdfTask, PdfTextChar, Pixels, RasterRequest, Shared,
    TextPosition, Wanted,
    forms::{self, FieldEdit},
    geometry::PageSpace,
    line_rects,
    night::{self, NightPage},
    print::PrintJob,
    search::{Needle, snippet},
};
use crate::{
    i18n::Language,
    platform::{clipboard::PreparedImage, open_failure},
};

const MAX_PDF_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_DOCUMENT_PAGES: usize = 20_000;
const MAX_PAGE_POINTS: f32 = 250_000.0;
const MAX_PAGE_ITEMS: usize = 20_000;
const MAX_PAGE_CHARS: usize = 400_000;
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;
const MAX_QUERY_BYTES: usize = 4096;
const MAX_LABEL_BYTES: usize = 4096;
const MAX_FIELD_BYTES: usize = 32_768;
const MAX_BOOKMARKS: usize = 5000;
const MAX_MATCHES: usize = 5000;
const EXPORT_DPI: f32 = 200.0;
/// How long the bookmarks wait for the first page to be asked for.
const FIRST_PAGE_WAIT: Duration = Duration::from_millis(500);
/// Long tasks go in steps of this length, so new orders do not wait.
const STEP: Duration = Duration::from_millis(15);

/// PDFium work outside the reader: the tools of the assistant and of the console.
#[path = "ops.rs"]
pub(crate) mod ops;

static PDFIUM: OnceLock<Pdfium> = OnceLock::new();

type Document = PdfDocument<'static>;

/// Bookmarks whose height in the page is not known yet. PDFium has to load each
/// page for that, which takes seconds in a long book.
struct PlacesJob {
    generation: u64,
    pending: VecDeque<Option<RawPlace>>,
    places: Vec<Option<f32>>,
    /// The first page goes before the bookmarks.
    page_shown: bool,
}

/// A place in the coordinates of the file.
#[derive(Clone, Copy)]
struct RawPlace {
    page: usize,
    x: Option<f32>,
    y: f32,
}

struct SearchJob {
    generation: u64,
    search: u32,
    needle: Needle,
    start: usize,
    scanned: usize,
    found: usize,
}

pub(super) fn run(receiver: &Receiver<(u64, PdfCommand)>, shared: &Shared) {
    let mut worker = Worker {
        shared,
        document: None,
        password: None,
        search: None,
        places: None,
        prints: VecDeque::new(),
        nights: HashMap::new(),
    };
    loop {
        // Orders go first, then what is on screen, and the long tasks fill the gaps.
        let command = if !worker.idle() {
            receiver.try_recv()
        } else {
            match &mut worker.places {
                None => receiver.recv().map_err(|_| TryRecvError::Disconnected),
                Some(job) if job.page_shown => receiver.try_recv(),
                Some(job) => receiver
                    .recv_timeout(FIRST_PAGE_WAIT)
                    .map_err(|error| match error {
                        RecvTimeoutError::Timeout => {
                            job.page_shown = true;
                            TryRecvError::Empty
                        }
                        RecvTimeoutError::Disconnected => TryRecvError::Disconnected,
                    }),
            }
        };
        match command {
            Ok((_, PdfCommand::Stop)) | Err(TryRecvError::Disconnected) => break,
            Ok((generation, command)) => {
                worker.handle(generation, command);
                continue;
            }
            Err(TryRecvError::Empty) => {}
        }
        if let Some(wanted) = shared.next_wanted() {
            worker.draw(wanted);
        } else if worker.search.is_some() {
            worker.search_step();
        } else if !worker.prints.is_empty() {
            worker.print_step();
        } else {
            worker.places_step();
        }
    }
    while !worker.prints.is_empty() {
        worker.print_step();
    }
}

struct Worker<'a> {
    shared: &'a Shared,
    document: Option<Document>,
    password: Option<String>,
    search: Option<SearchJob>,
    places: Option<PlacesJob>,
    prints: VecDeque<PrintJob>,
    /// How the pages change for the night mode.
    nights: HashMap<usize, NightPage>,
}

const NO_DOCUMENT: &str = "No hay un PDF abierto.";

impl Worker<'_> {
    fn idle(&self) -> bool {
        self.search.is_none()
            && self.prints.is_empty()
            && super::lock(&self.shared.wanted).queue.is_empty()
    }

    fn open_document(&self) -> Result<&Document, String> {
        self.document.as_ref().ok_or_else(|| NO_DOCUMENT.to_owned())
    }

    fn close(&mut self) {
        self.search = None;
        self.places = None;
        self.nights.clear();
        // Pages that still have to be printed keep the document open.
        let document = self.document.take();
        if let Some(job) = self.prints.iter_mut().rfind(|job| job.document.is_none()) {
            job.document = document;
        }
    }

    fn handle(&mut self, generation: u64, command: PdfCommand) {
        if let PdfCommand::Close = command {
            self.close();
            return;
        }
        if !self.shared.is_current(generation) {
            return;
        }
        let event = match command {
            PdfCommand::Open { path, password } => {
                self.close();
                match open_quickly(&path, password.as_deref()) {
                    Ok((document, info, pending)) => {
                        self.document = Some(document);
                        self.places = pending.iter().any(Option::is_some).then(|| PlacesJob {
                            generation,
                            places: Vec::with_capacity(pending.len()),
                            pending: pending.into(),
                            page_shown: false,
                        });
                        self.password = password;
                        PdfEvent::Opened {
                            result: Ok(Box::new(info)),
                            needs_password: false,
                        }
                    }
                    Err((error, needs_password)) => PdfEvent::Opened {
                        result: Err(error),
                        needs_password,
                    },
                }
            }
            PdfCommand::Search {
                search,
                query,
                start_page,
            } => {
                self.search = Needle::new(&query)
                    .filter(|_| query.len() <= MAX_QUERY_BYTES)
                    .map(|needle| SearchJob {
                        generation,
                        search,
                        needle,
                        start: start_page,
                        scanned: 0,
                        found: 0,
                    });
                if self.search.is_some() {
                    return;
                }
                PdfEvent::Found {
                    search,
                    matches: Vec::new(),
                    scanned: 0,
                    done: true,
                }
            }
            PdfCommand::CancelSearch => {
                self.search = None;
                return;
            }
            PdfCommand::Text { start, end } => {
                PdfEvent::Text(self.open_document().and_then(|document| {
                    document_text(document, start, end, || self.shared.is_current(generation))
                }))
            }
            PdfCommand::CopyImage { page, quarters } => PdfEvent::CopiedImage(
                self.open_document()
                    .and_then(|document| render_export(document, page, quarters))
                    .and_then(|pixels| {
                        PreparedImage::new(pixels.width, pixels.height, &pixels.bgra)
                    }),
            ),
            PdfCommand::ExportImage {
                page,
                quarters,
                path,
            } => {
                let result = self
                    .open_document()
                    .and_then(|document| render_export(document, page, quarters))
                    .and_then(|pixels| write_png(pixels, &path));
                PdfEvent::Done {
                    task: PdfTask::Exported(path),
                    result,
                }
            }
            PdfCommand::ExtractPages { first, last, path } => {
                let result = self
                    .open_document()
                    .and_then(|document| extract_pages(document, first, last))
                    .and_then(|extracted| {
                        write_safely(&path, |file| save_to(&extracted, file)).map(|_| ())
                    });
                PdfEvent::Done {
                    task: PdfTask::Exported(path),
                    result,
                }
            }
            PdfCommand::EditField {
                page,
                annotation,
                edit,
            } => PdfEvent::FieldChanged(self.edit_field(page, annotation, &edit)),
            PdfCommand::Highlight { start, end, color } => PdfEvent::Highlighted(
                self.open_document()
                    .and_then(|document| highlight(document, start, end, color)),
            ),
            PdfCommand::Save(path) => {
                let result = self.save(&path);
                PdfEvent::Saved { path, result }
            }
            PdfCommand::Print(settings) => {
                self.prints.push_back(PrintJob::new(generation, settings));
                return;
            }
            PdfCommand::Close | PdfCommand::Wake | PdfCommand::Stop => return,
        };
        self.shared.publish(generation, event);
    }

    /// The new file replaces the old one only when it is complete. PDFium reads the open file on
    /// demand, so writing over it would destroy the document.
    fn save(&mut self, path: &Path) -> Result<u64, String> {
        let document = self.document.as_ref().ok_or(NO_DOCUMENT)?;
        let temporary = write_temporary(path, |file| save_to(document, file))?;
        let size = fs::metadata(&temporary).map_or(0, |data| data.len());
        if fs::rename(&temporary, path).is_ok() {
            return Ok(size);
        }
        // Some network drives cannot replace a file while it is open. Continue from memory.
        let result = fs::read(&temporary)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                engine()?
                    .load_pdf_from_byte_vec(bytes, self.password.as_deref())
                    .map_err(|error| error.to_string())
            })
            .and_then(|copy| {
                self.document = Some(copy);
                fs::rename(&temporary, path)
                    .map_err(|error| format!("No se pudo reemplazar el archivo: {error}"))
            });
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result.map(|()| size)
    }

    fn edit_field(
        &mut self,
        page: usize,
        annotation: usize,
        edit: &FieldEdit,
    ) -> Result<(), String> {
        let document = self.open_document()?;
        self.document = Some(edit_field(
            document,
            self.password.as_deref(),
            page,
            annotation,
            edit,
        )?);
        Ok(())
    }

    fn draw(&mut self, wanted: Wanted) {
        let Some(document) = &self.document else {
            return;
        };
        let generation = super::lock(&self.shared.wanted).generation;
        let event = match wanted {
            Wanted::Raster(request) => PdfEvent::Rendered {
                request,
                result: render_page(document, &request, &mut self.nights),
            },
            Wanted::Details { page, revision } => PdfEvent::Details {
                page,
                revision,
                result: page_details(document, page),
            },
        };
        self.shared.publish(generation, event);
        if let Some(job) = &mut self.places
            && let Wanted::Raster(_) = wanted
        {
            job.page_shown = true;
        }
    }

    fn places_step(&mut self) {
        let (Some(job), Some(document)) = (self.places.as_mut(), self.document.as_ref()) else {
            self.places = None;
            return;
        };
        let started = Instant::now();
        while started.elapsed() < STEP {
            let Some(raw) = job.pending.pop_front() else {
                let (generation, places) = (job.generation, std::mem::take(&mut job.places));
                self.places = None;
                self.shared
                    .publish(generation, PdfEvent::BookmarkPlaces(places));
                return;
            };
            job.places
                .push(raw.and_then(|raw| place_height(document, raw)));
        }
    }

    fn search_step(&mut self) {
        let (Some(job), Some(document)) = (self.search.as_mut(), self.document.as_ref()) else {
            self.search = None;
            return;
        };
        let count = document.pages().len().max(0) as usize;
        let started = Instant::now();
        let mut matches = Vec::new();
        while job.scanned < count && job.found < MAX_MATCHES {
            let page = (job.start + job.scanned) % count;
            job.scanned += 1;
            // A damaged page must not hide the results of the others.
            let found = page_matches(document, page, &job.needle).unwrap_or_default();
            job.found += found.len();
            matches.extend(found);
            if started.elapsed() > STEP {
                break;
            }
        }
        let done = job.scanned >= count || job.found >= MAX_MATCHES;
        self.shared.publish(
            job.generation,
            PdfEvent::Found {
                search: job.search,
                matches,
                scanned: job.scanned,
                done,
            },
        );
        if done {
            self.search = None;
        }
    }

    fn print_step(&mut self) {
        let Some(job) = self.prints.front_mut() else {
            return;
        };
        let result = match job.step(self.document.as_ref()) {
            Ok(false) => return,
            Ok(true) => Ok(()),
            Err(error) => Err(error),
        };
        let generation = job.generation;
        let document = self
            .prints
            .pop_front()
            .and_then(|mut job| job.document.take());
        // Another job for the same document can be waiting for it.
        if let Some(next) = self
            .prints
            .iter_mut()
            .rfind(|job| job.generation == generation && job.document.is_none())
        {
            next.document = document;
        }
        self.shared.publish(
            generation,
            PdfEvent::Done {
                task: PdfTask::Printed,
                result,
            },
        );
    }
}

fn engine() -> Result<&'static Pdfium, String> {
    // The library is only loaded once, even if two threads need it at the same time.
    static LOADING: Mutex<()> = Mutex::new(());
    let _loading = LOADING.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(pdfium) = PDFIUM.get() {
        return Ok(pdfium);
    }
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let exe_directory = exe
        .parent()
        .ok_or_else(|| "No se pudo determinar la carpeta de la aplicación.".to_owned())?;
    let portable_directory = exe_directory.join("pdfium");
    // `target/debug/deps` for the tests and `target/debug` for the application.
    let development_directory = exe_directory
        .ancestors()
        .skip(1)
        .take(2)
        .map(|target| target.join("pdfium-deps").join("pdfium"))
        .find(|path| path.join("pdfium.dll").is_file());
    let directory = if portable_directory.join("pdfium.dll").is_file() {
        portable_directory
    } else {
        development_directory.unwrap_or(portable_directory)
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

/// Opens the document with everything about it.
fn open_document(
    path: &Path,
    password: Option<&str>,
) -> Result<(Document, PdfOpenInfo), (String, bool)> {
    let (document, mut info, pending) = open_quickly(path, password)?;
    for (bookmark, raw) in info.bookmarks.iter_mut().zip(pending) {
        if let (Some(target), Some(raw)) = (&mut bookmark.target, raw) {
            target.y = place_height(&document, raw);
        }
    }
    Ok((document, info))
}

type OpenedQuickly = (Document, PdfOpenInfo, Vec<Option<RawPlace>>);

/// Opens the document without the height of the bookmarks, which comes apart.
fn open_quickly(path: &Path, password: Option<&str>) -> Result<OpenedQuickly, (String, bool)> {
    // This module writes its messages in Spanish.
    let explain = |error: &str| open_failure::explain(path, error, Language::Spanish);
    let file_size = fs::metadata(path)
        .map_err(|error| (explain(&error.to_string()), false))?
        .len();
    if file_size > MAX_PDF_BYTES {
        return Err(("El PDF supera el límite de tamaño de 2 GiB.".into(), false));
    }
    let pdfium = engine().map_err(|error| (error, false))?;
    let document = pdfium.load_pdf_from_file(path, password).map_err(|error| {
        let needs_password = matches!(
            error,
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError)
        );
        let message = match error {
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::FormatError) => {
                "El archivo está dañado o no es un PDF.".to_owned()
            }
            PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::SecurityError) => {
                "El PDF usa un tipo de protección que no se puede abrir.".to_owned()
            }
            error => error.to_string(),
        };
        (explain(&message), needs_password)
    })?;
    let pages = document.pages();
    if pages.is_empty() {
        return Err(("El documento PDF no contiene páginas.".into(), false));
    }
    if pages.len() as usize > MAX_DOCUMENT_PAGES {
        return Err(("El PDF supera el límite de 20 000 páginas.".into(), false));
    }
    let valid = |value: f32| value.is_finite() && value > 0.0 && value <= MAX_PAGE_POINTS;
    let page_sizes = pages
        .as_range()
        .map(|index| {
            pages
                .page_size(index)
                .ok()
                .map(|size| PageSize {
                    width: size.width().value,
                    height: size.height().value,
                })
                .filter(|size| valid(size.width) && valid(size.height))
                // One damaged page does not prevent reading the rest.
                .unwrap_or(PageSize {
                    width: 595.0,
                    height: 842.0,
                })
        })
        .collect();
    let (bookmarks, places) = bookmarks(&document);
    let info = PdfOpenInfo {
        path: path.to_path_buf(),
        file_size,
        pages: page_sizes,
        bookmarks,
        metadata: metadata(&document),
    };
    Ok((document, info, places))
}

/// The bookmarks and, for each one, the place that is still in the coordinates of the file.
fn bookmarks(document: &Document) -> (Vec<PdfBookmark>, Vec<Option<RawPlace>>) {
    let mut list = Vec::new();
    let mut places = Vec::new();
    // Damaged documents can have cycles.
    let mut seen = HashSet::new();
    let mut pending: Vec<(Bookmark<'_>, usize)> = document
        .bookmarks()
        .root()
        .into_iter()
        .map(|root| (root, 0))
        .collect();
    while let Some((bookmark, depth)) = pending.pop() {
        if list.len() >= MAX_BOOKMARKS || !seen.insert(bookmark.clone()) {
            continue;
        }
        let target = bookmark
            .destination()
            .and_then(|destination| raw_target(document, &destination));
        places.push(target.and_then(|(_, place)| place));
        list.push(PdfBookmark {
            title: limit_string(
                bookmark.title().unwrap_or_default().trim().to_owned(),
                MAX_LABEL_BYTES,
            ),
            depth,
            target: target.map(|(page, _)| PdfTarget { page, y: None }),
        });
        if let Some(next) = bookmark.next_sibling() {
            pending.push((next, depth));
        }
        if let Some(child) = bookmark.first_child().filter(|_| depth < 32) {
            pending.push((child, depth + 1));
        }
    }
    (list, places)
}

fn target(document: &Document, destination: &PdfDestination<'_>) -> Option<PdfTarget> {
    let (page, place) = raw_target(document, destination)?;
    Some(PdfTarget {
        page,
        y: place.and_then(|place| place_height(document, place)),
    })
}

/// The page of a destination and the place in it, without loading the page.
fn raw_target(
    document: &Document,
    destination: &PdfDestination<'_>,
) -> Option<(usize, Option<RawPlace>)> {
    let index = destination.page_index().ok()?;
    let page = usize::try_from(index).ok()?;
    if index >= document.pages().len() {
        return None;
    }
    let (x, y) = match destination.view_settings().ok()? {
        PdfDestinationViewSettings::SpecificCoordinatesAndZoom(x, y, _) => (x, y),
        PdfDestinationViewSettings::FitPageHorizontallyToWindow(y)
        | PdfDestinationViewSettings::FitBoundsHorizontallyToWindow(y) => (None, y),
        _ => (None, None),
    };
    let place = y.map(|y| RawPlace {
        page,
        x: x.map(|x| x.value),
        y: y.value,
    });
    Some((page, place))
}

/// The height of a place in display space.
fn place_height(document: &Document, place: RawPlace) -> Option<f32> {
    let page = get_page(document, place.page).ok()?;
    let space = page_space(&page);
    let x = place.x.unwrap_or(space.origin.0);
    Some(space.point(x, place.y).1.max(0.0))
}

fn metadata(document: &Document) -> PdfMetadata {
    let value = |tag| {
        let value = document
            .metadata()
            .get(tag)
            .map(|tag| tag.value().trim().to_owned())
            .unwrap_or_default();
        limit_string(value, MAX_LABEL_BYTES)
    };
    PdfMetadata {
        title: value(PdfDocumentMetadataTagType::Title),
        author: value(PdfDocumentMetadataTagType::Author),
        subject: value(PdfDocumentMetadataTagType::Subject),
        keywords: value(PdfDocumentMetadataTagType::Keywords),
        creator: value(PdfDocumentMetadataTagType::Creator),
        producer: value(PdfDocumentMetadataTagType::Producer),
        created: value(PdfDocumentMetadataTagType::CreationDate),
        modified: value(PdfDocumentMetadataTagType::ModificationDate),
    }
}

fn limit_string(mut value: String, max_bytes: usize) -> String {
    if value.len() > max_bytes {
        value.truncate(value.floor_char_boundary(max_bytes));
    }
    value
}

fn get_page<'a>(document: &'a Document, page: usize) -> Result<PdfPage<'a>, String> {
    let index = PdfPageIndex::try_from(page).map_err(|error| error.to_string())?;
    document
        .pages()
        .get(index)
        .map_err(|error| error.to_string())
}

fn page_space(page: &PdfPage<'_>) -> PageSpace {
    let quarters = match page.rotation() {
        Ok(PdfPageRenderRotation::Degrees90) => 1,
        Ok(PdfPageRenderRotation::Degrees180) => 2,
        Ok(PdfPageRenderRotation::Degrees270) => 3,
        _ => 0,
    };
    let bounds = page.boundaries().bounding().map(|bounds| bounds.bounds);
    match bounds {
        Ok(rect) if rect.width().value > 0.0 && rect.height().value > 0.0 => PageSpace {
            origin: (rect.left().value, rect.top().value),
            size: (rect.width().value, rect.height().value),
            quarters,
        },
        _ => {
            let shown = (page.width().value, page.height().value);
            let size = if quarters % 2 == 1 {
                (shown.1, shown.0)
            } else {
                shown
            };
            PageSpace {
                origin: (0.0, size.1),
                size,
                quarters,
            }
        }
    }
}

fn display_rect(space: &PageSpace, rect: &PdfRect) -> PageRect {
    space.rect(
        rect.left().value,
        rect.bottom().value,
        rect.right().value,
        rect.top().value,
    )
}

fn page_details(document: &Document, index: usize) -> Result<PageDetails, String> {
    let page = get_page(document, index)?;
    let space = page_space(&page);
    let mut details = PageDetails::default();
    if let Ok(text) = page.text() {
        details.chars = text
            .chars()
            .iter()
            .take(MAX_PAGE_CHARS)
            .map(|char| PdfTextChar {
                value: char.unicode_char().unwrap_or('\u{fffd}'),
                rect: char
                    .loose_bounds()
                    .ok()
                    .map(|rect| display_rect(&space, &rect)),
            })
            .collect();
    }
    for link in page.links().iter().take(MAX_PAGE_ITEMS) {
        let Ok(rect) = link.rect() else { continue };
        let web = link
            .action()
            .as_ref()
            .and_then(PdfAction::as_uri_action)
            .and_then(|action| action.uri().ok());
        let place = || {
            link.destination()
                .and_then(|destination| target(document, &destination))
        };
        let target = match web {
            Some(uri) => LinkTarget::Web(limit_string(uri, MAX_LABEL_BYTES)),
            None => match place() {
                Some(place) => LinkTarget::Place(place),
                None => continue,
            },
        };
        let link = PdfLink {
            rect: display_rect(&space, &rect),
            target,
        };
        // PDFium repeats a link for each annotation before it.
        if details.links.last() != Some(&link) {
            details.links.push(link);
        }
    }
    written_links(&mut details);
    for annotation_index in 0..page.annotations().len().min(MAX_PAGE_ITEMS) {
        let Ok(annotation) = page.annotations().get(annotation_index) else {
            continue;
        };
        if annotation.annotation_type() == PdfPageAnnotationType::Highlight {
            details.marks.push(PdfMark {
                rects: highlight_rects(&annotation, &space),
                color: None,
            });
            continue;
        }
        let (Some(field), Ok(rect)) = (annotation.as_form_field(), annotation.bounds()) else {
            continue;
        };
        if field.is_read_only() {
            continue;
        }
        let mut options = Vec::new();
        let labels = |list: &PdfFormFieldOptions<'_>| {
            list.iter()
                .take(1000)
                .map(|option| option.label().cloned().unwrap_or_default())
                .collect()
        };
        let (kind, value) = if let Some(text) = field.as_text_field() {
            let multiline = text.is_multiline();
            (PdfFieldKind::Text { multiline }, text.value())
        } else if let Some(combo) = field.as_combo_box_field() {
            options = labels(combo.options());
            (PdfFieldKind::Choice, combo.value())
        } else if let Some(list) = field.as_list_box_field() {
            options = labels(list.options());
            (PdfFieldKind::Choice, list.value())
        } else if let Some(checkbox) = field.as_checkbox_field() {
            // The value belongs to every box with this name. `find_checked` reads each one.
            let marked = checkbox
                .group_value()
                .is_some_and(|value| !value.is_empty() && value != "Off");
            (PdfFieldKind::CheckBox, marked.then(|| "on".to_owned()))
        } else if let Some(radio) = field.as_radio_button_field() {
            let chosen = radio.is_checked().unwrap_or(false);
            (PdfFieldKind::Radio, chosen.then(|| "on".to_owned()))
        } else {
            continue;
        };
        details.fields.push(PdfField {
            page: index,
            annotation: annotation_index,
            name: limit_string(field.name().unwrap_or_default(), MAX_LABEL_BYTES),
            value: limit_string(
                value.unwrap_or_default().replace('\r', "\n"),
                MAX_FIELD_BYTES,
            ),
            kind,
            options,
            rect: display_rect(&space, &rect),
        });
    }
    find_checked(document, index, &mut details.fields);
    find_mark_colors(&page, &mut details.marks);
    Ok(details)
}

/// Boxes can share a name, and then the value of the form does not say which one has the mark.
fn find_checked(document: &Document, page: usize, fields: &mut [PdfField]) {
    let is_marked = |field: &PdfField| field.kind == PdfFieldKind::CheckBox && field.value == "on";
    let shared = fields.iter().any(|field| {
        is_marked(field)
            && fields
                .iter()
                .any(|other| other.annotation != field.annotation && other.name == field.name)
    });
    if !shared {
        return;
    }
    let boxes: Vec<_> = fields
        .iter()
        .filter(|field| is_marked(field))
        .map(|field| field.annotation)
        .collect();
    let states = document
        .save_to_bytes()
        .ok()
        .and_then(|bytes| forms::checked(&bytes, page, &boxes));
    let Some(states) = states else { return };
    for (annotation, checked) in boxes.iter().zip(states) {
        if let Some(field) = fields.iter_mut().find(|it| it.annotation == *annotation)
            && !checked
        {
            field.value.clear();
        }
    }
}

/// Addresses that are only text on the page.
fn written_links(details: &mut PageDetails) {
    const PREFIX: &str = "https://";
    let chars = &details.chars;
    let mut links = Vec::new();
    let mut start = 0;
    while start + PREFIX.len() < chars.len() {
        let is_link = PREFIX
            .chars()
            .zip(&chars[start..])
            .all(|(wanted, char)| char.value == wanted);
        if !is_link {
            start += 1;
            continue;
        }
        let mut end = start;
        while end < chars.len()
            && !chars[end].value.is_whitespace()
            && !chars[end].value.is_control()
        {
            end += 1;
        }
        while matches!(
            chars[end - 1].value,
            '.' | ',' | ';' | ':' | ')' | ']' | '>' | '"' | '\''
        ) {
            end -= 1;
        }
        let uri: String = chars[start..end].iter().map(|char| char.value).collect();
        for rect in line_rects(chars[start..end].iter().filter_map(|char| char.rect)) {
            if !details.links.iter().any(|link| link.rect.overlaps(&rect)) {
                links.push(PdfLink {
                    rect,
                    target: LinkTarget::Web(uri.clone()),
                });
            }
        }
        start = end.max(start + 1);
    }
    details.links.append(&mut links);
}

fn rotation(quarters: u16) -> PdfPageRenderRotation {
    match quarters % 4 {
        1 => PdfPageRenderRotation::Degrees90,
        2 => PdfPageRenderRotation::Degrees180,
        3 => PdfPageRenderRotation::Degrees270,
        _ => PdfPageRenderRotation::None,
    }
}

fn render_page(
    document: &Document,
    request: &RasterRequest,
    nights: &mut HashMap<usize, NightPage>,
) -> Result<Pixels, String> {
    let page = get_page(document, request.page)?;
    let (left, top, width, height) =
        request
            .region
            .unwrap_or((0, 0, request.size.0, request.size.1));
    let mut pixels = render(
        &page,
        request.size,
        (left, top),
        (width, height),
        request.quarters,
        false,
    )?;
    let kept = if request.colors == PageColors::Night {
        nights
            .entry(request.page)
            .or_insert_with(|| night_page(&page))
            .kept(request.size, (left, top), (width, height), request.quarters)
    } else {
        Vec::new()
    };
    request
        .colors
        .apply(&mut pixels.bgra, width as usize, &kept);
    Ok(pixels)
}

/// Looks for the photos and the dark parts of a page. When it fails, everything changes.
fn night_page(page: &PdfPage<'_>) -> NightPage {
    let (width, height) = (page.width().value, page.height().value);
    let size = fitted((width, height), (240.0, 240.0));
    let Ok(sample) = render(page, size, (0, 0), size, 0, false) else {
        return NightPage::default();
    };
    let space = page_space(page);
    let parts = page
        .objects()
        .iter()
        .take(MAX_PAGE_ITEMS)
        .filter_map(|object| {
            let photo = match object.object_type() {
                PdfPageObjectType::Image => true,
                PdfPageObjectType::Path => false,
                _ => return None,
            };
            let rect = display_rect(&space, &object.bounds().ok()?.to_rect());
            Some(night::Part {
                photo,
                area: [
                    rect.left / width,
                    rect.top / height,
                    rect.right / width,
                    rect.bottom / height,
                ],
            })
        });
    NightPage::new(&sample, parts)
}

fn render(
    page: &PdfPage<'_>,
    full: (u32, u32),
    origin: (u32, u32),
    size: (u32, u32),
    quarters: u16,
    printing: bool,
) -> Result<Pixels, String> {
    // Leave some room over the limit of the viewer for its rounding.
    if size.0 == 0 || size.1 == 0 || size.0 as f32 * size.1 as f32 > MAX_RASTER_PIXELS * 1.2 {
        return Err("El tamaño de la página supera el límite de memoria.".into());
    }
    let config = PdfRenderConfig::new()
        .set_fixed_size(full.0 as i32, full.1 as i32)
        .set_origin(-(origin.0 as i32), -(origin.1 as i32))
        .rotate(rotation(quarters), false)
        .set_reverse_byte_order(false)
        .use_print_quality(printing);
    let mut bitmap = PdfBitmap::empty(size.0 as i32, size.1 as i32, PdfBitmapFormat::BGRA)
        .map_err(|error| error.to_string())?;
    page.render_into_bitmap_with_config(&mut bitmap, &config)
        .map_err(|error| error.to_string())?;
    let mut bgra = bitmap.as_raw_bytes();
    if bgra.len() != size.0 as usize * size.1 as usize * 4 {
        return Err("PDFium devolvió una página con datos incompletos.".into());
    }
    PageColors::Original.apply(&mut bgra, size.0 as usize, &[]);
    Ok(Pixels {
        width: size.0,
        height: size.1,
        bgra,
    })
}

/// Fits a page of the given size in points inside an area in pixels.
fn fitted(page: (f32, f32), area: (f32, f32)) -> (u32, u32) {
    let limit = (MAX_RASTER_PIXELS / (page.0 * page.1)).sqrt();
    let scale = (area.0 / page.0).min(area.1 / page.1).min(limit);
    (
        (page.0 * scale).round().max(1.0) as u32,
        (page.1 * scale).round().max(1.0) as u32,
    )
}

/// Turns the page when the paper has the other orientation.
pub(super) fn render_print_page(
    document: &PdfDocument<'_>,
    index: usize,
    area: (f32, f32),
) -> Result<Pixels, String> {
    let index = PdfPageIndex::try_from(index).map_err(|error| error.to_string())?;
    let page = document
        .pages()
        .get(index)
        .map_err(|error| error.to_string())?;
    let (width, height) = (page.width().value, page.height().value);
    let turn = (width > height) != (area.0 > area.1) && width != height;
    let shown = if turn {
        (height, width)
    } else {
        (width, height)
    };
    let size = fitted(shown, area);
    render(&page, size, (0, 0), size, u16::from(turn), true)
}

fn render_export(document: &Document, index: usize, quarters: u16) -> Result<Pixels, String> {
    let page = get_page(document, index)?;
    let (width, height) = (page.width().value, page.height().value);
    let shown = if quarters % 2 == 1 {
        (height, width)
    } else {
        (width, height)
    };
    let scale = EXPORT_DPI / 72.0;
    let size = fitted(shown, (shown.0 * scale, shown.1 * scale));
    render(&page, size, (0, 0), size, quarters, false)
}

fn page_chars(document: &Document, index: usize) -> Result<Vec<char>, String> {
    let page = get_page(document, index)?;
    let text = page.text().map_err(|error| error.to_string())?;
    Ok(text
        .chars()
        .iter()
        .take(MAX_PAGE_CHARS)
        .map(|char| char.unicode_char().unwrap_or('\u{fffd}'))
        .collect())
}

fn page_matches(
    document: &Document,
    index: usize,
    needle: &Needle,
) -> Result<Vec<PdfMatch>, String> {
    let chars = page_chars(document, index)?;
    let found = needle.find(&chars);
    if found.is_empty() {
        return Ok(Vec::new());
    }
    let page = get_page(document, index)?;
    let space = page_space(&page);
    let text = page.text().map_err(|error| error.to_string())?;
    let list = text.chars();
    Ok(found
        .into_iter()
        .map(|range| PdfMatch {
            page: index,
            rects: line_rects((range.0..=range.1).filter_map(|index| {
                let rect = list.get(index as _).ok()?.loose_bounds().ok()?;
                Some(display_rect(&space, &rect))
            })),
            snippet: snippet(&chars, range),
        })
        .collect())
}

/// Text between two characters, also of different pages.
fn document_text(
    document: &Document,
    start: TextPosition,
    end: TextPosition,
    is_current: impl Fn() -> bool,
) -> Result<String, String> {
    let last_page = end.0.min((document.pages().len().max(1) - 1) as usize);
    let mut text = String::new();
    for page in start.0..=last_page {
        if !is_current() {
            break;
        }
        let chars = page_chars(document, page)?;
        let first = if page == start.0 { start.1 } else { 0 };
        let last = if page == end.0 { end.1 } else { usize::MAX };
        if page != start.0 && !text.is_empty() {
            text.push_str("\r\n");
        }
        text.extend(
            chars
                .iter()
                .take(last.saturating_add(1))
                .skip(first)
                .map(|value| match value {
                    // The hyphen that splits a word between two lines.
                    '\u{2}' | '\u{fffe}' => '-',
                    value => *value,
                })
                .filter(|value| !value.is_control() || matches!(value, '\r' | '\n' | '\t')),
        );
        if text.len() > MAX_TEXT_BYTES {
            return Ok(limit_string(text, MAX_TEXT_BYTES));
        }
    }
    Ok(text)
}

fn highlight_rects(annotation: &impl PdfPageAnnotationCommon, space: &PageSpace) -> Vec<PageRect> {
    let quads: Vec<_> = annotation
        .attachment_points()
        .iter()
        .map(|quad| display_rect(space, &quad.to_rect()))
        .collect();
    if quads.is_empty() {
        annotation
            .bounds()
            .map(|rect| vec![display_rect(space, &rect)])
            .unwrap_or_default()
    } else {
        quads
    }
}

fn mark_color(value: u32) -> PdfColor {
    let part = |shift: u32| (value >> shift & 0xff) as u8;
    PdfColor::new(part(16), part(8), part(0), 255)
}

/// Finds the color of each highlight in a picture of the page. The library reads it from the
/// annotation as if it was another kind of object, which breaks the memory of PDFium.
fn find_mark_colors(page: &PdfPage<'_>, marks: &mut [PdfMark]) {
    if marks.is_empty() {
        return;
    }
    let points = (page.width().value, page.height().value);
    let size = fitted(points, points);
    let Ok(picture) = render(page, size, (0, 0), size, 0, false) else {
        return;
    };
    let (x, y) = (size.0 as f32 / points.0, size.1 as f32 / points.1);
    for mark in marks {
        let mut counts = [0_usize; MARK_COLORS.len()];
        for rect in &mark.rects {
            let columns = (rect.left * x).max(0.0) as u32..(rect.right * x).max(0.0) as u32;
            let rows =
                (rect.top * y).max(0.0) as u32..((rect.bottom * y).max(0.0) as u32).min(size.1);
            for row in rows {
                for column in columns.clone().take_while(|column| *column < size.0) {
                    let at = (row as usize * size.0 as usize + column as usize) * 4;
                    let Some(&[blue, green, red]) = picture.bgra.get(at..at + 3) else {
                        break;
                    };
                    for (count, color) in counts.iter_mut().zip(MARK_COLORS) {
                        let [_, r, g, b] = color.to_be_bytes();
                        let far = red.abs_diff(r).max(green.abs_diff(g)).max(blue.abs_diff(b));
                        *count += usize::from(far < 4);
                    }
                }
            }
        }
        mark.color = (0..counts.len())
            .max_by_key(|color| counts[*color])
            .filter(|color| counts[*color] > 0);
    }
}

/// Marks text with a standard highlight, or removes the ones that it touches when there is no
/// color.
fn highlight(
    document: &Document,
    start: TextPosition,
    end: TextPosition,
    color: Option<usize>,
) -> Result<(), String> {
    let message = |error: PdfiumError| error.to_string();
    let last_page = end.0.min((document.pages().len().max(1) - 1) as usize);
    for index in start.0..=last_page {
        let mut page = get_page(document, index)?;
        let space = page_space(&page);
        let first = if index == start.0 { start.1 } else { 0 };
        let last = if index == end.0 { end.1 } else { usize::MAX };
        let rects = {
            let text = page.text().map_err(message)?;
            line_rects(
                text.chars()
                    .iter()
                    .take(last.saturating_add(1).min(MAX_PAGE_CHARS))
                    .skip(first)
                    .filter(|char| char.unicode_char().is_some_and(|c| !c.is_whitespace()))
                    .filter_map(|char| char.loose_bounds().ok())
                    .map(|rect| display_rect(&space, &rect)),
            )
        };
        let Some(bounds) = rects.iter().copied().reduce(|a, b| a.union(&b)) else {
            continue;
        };
        // Marking the same text again only changes its color.
        let replaced = |marks: Vec<PageRect>| {
            let touches = |mark: &PageRect| {
                rects
                    .iter()
                    .any(|rect| mark.is_inside(rect, color.is_some()))
            };
            if color.is_some() {
                marks.iter().all(touches)
            } else {
                marks.iter().any(touches)
            }
        };
        for annotation_index in (0..page.annotations().len()).rev() {
            let Ok(annotation) = page.annotations_mut().get(annotation_index) else {
                continue;
            };
            if annotation.annotation_type() == PdfPageAnnotationType::Highlight
                && replaced(highlight_rects(&annotation, &space))
            {
                page.annotations_mut()
                    .delete_annotation(annotation)
                    .map_err(message)?;
            }
        }
        let Some(color) = color.and_then(|color| MARK_COLORS.get(color)) else {
            continue;
        };
        let mut annotation = page
            .annotations_mut()
            .create_highlight_annotation()
            .map_err(message)?;
        annotation
            .set_stroke_color(mark_color(*color))
            .map_err(message)?;
        let (left, bottom, right, top) = space.user_rect(&bounds);
        annotation
            .set_bounds(PdfRect::new_from_values(bottom, left, top, right))
            .map_err(message)?;
        for rect in &rects {
            // Some space between the lines.
            let trim = (rect.bottom - rect.top) * 0.06;
            let rect = PageRect::new(rect.left, rect.top + trim, rect.right, rect.bottom - trim);
            let (left, bottom, right, top) = space.user_rect(&rect);
            let points = [left, top, right, top, left, bottom, right, bottom].map(PdfPoints::new);
            let [x1, y1, x2, y2, x3, y3, x4, y4] = points;
            annotation
                .attachment_points_mut()
                .create_attachment_point_at_end(PdfQuadPoints::new(x1, y1, x2, y2, x3, y3, x4, y4))
                .map_err(message)?;
        }
        let _ = annotation.set_is_printed(true);
    }
    Ok(())
}

/// The document with a field changed.
fn edit_field(
    document: &Document,
    password: Option<&str>,
    page: usize,
    annotation: usize,
    edit: &FieldEdit,
) -> Result<Document, String> {
    if let FieldEdit::Text(value) = edit
        && (value.len() > MAX_FIELD_BYTES || value.contains('\0'))
    {
        return Err("El valor del campo no es válido.".into());
    }
    let message = |error: PdfiumError| error.to_string();
    let bounds = get_page(document, page)?
        .annotations()
        .get(annotation)
        .and_then(|annotation| annotation.bounds())
        .map_err(message)?;
    let center = (
        (bounds.left().value + bounds.right().value) / 2.0,
        (bounds.bottom().value + bounds.top().value) / 2.0,
    );
    let bytes = document.save_to_bytes().map_err(message)?;
    let bytes = forms::edit(&bytes, password, page, center, edit)?;
    engine()?
        .load_pdf_from_byte_vec(bytes, password)
        .map_err(message)
}

fn extract_pages(document: &Document, first: usize, last: usize) -> Result<Document, String> {
    let index = |page: usize| PdfPageIndex::try_from(page).map_err(|error| error.to_string());
    let mut extracted = engine()?
        .create_new_pdf()
        .map_err(|error| error.to_string())?;
    extracted
        .pages_mut()
        .copy_page_range_from_document(document, index(first)?..=index(last)?, 0)
        .map_err(|error| error.to_string())?;
    Ok(extracted)
}

fn save_to(document: &Document, file: &mut File) -> Result<(), String> {
    // PDFium wants to own its writer for as long as it lives.
    let mut writer = file.try_clone().map_err(|error| error.to_string())?;
    document
        .save_to_writer(&mut writer)
        .map_err(|error| error.to_string())
}

fn write_png(mut pixels: Pixels, path: &Path) -> Result<(), String> {
    for pixel in pixels.bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let image = image::RgbaImage::from_raw(pixels.width, pixels.height, pixels.bgra)
        .ok_or("La imagen de la página está incompleta.")?;
    let image = image::DynamicImage::ImageRgba8(image).into_rgb8();
    write_safely(path, |file| {
        image
            .write_to(&mut std::io::BufWriter::new(file), image::ImageFormat::Png)
            .map_err(|error| error.to_string())
    })
    .map(|_| ())
}

fn write_temporary(
    path: &Path,
    write: impl FnOnce(&mut File) -> Result<(), String>,
) -> Result<PathBuf, String> {
    let name = path
        .file_name()
        .ok_or("El nombre del archivo no es válido.")?
        .to_string_lossy();
    let temporary = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let result = File::create(&temporary)
        .map_err(|error| error.to_string())
        .and_then(|mut file| {
            write(&mut file)?;
            file.sync_all().map_err(|error| error.to_string())
        });
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(format!("No se pudo guardar el archivo: {error}"));
    }
    Ok(temporary)
}

fn write_safely(
    path: &Path,
    write: impl FnOnce(&mut File) -> Result<(), String>,
) -> Result<(), String> {
    let temporary = write_temporary(path, write)?;
    fs::rename(&temporary, path).map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("No se pudo guardar el archivo: {error}")
    })
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;

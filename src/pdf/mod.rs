//! Background PDF loading, rendering, text search, printing and editing.
//!
//! PDFium is initialized once on the worker thread and kept process-wide. The UI only receives
//! owned page pixels and document summaries, so it never calls into PDFium or waits on disk I/O.

mod forms;
mod geometry;
mod night;
mod print;
mod search;
mod worker;

pub(crate) use forms::FieldEdit;
pub(crate) use geometry::{PageRect, line_rects, rotate_point, unrotate_point};
pub(crate) use print::{PrintSettings, PrinterDc};
pub(crate) use search::Snippet;
pub(crate) use worker::ops;

use std::{
    collections::{HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::PostMessageW,
};

use crate::platform::clipboard::PreparedImage;

const WM_PDF_DONE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 19;
/// Pixels of one rendered image. Larger pages are drawn from a detail of the visible part.
pub(crate) const MAX_RASTER_PIXELS: f32 = 14_000_000.0;
pub(crate) const MAX_RASTER_SIDE: f32 = 8192.0;

#[derive(Clone, Copy, Debug)]
pub(crate) struct PageSize {
    pub width: f32,
    pub height: f32,
}

/// A place in the document. `y` is in display space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PdfTarget {
    pub page: usize,
    pub y: Option<f32>,
}

#[derive(Clone, Debug)]
pub(crate) struct PdfBookmark {
    pub title: String,
    pub depth: usize,
    pub target: Option<PdfTarget>,
}

#[derive(Clone, Debug)]
pub(crate) struct PdfField {
    pub page: usize,
    pub annotation: usize,
    pub name: String,
    pub value: String,
    pub kind: PdfFieldKind,
    pub options: Vec<String>,
    pub rect: PageRect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PdfFieldKind {
    Text {
        multiline: bool,
    },
    CheckBox,
    Radio,
    /// A list or a drop-down.
    Choice,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LinkTarget {
    Web(String),
    Place(PdfTarget),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PdfLink {
    pub rect: PageRect,
    pub target: LinkTarget,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PdfTextChar {
    pub value: char,
    pub rect: Option<PageRect>,
}

/// Soft colors of the highlights, so the text stays easy to read over them.
pub(crate) const MARK_COLORS: [u32; 6] =
    [0xffe680, 0xb4ebad, 0xabd9ff, 0xffc0da, 0xffb8ad, 0xd8c4ff];

/// The same colors for lines and letters, dark enough to read them over white.
const INK_COLORS: [u32; MARK_COLORS.len()] =
    [0xb86e00, 0x15803d, 0x1d5fd1, 0xd6246e, 0xd92d20, 0x7c3aed];

/// Names of the colors for the assistant, in the same order.
pub(crate) const COLOR_NAMES: [&str; MARK_COLORS.len()] =
    ["yellow", "green", "blue", "pink", "red", "purple"];

/// What a mark does to the text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum MarkStyle {
    #[default]
    Highlight,
    Underline,
    Strike,
    /// Another color for the letters.
    Text,
}

impl MarkStyle {
    pub const ALL: [Self; 4] = [Self::Highlight, Self::Underline, Self::Strike, Self::Text];
    /// Names for the assistant, in the same order.
    pub const NAMES: [&str; 4] = ["highlight", "underline", "strikeout", "text"];

    pub fn named(name: &str) -> Option<Self> {
        let at = Self::NAMES.iter().position(|known| *known == name)?;
        Some(Self::ALL[at])
    }

    pub fn colors(self) -> &'static [u32; MARK_COLORS.len()] {
        match self {
            Self::Highlight => &MARK_COLORS,
            _ => &INK_COLORS,
        }
    }
}

/// Text marked together.
#[derive(Clone, Debug)]
pub(crate) struct PdfMark {
    pub rects: Vec<PageRect>,
    pub style: MarkStyle,
    /// One of the colors of the style. Other programs can use any color.
    pub color: Option<usize>,
}

/// Everything in a page that reacts to the mouse.
#[derive(Clone, Debug, Default)]
pub(crate) struct PageDetails {
    pub chars: Vec<PdfTextChar>,
    pub links: Vec<PdfLink>,
    pub fields: Vec<PdfField>,
    pub marks: Vec<PdfMark>,
}

#[derive(Clone, Debug)]
pub(crate) struct PdfMatch {
    pub page: usize,
    pub rects: Vec<PageRect>,
    pub snippet: Snippet,
}

/// A character of a page. The last page can use `usize::MAX` for its end.
pub(crate) type TextPosition = (usize, usize);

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
    pub metadata: PdfMetadata,
}

/// Colors of the page while reading. They do not change the file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) enum PageColors {
    #[default]
    Original,
    Night,
}

impl PageColors {
    /// Color of blank paper.
    pub fn paper(self) -> u32 {
        match self {
            Self::Original => 0xffffff,
            Self::Night => 0x1c1c20,
        }
    }

    /// `kept` are the parts that look the same at night: left, top, right and bottom. Their first
    /// and last pixels can be half paper and take the darkest side.
    fn apply(self, bgra: &mut [u8], width: usize, kept: &[[i32; 4]]) {
        let paper = self.paper().to_le_bytes();
        match self {
            Self::Original => {
                for pixel in bgra.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
            }
            Self::Night => {
                // Light and dark change places and every color keeps its hue.
                for (at, pixel) in bgra.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    pixel[3] = 255;
                    let (x, y) = ((at % width.max(1)) as i32, (at / width.max(1)) as i32);
                    let inside = |edge: i32| {
                        kept.iter().any(|part| {
                            x >= part[0] + edge
                                && y >= part[1] + edge
                                && x < part[2] - edge
                                && y < part[3] - edge
                        })
                    };
                    if !kept.is_empty() && inside(1) {
                        continue;
                    }
                    let color = [pixel[0], pixel[1], pixel[2]];
                    let high = i32::from(color[0].max(color[1]).max(color[2]));
                    let low = i32::from(color[0].min(color[1]).min(color[2]));
                    for channel in 0..3 {
                        let value = i32::from(color[channel]) + 255 - high - low;
                        let floor = i32::from(paper[channel]);
                        pixel[channel] = (floor + value * (232 - floor) / 255).clamp(0, 255) as u8;
                    }
                    let light = |color: &[u8]| color.iter().map(|c| u32::from(*c)).sum::<u32>();
                    if !kept.is_empty() && inside(0) && light(&color) < light(&pixel[..3]) {
                        pixel[..3].copy_from_slice(&color);
                    }
                }
            }
        }
    }
}

/// Part of a page in pixels: left, top, width and height.
pub(crate) type RasterRegion = (u32, u32, u32, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct RasterRequest {
    pub page: usize,
    pub thumbnail: bool,
    /// Size of the whole page in pixels, already turned.
    pub size: (u32, u32),
    pub region: Option<RasterRegion>,
    pub quarters: u16,
    pub colors: PageColors,
    /// Changes with each edit of the document.
    pub revision: u32,
}

/// Work for what is on screen. Only the newest list counts, so scrolling quickly over many pages
/// does not leave them all waiting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Wanted {
    Raster(RasterRequest),
    Details { page: usize, revision: u32 },
}

pub(crate) struct Pixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// Work that only reports its end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PdfTask {
    Printed,
    Exported(PathBuf),
}

pub(crate) enum PdfEvent {
    Opened {
        result: Result<Box<PdfOpenInfo>, String>,
        needs_password: bool,
    },
    /// The height of each bookmark in its page, once the document is on screen.
    BookmarkPlaces(Vec<Option<f32>>),
    Rendered {
        request: RasterRequest,
        result: Result<Pixels, String>,
    },
    Details {
        page: usize,
        revision: u32,
        result: Result<PageDetails, String>,
    },
    Text(Result<String, String>),
    CopiedImage(Result<PreparedImage, String>),
    Found {
        search: u32,
        matches: Vec<PdfMatch>,
        /// Pages read so far.
        scanned: usize,
        done: bool,
    },
    FieldChanged(Result<(), String>),
    Marked(Result<(), String>),
    Saved {
        path: PathBuf,
        result: Result<u64, String>,
    },
    Done {
        task: PdfTask,
        result: Result<(), String>,
    },
}

enum PdfCommand {
    Open {
        path: PathBuf,
        password: Option<String>,
    },
    Search {
        search: u32,
        query: String,
        start_page: usize,
    },
    CancelSearch,
    Text {
        start: TextPosition,
        end: TextPosition,
    },
    CopyImage {
        page: usize,
        quarters: u16,
    },
    ExportImage {
        page: usize,
        quarters: u16,
        path: PathBuf,
    },
    ExtractPages {
        first: usize,
        last: usize,
        path: PathBuf,
    },
    EditField {
        page: usize,
        annotation: usize,
        edit: FieldEdit,
    },
    Mark {
        start: TextPosition,
        end: TextPosition,
        /// Without a style, marks of any kind go away.
        style: Option<MarkStyle>,
        /// Without a color, the marks that the text touches go away.
        color: Option<u32>,
    },
    Save(PathBuf),
    Print(PrintSettings),
    Close,
    /// The list of wanted work changed.
    Wake,
    Stop,
}

#[derive(Default)]
struct WantedWork {
    queue: VecDeque<Wanted>,
    /// Already started, and not yet read by the UI.
    started: HashSet<Wanted>,
    generation: u64,
}

struct Shared {
    latest_generation: AtomicU64,
    wanted: Mutex<WantedWork>,
    results: Mutex<Vec<(u64, PdfEvent)>>,
    hwnd: std::sync::atomic::AtomicUsize,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

impl Shared {
    fn is_current(&self, generation: u64) -> bool {
        self.latest_generation.load(Ordering::Acquire) == generation
    }

    fn next_wanted(&self) -> Option<Wanted> {
        let mut wanted = lock(&self.wanted);
        if !self.is_current(wanted.generation) {
            wanted.queue.clear();
        }
        let next = wanted.queue.pop_front()?;
        wanted.started.insert(next);
        Some(next)
    }

    fn publish(&self, generation: u64, event: PdfEvent) {
        lock(&self.results).push((generation, event));
        let hwnd = HWND(self.hwnd.load(Ordering::Acquire) as *mut _);
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_PDF_DONE, WPARAM(0), LPARAM(0));
        }
    }
}

pub(crate) struct PdfService {
    sender: Option<Sender<(u64, PdfCommand)>>,
    worker: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
}

impl PdfService {
    pub fn new() -> Self {
        Self {
            sender: None,
            worker: None,
            shared: Arc::new(Shared {
                latest_generation: AtomicU64::new(0),
                wanted: Mutex::default(),
                results: Mutex::default(),
                hwnd: Default::default(),
            }),
        }
    }

    pub fn start(&mut self, hwnd: HWND) {
        if self.worker.is_some() {
            return;
        }
        self.shared.hwnd.store(hwnd.0 as usize, Ordering::Release);
        let (sender, receiver) = mpsc::channel();
        let shared = self.shared.clone();
        match thread::Builder::new()
            .name("kgen-pdfium".into())
            .spawn(move || worker::run(&receiver, &shared))
        {
            Ok(worker) => {
                self.sender = Some(sender);
                self.worker = Some(worker);
            }
            Err(error) => eprintln!("KGen View could not start the PDF worker: {error}"),
        }
    }

    pub fn open(&self, generation: u64, path: PathBuf, password: Option<String>) {
        self.begin(generation);
        self.send(generation, PdfCommand::Open { path, password });
    }

    pub fn close(&self, generation: u64) {
        self.begin(generation);
        self.send(generation, PdfCommand::Close);
    }

    fn begin(&self, generation: u64) {
        self.shared
            .latest_generation
            .store(generation, Ordering::Release);
        *lock(&self.shared.wanted) = WantedWork {
            generation,
            ..Default::default()
        };
    }

    /// Replaces the pending work for the screen, the most important first.
    pub fn want(&self, generation: u64, list: impl IntoIterator<Item = Wanted>) {
        let mut wanted = lock(&self.shared.wanted);
        if wanted.generation != generation {
            return;
        }
        let queue: VecDeque<_> = list
            .into_iter()
            .filter(|item| !wanted.started.contains(item))
            .collect();
        let changed = queue != wanted.queue && !queue.is_empty();
        wanted.queue = queue;
        drop(wanted);
        if changed {
            self.send(generation, PdfCommand::Wake);
        }
    }

    pub fn search(&self, generation: u64, search: u32, query: String, start_page: usize) {
        self.send(
            generation,
            PdfCommand::Search {
                search,
                query,
                start_page,
            },
        );
    }

    pub fn cancel_search(&self, generation: u64) {
        self.send(generation, PdfCommand::CancelSearch);
    }

    pub fn text(&self, generation: u64, start: TextPosition, end: TextPosition) {
        self.send(generation, PdfCommand::Text { start, end });
    }

    pub fn copy_image(&self, generation: u64, page: usize, quarters: u16) {
        self.send(generation, PdfCommand::CopyImage { page, quarters });
    }

    pub fn export_image(&self, generation: u64, page: usize, quarters: u16, path: PathBuf) {
        self.send(
            generation,
            PdfCommand::ExportImage {
                page,
                quarters,
                path,
            },
        );
    }

    pub fn extract_pages(&self, generation: u64, first: usize, last: usize, path: PathBuf) {
        self.send(generation, PdfCommand::ExtractPages { first, last, path });
    }

    pub fn edit_field(&self, generation: u64, page: usize, annotation: usize, edit: FieldEdit) {
        self.send(
            generation,
            PdfCommand::EditField {
                page,
                annotation,
                edit,
            },
        );
    }

    /// `color` is one of the colors of the style, or nothing to remove marks.
    pub fn mark(
        &self,
        generation: u64,
        start: TextPosition,
        end: TextPosition,
        style: Option<MarkStyle>,
        color: Option<usize>,
    ) {
        let colors = style.unwrap_or_default().colors();
        let color = color.and_then(|color| colors.get(color)).copied();
        self.send(
            generation,
            PdfCommand::Mark {
                start,
                end,
                style,
                color,
            },
        );
    }

    pub fn save(&self, generation: u64, path: PathBuf) {
        self.send(generation, PdfCommand::Save(path));
    }

    pub fn print(&self, generation: u64, settings: PrintSettings) {
        self.send(generation, PdfCommand::Print(settings));
    }

    pub fn take_results(&self) -> Vec<(u64, PdfEvent)> {
        let results = std::mem::take(&mut *lock(&self.shared.results));
        let mut wanted = lock(&self.shared.wanted);
        for (generation, event) in &results {
            if *generation != wanted.generation {
                continue;
            }
            match event {
                PdfEvent::Rendered { request, .. } => {
                    wanted.started.remove(&Wanted::Raster(*request));
                }
                PdfEvent::Details { page, revision, .. } => {
                    wanted.started.remove(&Wanted::Details {
                        page: *page,
                        revision: *revision,
                    });
                }
                _ => {}
            }
        }
        drop(wanted);
        results
    }

    fn send(&self, generation: u64, command: PdfCommand) {
        if let Some(sender) = &self.sender
            && let Err(error) = sender.send((generation, command))
        {
            eprintln!("KGen View could not queue PDF work: {error}");
        }
    }

    /// Waits for the pages that are still going to the printer.
    pub fn shutdown(&mut self) {
        self.shared.latest_generation.fetch_add(1, Ordering::AcqRel);
        if let Some(sender) = self.sender.take() {
            let _ = sender.send((0, PdfCommand::Stop));
        }
        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            eprintln!("KGen View PDF worker did not stop cleanly.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(page: usize) -> Wanted {
        Wanted::Details { page, revision: 0 }
    }

    #[test]
    fn only_the_newest_visible_pages_wait_for_the_worker() {
        let service = PdfService::new();
        service.begin(3);
        service.want(3, (0..5).map(request));
        assert_eq!(service.shared.next_wanted(), Some(request(0)));
        // The page that is already rendering is not requested twice.
        service.want(3, [request(0), request(9)]);
        assert_eq!(service.shared.next_wanted(), Some(request(9)));
        assert_eq!(service.shared.next_wanted(), None);
        // Lists of a document that is no longer open are ignored.
        service.want(2, [request(1)]);
        assert_eq!(service.shared.next_wanted(), None);
    }

    #[test]
    fn page_colors_keep_the_paper_and_the_ink_apart() {
        for colors in [PageColors::Original, PageColors::Night] {
            let mut pixels = [255, 255, 255, 0, 0, 0, 0, 0];
            colors.apply(&mut pixels, 2, &[]);
            let paper = colors.paper().to_le_bytes();
            assert_eq!(&pixels[..3], &paper[..3], "{colors:?}");
            assert!(pixels[0].abs_diff(pixels[4]) > 150, "{colors:?}");
            assert_eq!((pixels[3], pixels[7]), (255, 255));
        }
        // Red stays red at night.
        let mut red = [0, 0, 200, 255];
        PageColors::Night.apply(&mut red, 1, &[]);
        assert!(red[2] > red[0] + 100 && red[0].abs_diff(red[1]) < 4);
        // A photo is the same as during the day.
        let mut photo = [250, 250, 250, 0, 90, 120, 200, 0];
        PageColors::Night.apply(&mut photo, 2, &[[0, -1, 3, 2]]);
        assert!(photo[0] < 60);
        assert_eq!(&photo[4..], &[90, 120, 200, 255]);
    }
}

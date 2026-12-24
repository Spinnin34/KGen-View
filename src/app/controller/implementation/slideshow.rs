//! Slideshow: its order, the folders that it visits and the crossfade.
use super::compare::rect_f;
use super::*;
use crate::catalog::SortOrder;
use std::sync::Mutex;
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_LAYER_PARAMETERS,
};

const FADE: Duration = Duration::from_millis(700);
const FADE_FRAME_MS: u32 = 16;
/// Bounds the memory of a slideshow over a whole disk.
const MAX_FILES: usize = 100_000;

/// The previous image while the next one appears over it.
struct Fade {
    tiles: Vec<(
        ID2D1Bitmap,
        D2D_RECT_F,
        std::sync::Arc<crate::resources::Reservation>,
    )>,
    started: Instant,
}

struct Scan {
    cancel: Arc<AtomicBool>,
    found: Arc<Mutex<Option<Vec<PathBuf>>>>,
}

#[derive(Default)]
pub(in crate::app::controller) struct Slideshow {
    /// Only for a random order or with subfolders. The list of the folder is
    /// enough otherwise.
    files: Vec<PathBuf>,
    index: usize,
    scan: Option<Scan>,
    fade: Option<Fade>,
}

/// Images of a folder and the ones inside it, folder by folder.
fn collect(root: &Path, cancelled: &impl Fn() -> bool) -> Vec<PathBuf> {
    let order = SortOrder::default();
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        if cancelled() || found.len() >= MAX_FILES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        let (mut files, mut children) = (Vec::new(), Vec::new());
        for entry in entries.flatten() {
            // Links are neither files nor folders here, so there are no loops.
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => children.push(entry.path()),
                Ok(kind) if kind.is_file() && crate::catalog::is_supported(&entry.path()) => {
                    files.push(entry.path());
                }
                _ => {}
            }
        }
        found.extend(order.apply(files));
        folders.extend(order.apply(children).into_iter().rev());
    }
    found.truncate(MAX_FILES);
    found
}

impl Slideshow {
    /// Whether it still looks for files in the folders.
    pub(super) fn is_reading(&self) -> bool {
        self.scan.is_some()
    }
}

impl AppState {
    /// Prepares the order of a slideshow that starts or changes its options.
    pub(super) fn prepare_slides(&mut self) {
        self.stop_slides();
        if !self.slideshow || !self.shows_images() {
            return;
        }
        if Settings::slideshow_subfolders()
            && self.local_images()
            && let Some(root) = self
                .current_path()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        {
            self.scan_slides(root);
        } else if Settings::slideshow_random() {
            let files = (0..self.nav_len())
                .filter_map(|index| self.nav_path(index))
                .collect();
            self.set_slides(files);
        }
    }

    pub(super) fn stop_slides(&mut self) {
        if let Some(scan) = self.slides.scan.take() {
            scan.cancel.store(true, Ordering::Release);
        }
        self.slides.files.clear();
        self.slides.index = 0;
    }

    fn scan_slides(&mut self, root: PathBuf) {
        let scan = Scan {
            cancel: Arc::default(),
            found: Arc::default(),
        };
        let (cancel, found) = (scan.cancel.clone(), scan.found.clone());
        let hwnd = self.hwnd.0 as usize;
        let worker = std::thread::Builder::new()
            .name("kgen-slides".into())
            .spawn(move || {
                let files = collect(&root, &|| cancel.load(Ordering::Acquire));
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                *found.lock().unwrap_or_else(|error| error.into_inner()) = Some(files);
                let _ = unsafe {
                    PostMessageW(
                        Some(HWND(hwnd as *mut c_void)),
                        WM_SLIDES,
                        WPARAM(0),
                        LPARAM(0),
                    )
                };
            });
        match worker {
            Ok(_) => self.slides.scan = Some(scan),
            Err(error) => eprintln!("KGen View could not read the subfolders: {error}"),
        }
    }

    pub(super) fn accept_slides(&mut self) {
        let files = self.slides.scan.as_ref().and_then(|scan| {
            scan.found
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take()
        });
        if let Some(files) = files {
            self.slides.scan = None;
            self.set_slides(files);
        }
    }

    /// The open image goes first in a random order.
    fn set_slides(&mut self, mut files: Vec<PathBuf>) {
        let current = self.current_path().map(Path::to_path_buf);
        let position =
            |files: &[PathBuf]| files.iter().position(|path| Some(path) == current.as_ref());
        let mut index = position(&files).unwrap_or(0);
        if Settings::slideshow_random() {
            files = SortOrder::random().apply(files);
            index = 0;
            if let Some(found) = position(&files) {
                files.swap(0, found);
            }
        }
        self.slides.files = files;
        self.slides.index = index;
        if self.prefetch_enabled && self.load_started.is_none() {
            self.loader.invalidate_prefetch();
            self.start_prefetch();
        }
    }

    /// The image at that distance in the slideshow, or in the folder.
    pub(super) fn upcoming_image(&self, offset: isize) -> Option<PathBuf> {
        let files = &self.slides.files;
        if files.is_empty() || !self.slideshow {
            return self.adjacent_image_path(offset);
        }
        let index = (self.slides.index as isize + offset).rem_euclid(files.len() as isize);
        files.get(index as usize).cloned()
    }

    pub(super) fn advance_slides(&mut self, offset: isize) {
        let count = self.slides.files.len();
        if count > 0 {
            let index = (self.slides.index as isize + offset).rem_euclid(count as isize);
            self.slides.index = index as usize;
        }
    }

    pub(super) fn fades(&self) -> bool {
        self.slideshow && self.document.is_some() && Settings::slideshow_fade()
    }

    /// Keeps what is on screen, right before another image replaces it.
    pub(super) fn begin_fade(&mut self) {
        self.slides.fade = None;
        if !self.fades()
            || self.holds_page()
            || self.gallery.open
            || self.fast_preview_bitmap.is_some()
        {
            return;
        }
        let Some(destination) = self.calculate_view() else {
            return;
        };
        let tiles: Vec<_> = self
            .tile_places(destination)
            .map(|(tile, place)| (tile.bitmap.clone(), place, tile.memory.clone()))
            .collect();
        if tiles.is_empty()
            || unsafe { SetTimer(Some(self.hwnd), TIMER_FADE, FADE_FRAME_MS, None) } == 0
        {
            return;
        }
        self.slides.fade = Some(Fade {
            tiles,
            started: Instant::now(),
        });
    }

    pub(super) fn end_fade(&mut self) {
        if self.slides.fade.take().is_some() {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_FADE);
            }
        }
    }

    pub(super) fn fade_tick(&mut self) {
        if self
            .slides
            .fade
            .as_ref()
            .is_none_or(|fade| fade.started.elapsed() >= FADE)
        {
            self.end_fade();
        }
        self.invalidate_image();
    }

    /// Draws the previous image and opens a translucent layer for the new one.
    /// The caller closes the layer when this returns true.
    pub(super) fn push_fade(&self, target: &ID2D1HwndRenderTarget) -> bool {
        let Some(fade) = &self.slides.fade else {
            return false;
        };
        let progress = (fade.started.elapsed().as_secs_f32() / FADE.as_secs_f32()).min(1.0);
        let area = rect_f(self.whole_image_area());
        let palette = Palette::for_dark(self.settings.is_dark());
        let layer = unsafe {
            target
                .CreateLayer(None)
                .and_then(|layer| Ok((layer, target.CreateSolidColorBrush(&palette.canvas, None)?)))
        };
        let Ok((layer, brush)) = layer else {
            return false;
        };
        let mut parameters = D2D1_LAYER_PARAMETERS {
            contentBounds: area,
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            // Slow at both ends.
            opacity: progress * progress * (3.0 - 2.0 * progress),
            ..Default::default()
        };
        // The identity matrix.
        (parameters.maskTransform.M11, parameters.maskTransform.M22) = (1.0, 1.0);
        unsafe {
            for (bitmap, place, _) in &fade.tiles {
                target.DrawBitmap(
                    bitmap,
                    Some(place),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
            target.PushLayer(&parameters, &layer);
            target.FillRectangle(&area, &brush);
        }
        true
    }

    pub(super) fn set_slideshow_interval(&mut self, milliseconds: u32) {
        self.settings.slideshow_ms = milliseconds;
        self.settings.save();
        if self.slideshow && !unsafe { IsIconic(self.hwnd).as_bool() } {
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_SLIDESHOW, milliseconds, None);
            }
        }
    }
}

#[test]
fn subfolders_are_visited_in_order() {
    let root = std::env::temp_dir().join(format!("kgen-slides-{}", std::process::id()));
    let paths = ["a.png", "b10/x.jpg", "b2/c/z.png", "b2/y.png"].map(|name| root.join(name));
    for path in &paths {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    }
    std::fs::write(root.join("notes.txt"), b"").unwrap();
    let found = collect(&root, &|| false);
    assert!(collect(&root, &|| true).is_empty());
    std::fs::remove_dir_all(&root).unwrap();
    let [first, last, deep, second] = paths;
    let normal = |paths: Vec<PathBuf>| -> Vec<PathBuf> {
        paths
            .iter()
            .map(|path| path.components().collect())
            .collect()
    };
    assert_eq!(normal(found), normal(vec![first, second, deep, last]));
}

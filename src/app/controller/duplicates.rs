//! Finds copies of the same picture, also with another size, format or quality.
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::{
        Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL},
    },
    UI::WindowsAndMessaging::PostMessageW,
};

use super::WM_DUPLICATES;
use crate::imaging::{DecodeRequest, Frame, ImageDocument};

/// Pictures are compared at this size.
const SAMPLE_SIDE: u32 = 72;
const MAX_WORKERS: usize = 4;
/// Different bits out of 128 that a new compression can cause.
const MAX_DISTANCE: u32 = 10;
/// Average difference of each color, from 0 to 255.
const MAX_COLOR: i32 = 12;
const MAX_ASPECT: f64 = 0.03;

/// Groups of at least two pictures. The first one has the best quality.
pub(super) type Groups = Vec<Vec<PathBuf>>;

pub(super) enum Progress {
    Compared(usize, usize),
    Done(Groups),
}

#[derive(Clone, Debug)]
struct Fingerprint {
    path: PathBuf,
    /// Whether every pixel is brighter than its right and lower neighbours.
    gradient: u128,
    color: [i32; 3],
    size: (u32, u32),
    bytes: u64,
}

#[derive(Default)]
struct State {
    compared: usize,
    groups: Option<Groups>,
    /// A message is already on its way to the window.
    notified: bool,
}

struct Search {
    state: Arc<Mutex<State>>,
    cancel: Arc<AtomicBool>,
    total: usize,
    worker: JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct DuplicateFinder {
    search: Option<Search>,
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(|error| error.into_inner())
}

impl DuplicateFinder {
    pub fn is_running(&self) -> bool {
        self.search.is_some()
    }

    pub fn start(&mut self, paths: Vec<PathBuf>, hwnd: HWND) -> std::io::Result<()> {
        self.cancel();
        let state = Arc::<Mutex<State>>::default();
        let cancel = Arc::<AtomicBool>::default();
        let total = paths.len();
        let hwnd = hwnd.0 as usize;
        let worker = {
            let (state, cancel) = (state.clone(), cancel.clone());
            thread::Builder::new()
                .name("kgen-duplicates".into())
                .spawn(move || {
                    let notify = |change: &dyn Fn(&mut State)| {
                        let mut state = lock(&state);
                        change(&mut state);
                        if !std::mem::replace(&mut state.notified, true) {
                            let _ = unsafe {
                                PostMessageW(
                                    Some(HWND(hwnd as *mut _)),
                                    WM_DUPLICATES,
                                    WPARAM(0),
                                    LPARAM(0),
                                )
                            };
                        }
                    };
                    let found = fingerprints(&paths, &cancel, &|| {
                        notify(&|state| state.compared += 1);
                    });
                    let groups = group(found, &cancel);
                    if !cancel.load(Ordering::Acquire) {
                        notify(&|state| state.groups = Some(groups.clone()));
                    }
                })?
        };
        self.search = Some(Search {
            state,
            cancel,
            total,
            worker,
        });
        Ok(())
    }

    pub fn take(&mut self) -> Option<Progress> {
        let search = self.search.as_ref()?;
        let mut state = lock(&search.state);
        state.notified = false;
        let progress = Progress::Compared(state.compared, search.total);
        let Some(groups) = state.groups.take() else {
            return Some(progress);
        };
        drop(state);
        self.search = None;
        Some(Progress::Done(groups))
    }

    /// Returns whether there was a search. Its thread ends by itself.
    pub fn cancel(&mut self) -> bool {
        self.search.take().is_some_and(|search| {
            search.cancel.store(true, Ordering::Release);
            true
        })
    }

    pub fn shutdown(&mut self) {
        if let Some(search) = self.search.take() {
            search.cancel.store(true, Ordering::Release);
            let _ = search.worker.join();
        }
    }
}

/// Search without a window, for the tools.
pub(crate) fn duplicate_groups(
    paths: &[PathBuf],
    cancel: &AtomicBool,
    done: &(dyn Fn() + Sync),
) -> Groups {
    group(fingerprints(paths, cancel, done), cancel)
}

fn fingerprints(
    paths: &[PathBuf],
    cancel: &AtomicBool,
    done: &(dyn Fn() + Sync),
) -> Vec<Fingerprint> {
    let workers = thread::available_parallelism()
        .map_or(1, |count| count.get() / 2)
        .clamp(1, MAX_WORKERS);
    let next = AtomicUsize::new(0);
    let cancelled = || cancel.load(Ordering::Acquire);
    let mut found: Vec<Fingerprint> = thread::scope(|scope| {
        let threads: Vec<_> = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    // The visible image and the interface always go first.
                    let _ = unsafe {
                        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL)
                    };
                    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                    let factory = ImageDocument::create_wic_factory().ok();
                    let mut found = Vec::new();
                    while !cancelled()
                        && let Some(path) = paths.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        let request = DecodeRequest::preview((SAMPLE_SIDE, SAMPLE_SIDE));
                        if let Ok(document) = ImageDocument::decode_request(
                            path,
                            &cancelled,
                            factory.as_ref(),
                            &request,
                        ) {
                            found.extend(fingerprint(path, &document));
                        }
                        done();
                    }
                    drop(factory);
                    if initialized {
                        unsafe { CoUninitialize() };
                    }
                    found
                })
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|thread| thread.join().unwrap_or_default())
            .collect()
    });
    // Threads finish in any order, but the groups keep the one of the folder.
    let order: std::collections::HashMap<_, _> = paths.iter().zip(0..).collect();
    found.sort_by_key(|item| order.get(&item.path).copied().unwrap_or(usize::MAX));
    found
}

fn fingerprint(path: &Path, document: &ImageDocument) -> Option<Fingerprint> {
    let frame = document.frames.first()?;
    let (gradient, color) = measure(frame)?;
    Some(Fingerprint {
        path: path.to_path_buf(),
        gradient,
        color,
        size: document.original_size,
        bytes: document.file_size,
    })
}

fn measure(frame: &Frame) -> Option<(u128, [i32; 3])> {
    const CELLS: usize = 9;
    let (width, height) = (frame.width as usize, frame.height as usize);
    if width == 0 || height == 0 || frame.pixels.len() < width * height * 4 {
        return None;
    }
    let average = |column: usize, row: usize| -> [i32; 3] {
        let range = |index: usize, length: usize| {
            let start = (index * length / CELLS).min(length - 1);
            start..((index + 1) * length / CELLS).max(start + 1)
        };
        let (columns, rows) = (range(column, width), range(row, height));
        let count = (columns.len() * rows.len()) as u32;
        let mut sum = [0u32; 3];
        for y in rows {
            for x in columns.clone() {
                let at = (y * width + x) * 4;
                for (sum, value) in sum.iter_mut().zip(&frame.pixels[at..at + 3]) {
                    *sum += u32::from(*value);
                }
            }
        }
        sum.map(|sum| (sum / count) as i32)
    };
    let mut light = [[0i32; CELLS]; CELLS];
    let mut color = [0i32; 3];
    for (row, line) in light.iter_mut().enumerate() {
        for (column, light) in line.iter_mut().enumerate() {
            let [blue, green, red] = average(column, row);
            // Integers keep flat areas equal in every format.
            *light = (red * 299 + green * 587 + blue * 114) / 1000;
            for (total, value) in color.iter_mut().zip([red, green, blue]) {
                *total += value;
            }
        }
    }
    let mut gradient = 0u128;
    for row in 0..CELLS - 1 {
        for column in 0..CELLS - 1 {
            // The noise of the compression must not decide flat areas.
            let brighter = |other: i32| u128::from(light[row][column] > other + 2);
            gradient = gradient << 2
                | brighter(light[row][column + 1]) << 1
                | brighter(light[row + 1][column]);
        }
    }
    Some((gradient, color.map(|sum| sum / (CELLS * CELLS) as i32)))
}

fn alike(a: &Fingerprint, b: &Fingerprint) -> bool {
    let aspect = |size: (u32, u32)| f64::from(size.0.max(1)) / f64::from(size.1.max(1));
    (a.gradient ^ b.gradient).count_ones() <= MAX_DISTANCE
        && a.color
            .iter()
            .zip(b.color)
            .all(|(a, b)| (a - b).abs() <= MAX_COLOR)
        && (aspect(a.size) / aspect(b.size) - 1.0).abs() <= MAX_ASPECT
}

/// Every picture is compared with the first one of each group, so a chain of
/// small differences never joins two different pictures.
fn group(found: Vec<Fingerprint>, cancel: &AtomicBool) -> Groups {
    let mut groups: Vec<Vec<Fingerprint>> = Vec::new();
    for item in found {
        if cancel.load(Ordering::Acquire) {
            return Vec::new();
        }
        match groups.iter_mut().find(|group| alike(&group[0], &item)) {
            Some(group) => group.push(item),
            None => groups.push(vec![item]),
        }
    }
    groups
        .into_iter()
        .filter(|group| group.len() > 1)
        .map(|mut group| {
            group.sort_by_key(|item| {
                let pixels = u64::from(item.size.0) * u64::from(item.size.1);
                std::cmp::Reverse((pixels, item.bytes))
            });
            group.into_iter().map(|item| item.path).collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, RgbImage, imageops::FilterType};

    fn scene(seed: u32) -> DynamicImage {
        RgbImage::from_fn(480, 320, |x, y| {
            let wave = |scale: u32, shift: u32| {
                let angle = (x * scale + y * (seed * 3 + 1) + shift * 40) as f32 / 90.0;
                ((angle.sin() + 1.0) * 120.0) as u8
            };
            image::Rgb([wave(1 + seed, 0), wave(2, seed), wave(seed * 2, 2)])
        })
        .into()
    }

    #[test]
    fn copies_are_grouped_and_the_largest_goes_first() {
        let folder = std::env::temp_dir().join(format!("kgen-duplicates-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = |name: &str| folder.join(name);
        let first = scene(1);
        first
            .resize(240, 160, FilterType::Triangle)
            .to_rgb8()
            .save(path("small.jpg"))
            .unwrap();
        scene(2).save(path("other.png")).unwrap();
        first.save(path("large.png")).unwrap();
        scene(4).save(path("alone.png")).unwrap();
        first
            .crop_imm(0, 0, 300, 320)
            .save(path("part.png"))
            .unwrap();
        for (name, value) in [("grey.png", 120u8), ("white.png", 250)] {
            RgbImage::from_pixel(60, 40, image::Rgb([value; 3]))
                .save(path(name))
                .unwrap();
        }
        std::fs::write(path("broken.png"), b"no image").unwrap();
        let paths: Vec<_> = [
            "alone.png",
            "broken.png",
            "small.jpg",
            "large.png",
            "other.png",
            "part.png",
            "grey.png",
            "white.png",
        ]
        .map(path)
        .into();
        let cancel = AtomicBool::new(false);
        let compared = AtomicUsize::new(0);
        let found = fingerprints(&paths, &cancel, &|| {
            compared.fetch_add(1, Ordering::Relaxed);
        });
        let groups = group(found, &cancel);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(compared.into_inner(), paths.len());
        assert_eq!(groups, [[path("large.png"), path("small.jpg")]]);
    }
}

//! Background thumbnails for the filmstrip and the folder grid.
//!
//! Every request replaces the queue, so scrolling never decodes images that
//! are no longer visible.
use std::{
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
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

use super::{WM_THUMBNAILS, archive::ArchiveMemberRef};
use crate::{
    i18n::Language,
    imaging::{DecodeRequest, Frame, ImageDocument},
};

/// Longest side of a stored thumbnail.
pub(super) const THUMBNAIL_SIDE: u32 = 192;
const WORKERS: usize = 2;

pub(super) struct ThumbnailTarget {
    pub path: PathBuf,
    pub archive_member: Option<ArchiveMemberRef>,
}

pub(super) struct Thumbnail {
    pub path: PathBuf,
    /// Absent when the file cannot be decoded.
    pub frame: Option<Frame>,
}

#[derive(Default)]
struct Queue {
    pending: Vec<ThumbnailTarget>,
    active: Vec<PathBuf>,
    finished: Vec<Thumbnail>,
}

pub(super) struct ThumbnailService {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    stopping: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
}

fn lock(shared: &(Mutex<Queue>, Condvar)) -> MutexGuard<'_, Queue> {
    shared
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl ThumbnailService {
    /// No thread runs until the first thumbnail is needed.
    pub fn new() -> Self {
        Self {
            shared: Arc::default(),
            stopping: Arc::default(),
            workers: Vec::new(),
        }
    }

    /// Replaces the queue. The first targets are decoded first.
    pub fn request(&mut self, mut targets: Vec<ThumbnailTarget>, hwnd: HWND, language: Language) {
        if self.workers.is_empty() {
            if targets.is_empty() {
                return;
            }
            self.start(hwnd, language);
        }
        let mut queue = lock(&self.shared);
        targets.retain(|target| !queue.active.contains(&target.path));
        targets.reverse();
        queue.pending = targets;
        self.shared.1.notify_all();
    }

    pub fn take(&self) -> Vec<Thumbnail> {
        std::mem::take(&mut lock(&self.shared).finished)
    }

    fn start(&mut self, hwnd: HWND, language: Language) {
        let hwnd = hwnd.0 as usize;
        for _ in 0..WORKERS {
            let shared = self.shared.clone();
            let stopping = self.stopping.clone();
            let worker = thread::Builder::new()
                .name("kgen-thumbnails".into())
                .spawn(move || run(&shared, &stopping, hwnd, language));
            match worker {
                Ok(worker) => self.workers.push(worker),
                Err(error) => eprintln!("KGen View could not start a thumbnail worker: {error}"),
            }
        }
    }

    pub fn shutdown(&mut self) {
        self.stopping.store(true, Ordering::Release);
        lock(&self.shared).pending.clear();
        self.shared.1.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

impl Drop for ThumbnailService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(shared: &(Mutex<Queue>, Condvar), stopping: &AtomicBool, hwnd: usize, language: Language) {
    // The visible image and the interface always go first.
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let factory = ImageDocument::create_wic_factory().ok();
    let cancelled = || stopping.load(Ordering::Acquire);
    loop {
        let target = {
            let mut queue = lock(shared);
            loop {
                if cancelled() {
                    break None;
                }
                if let Some(target) = queue.pending.pop() {
                    queue.active.push(target.path.clone());
                    break Some(target);
                }
                queue = shared
                    .1
                    .wait(queue)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
        };
        let Some(target) = target else { break };
        // The lease keeps the extracted ZIP member until it is decoded.
        let _lease = target.archive_member.as_ref().map(|member| member.lease());
        let ready = target
            .archive_member
            .as_ref()
            .is_none_or(|member| member.extract(&cancelled, language).is_ok());
        let request = DecodeRequest::preview((THUMBNAIL_SIDE, THUMBNAIL_SIDE));
        let frame = ready
            .then(|| {
                ImageDocument::decode_request(&target.path, &cancelled, factory.as_ref(), &request)
                    .ok()
            })
            .flatten()
            .and_then(|mut document| document.frames.pop());
        let mut queue = lock(shared);
        queue.active.retain(|path| *path != target.path);
        queue.finished.push(Thumbnail {
            path: target.path,
            frame,
        });
        // One wakeup is enough for every result that is still waiting.
        let notify = queue.finished.len() == 1 && !cancelled();
        drop(queue);
        if notify {
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(hwnd as *mut _)),
                    WM_THUMBNAILS,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }
    drop(factory);
    if initialized {
        unsafe { CoUninitialize() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn worker_returns_bounded_thumbnails_and_reports_broken_files() {
        let folder = std::env::temp_dir().join(format!("kgen-thumbnails-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (good, bad) = (folder.join("good.png"), folder.join("bad.png"));
        image::RgbImage::new(800, 400).save(&good).unwrap();
        std::fs::write(&bad, b"no image").unwrap();
        let mut service = ThumbnailService::new();
        let targets = [&good, &bad]
            .map(|path| ThumbnailTarget {
                path: path.clone(),
                archive_member: None,
            })
            .into();
        service.request(targets, HWND::default(), Language::Spanish);
        let started = Instant::now();
        let mut results = Vec::new();
        while results.len() < 2 && started.elapsed() < Duration::from_secs(10) {
            results.extend(service.take());
            thread::sleep(Duration::from_millis(5));
        }
        service.shutdown();
        std::fs::remove_dir_all(folder).unwrap();
        let size = |path: &PathBuf| {
            let result = results.iter().find(|item| item.path == *path).unwrap();
            result
                .frame
                .as_ref()
                .map(|frame| (frame.width, frame.height))
        };
        assert_eq!(size(&good), Some((192, 96)));
        assert_eq!(size(&bad), None);
    }
}

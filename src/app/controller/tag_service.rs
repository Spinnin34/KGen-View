//! Reads stars and tags in the background for the grid and the filters.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
    time::SystemTime,
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::{
        Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL},
    },
    UI::WindowsAndMessaging::PostMessageW,
};

use super::WM_TAGS;
use crate::platform::tags::{self, Tags};

#[derive(Default)]
struct Queue {
    pending: Vec<PathBuf>,
    finished: Vec<(PathBuf, Tags)>,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    stopping: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|error| error.into_inner())
    }
}

#[derive(Default)]
pub(super) struct TagService {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl TagService {
    /// Replaces the queue. The first paths are read first.
    pub fn request(&mut self, mut paths: Vec<PathBuf>, hwnd: HWND) {
        if self.worker.is_none() {
            if paths.is_empty() {
                return;
            }
            let shared = self.shared.clone();
            let hwnd = hwnd.0 as usize;
            match thread::Builder::new()
                .name("kgen-tags".into())
                .spawn(move || run(&shared, hwnd))
            {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    eprintln!("KGen View could not start the tag reader: {error}");
                    return;
                }
            }
        }
        paths.reverse();
        self.shared.lock().pending = paths;
        self.shared.wake.notify_one();
    }

    pub fn take(&self) -> Vec<(PathBuf, Tags)> {
        std::mem::take(&mut self.shared.lock().finished)
    }

    pub fn shutdown(&mut self) {
        {
            let mut queue = self.shared.lock();
            self.shared.stopping.store(true, Ordering::Release);
            queue.pending.clear();
        }
        self.shared.wake.notify_one();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for TagService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

type Stamp = (Option<SystemTime>, Option<SystemTime>);

fn stamp(path: &Path) -> Stamp {
    let modified = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok()
    };
    (modified(path), modified(&tags::sidecar(path)))
}

fn run(shared: &Shared, hwnd: usize) {
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
    let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    // A changed folder asks again for everything, but few files are different.
    let mut known: HashMap<PathBuf, (Stamp, Tags)> = HashMap::new();
    loop {
        let path = {
            let mut queue = shared.lock();
            loop {
                if shared.stopping.load(Ordering::Acquire) {
                    break None;
                }
                if let Some(path) = queue.pending.pop() {
                    break Some(path);
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(|error| error.into_inner());
            }
        };
        let Some(path) = path else { break };
        let current = stamp(&path);
        let found = match known.get(&path) {
            Some((stamp, tags)) if *stamp == current => tags.clone(),
            _ => {
                let tags = tags::read(&path);
                known.insert(path.clone(), (current, tags.clone()));
                tags
            }
        };
        let mut queue = shared.lock();
        queue.finished.push((path, found));
        // Whole folders are delivered in a few batches.
        let notify = queue.pending.is_empty() || queue.finished.len() % 32 == 1;
        drop(queue);
        if notify {
            let _ =
                unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_TAGS, WPARAM(0), LPARAM(0)) };
        }
    }
    if initialized {
        unsafe { CoUninitialize() };
    }
}

//! Decodes the pictures that accompany the open image, such as the other side
//! of a comparison, without delaying the main decoder.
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
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
    UI::WindowsAndMessaging::PostMessageW,
};

use super::{WM_AUX_RENDER, archive::ArchiveMemberRef};
use crate::{
    i18n::Language,
    imaging::{DecodeRequest, ImageDocument, ImageResult},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AuxKind {
    Compare,
    Loupe,
    Facing,
    Pixel,
}

pub(super) enum AuxSource {
    File {
        path: PathBuf,
        archive_member: Option<ArchiveMemberRef>,
    },
    Document(Box<ImageDocument>),
}

pub(super) struct AuxRequest {
    pub kind: AuxKind,
    /// Returned with the result, to recognize outdated ones.
    pub id: u64,
    pub source: AuxSource,
    pub request: DecodeRequest,
}

pub(super) struct AuxResult {
    pub kind: AuxKind,
    pub id: u64,
    pub result: ImageResult<ImageDocument>,
}

#[derive(Default)]
struct Queue {
    pending: Vec<AuxRequest>,
    finished: Vec<AuxResult>,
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
pub(super) struct AuxRenderer {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl AuxRenderer {
    /// Replaces the waiting request of the same kind and cancels the active one.
    pub fn submit(&mut self, request: AuxRequest, hwnd: HWND, language: Language) {
        if self.worker.is_none() {
            let shared = self.shared.clone();
            let hwnd = hwnd.0 as usize;
            let worker = thread::Builder::new()
                .name("kgen-aux-render".into())
                .spawn(move || run(&shared, hwnd, language));
            match worker {
                Ok(worker) => self.worker = Some(worker),
                Err(error) => {
                    eprintln!("KGen View could not start the second decoder: {error}");
                    return;
                }
            }
        }
        let mut queue = self.shared.lock();
        queue.pending.retain(|waiting| waiting.kind != request.kind);
        queue.pending.push(request);
        self.shared.wake.notify_one();
    }

    pub fn take(&self) -> Vec<AuxResult> {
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

impl Drop for AuxRenderer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run(shared: &Shared, hwnd: usize, language: Language) {
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let factory = ImageDocument::create_wic_factory().ok();
    let stopping = || shared.stopping.load(Ordering::Acquire);
    loop {
        let work = {
            let mut queue = shared.lock();
            loop {
                if stopping() {
                    break None;
                }
                if !queue.pending.is_empty() {
                    break Some(queue.pending.remove(0));
                }
                queue = shared
                    .wake
                    .wait(queue)
                    .unwrap_or_else(|error| error.into_inner());
            }
        };
        let Some(work) = work else { break };
        let kind = work.kind;
        let cancel = || {
            stopping()
                || shared
                    .lock()
                    .pending
                    .iter()
                    .any(|waiting| waiting.kind == kind)
        };
        let result = match work.source {
            AuxSource::Document(document) => {
                document.render_view(work.request, &cancel, factory.as_ref())
            }
            AuxSource::File {
                path,
                archive_member,
            } => archive_member
                .as_ref()
                .map_or(Ok(()), |member| member.extract(&cancel, language))
                .and_then(|()| {
                    ImageDocument::decode_request(&path, &cancel, factory.as_ref(), &work.request)
                })
                .map(|mut document| {
                    document.source_lease = archive_member
                        .map(|member| member.lease() as Arc<dyn crate::imaging::SourceLease>);
                    document
                }),
        };
        if cancel() {
            continue;
        }
        let mut queue = shared.lock();
        queue.finished.retain(|finished| finished.kind != kind);
        queue.finished.push(AuxResult {
            kind,
            id: work.id,
            result,
        });
        drop(queue);
        let _ = unsafe {
            PostMessageW(
                Some(HWND(hwnd as *mut _)),
                WM_AUX_RENDER,
                WPARAM(0),
                LPARAM(0),
            )
        };
    }
    drop(factory);
    if initialized {
        unsafe { CoUninitialize() };
    }
}

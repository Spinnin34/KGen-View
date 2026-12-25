//! Coalescing background work for image decoding and folder catalog updates.
//!
//! Navigation can generate requests much faster than an image can be decoded.
//! Both services therefore keep only the newest pending request and use one
//! worker each. This bounds CPU and memory use while preserving the latest
//! navigation target.

mod catalog;
pub(super) use catalog::CatalogService;

use std::{
    ffi::c_void,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::{
        Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL},
    },
    UI::WindowsAndMessaging::PostMessageW,
};

use crate::{
    i18n::Language,
    imaging::{DecodeRequest, ImageDocument},
    mailbox::Mailbox,
};

use super::{
    CatalogPayload, FastPreviewPayload, LoadPayload, PrefetchPayload, ViewPayload, WM_CATALOG_DONE,
    WM_FAST_PREVIEW_DONE, WM_LOAD_DONE, WM_PREFETCH_DONE, WM_VIEW_DONE,
    archive::{ArchiveMemberRef, ArchiveSession, is_archive_path, is_comic},
};

enum DecodeWork {
    Load {
        generation: u64,
        path: PathBuf,
        archive_member: Option<ArchiveMemberRef>,
        archive_member_name: Option<String>,
        hwnd: usize,
        language: Language,
        request: DecodeRequest,
        queued_at: Instant,
    },
    View {
        generation: u64,
        request_id: u64,
        document: ImageDocument,
        request: DecodeRequest,
        hwnd: usize,
        queued_at: Instant,
    },
}

pub(super) struct DecodeTarget {
    pub path: PathBuf,
    pub archive_member: Option<ArchiveMemberRef>,
}

struct PrefetchWork {
    generation: u64,
    epoch: u64,
    targets: Vec<DecodeTarget>,
    hwnd: usize,
    language: Language,
}

type FastPreviewAck = Arc<(Mutex<Option<(u64, PathBuf)>>, Condvar)>;

pub(super) struct DecodeService {
    pending: Arc<(Mutex<Option<DecodeWork>>, Condvar)>,
    prefetch_pending: Arc<(Mutex<Option<PrefetchWork>>, Condvar)>,
    prefetch_ack: Arc<(Mutex<bool>, Condvar)>,
    fast_preview_ack: FastPreviewAck,
    current_generation: Arc<AtomicU64>,
    prefetch_epoch: Arc<AtomicU64>,
    shutdown: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
    suspended: Arc<AtomicBool>,
    foreground_active: Arc<AtomicBool>,
    loads: Arc<Mailbox<LoadPayload>>,
    fast_previews: Arc<Mailbox<FastPreviewPayload>>,
    prefetches: Arc<Mailbox<PrefetchPayload>>,
    views: Arc<Mailbox<ViewPayload>>,
}

impl DecodeService {
    pub fn new(window_alive: Arc<AtomicBool>) -> Self {
        let suspended = Arc::new(AtomicBool::new(false));
        let foreground_active = Arc::new(AtomicBool::new(false));
        let worker_active = foreground_active.clone();
        let loads = Arc::new(Mailbox::default());
        let fast_previews = Arc::new(Mailbox::default());
        let prefetches = Arc::new(Mailbox::default());
        let views = Arc::new(Mailbox::default());
        let worker_loads = loads.clone();
        let worker_fast_previews = fast_previews.clone();
        let worker_views = views.clone();
        let pending = Arc::new((Mutex::new(None::<DecodeWork>), Condvar::new()));
        let prefetch_pending = Arc::new((Mutex::new(None::<PrefetchWork>), Condvar::new()));
        let prefetch_ack = Arc::new((Mutex::new(false), Condvar::new()));
        let fast_preview_ack = Arc::new((Mutex::new(None), Condvar::new()));
        let worker_fast_preview_ack = fast_preview_ack.clone();
        let current_generation = Arc::new(AtomicU64::new(0));
        let prefetch_epoch = Arc::new(AtomicU64::new(0));
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_pending = pending.clone();
        let worker_generation = current_generation.clone();
        let worker_shutdown = shutdown.clone();
        let worker_alive = window_alive.clone();

        let decode_worker = thread::Builder::new()
            .name("kgen-decode".into())
            .spawn(move || {
                let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                let wic_factory = ImageDocument::create_wic_factory().ok();
                loop {
                    let work = {
                        let (lock, wake) = &*worker_pending;
                        let mut slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        while slot.is_none() && !worker_shutdown.load(Ordering::Acquire) {
                            slot = wake
                                .wait(slot)
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                        }
                        if worker_shutdown.load(Ordering::Acquire) {
                            break;
                        }
                        slot.take()
                    };

                    let Some(work) = work else { continue };
                    worker_active.store(true,Ordering::Release);
                    let _active=ActiveWork(worker_active.clone());
                    match work {
                        DecodeWork::Load {
                            generation,
                            path,
                            archive_member,
                            archive_member_name,
                            hwnd,
                            language,
                            request,
                            queued_at,
                        } => {
                            crate::diagnostics::elapsed("decode_queue", queued_at.elapsed());
                            let should_cancel = || {
                                worker_shutdown.load(Ordering::Acquire)
                                    || worker_generation.load(Ordering::Acquire) != generation
                                    || pending_has_work(&worker_pending)
                            };
                            let decode = |path: &std::path::Path| ImageDocument::decode_request(path,&should_cancel,wic_factory.as_ref(),&request);
                            let requested_path = path.clone();
                            let mut cancelled_during_preview = false;
                            let from_archive = archive_member.is_some();
                            let (loaded_path, result, archive) = if is_archive_path(&path)
                            {
                                match ArchiveSession::open(&path, &should_cancel, language) {
                                    Ok(archive) => {
                                        let member = match archive_member_name.as_deref() {
                                            // A remembered page can be missing in a new version.
                                            Some(name) if is_comic(&path) => archive
                                                .member_ref_by_name(name)
                                                .or_else(|| archive.first_member()),
                                            Some(name) => archive.member_ref_by_name(name),
                                            None => archive.first_member(),
                                        };
                                        if let Some(member) = member {
                                            let image_path = member.path().to_path_buf();
                                            let lease=member.lease();
                                            let result = match member.extract(&should_cancel, language) {
                                                Ok(()) if publish_fast_preview(
                                                    &image_path,
                                                    &requested_path,
                                                    generation,
                                                    queued_at,
                                                    hwnd,
                                                    &worker_alive,
                                                    &worker_fast_previews,
                                                    &worker_fast_preview_ack,
                                                    &should_cancel,
                                                    wic_factory.as_ref(),
                                                ) => decode(&image_path),
                                                Ok(()) => {
                                                    cancelled_during_preview = true;
                                                    Err(crate::imaging::ImageError("Carga cancelada.".into()))
                                                }
                                                Err(error) => Err(error),
                                            }
                                            .map(|mut document| { document.source_lease=Some(lease); document });
                                            (image_path, result, Some(archive))
                                        } else {
                                            let error = if language == Language::Spanish {
                                                "No se encontró la imagen seleccionada dentro del ZIP."
                                            } else {
                                                "The selected image was not found inside the ZIP archive."
                                            };
                                            (
                                                path,
                                                Err(crate::imaging::ImageError(error.into())),
                                                None,
                                            )
                                        }
                                    }
                                    Err(error) => {
                                        (path, Err(error), None)
                                    }
                                }
                            } else {
                                let result = match archive_member {
                                    Some(member) => {
                                        let lease=member.lease();
                                        match member.extract(&should_cancel, language) {
                                            Ok(()) if publish_fast_preview(
                                                &path,
                                                &requested_path,
                                                generation,
                                                queued_at,
                                                hwnd,
                                                &worker_alive,
                                                &worker_fast_previews,
                                                &worker_fast_preview_ack,
                                                &should_cancel,
                                                wic_factory.as_ref(),
                                            ) => decode(&path),
                                            Ok(()) => {
                                                cancelled_during_preview = true;
                                                Err(crate::imaging::ImageError("Carga cancelada.".into()))
                                            }
                                            Err(error) => Err(error),
                                        }
                                        .map(|mut document| { document.source_lease=Some(lease); document })
                                    },
                                    None => {
                                        if publish_fast_preview(
                                            &path,
                                            &requested_path,
                                            generation,
                                            queued_at,
                                            hwnd,
                                            &worker_alive,
                                            &worker_fast_previews,
                                            &worker_fast_preview_ack,
                                            &should_cancel,
                                            wic_factory.as_ref(),
                                        ) {
                                            decode(&path)
                                        } else {
                                            cancelled_during_preview = true;
                                            Err(crate::imaging::ImageError("Carga cancelada.".into()))
                                        }
                                    }
                                };
                                (path, result, None)
                            };
                            if cancelled_during_preview || should_cancel() {
                                crate::diagnostics::event("load_cancelled");
                                continue;
                            }
                            // The path of a ZIP page is only a temporary copy.
                            let result = result.map_err(|error| {
                                if from_archive || archive.is_some() {
                                    error
                                } else {
                                    crate::imaging::ImageError(
                                        crate::platform::open_failure::explain(
                                            &loaded_path,
                                            &error.to_string(),
                                            language,
                                        ),
                                    )
                                }
                            });
                            worker_active.store(false,Ordering::Release);
                            if !post_load(
                                &worker_loads, &worker_alive,
                                hwnd,
                                LoadPayload {
                                    generation,
                                    path: loaded_path,
                                    result,
                                    archive,
                                },
                            ) {
                                break;
                            }
                        }
                        DecodeWork::View { generation, request_id, document, request, hwnd, queued_at } => {
                            crate::diagnostics::elapsed("view_queue", queued_at.elapsed());
                            let should_cancel = || worker_shutdown.load(Ordering::Acquire)
                                || worker_generation.load(Ordering::Acquire) != generation
                                || pending_has_work(&worker_pending);
                            let result = document.render_view(request,&should_cancel,wic_factory.as_ref());
                            worker_active.store(false,Ordering::Release);
                            if !should_cancel() && worker_alive.load(Ordering::Acquire)
                                && worker_views.publish(ViewPayload { generation,request_id,result }) {
                                wake_window(hwnd,WM_VIEW_DONE);
                            }
                        }
                    }
                }
                drop(wic_factory);
                if initialized {
                    unsafe { CoUninitialize() };
                }
            })
            .expect("start image decode worker");

        let worker_pending = pending.clone();
        let worker_prefetch_pending = prefetch_pending.clone();
        let worker_prefetch_ack = prefetch_ack.clone();
        let worker_generation = current_generation.clone();
        let worker_prefetch_epoch = prefetch_epoch.clone();
        let worker_shutdown = shutdown.clone();
        let worker_prefetches = prefetches.clone();
        let worker_suspended = suspended.clone();
        let worker_foreground = foreground_active.clone();
        let prefetch_worker = thread::Builder::new()
            .name("kgen-prefetch".into())
            .spawn(move || {
                // Speculative decoding should give way immediately to the
                // foreground decode and UI when both are runnable.
                let _ =
                    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) };
                let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                let wic_factory = ImageDocument::create_wic_factory().ok();
                loop {
                    let request = {
                        let (lock, wake) = &*worker_prefetch_pending;
                        let mut slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        while slot.is_none() && !worker_shutdown.load(Ordering::Acquire) {
                            slot = wake
                                .wait(slot)
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                        }
                        if worker_shutdown.load(Ordering::Acquire) {
                            break;
                        }
                        slot.take()
                    };

                    let Some(request) = request else { continue };
                    for target in request.targets {
                        let DecodeTarget {
                            path,
                            archive_member,
                        } = target;
                        let should_cancel = || {
                            worker_suspended.load(Ordering::Acquire)
                                || worker_foreground.load(Ordering::Acquire)
                                || worker_shutdown.load(Ordering::Acquire)
                                || worker_generation.load(Ordering::Acquire) != request.generation
                                || worker_prefetch_epoch.load(Ordering::Acquire) != request.epoch
                                || pending_has_work(&worker_pending)
                                || pending_has_work(&worker_prefetch_pending)
                        };
                        if should_cancel() {
                            crate::diagnostics::event("prefetch_cancelled");
                            break;
                        }
                        crate::diagnostics::event("prefetch_started");
                        let lease = archive_member.as_ref().map(|member| member.lease());
                        if let Some(member) = archive_member
                            && member.extract(&should_cancel, request.language).is_err()
                        {
                            if should_cancel() {
                                crate::diagnostics::event("prefetch_cancelled");
                                break;
                            }
                            crate::diagnostics::event("prefetch_failed");
                            continue;
                        }
                        let prefetch_decode_started =
                            crate::diagnostics::enabled().then(Instant::now);
                        let Some(result) = ImageDocument::decode_prefetch_cancellable(
                            &path,
                            &should_cancel,
                            wic_factory.as_ref(),
                        ) else {
                            if let Some(started) = prefetch_decode_started {
                                crate::diagnostics::elapsed("prefetch_decode", started.elapsed());
                            }
                            if should_cancel() {
                                crate::diagnostics::event("prefetch_cancelled");
                                break;
                            }
                            crate::diagnostics::event("prefetch_skipped");
                            continue;
                        };
                        if let Some(started) = prefetch_decode_started {
                            crate::diagnostics::elapsed("prefetch_decode", started.elapsed());
                        }
                        if should_cancel() {
                            crate::diagnostics::event("prefetch_cancelled");
                            break;
                        }
                        if result.is_err() {
                            crate::diagnostics::event("prefetch_failed");
                            continue;
                        }
                        {
                            let (lock, _) = &*worker_prefetch_ack;
                            *lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
                        }
                        if !post_prefetch(
                            &worker_prefetches,
                            &window_alive,
                            request.hwnd,
                            PrefetchPayload {
                                generation: request.generation,
                                epoch: request.epoch,
                                path,
                                result: result.map(|mut document| {
                                    document.source_lease = lease
                                        .map(|lease| lease as Arc<dyn crate::imaging::SourceLease>);
                                    document
                                }),
                            },
                        ) {
                            wake_prefetch_ack(&worker_prefetch_ack);
                            crate::diagnostics::event("prefetch_delivery_failed");
                            break;
                        }
                        let ack_started = crate::diagnostics::enabled().then(Instant::now);
                        wait_for_prefetch_ack(&worker_prefetch_ack, &should_cancel);
                        if let Some(started) = ack_started {
                            crate::diagnostics::elapsed("prefetch_ui_ack", started.elapsed());
                        }
                        if should_cancel() {
                            crate::diagnostics::event("prefetch_cancelled");
                            break;
                        }
                        crate::diagnostics::event("prefetch_acknowledged");
                    }
                }
                drop(wic_factory);
                if initialized {
                    unsafe { CoUninitialize() };
                }
            })
            .expect("start image prefetch worker");

        Self {
            pending,
            prefetch_pending,
            prefetch_ack,
            fast_preview_ack,
            current_generation,
            prefetch_epoch,
            shutdown,
            workers: vec![decode_worker, prefetch_worker],
            loads,
            fast_previews,
            prefetches,
            views,
            suspended,
            foreground_active,
        }
    }

    pub fn submit(
        &self,
        generation: u64,
        path: PathBuf,
        archive_member: Option<ArchiveMemberRef>,
        archive_member_name: Option<String>,
        hwnd: HWND,
        language: Language,
        request: DecodeRequest,
    ) {
        self.current_generation.store(generation, Ordering::Release);
        self.replace(DecodeWork::Load {
            generation,
            path,
            archive_member,
            archive_member_name,
            hwnd: hwnd.0 as usize,
            language,
            request,
            queued_at: Instant::now(),
        });
        // A foreground navigation invalidates queued look-ahead immediately.
        // An active prefetch observes the pending load through its cancellation
        // predicate and exits at the next decode checkpoint.
        let (lock, wake) = &*self.prefetch_pending;
        let mut slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = None;
        wake.notify_one();
        drop(slot);
        wake_prefetch_ack(&self.prefetch_ack);
    }

    pub fn set_suspended(&self, value: bool) {
        self.suspended.store(value, Ordering::Release);
        if value {
            self.prefetch_pending
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            self.prefetches.take();
            wake_prefetch_ack(&self.prefetch_ack);
        }
    }

    pub fn take_load(&self) -> Option<LoadPayload> {
        self.loads.take()
    }
    pub fn take_fast_preview(&self) -> Option<FastPreviewPayload> {
        self.fast_previews.take()
    }
    pub fn ack_fast_preview(&self, generation: u64, path: &Path) {
        *self
            .fast_preview_ack
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((generation, path.to_path_buf()));
        self.fast_preview_ack.1.notify_all();
    }
    pub fn take_prefetch(&self) -> Option<PrefetchPayload> {
        self.prefetches.take()
    }
    pub fn ack_prefetch(&self) {
        wake_prefetch_ack(&self.prefetch_ack);
    }
    pub fn take_view(&self) -> Option<ViewPayload> {
        self.views.take()
    }

    pub fn submit_view(
        &self,
        generation: u64,
        request_id: u64,
        document: ImageDocument,
        request: DecodeRequest,
        hwnd: HWND,
    ) {
        self.replace(DecodeWork::View {
            generation,
            request_id,
            document,
            request,
            hwnd: hwnd.0 as usize,
            queued_at: Instant::now(),
        });
    }

    pub fn submit_prefetch(
        &self,
        generation: u64,
        targets: Vec<DecodeTarget>,
        hwnd: HWND,
        language: Language,
    ) {
        if self.suspended.load(Ordering::Acquire)
            || self.foreground_active.load(Ordering::Acquire)
            || targets.is_empty()
            || self.current_generation.load(Ordering::Acquire) != generation
        {
            return;
        }
        let (lock, wake) = &*self.prefetch_pending;
        let mut slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(PrefetchWork {
            generation,
            epoch: self.prefetch_epoch.load(Ordering::Acquire),
            targets,
            hwnd: hwnd.0 as usize,
            language,
        });
        wake.notify_one();
        drop(slot);
        wake_prefetch_ack(&self.prefetch_ack);
    }

    pub fn invalidate(&self, generation: u64) {
        self.current_generation.store(generation, Ordering::Release);
        self.loads.take();
        self.fast_previews.take();
        self.views.take();
        self.prefetches.take();
        let (lock, wake) = &*self.pending;
        *lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        wake.notify_one();
        let (lock, wake) = &*self.prefetch_pending;
        *lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        wake.notify_one();
        wake_prefetch_ack(&self.prefetch_ack);
        wake_fast_preview_ack(&self.fast_preview_ack);
    }

    pub fn invalidate_prefetch(&self) {
        self.prefetch_epoch.fetch_add(1, Ordering::AcqRel);
        self.prefetches.take();
        let (lock, wake) = &*self.prefetch_pending;
        *lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        wake.notify_one();
        wake_prefetch_ack(&self.prefetch_ack);
    }

    pub fn prefetch_epoch(&self) -> u64 {
        self.prefetch_epoch.load(Ordering::Acquire)
    }

    fn replace(&self, work: DecodeWork) {
        let (lock, wake) = &*self.pending;
        let mut slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(work);
        wake.notify_one();
        drop(slot);
        wake_fast_preview_ack(&self.fast_preview_ack);
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        self.loads.close();
        self.fast_previews.close();
        self.views.close();
        self.prefetches.close();
        self.pending
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.prefetch_pending
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        wake_prefetch_ack(&self.prefetch_ack);
        wake_fast_preview_ack(&self.fast_preview_ack);
        self.pending.1.notify_one();
        self.prefetch_pending.1.notify_one();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

impl Drop for DecodeService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn pending_has_work<T>(pending: &Arc<(Mutex<Option<T>>, Condvar)>) -> bool {
    pending
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_some()
}

fn wake_prefetch_ack(ack: &Arc<(Mutex<bool>, Condvar)>) {
    *ack.0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = false;
    ack.1.notify_all();
}

fn wait_for_prefetch_ack(ack: &Arc<(Mutex<bool>, Condvar)>, should_cancel: &impl Fn() -> bool) {
    let mut waiting = ack
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    while *waiting && !should_cancel() {
        let (next, _) = ack
            .1
            .wait_timeout(waiting, Duration::from_millis(10))
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        waiting = next;
    }
}

fn wake_fast_preview_ack(ack: &FastPreviewAck) {
    *ack.0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    ack.1.notify_all();
}

fn wait_for_fast_preview_ack(
    ack: &FastPreviewAck,
    generation: u64,
    path: &Path,
    should_cancel: &impl Fn() -> bool,
) -> bool {
    const ACK_TIMEOUT: Duration = Duration::from_millis(100);
    const POLL_INTERVAL: Duration = Duration::from_millis(10);

    let deadline = Instant::now() + ACK_TIMEOUT;
    let mut acknowledged = ack
        .0
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    loop {
        if acknowledged
            .as_ref()
            .is_some_and(|(current_generation, current_path)| {
                *current_generation == generation && current_path == path
            })
        {
            acknowledged.take();
            return true;
        }
        if should_cancel() {
            return false;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return true;
        }
        let (next, _) = ack
            .1
            .wait_timeout(acknowledged, remaining.min(POLL_INTERVAL))
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        acknowledged = next;
    }
}

#[allow(clippy::too_many_arguments)]
fn publish_fast_preview(
    source_path: &Path,
    request_path: &Path,
    generation: u64,
    queued_at: Instant,
    hwnd: usize,
    alive: &AtomicBool,
    inbox: &Mailbox<FastPreviewPayload>,
    ack: &FastPreviewAck,
    should_cancel: &impl Fn() -> bool,
    factory: Option<&windows::Win32::Graphics::Imaging::IWICImagingFactory>,
) -> bool {
    if should_cancel() {
        return false;
    }
    let preview = match ImageDocument::decode_fast_preview(source_path, should_cancel, factory) {
        Ok(Some(preview)) => preview,
        Ok(None) | Err(_) => return !should_cancel(),
    };
    if should_cancel() || !alive.load(Ordering::Acquire) {
        return false;
    }
    if !inbox.publish(FastPreviewPayload {
        generation,
        path: request_path.to_path_buf(),
        preview,
        queued_at,
    }) {
        return false;
    }
    wake_window(hwnd, WM_FAST_PREVIEW_DONE);
    wait_for_fast_preview_ack(ack, generation, request_path, should_cancel)
}

fn post_load(
    inbox: &Mailbox<LoadPayload>,
    alive: &AtomicBool,
    hwnd: usize,
    payload: LoadPayload,
) -> bool {
    if !alive.load(Ordering::Acquire) {
        return false;
    }
    if !inbox.publish(payload) {
        return false;
    }
    wake_window(hwnd, WM_LOAD_DONE);
    true
}

fn post_prefetch(
    inbox: &Mailbox<PrefetchPayload>,
    alive: &AtomicBool,
    hwnd: usize,
    payload: PrefetchPayload,
) -> bool {
    if !alive.load(Ordering::Acquire) {
        return false;
    }
    if !inbox.publish(payload) {
        return false;
    }
    wake_window(hwnd, WM_PREFETCH_DONE);
    true
}

fn wake_window(hwnd: usize, message: u32) {
    let _ = unsafe {
        PostMessageW(
            Some(HWND(hwnd as *mut c_void)),
            message,
            WPARAM(0),
            LPARAM(0),
        )
    };
}

struct ActiveWork(Arc<AtomicBool>);
impl Drop for ActiveWork {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefetch_results_are_delivered_one_at_a_time() {
        let alive = Arc::new(AtomicBool::new(true));
        let mut loader = DecodeService::new(alive.clone());
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/kgen-view-logo.png");
        loader.invalidate(1);
        let target = || DecodeTarget {
            path: path.clone(),
            archive_member: None,
        };
        loader.submit_prefetch(
            1,
            vec![target(), target()],
            HWND::default(),
            Language::Spanish,
        );

        let start = std::time::Instant::now();
        let mut received = 0;
        while received < 2 {
            if let Some(payload) = loader.take_prefetch() {
                assert_eq!(payload.generation, 1);
                assert!(payload.result.is_ok());
                received += 1;
                loader.ack_prefetch();
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "prefetch worker did not deliver both results"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        alive.store(false, Ordering::Release);
        loader.shutdown();
    }

    #[test]
    fn rapid_navigation_keeps_the_latest_generation_and_shuts_down_cleanly() {
        let alive = Arc::new(AtomicBool::new(true));
        let mut loader = DecodeService::new(alive.clone());
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("resources/kgen-view-logo.png");
        for generation in 1..=1000 {
            loader.invalidate(generation);
            loader.submit(
                generation,
                path.clone(),
                None,
                None,
                HWND::default(),
                Language::Spanish,
                DecodeRequest::preview((64, 64)),
            );
        }
        let start = std::time::Instant::now();
        loop {
            if let Some(payload) = loader.take_load()
                && payload.generation == 1000
            {
                assert!(payload.result.is_ok());
                break;
            }
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "latest navigation did not complete"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        alive.store(false, Ordering::Release);
        loader.shutdown();
        assert!(loader.take_load().is_none());
        assert!(loader.take_prefetch().is_none());
        assert!(loader.take_view().is_none());
    }

    #[test]
    fn fast_preview_ack_requires_the_current_generation_and_path() {
        let ack = Arc::new((Mutex::new(None), Condvar::new()));
        let worker_ack = ack.clone();
        let path = PathBuf::from("current.jpg");
        let worker_path = path.clone();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(10));
            *worker_ack
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                Some((4, PathBuf::from("stale.jpg")));
            worker_ack.1.notify_all();
            std::thread::sleep(Duration::from_millis(10));
            *worker_ack
                .0
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((5, worker_path));
            worker_ack.1.notify_all();
        });

        assert!(wait_for_fast_preview_ack(&ack, 5, &path, &|| false));
        worker.join().unwrap();
    }

    #[test]
    fn fast_preview_ack_wait_cancels_when_navigation_changes() {
        let ack = Arc::new((Mutex::new(None), Condvar::new()));
        let changed = Arc::new(AtomicBool::new(false));
        let worker_changed = changed.clone();
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            worker_changed.store(true, Ordering::Release);
        });

        assert!(!wait_for_fast_preview_ack(
            &ack,
            7,
            Path::new("current.jpg"),
            &|| changed.load(Ordering::Acquire),
        ));
        worker.join().unwrap();
    }
}

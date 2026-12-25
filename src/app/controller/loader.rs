//! Coalescing background work for image decoding and folder catalog updates.
//!
//! Navigation can generate requests much faster than an image can be decoded.
//! Both services therefore keep only the newest pending request and use one
//! worker each. This bounds CPU and memory use while preserving the latest
//! navigation target.

mod catalog;
pub(super) use catalog::CatalogService;

use std::{
    cell::Cell,
    ffi::c_void,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::{
        Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY, THREAD_PRIORITY_BELOW_NORMAL,
            THREAD_PRIORITY_NORMAL,
        },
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
    /// Only the embedded thumbnail, while the prefetch worker ends the image.
    Thumbnail {
        generation: u64,
        path: PathBuf,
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
    size: (u32, u32),
}

/// The look-ahead image that is being decoded right now. Opening that same image
/// takes over the work instead of starting it again.
struct InFlight {
    path: PathBuf,
    generation: u64,
    epoch: u64,
    /// The worker already gave up, so nothing can wait for this image.
    aborted: bool,
    /// A newer look-ahead request also wants this image.
    keep: bool,
    /// Generation of the window that opens the image.
    opening: Option<u64>,
    /// The load that this work answers, to repeat it when the look-ahead fails.
    load: Option<DecodeWork>,
}

type InFlightSlot = Arc<Mutex<Option<InFlight>>>;

pub(super) struct DecodeService {
    pending: Arc<(Mutex<Option<DecodeWork>>, Condvar)>,
    prefetch_pending: Arc<(Mutex<Option<PrefetchWork>>, Condvar)>,
    prefetch_ack: Arc<(Mutex<bool>, Condvar)>,
    in_flight: InFlightSlot,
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
        let in_flight: InFlightSlot = Arc::default();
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
                    let work = match work {
                        DecodeWork::Thumbnail { generation, path, hwnd, queued_at } => {
                            let should_cancel = || worker_shutdown.load(Ordering::Acquire)
                                || worker_generation.load(Ordering::Acquire) != generation
                                || pending_has_work(&worker_pending);
                            publish_fast_preview(
                                &path,
                                &path,
                                generation,
                                queued_at,
                                hwnd,
                                &worker_alive,
                                &worker_fast_previews,
                                &should_cancel,
                                wic_factory.as_ref(),
                            );
                            continue;
                        }
                        work => work,
                    };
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
                        DecodeWork::Thumbnail { .. } => {}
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
        let worker_in_flight = in_flight.clone();
        let worker_loads = loads.clone();
        let prefetch_worker = thread::Builder::new()
            .name("kgen-prefetch".into())
            .spawn(move || {
                // Speculative decoding should give way immediately to the
                // foreground decode and UI when both are runnable.
                set_thread_priority(THREAD_PRIORITY_BELOW_NORMAL);
                let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                // Created with the first request, so it does not compete with the opening image.
                let mut wic_factory = None;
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
                    if wic_factory.is_none() {
                        wic_factory = ImageDocument::create_wic_factory().ok();
                    }
                    for target in request.targets {
                        let DecodeTarget {
                            path,
                            archive_member,
                        } = target;
                        let raised = Cell::new(false);
                        let should_cancel = || {
                            let keep = {
                                let slot = lock_in_flight(&worker_in_flight);
                                let active = slot.as_ref();
                                if let Some(opening) = active.and_then(|active| active.opening) {
                                    if !raised.replace(true) {
                                        // The user is waiting for it now.
                                        set_thread_priority(THREAD_PRIORITY_NORMAL);
                                    }
                                    return worker_shutdown.load(Ordering::Acquire)
                                        || worker_generation.load(Ordering::Acquire) != opening;
                                }
                                active.is_some_and(|active| active.keep)
                            };
                            let cancel = worker_suspended.load(Ordering::Acquire)
                                || worker_foreground.load(Ordering::Acquire)
                                || worker_shutdown.load(Ordering::Acquire)
                                || worker_generation.load(Ordering::Acquire) != request.generation
                                || worker_prefetch_epoch.load(Ordering::Acquire) != request.epoch
                                || pending_has_work(&worker_pending)
                                || (!keep && pending_has_work(&worker_prefetch_pending));
                            if cancel
                                && let Some(active) = lock_in_flight(&worker_in_flight).as_mut()
                            {
                                active.aborted = true;
                            }
                            cancel
                        };
                        if should_cancel() {
                            crate::diagnostics::event("prefetch_cancelled");
                            break;
                        }
                        *lock_in_flight(&worker_in_flight) = Some(InFlight {
                            path: path.clone(),
                            generation: request.generation,
                            epoch: request.epoch,
                            aborted: false,
                            keep: false,
                            opening: None,
                            load: None,
                        });
                        crate::diagnostics::event("prefetch_started");
                        let lease = archive_member.as_ref().map(|member| member.lease());
                        let extracted = archive_member.is_none_or(|member| {
                            member.extract(&should_cancel, request.language).is_ok()
                        });
                        let prefetch_decode_started =
                            crate::diagnostics::enabled().then(Instant::now);
                        let result = extracted
                            .then(|| {
                                ImageDocument::decode_prefetch_cancellable(
                                    &path,
                                    request.size,
                                    &should_cancel,
                                    wic_factory.as_ref(),
                                )
                            })
                            .flatten();
                        if extracted && let Some(started) = prefetch_decode_started {
                            crate::diagnostics::elapsed("prefetch_decode", started.elapsed());
                        }
                        let result = result.map(|result| {
                            result.map(|mut document| {
                                document.source_lease = lease
                                    .map(|lease| lease as Arc<dyn crate::imaging::SourceLease>);
                                document
                            })
                        });
                        let cancelled = should_cancel();
                        let taken = lock_in_flight(&worker_in_flight).take();
                        if raised.get() {
                            set_thread_priority(THREAD_PRIORITY_BELOW_NORMAL);
                        }
                        if let Some(InFlight {
                            opening: Some(opening),
                            load,
                            ..
                        }) = taken
                        {
                            // Not `cancelled`: it can come from just before the image was opened.
                            if worker_generation.load(Ordering::Acquire) == opening
                                && let Some(load) = load
                            {
                                if let Some(Ok(document)) = result {
                                    crate::diagnostics::event("prefetch_opened");
                                    post_load(
                                        &worker_loads,
                                        &window_alive,
                                        request.hwnd,
                                        LoadPayload {
                                            generation: opening,
                                            path,
                                            result: Ok(document),
                                            archive: None,
                                        },
                                    );
                                } else {
                                    // The full decode has other limits and explains the error.
                                    let (lock, wake) = &*worker_pending;
                                    let mut slot =
                                        lock.lock().unwrap_or_else(|error| error.into_inner());
                                    if worker_generation.load(Ordering::Acquire) == opening {
                                        *slot = Some(load);
                                        wake.notify_one();
                                    }
                                }
                            }
                            break;
                        }
                        if cancelled {
                            crate::diagnostics::event("prefetch_cancelled");
                            break;
                        }
                        let Some(result) = result else {
                            crate::diagnostics::event("prefetch_skipped");
                            continue;
                        };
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
                                result,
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
            in_flight,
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
        let queued_at = Instant::now();
        let hwnd = hwnd.0 as usize;
        let mut slot = lock_in_flight(&self.in_flight);
        if let Some(active) = slot.as_mut()
            && active.opening == Some(generation)
            && active.path == path
        {
            let thumbnail = archive_member.is_none().then(|| DecodeWork::Thumbnail {
                generation,
                path: path.clone(),
                hwnd,
                queued_at,
            });
            active.load = Some(DecodeWork::Load {
                generation,
                path,
                archive_member,
                archive_member_name,
                hwnd,
                language,
                request,
                queued_at,
            });
            // The worker can only finish after this, so its result is newer.
            if let Some(thumbnail) = thumbnail {
                self.replace(thumbnail);
            }
            return;
        }
        drop(slot);
        self.replace(DecodeWork::Load {
            generation,
            path,
            archive_member,
            archive_member_name,
            hwnd,
            language,
            request,
            queued_at,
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
        mut targets: Vec<DecodeTarget>,
        size: (u32, u32),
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
        let epoch = self.prefetch_epoch.load(Ordering::Acquire);
        if let Some(active) = lock_in_flight(&self.in_flight).as_mut()
            && (active.generation, active.epoch) == (generation, epoch)
            && !active.aborted
        {
            let wanted = targets.len();
            targets.retain(|target| target.path != active.path);
            active.keep = targets.len() < wanted;
        }
        let (lock, wake) = &*self.prefetch_pending;
        let mut slot = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *slot = Some(PrefetchWork {
            generation,
            epoch,
            targets,
            hwnd: hwnd.0 as usize,
            language,
            size,
        });
        wake.notify_one();
        drop(slot);
        wake_prefetch_ack(&self.prefetch_ack);
    }

    /// Like `invalidate`, but the look-ahead of the image that is about to open goes on.
    pub fn invalidate_for(&self, generation: u64, path: &Path) {
        {
            // Both change together, or the worker would see an outdated opening.
            let mut slot = lock_in_flight(&self.in_flight);
            if let Some(active) = slot.as_mut() {
                let same = active.path == path && !active.aborted;
                active.opening = same.then_some(generation);
                active.load = None;
            }
            self.current_generation.store(generation, Ordering::Release);
        }
        self.invalidate(generation);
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

fn lock_in_flight(slot: &Mutex<Option<InFlight>>) -> MutexGuard<'_, Option<InFlight>> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn set_thread_priority(priority: THREAD_PRIORITY) {
    let _ = unsafe { SetThreadPriority(GetCurrentThread(), priority) };
}

/// Shows the thumbnail of the file while the image is decoded. Returns false
/// when the load is no longer wanted.
#[allow(clippy::too_many_arguments)]
fn publish_fast_preview(
    source_path: &Path,
    request_path: &Path,
    generation: u64,
    queued_at: Instant,
    hwnd: usize,
    alive: &AtomicBool,
    inbox: &Mailbox<FastPreviewPayload>,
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
    true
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
            (1920, 1080),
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
    fn opening_the_image_being_prefetched_takes_over_its_work() {
        let folder = std::env::temp_dir().join(format!("kgen-take-over-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("next.png");
        let mut seed = 1u32;
        image::RgbImage::from_fn(3000, 2000, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            image::Rgb([(seed >> 24) as u8, (seed >> 16) as u8, (seed >> 8) as u8])
        })
        .save(&path)
        .unwrap();
        let alive = Arc::new(AtomicBool::new(true));
        let mut loader = DecodeService::new(alive.clone());
        loader.invalidate(1);
        let target = DecodeTarget {
            path: path.clone(),
            archive_member: None,
        };
        let language = Language::Spanish;
        loader.submit_prefetch(1, vec![target], (640, 480), HWND::default(), language);
        let start = Instant::now();
        while lock_in_flight(&loader.in_flight).is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "no prefetch");
            std::thread::yield_now();
        }

        loader.invalidate_for(2, &path);
        loader.submit(
            2,
            path.clone(),
            None,
            None,
            HWND::default(),
            language,
            DecodeRequest::preview((640, 480)),
        );
        assert!(
            lock_in_flight(&loader.in_flight)
                .as_ref()
                .is_some_and(|active| active.opening == Some(2) && active.load.is_some()),
            "the load did not take over the look-ahead"
        );
        let payload = loop {
            if let Some(payload) = loader.take_load() {
                break payload;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no load");
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!((payload.generation, &payload.path), (2, &path));
        assert_eq!(payload.result.unwrap().original_size, (3000, 2000));
        assert!(loader.take_prefetch().is_none());

        alive.store(false, Ordering::Release);
        loader.shutdown();
        std::fs::remove_dir_all(folder).unwrap();
    }
}

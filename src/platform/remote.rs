use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::c_void,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde_json::Value;
use windows::{
    Win32::Networking::WinHttp::{
        WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DECOMPRESSION_FLAG_DEFLATE,
        WINHTTP_DECOMPRESSION_FLAG_GZIP, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_CONNECT_RETRIES,
        WINHTTP_OPTION_DECOMPRESSION, WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS,
        WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP, WINHTTP_QUERY_CONTENT_LENGTH,
        WINHTTP_QUERY_CONTENT_TYPE, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
        WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption,
        WinHttpSetTimeouts,
    },
    Win32::System::{
        Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
        Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL},
    },
    core::PCWSTR,
};

use crate::platform::text::wide;
use crate::{
    i18n::Language,
    imaging::{DecodeRequest, ImageDocument},
};

const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;
const MAX_IMAGE_BYTES: u64 = 128 * 1024 * 1024;
const MAX_REMOTE_IMAGES: usize = 5_000;
const MAX_MANIFEST_PAGES: usize = 20;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(45);
const CATALOG_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_CATALOG_CACHE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_CACHED_REMOTE_IMAGES: usize = 40;
const MAX_REMOTE_DECODE_CACHE_BYTES: usize = 384 * 1024 * 1024;
const MAX_REMOTE_PREFETCH_DECODE_BYTES: usize = 16 * 1024 * 1024;
const PREFETCH_CONCURRENCY: usize = 4;
// Keep the active image plus 38 images ahead and one behind in the disk cache.
const PREFETCH_AHEAD: usize = MAX_CACHED_REMOTE_IMAGES - 2;
const WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL: u32 = 133;
const WINHTTP_PROTOCOL_FLAG_HTTP2: u32 = 0x1;

pub fn localize_error(language: Language, message: &str) -> String {
    if language == Language::Spanish {
        return message.to_owned();
    }
    for (spanish, english) in [
        (
            "La imagen ya no está en el catálogo remoto.",
            "The image is no longer in the remote catalog.",
        ),
        (
            "La previsualización no está disponible.",
            "The preview is unavailable.",
        ),
        (
            "La descarga remota se canceló.",
            "The remote download was canceled.",
        ),
        (
            "El servidor no devolvió una imagen válida.",
            "The server did not return a valid image.",
        ),
        (
            "La respuesta de la API no contiene imágenes válidas.",
            "The API response contains no valid images.",
        ),
        (
            "La respuesta de la API no es un catálogo válido.",
            "The API response is not a valid catalog.",
        ),
        (
            "El enlace no devolvió una imagen ni un catálogo JSON válido.",
            "The link did not return an image or a valid JSON catalog.",
        ),
        (
            "La lectura del catálogo remoto se canceló.",
            "Reading the remote catalog was canceled.",
        ),
        (
            "La lectura del catálogo superó el límite de dos minutos.",
            "Reading the catalog exceeded the two-minute limit.",
        ),
        (
            "No se pudo iniciar una conexión segura con el servidor.",
            "Could not start a secure connection to the server.",
        ),
        (
            "No se pudo conectar con el servidor de imágenes.",
            "Could not connect to the image server.",
        ),
        (
            "La solicitud superó el tiempo máximo permitido.",
            "The request exceeded its time limit.",
        ),
        (
            "El servidor no completó la respuesta:",
            "The server did not complete the response:",
        ),
        (
            "No se pudo enviar la solicitud al servidor:",
            "Could not send the request to the server:",
        ),
        (
            "No se pudo leer la respuesta del servidor:",
            "Could not read the server response:",
        ),
        (
            "La descarga desde el servidor falló:",
            "The download from the server failed:",
        ),
        (
            "El servidor respondió con HTTP ",
            "The server returned HTTP ",
        ),
        (
            "El servidor remoto no es válido.",
            "The remote server is invalid.",
        ),
        (
            "El enlace remoto contiene caracteres no válidos.",
            "The remote link contains invalid characters.",
        ),
        (
            "El enlace remoto no contiene un servidor válido.",
            "The remote link does not contain a valid server.",
        ),
    ] {
        if message == spanish {
            return english.to_owned();
        }
        if let Some(detail) = message.strip_prefix(spanish) {
            return format!("{english}{detail}");
        }
    }
    message.to_owned()
}

#[derive(Clone)]
pub struct RemoteEntry {
    pub name: String,
    pub url: String,
    pub cache_path: PathBuf,
    pub preview_url: Option<String>,
    pub preview_cache_path: Option<PathBuf>,
}

type InFlightSlot = Arc<(Mutex<Option<Result<(), String>>>, Condvar)>;

struct RemoteRuntime {
    cache: Mutex<RemoteCache>,
    decoded_cache: Mutex<RemoteDocumentCache>,
    active_index: AtomicUsize,
    inflight: Mutex<HashMap<(usize, bool), InFlightSlot>>,
    prefetch_queue: Mutex<RemotePrefetchQueue>,
    cancelled: AtomicBool,
}

#[derive(Default)]
struct RemoteCache {
    files: VecDeque<(usize, PathBuf, u64)>,
    bytes: u64,
}

#[derive(Default)]
struct RemoteDocumentCache {
    documents: VecDeque<(usize, PathBuf, ImageDocument, usize)>,
    bytes: usize,
}

#[derive(Default)]
struct RemotePrefetchQueue {
    pending: VecDeque<(usize, bool)>,
    queued: HashSet<(usize, bool)>,
    workers: usize,
}

impl RemoteDocumentCache {
    fn clear(&mut self) {
        self.documents.clear();
        self.bytes = 0;
    }

    fn contains(&mut self, index: usize) -> bool {
        let Some(position) = self
            .documents
            .iter()
            .position(|(cached_index, _, _, _)| *cached_index == index)
        else {
            return false;
        };
        if !self.documents[position].1.is_file() {
            if let Some((_, _, _, bytes)) = self.documents.remove(position) {
                self.bytes = self.bytes.saturating_sub(bytes);
            }
            return false;
        }
        if let Some(document) = self.documents.remove(position) {
            self.documents.push_back(document);
        }
        true
    }

    fn take(&mut self, index: usize) -> Option<(PathBuf, ImageDocument)> {
        let position = self
            .documents
            .iter()
            .position(|(cached_index, _, _, _)| *cached_index == index)?;
        let (_, path, document, bytes) = self.documents.remove(position)?;
        self.bytes = self.bytes.saturating_sub(bytes);
        Some((path, document))
    }

    fn insert(
        &mut self,
        index: usize,
        active_index: usize,
        path: PathBuf,
        document: ImageDocument,
    ) {
        if !path.is_file() {
            return;
        }
        let bytes = document.frames.iter().fold(0usize, |total, frame| {
            total.saturating_add(frame.byte_len())
        });
        if bytes == 0 || bytes > MAX_REMOTE_DECODE_CACHE_BYTES {
            return;
        }
        if let Some(position) = self
            .documents
            .iter()
            .position(|(cached_index, _, _, _)| *cached_index == index)
        {
            let existing_is_better = self.documents[position].1.is_file()
                && self.documents[position]
                    .2
                    .current_frame()
                    .width
                    .saturating_mul(self.documents[position].2.current_frame().height)
                    >= document
                        .current_frame()
                        .width
                        .saturating_mul(document.current_frame().height);
            if existing_is_better {
                if let Some(existing) = self.documents.remove(position) {
                    self.documents.push_back(existing);
                }
                return;
            }
            if let Some((_, _, _, removed_bytes)) = self.documents.remove(position) {
                self.bytes = self.bytes.saturating_sub(removed_bytes);
            }
        }
        while self.documents.len() >= MAX_CACHED_REMOTE_IMAGES
            || self.bytes.saturating_add(bytes) > MAX_REMOTE_DECODE_CACHE_BYTES
        {
            let Some(position) = self.documents.iter().position(|(cached_index, _, _, _)| {
                *cached_index != active_index && *cached_index != index
            }) else {
                return;
            };
            if let Some((_, _, _, removed_bytes)) = self.documents.remove(position) {
                self.bytes = self.bytes.saturating_sub(removed_bytes);
            }
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.documents.push_back((index, path, document, bytes));
    }
}

impl RemoteCache {
    fn image_count(&self) -> usize {
        self.files
            .iter()
            .map(|(index, _, _)| *index)
            .collect::<HashSet<_>>()
            .len()
    }

    fn touch(&mut self, index: usize) {
        let mut touched = VecDeque::new();
        let mut untouched = VecDeque::with_capacity(self.files.len());
        while let Some(entry) = self.files.pop_front() {
            if entry.0 == index {
                touched.push_back(entry);
            } else {
                untouched.push_back(entry);
            }
        }
        untouched.append(&mut touched);
        self.files = untouched;
    }

    fn evict_image(&mut self, index: usize) -> bool {
        let mut retained = VecDeque::with_capacity(self.files.len());
        let mut removed_any = false;
        while let Some((cached_index, path, size)) = self.files.pop_front() {
            if cached_index != index {
                retained.push_back((cached_index, path, size));
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => {
                    self.bytes = self.bytes.saturating_sub(size);
                    removed_any = true;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    self.bytes = self.bytes.saturating_sub(size);
                    removed_any = true;
                }
                Err(_) => retained.push_back((cached_index, path, size)),
            }
        }
        self.files = retained;
        removed_any
    }

    fn evict_oldest_image(&mut self, active: usize, incoming: usize) -> bool {
        let attempts = self.image_count();
        for _ in 0..attempts {
            let Some(index) = self
                .files
                .iter()
                .map(|(index, _, _)| *index)
                .find(|index| *index != active && *index != incoming)
            else {
                return false;
            };
            if self.evict_image(index) {
                return true;
            }
            self.touch(index);
        }
        false
    }

    fn write(
        &mut self,
        index: usize,
        active: usize,
        path: &Path,
        body: &[u8],
    ) -> Result<(), String> {
        let incoming = body.len() as u64;
        if incoming > MAX_CATALOG_CACHE_BYTES {
            return Err("La imagen supera el límite de 512 MiB de la caché remota.".into());
        }
        if let Some(position) = self
            .files
            .iter()
            .position(|(_, existing, _)| existing == path)
            && let Some((_, _, size)) = self.files.remove(position)
        {
            self.bytes = self.bytes.saturating_sub(size);
        }
        if !self
            .files
            .iter()
            .any(|(cached_index, _, _)| *cached_index == index)
        {
            while self.image_count() >= MAX_CACHED_REMOTE_IMAGES {
                if !self.evict_oldest_image(active, index) {
                    return Err("La caché remota alcanzó el límite de 40 imágenes.".into());
                }
            }
        }
        while self.bytes + incoming > MAX_CATALOG_CACHE_BYTES {
            if !self.evict_oldest_image(active, index) {
                return Err("La caché de este catálogo alcanzó el límite de 512 MiB.".into());
            }
        }
        write_cache(path, body)?;
        self.files.push_back((index, path.to_path_buf(), incoming));
        self.bytes += incoming;
        self.touch(index);
        Ok(())
    }
}

#[derive(Clone)]
pub struct RemoteCatalog {
    pub title: String,
    pub entries: Vec<RemoteEntry>,
    pub active_index: usize,
    pub total_count: usize,
    pub has_more: bool,
    next_manifest_url: Option<String>,
    manifest_page: usize,
    credential_url: String,
    api_key: String,
    runtime: Arc<RemoteRuntime>,
}

impl RemoteCatalog {
    fn new(
        title: String,
        entries: Vec<RemoteEntry>,
        total_count: usize,
        has_more: bool,
        next_manifest_url: Option<String>,
        manifest_page: usize,
        credential_url: String,
        api_key: String,
    ) -> Self {
        Self {
            title,
            entries,
            active_index: 0,
            total_count,
            has_more,
            next_manifest_url,
            manifest_page,
            credential_url,
            api_key,
            runtime: Arc::new(RemoteRuntime {
                cache: Mutex::new(RemoteCache::default()),
                decoded_cache: Mutex::new(RemoteDocumentCache::default()),
                active_index: AtomicUsize::new(0),
                inflight: Mutex::new(HashMap::new()),
                prefetch_queue: Mutex::new(RemotePrefetchQueue::default()),
                cancelled: AtomicBool::new(false),
            }),
        }
    }

    pub fn cancel(&self) {
        self.runtime.cancelled.store(true, Ordering::Release);
        self.runtime
            .decoded_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    pub fn set_active_index(&mut self, index: usize) {
        self.active_index = index;
        self.runtime.active_index.store(index, Ordering::Release);
    }

    pub fn paths(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .map(|entry| entry.cache_path.clone())
            .collect()
    }

    pub fn index_of(&self, path: &Path) -> Option<usize> {
        self.entries.iter().position(|entry| {
            entry.cache_path == path || entry.preview_cache_path.as_deref() == Some(path)
        })
    }

    pub fn entry_for(&self, path: &Path) -> Option<(usize, &RemoteEntry)> {
        let index = self.index_of(path)?;
        Some((index, self.entries.get(index)?))
    }

    pub fn is_preview_path(&self, path: &Path) -> bool {
        self.entries
            .iter()
            .any(|entry| entry.preview_cache_path.as_deref() == Some(path))
    }

    pub fn preview_path(&self, index: usize) -> Option<PathBuf> {
        self.entries.get(index)?.preview_cache_path.clone()
    }

    pub fn original_path(&self, index: usize) -> Option<PathBuf> {
        self.entries
            .get(index)
            .map(|entry| entry.cache_path.clone())
    }

    pub fn take_decoded_preview(&self, index: usize) -> Option<(PathBuf, ImageDocument)> {
        let cached = self
            .runtime
            .decoded_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take(index)?;
        cached.0.is_file().then_some(cached)
    }

    pub fn cache_decoded_preview(&self, index: usize, path: PathBuf, document: ImageDocument) {
        let mut cache = self
            .runtime
            .decoded_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if self.runtime.cancelled.load(Ordering::Acquire) {
            return;
        }
        cache.insert(
            index,
            self.runtime.active_index.load(Ordering::Acquire),
            path,
            document,
        );
    }

    pub fn load_image(&self, index: usize) -> Result<(), String> {
        self.load_asset(index, false)
    }

    pub fn load_preview(&self, index: usize) -> Result<bool, String> {
        let Some(entry) = self.entries.get(index) else {
            return Err("La imagen ya no está en el catálogo remoto.".into());
        };
        if entry.preview_url.is_none() || entry.preview_cache_path.is_none() {
            return Ok(false);
        }
        self.load_asset(index, true)?;
        Ok(true)
    }

    fn load_asset(&self, index: usize, preview: bool) -> Result<(), String> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| "La imagen ya no está en el catálogo remoto.".to_string())?;
        let (url, cache_path) = if preview {
            (
                entry.preview_url.as_deref(),
                entry.preview_cache_path.as_deref(),
            )
        } else {
            (Some(entry.url.as_str()), Some(entry.cache_path.as_path()))
        };
        let (Some(url), Some(cache_path)) = (url, cache_path) else {
            return Err("La previsualización no está disponible.".into());
        };
        if cache_path.is_file() {
            self.runtime
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .touch(index);
            return Ok(());
        }

        enum Role {
            Leader(InFlightSlot),
            Follower(InFlightSlot),
        }

        let role = {
            let mut map = self
                .runtime
                .inflight
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let key = (index, preview);
            if let Some(existing) = map.get(&key) {
                Role::Follower(existing.clone())
            } else {
                let slot = Arc::new((Mutex::new(None), Condvar::new()));
                map.insert(key, slot.clone());
                Role::Leader(slot)
            }
        };

        let slot = match role {
            Role::Follower(existing) => {
                let (lock, cond) = &*existing;
                let mut guard = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                while guard.is_none() {
                    guard = cond
                        .wait(guard)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
                return guard.as_ref().expect("inflight result").clone();
            }
            Role::Leader(slot) => slot,
        };

        let result = self.fetch_and_cache_image(index, url, cache_path, preview);
        {
            let (lock, cond) = &*slot;
            *lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(result.clone());
            cond.notify_all();
        }
        self.runtime
            .inflight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&(index, preview));
        result
    }

    fn fetch_and_cache_image(
        &self,
        index: usize,
        url: &str,
        cache_path: &Path,
        preview: bool,
    ) -> Result<(), String> {
        if cache_path.is_file() {
            return Ok(());
        }
        if self.runtime.cancelled.load(Ordering::Acquire) {
            return Err("La descarga remota se canceló.".into());
        }
        let started = Instant::now();
        let response = get(
            url,
            key_for(url, &self.credential_url, &self.api_key),
            if preview {
                MAX_MANIFEST_BYTES
            } else {
                MAX_IMAGE_BYTES
            },
            Instant::now() + REQUEST_TIMEOUT,
            &self.runtime.cancelled,
        )?;
        if self.runtime.cancelled.load(Ordering::Acquire) {
            return Err("La descarga remota se canceló.".into());
        }
        crate::diagnostics::elapsed(
            if preview {
                "remote_preview_download"
            } else {
                "remote_original_download"
            },
            started.elapsed(),
        );
        if !is_image_type(&response.content_type) && image::guess_format(&response.body).is_err() {
            return Err("El servidor no devolvió una imagen válida.".into());
        }
        if self.runtime.cancelled.load(Ordering::Acquire) {
            return Err("La descarga remota se canceló.".into());
        }
        self.runtime
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .write(
                index,
                self.runtime.active_index.load(Ordering::Acquire),
                cache_path,
                &response.body,
            )
    }

    pub fn prefetch_around(&self, center: usize, direction: isize) {
        let count = self.entries.len();
        if count <= 1 || self.runtime.cancelled.load(Ordering::Acquire) {
            return;
        }
        let step = if direction < 0 { -1isize } else { 1isize };
        let mut candidates = Vec::with_capacity(PREFETCH_AHEAD + 1);
        for offset in 1..=PREFETCH_AHEAD as isize {
            let idx = (center as isize + step * offset).rem_euclid(count as isize) as usize;
            if idx != center && !candidates.contains(&idx) {
                candidates.push(idx);
            }
        }
        let back = (center as isize - step).rem_euclid(count as isize) as usize;
        if back != center && !candidates.contains(&back) {
            candidates.push(back);
        }

        {
            let mut cache = self
                .runtime
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for idx in std::iter::once(center).chain(candidates.iter().copied()) {
                let Some(entry) = self.entries.get(idx) else {
                    continue;
                };
                if entry.cache_path.is_file()
                    || entry
                        .preview_cache_path
                        .as_ref()
                        .is_some_and(|path| path.is_file())
                {
                    cache.touch(idx);
                }
            }
        }

        let ordered_keys: Vec<(usize, bool)> = {
            let mut decoded = self
                .runtime
                .decoded_cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            candidates
                .iter()
                .filter_map(|index| {
                    let entry = self.entries.get(*index)?;
                    if decoded.contains(*index) {
                        return None;
                    }
                    Some((
                        *index,
                        entry.preview_url.is_some() && entry.preview_cache_path.is_some(),
                    ))
                })
                .collect()
        };

        let worker_count = {
            let mut queue = self
                .runtime
                .prefetch_queue
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let mut pending = std::mem::take(&mut queue.pending);
            let mut prioritized = VecDeque::new();
            for key in ordered_keys {
                if let Some(position) = pending.iter().position(|queued| *queued == key) {
                    if let Some(key) = pending.remove(position) {
                        prioritized.push_back(key);
                    }
                } else if queue.queued.insert(key) {
                    prioritized.push_back(key);
                }
            }
            for stale in pending {
                queue.queued.remove(&stale);
            }
            queue.pending = prioritized;
            let available = PREFETCH_CONCURRENCY.saturating_sub(queue.workers);
            let workers = available.min(queue.pending.len());
            queue.workers += workers;
            workers
        };

        for worker_id in 0..worker_count {
            let catalog = self.clone();
            if thread::Builder::new()
                .name(format!("kgen-remote-prefetch-{worker_id}"))
                .spawn(move || {
                    let _ = unsafe {
                        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL)
                    };
                    let com_initialized =
                        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
                    let wic_factory = com_initialized
                        .then(|| ImageDocument::create_wic_factory().ok())
                        .flatten();
                    loop {
                        let next = {
                            let mut queue = catalog
                                .runtime
                                .prefetch_queue
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner());
                            if catalog.runtime.cancelled.load(Ordering::Acquire) {
                                queue.workers = queue.workers.saturating_sub(1);
                                None
                            } else if let Some(next) = queue.pending.pop_front() {
                                Some(next)
                            } else {
                                queue.workers = queue.workers.saturating_sub(1);
                                None
                            }
                        };
                        let Some((index, preview)) = next else {
                            break;
                        };
                        let cached_path = if preview {
                            if matches!(catalog.load_preview(index), Ok(true)) {
                                catalog.preview_path(index)
                            } else if catalog.load_image(index).is_ok() {
                                catalog.original_path(index)
                            } else {
                                None
                            }
                        } else if catalog.load_image(index).is_ok() {
                            catalog.original_path(index)
                        } else {
                            None
                        };
                        if let Some(path) = cached_path {
                            let already_decoded = catalog
                                .runtime
                                .decoded_cache
                                .lock()
                                .unwrap_or_else(|poisoned| poisoned.into_inner())
                                .contains(index);
                            let should_cancel =
                                || catalog.runtime.cancelled.load(Ordering::Acquire);
                            if !already_decoded
                                && com_initialized
                                && let Some(document) = decode_remote_prefetch(
                                    &path,
                                    &should_cancel,
                                    wic_factory.as_ref(),
                                )
                            {
                                catalog.cache_decoded_preview(index, path, document);
                            }
                        }
                        catalog
                            .runtime
                            .prefetch_queue
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .queued
                            .remove(&(index, preview));
                    }
                    drop(wic_factory);
                    if com_initialized {
                        unsafe { CoUninitialize() };
                    }
                })
                .is_err()
            {
                let mut queue = self
                    .runtime
                    .prefetch_queue
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                queue.workers = queue.workers.saturating_sub(1);
            }
        }
    }
}

fn decode_remote_prefetch(
    path: &Path,
    should_cancel: &impl Fn() -> bool,
    factory: Option<&windows::Win32::Graphics::Imaging::IWICImagingFactory>,
) -> Option<ImageDocument> {
    if should_cancel() {
        return None;
    }
    let file_size = fs::metadata(path).ok()?.len();
    if !crate::imaging::prefetch_source_supported(path, file_size) {
        return None;
    }
    let mut request = DecodeRequest::preview((1920, 1080));
    request.max_bytes = MAX_REMOTE_PREFETCH_DECODE_BYTES;
    ImageDocument::decode_request(path, should_cancel, factory, &request).ok()
}

pub struct RemotePayload {
    pub generation: u64,
    pub event: RemoteEvent,
}

pub enum RemoteEvent {
    Catalog(Result<RemoteCatalog, String>),
    CatalogExtended(Result<(Vec<RemoteEntry>, usize), String>),
    ImageReady {
        path: PathBuf,
        preview: bool,
        result: Result<(), String>,
    },
}

pub fn resolve(
    url: &str,
    credential_url: &str,
    api_key: &str,
    cache_dir: &Path,
    cancelled: &AtomicBool,
) -> Result<RemoteCatalog, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("La lectura del catálogo remoto se canceló.".into());
    }
    validate_https_url(url)?;
    fs::create_dir_all(cache_dir)
        .map_err(|error| format!("No se pudo preparar la caché remota: {error}"))?;
    let credential_url = credential_url.trim().to_owned();
    let api_key = api_key.trim().to_owned();
    let url = url.trim();
    let first_url = if is_kgen_catalog_url(url) {
        set_query(url, "startup", "1")
    } else {
        url.to_owned()
    };
    let response_started = Instant::now();
    let response = get(
        &first_url,
        key_for(&first_url, &credential_url, &api_key),
        MAX_IMAGE_BYTES,
        Instant::now() + REQUEST_TIMEOUT,
        cancelled,
    )?;
    if cancelled.load(Ordering::Acquire) {
        return Err("La lectura del catálogo remoto se canceló.".into());
    }
    crate::diagnostics::elapsed("remote_initial_response", response_started.elapsed());
    if is_image_type(&response.content_type) || image::guess_format(&response.body).is_ok() {
        if cancelled.load(Ordering::Acquire) {
            return Err("La lectura del catálogo remoto se canceló.".into());
        }
        let name = filename_from_url(url);
        let entry = RemoteEntry {
            name,
            url: url.trim().to_owned(),
            cache_path: entry_path(cache_dir, 0, url, &response.content_type, "remote-image"),
            preview_url: None,
            preview_cache_path: None,
        };
        write_cache(&entry.cache_path, &response.body)?;
        return Ok(RemoteCatalog::new(
            entry.name.clone(),
            vec![entry],
            1,
            false,
            None,
            1,
            credential_url,
            api_key,
        ));
    }

    let json: Value = serde_json::from_slice(&response.body)
        .map_err(|_| "El enlace no devolvió una imagen ni un catálogo JSON válido.".to_string())?;
    let entries = manifest_entries(&json, url, cache_dir, 0);
    if entries.is_empty() {
        return Err("La respuesta de la API no contiene imágenes válidas.".into());
    }
    let title = catalog_title(&json).unwrap_or_else(|| filename_from_url(url));
    let total_count = catalog_total(&json).unwrap_or(entries.len());
    let next = if has_more(&json) && entries.len() < MAX_REMOTE_IMAGES {
        next_page_url(&first_url, &json, 2)
    } else {
        None
    };
    let has_more = next.is_some();
    Ok(RemoteCatalog::new(
        title,
        entries,
        total_count,
        has_more,
        next,
        1,
        credential_url,
        api_key,
    ))
}

impl RemoteCatalog {
    pub fn load_remaining_entries(&self) -> Result<(Vec<RemoteEntry>, usize), String> {
        let mut request_url = self.next_manifest_url.clone();
        let Some(mut request_url) = request_url.take() else {
            return Ok((Vec::new(), self.total_count));
        };
        let cache_dir = self
            .entries
            .first()
            .and_then(|entry| entry.cache_path.parent())
            .ok_or_else(|| "La ruta de caché remota no es válida.".to_string())?;
        let base_index = self.entries.len();
        let mut added = Vec::new();
        let mut page = self.manifest_page + 1;
        let mut total_count = self.total_count;
        let deadline = Instant::now() + CATALOG_TIMEOUT;

        while page <= MAX_MANIFEST_PAGES && base_index + added.len() < MAX_REMOTE_IMAGES {
            if self.runtime.cancelled.load(Ordering::Acquire) {
                return Err("La lectura del catálogo remoto se canceló.".into());
            }
            if Instant::now() >= deadline {
                return Err("La lectura del catálogo superó el límite de dos minutos.".into());
            }
            let response_started = Instant::now();
            let response = get(
                &request_url,
                key_for(&request_url, &self.credential_url, &self.api_key),
                MAX_MANIFEST_BYTES,
                deadline,
                &self.runtime.cancelled,
            )?;
            if self.runtime.cancelled.load(Ordering::Acquire) {
                return Err("La lectura del catálogo remoto se canceló.".into());
            }
            crate::diagnostics::elapsed("remote_manifest_page", response_started.elapsed());
            let json: Value = serde_json::from_slice(&response.body)
                .map_err(|_| "La página remota no contiene un JSON válido.".to_string())?;
            if let Some(total) = catalog_total(&json) {
                total_count = total;
            }
            let page_entries =
                manifest_entries(&json, &request_url, cache_dir, base_index + added.len());
            if page_entries.is_empty() {
                break;
            }
            added.extend(page_entries);
            if !has_more(&json) || base_index + added.len() >= MAX_REMOTE_IMAGES {
                break;
            }
            let Some(next) = next_page_url(&request_url, &json, page + 1) else {
                break;
            };
            request_url = next;
            page += 1;
        }
        if total_count == 0 {
            total_count = base_index + added.len();
        }
        Ok((added, total_count))
    }
}

fn manifest_entries(
    value: &Value,
    request_url: &str,
    cache_dir: &Path,
    start: usize,
) -> Vec<RemoteEntry> {
    let mut entries = Vec::new();
    for item in image_items(value) {
        if start + entries.len() >= MAX_REMOTE_IMAGES {
            break;
        }
        let Some(raw_url) = image_url(item) else {
            continue;
        };
        let Some(absolute_url) = resolve_url(request_url, raw_url) else {
            continue;
        };
        let content_type = ["contentType", "content_type", "mimeType", "mime_type"]
            .iter()
            .find_map(|key| item.get(*key).and_then(Value::as_str))
            .unwrap_or_default();
        if !content_type.is_empty() && !is_image_type(content_type) {
            continue;
        }
        let name = ["name", "filename", "fileName", "title"]
            .iter()
            .find_map(|key| item.get(*key).and_then(Value::as_str))
            .filter(|name| !name.trim().is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| filename_from_url(&absolute_url));
        let index = start + entries.len();
        let cache_path = entry_path(cache_dir, index, &absolute_url, content_type, &name);
        let preview_url = ["previewUrl", "preview_url", "thumbnailUrl", "thumbnail_url"]
            .iter()
            .find_map(|key| item.get(*key).and_then(Value::as_str))
            .and_then(|url| resolve_url(request_url, url));
        let preview_cache_path = preview_url
            .as_ref()
            .map(|_| cache_dir.join(format!("preview-{:05}.webp", index + 1)));
        entries.push(RemoteEntry {
            name,
            url: absolute_url,
            cache_path,
            preview_url,
            preview_cache_path,
        });
    }
    entries
}

fn catalog_total(value: &Value) -> Option<usize> {
    value
        .get("total")
        .or_else(|| value.get("totalCount"))
        .or_else(|| value.get("total_count"))
        .and_then(Value::as_u64)
        .and_then(|total| usize::try_from(total).ok())
        .or_else(|| {
            value
                .get("catalog")
                .and_then(|catalog| catalog.get("count"))
                .and_then(Value::as_u64)
                .and_then(|total| usize::try_from(total).ok())
        })
}

struct WinHttpPool {
    session: InternetHandle,
    connections: Mutex<HashMap<(String, u16), Arc<InternetHandle>>>,
}

impl WinHttpPool {
    fn shared() -> Result<&'static Self, String> {
        static POOL: OnceLock<Result<WinHttpPool, String>> = OnceLock::new();
        POOL.get_or_init(Self::create)
            .as_ref()
            .map_err(Clone::clone)
    }

    fn create() -> Result<Self, String> {
        let user_agent = wide("KGen View");
        let session = InternetHandle(unsafe {
            WinHttpOpen(
                PCWSTR(user_agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        });
        if session.0.is_null() {
            return Err("No se pudo iniciar una conexión segura con el servidor.".into());
        }
        unsafe {
            WinHttpSetTimeouts(session.0, 3_000, 4_000, 10_000, 30_000).map_err(|error| {
                format!("No se pudieron configurar los tiempos de red: {error}")
            })?;
            WinHttpSetOption(
                Some(session.0),
                WINHTTP_OPTION_CONNECT_RETRIES,
                Some(&1u32.to_ne_bytes()),
            )
            .map_err(|error| error.to_string())?;
            let _ = WinHttpSetOption(
                Some(session.0),
                WINHTTP_OPTION_ENABLE_HTTP_PROTOCOL,
                Some(&WINHTTP_PROTOCOL_FLAG_HTTP2.to_ne_bytes()),
            );
            let _ = WinHttpSetOption(
                Some(session.0),
                WINHTTP_OPTION_DECOMPRESSION,
                Some(
                    &(WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE)
                        .to_ne_bytes(),
                ),
            );
        }
        Ok(Self {
            session,
            connections: Mutex::new(HashMap::new()),
        })
    }

    fn connection(&self, host: &str, port: u16) -> Result<Arc<InternetHandle>, String> {
        let key = (host.to_ascii_lowercase(), port);
        if let Some(existing) = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&key)
            .cloned()
        {
            return Ok(existing);
        }
        let host_wide = wide(host);
        let handle = InternetHandle(unsafe {
            WinHttpConnect(self.session.0, PCWSTR(host_wide.as_ptr()), port, 0)
        });
        if handle.0.is_null() {
            return Err("No se pudo conectar con el servidor de imágenes.".into());
        }
        let arc = Arc::new(handle);
        let mut map = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(map.entry(key).or_insert_with(|| arc.clone()).clone())
    }

    fn evict(&self, host: &str, port: u16, target: &Arc<InternetHandle>) {
        let key = (host.to_ascii_lowercase(), port);
        let mut map = self
            .connections
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if map
            .get(&key)
            .is_some_and(|current| Arc::ptr_eq(current, target))
        {
            map.remove(&key);
        }
    }
}

fn get(
    url: &str,
    api_key: Option<&str>,
    max_bytes: u64,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<HttpResponse, String> {
    if cancelled.load(Ordering::Acquire) {
        return Err("La descarga remota se canceló.".into());
    }
    if Instant::now() >= deadline {
        return Err("La solicitud superó el tiempo máximo permitido.".into());
    }
    let (host, port, path) = parse_https_url(url)?;
    let pool = WinHttpPool::shared()?;
    match get_with_connection(
        pool, &host, port, &path, url, api_key, max_bytes, deadline, cancelled,
    ) {
        Ok(response) => Ok(response),
        Err((_error, Some(conn)))
            if Instant::now() < deadline && !cancelled.load(Ordering::Acquire) =>
        {
            pool.evict(&host, port, &conn);
            get_with_connection(
                pool, &host, port, &path, url, api_key, max_bytes, deadline, cancelled,
            )
            .map_err(|(retry_error, _)| retry_error)
        }
        Err((error, None)) => Err(error),
        Err((error, _)) => Err(error),
    }
}

#[allow(clippy::too_many_arguments)]
fn get_with_connection(
    pool: &WinHttpPool,
    host: &str,
    port: u16,
    path: &str,
    url: &str,
    api_key: Option<&str>,
    max_bytes: u64,
    deadline: Instant,
    cancelled: &AtomicBool,
) -> Result<HttpResponse, (String, Option<Arc<InternetHandle>>)> {
    if cancelled.load(Ordering::Acquire) {
        return Err(("La descarga remota se canceló.".into(), None));
    }
    let request_deadline = (Instant::now() + REQUEST_TIMEOUT).min(deadline);
    let connection = pool.connection(host, port).map_err(|err| (err, None))?;
    let path_wide = wide(path);
    let get_method = wide("GET");
    let request = InternetHandle(unsafe {
        WinHttpOpenRequest(
            connection.0,
            PCWSTR(get_method.as_ptr()),
            PCWSTR(path_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    });
    if request.0.is_null() {
        return Err((
            "No se pudo preparar la solicitud al servidor.".into(),
            Some(connection),
        ));
    }
    let max_redirects = if api_key.is_some() { 0u32 } else { 3u32 }.to_ne_bytes();
    let no_https_downgrade = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_ne_bytes();
    let response_timeout = request_deadline
        .saturating_duration_since(Instant::now())
        .as_millis()
        .clamp(1, 30_000) as u32;
    let response_timeout = response_timeout.to_ne_bytes();
    unsafe {
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS,
            Some(&max_redirects),
        )
        .map_err(|error| (error.to_string(), Some(connection.clone())))?;
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&no_https_downgrade),
        )
        .map_err(|error| (error.to_string(), Some(connection.clone())))?;
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT,
            Some(&response_timeout),
        )
        .map_err(|error| (error.to_string(), Some(connection.clone())))?;
    }
    let headers = request_headers_utf16(api_key);
    unsafe {
        WinHttpSendRequest(
            request.0,
            if headers.is_empty() {
                None
            } else {
                Some(&headers)
            },
            None,
            0,
            0,
            0,
        )
        .map_err(|error| {
            (
                format!("No se pudo enviar la solicitud al servidor: {error}"),
                Some(connection.clone()),
            )
        })?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|error| {
            (
                format!("El servidor no completó la respuesta: {error}"),
                Some(connection.clone()),
            )
        })?;
    }
    let mut status_code = 0u32;
    let mut status_bytes = std::mem::size_of::<u32>() as u32;
    let mut header_index = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status_code as *mut u32).cast()),
            &mut status_bytes,
            &mut header_index,
        )
    }
    .map_err(|error| {
        (
            format!("No se pudo leer la respuesta del servidor: {error}"),
            Some(connection.clone()),
        )
    })?;
    if !(200..300).contains(&status_code) {
        return Err((match status_code {
            401 | 403 => {
                "La API rechazó la credencial de lectura configurada en Información de imagen."
                    .into()
            }
            404 => "El enlace no existe en el servidor.".into(),
            503 => "La API de KGen no está configurada. Comprueba que KGEN_READ_API_KEY tenga la misma clave en Astro y en el servicio Java, y reinicia ambos servicios.".into(),
            500 => "La API de imágenes devolvió un error interno. Comprueba los registros del servicio Java.".into(),
            _ => format!("El servidor respondió con HTTP {status_code}."),
        }, None));
    }
    let content_type = response_content_type(request.0);
    let binary_image = is_image_type(&content_type)
        || (content_type.is_empty() || content_type == "application/octet-stream")
            && url_extension(url).is_some();
    let effective_limit = if binary_image {
        MAX_IMAGE_BYTES.min(max_bytes)
    } else {
        MAX_MANIFEST_BYTES.min(max_bytes)
    };
    let initial_capacity = query_content_length(request.0)
        .unwrap_or(0)
        .min(usize::try_from(effective_limit).unwrap_or(usize::MAX));
    let mut body = Vec::with_capacity(initial_capacity);
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(("La descarga remota se canceló.".into(), None));
        }
        if Instant::now() >= deadline {
            return Err((
                "La solicitud superó el tiempo máximo permitido.".into(),
                None,
            ));
        }
        let mut read = 0u32;
        unsafe {
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
        }
        .map_err(|error| {
            (
                format!("La descarga desde el servidor falló: {error}"),
                Some(connection.clone()),
            )
        })?;
        if cancelled.load(Ordering::Acquire) {
            return Err(("La descarga remota se canceló.".into(), None));
        }
        if read == 0 {
            break;
        }
        let _size = (body.len() as u64)
            .checked_add(read as u64)
            .filter(|size| *size <= effective_limit)
            .ok_or_else(|| {
                (
                    "La respuesta supera el tamaño máximo permitido.".to_string(),
                    None,
                )
            })?;
        body.reserve(read as usize);
        body.extend_from_slice(&buffer[..read as usize]);
    }
    Ok(HttpResponse { content_type, body })
}

fn request_headers_utf16(api_key: Option<&str>) -> Vec<u16> {
    api_key.map_or_else(Vec::new, |key| {
        format!("X-KGen-Read-Key: {key}\r\n")
            .encode_utf16()
            .collect()
    })
}

fn query_content_length(request: *mut c_void) -> Option<usize> {
    let mut length = 0u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    let mut index = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut length).cast()),
            &mut bytes,
            &mut index,
        )
    }
    .ok()
    .map(|()| length as usize)
}

fn response_content_type(request: *mut c_void) -> String {
    let mut buffer = [0u16; 512];
    let mut bytes = std::mem::size_of_val(&buffer) as u32;
    let mut index = 0u32;
    if unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_CONTENT_TYPE,
            PCWSTR::null(),
            Some(buffer.as_mut_ptr().cast()),
            &mut bytes,
            &mut index,
        )
    }
    .is_err()
    {
        return String::new();
    }
    let end = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn image_items(value: &Value) -> Vec<&Value> {
    if let Some(items) = value.as_array() {
        return items.iter().collect();
    }
    let Some(object) = value.as_object() else {
        return Vec::new();
    };
    for key in ["items", "images", "files", "results", "entries"] {
        if let Some(items) = object.get(key).and_then(Value::as_array) {
            return items.iter().collect();
        }
    }
    for key in ["data", "catalog", "result"] {
        if let Some(nested) = object.get(key) {
            let found = image_items(nested);
            if !found.is_empty() {
                return found;
            }
        }
    }
    Vec::new()
}

fn image_url(value: &Value) -> Option<&str> {
    [
        "url",
        "imageUrl",
        "image_url",
        "directUrl",
        "direct_url",
        "downloadUrl",
        "download_url",
        "src",
        "href",
    ]
    .iter()
    .find_map(|key| value.get(*key).and_then(Value::as_str))
    .filter(|url| !url.trim().is_empty())
}

fn catalog_title(value: &Value) -> Option<String> {
    value
        .get("catalog")
        .and_then(|catalog| {
            catalog
                .get("name")
                .or_else(|| catalog.get("title"))
                .or_else(|| catalog.get("slug"))
        })
        .and_then(Value::as_str)
        .or_else(|| value.get("title").and_then(Value::as_str))
        .or_else(|| value.get("name").and_then(Value::as_str))
        .map(str::to_owned)
}

fn has_more(value: &Value) -> bool {
    value
        .get("hasMore")
        .or_else(|| value.get("has_more"))
        .or_else(|| value.get("hasNext"))
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            value
                .get("nextCursor")
                .or_else(|| value.get("next_cursor"))
                .or_else(|| value.get("next"))
                .or_else(|| value.get("nextUrl"))
                .or_else(|| value.get("next_url"))
                .is_some_and(|next| !next.is_null() && next.as_str() != Some(""))
        })
}

fn next_page_url(current: &str, value: &Value, next_page: usize) -> Option<String> {
    if let Some(next) = value
        .get("next")
        .or_else(|| value.get("nextUrl"))
        .or_else(|| value.get("next_url"))
        .and_then(Value::as_str)
    {
        let absolute = resolve_url(current, next)?;
        if origin(&absolute) == origin(current) {
            return Some(absolute);
        }
        return None;
    }
    if let Some(cursor) = value
        .get("nextCursor")
        .or_else(|| value.get("next_cursor"))
        .and_then(Value::as_str)
    {
        return Some(set_query(current, "after", cursor));
    }
    let limit = value
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(500)
        .clamp(1, 500);
    Some(set_query(
        &set_query(current, "limit", &limit.to_string()),
        "page",
        &next_page.to_string(),
    ))
}

fn is_kgen_catalog_url(url: &str) -> bool {
    let Ok((_, _, path)) = parse_https_url(url) else {
        return false;
    };
    let route = path.split('?').next().unwrap_or_default();
    route
        .strip_prefix("/api/v1/kgen/catalogs/")
        .is_some_and(|slug| {
            let slug = slug.strip_suffix("/images").unwrap_or(slug);
            !slug.is_empty() && !slug.contains('/')
        })
}

fn set_query(url: &str, key: &str, value: &str) -> String {
    let (without_fragment, fragment) = url.split_once('#').unwrap_or((url, ""));
    let (base, query) = without_fragment
        .split_once('?')
        .unwrap_or((without_fragment, ""));
    let mut pairs: Vec<String> = query
        .split('&')
        .filter(|pair| !pair.is_empty() && pair.split('=').next() != Some(key))
        .map(str::to_owned)
        .collect();
    let encoded = percent_encode(value);
    pairs.push(format!("{key}={encoded}"));
    let mut result = format!("{base}?{}", pairs.join("&"));
    if !fragment.is_empty() {
        result.push('#');
        result.push_str(fragment);
    }
    result
}

fn resolve_url(base: &str, value: &str) -> Option<String> {
    let value = value.trim();
    if value.starts_with("https://") {
        validate_https_url(value).ok()?;
        return Some(value.to_owned());
    }
    if value.starts_with("//") {
        let absolute = format!("https:{value}");
        validate_https_url(&absolute).ok()?;
        return Some(absolute);
    }
    let (origin, path) = split_origin_path(base)?;
    let absolute = if value.starts_with('/') {
        format!("{origin}{value}")
    } else {
        let directory = path.rsplit_once('/').map_or("/", |(prefix, _)| prefix);
        format!("{origin}{directory}/{value}")
    };
    validate_https_url(&absolute).ok()?;
    Some(absolute)
}

fn split_origin_path(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("https://")?;
    let boundary = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..boundary];
    let suffix = &rest[boundary..];
    if authority.is_empty() {
        return None;
    }
    let origin = format!("https://{authority}");
    let path = if suffix.starts_with('/') {
        suffix.to_owned()
    } else if suffix.starts_with('?') {
        format!("/{suffix}")
    } else {
        "/".to_owned()
    };
    Some((origin, path))
}

fn entry_path(dir: &Path, index: usize, url: &str, content_type: &str, name: &str) -> PathBuf {
    let ext = image_extension(content_type)
        .or_else(|| url_extension(url))
        .unwrap_or("jpg");
    let safe_name = name
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
        .take(64)
        .collect::<String>();
    let suffix = if safe_name.is_empty() {
        String::new()
    } else {
        format!("-{safe_name}")
    };
    dir.join(format!("{:05}{suffix}.{ext}", index + 1))
}

fn filename_from_url(url: &str) -> String {
    let path = url
        .split('#')
        .next()
        .unwrap_or(url)
        .split('?')
        .next()
        .unwrap_or(url);
    path.rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or("remote-image")
        .to_owned()
}

fn image_extension(content_type: &str) -> Option<&'static str> {
    match content_type
        .split(';')
        .next()?
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/png" => Some("png"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        "image/svg+xml" => Some("svg"),
        "image/tiff" => Some("tiff"),
        "image/avif" => Some("avif"),
        "image/x-icon" | "image/vnd.microsoft.icon" => Some("ico"),
        "image/jxl" => Some("jxl"),
        "image/x-exr" => Some("exr"),
        _ => None,
    }
}

fn url_extension(url: &str) -> Option<&'static str> {
    let path = url.split('#').next()?.split('?').next()?;
    match path.rsplit('.').next()?.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Some("jpg"),
        "png" => Some("png"),
        "gif" => Some("gif"),
        "webp" => Some("webp"),
        "bmp" => Some("bmp"),
        "svg" => Some("svg"),
        "tif" | "tiff" => Some("tiff"),
        "avif" => Some("avif"),
        "ico" => Some("ico"),
        "jxl" => Some("jxl"),
        "exr" => Some("exr"),
        "hdr" => Some("hdr"),
        "qoi" => Some("qoi"),
        "tga" => Some("tga"),
        "pnm" | "ppm" | "pgm" | "pbm" => Some("pnm"),
        _ => None,
    }
}

fn is_image_type(content_type: &str) -> bool {
    content_type
        .split(';')
        .next()
        .is_some_and(|value| value.trim().to_ascii_lowercase().starts_with("image/"))
}

fn write_cache(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "La ruta de caché no es válida.".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("No se pudo preparar la caché de imágenes: {error}"))?;
    let partial = path.with_extension(format!(
        "{}.partial",
        path.extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("img")
    ));
    if let Err(error) = fs::write(&partial, bytes) {
        let _ = fs::remove_file(&partial);
        return Err(format!("No se pudo guardar la imagen descargada: {error}"));
    }
    fs::rename(&partial, path).map_err(|error| {
        let _ = fs::remove_file(&partial);
        format!("No se pudo completar la caché de la imagen: {error}")
    })
}

pub fn validate_https_url(url: &str) -> Result<(), String> {
    parse_https_url(url).map(|_| ())
}

fn parse_https_url(url: &str) -> Result<(String, u16, String), String> {
    let value = url.trim();
    let rest = value
        .strip_prefix("https://")
        .ok_or_else(|| "Los enlaces remotos deben usar HTTPS.".to_string())?;
    if value.len() > 4096
        || value
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err("El enlace remoto contiene caracteres no válidos.".into());
    }
    let boundary = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..boundary];
    if authority.is_empty() || authority.contains('@') || authority.contains('\\') {
        return Err("El enlace remoto no contiene un servidor válido.".into());
    }
    let (host, port) = if let Some(ipv6) = authority.strip_prefix('[') {
        let close = ipv6
            .find(']')
            .ok_or_else(|| "El servidor IPv6 no es válido.".to_string())?;
        let host = &ipv6[..close];
        let suffix = &ipv6[close + 1..];
        let port = if suffix.is_empty() {
            443
        } else {
            suffix
                .strip_prefix(':')
                .ok_or_else(|| "El puerto del servidor no es válido.".to_string())?
                .parse::<u16>()
                .map_err(|_| "El puerto del servidor no es válido.".to_string())?
        };
        (host, port)
    } else if let Some((host, raw_port)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return Err("El servidor remoto no es válido.".into());
        }
        let port = raw_port
            .parse::<u16>()
            .map_err(|_| "El puerto del servidor no es válido.".to_string())?;
        (host, port)
    } else {
        (authority, 443)
    };
    if host.is_empty()
        || !host.is_ascii()
        || host.chars().any(|character| {
            !(character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | ':'))
        })
    {
        return Err("El servidor remoto no es válido.".into());
    }
    let suffix = &rest[boundary..];
    let path = suffix.split('#').next().unwrap_or_default();
    let path = if path.is_empty() {
        "/".to_owned()
    } else if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_owned()
    };
    Ok((host.to_owned(), port, path))
}

fn origin(url: &str) -> Option<String> {
    let (host, port, _) = parse_https_url(url).ok()?;
    Some(format!("{}:{}", host.to_ascii_lowercase(), port))
}

fn key_for<'a>(url: &str, credential_url: &str, api_key: &'a str) -> Option<&'a str> {
    (!api_key.is_empty()
        && api_key.len() <= 256
        && api_key.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
        && origin(url).is_some()
        && origin(url) == origin(credential_url))
    .then_some(api_key)
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

struct HttpResponse {
    content_type: String,
    body: Vec<u8>,
}

struct InternetHandle(*mut c_void);

// WinHTTP session and connection handles support synchronous requests from
// multiple threads. Arc ownership keeps each handle alive until all requests end.
unsafe impl Send for InternetHandle {}
unsafe impl Sync for InternetHandle {}

impl Drop for InternetHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_https_urls_and_rejects_credentials_and_plain_http() {
        assert!(validate_https_url("https://images.example.test/api/catalog").is_ok());
        assert!(validate_https_url("http://images.example.test/api/catalog").is_err());
        assert!(validate_https_url("https://user:pass@images.example.test/api").is_err());
    }

    #[test]
    fn resolves_relative_image_urls_against_api_origin() {
        assert_eq!(
            resolve_url(
                "https://images.example.test/api/catalog/one",
                "/images/a.png"
            ),
            Some("https://images.example.test/images/a.png".into())
        );
        assert_eq!(
            resolve_url("https://images.example.test/api/catalog/one", "../b.png"),
            Some("https://images.example.test/api/catalog/../b.png".into())
        );
    }

    #[test]
    fn query_parameters_are_replaced_without_losing_other_values() {
        let url = set_query("https://host.test/catalog?tags=1&page=1", "page", "2");
        assert!(url.contains("tags=1"));
        assert!(url.contains("page=2"));
        assert_eq!(url.matches("page=").count(), 1);
    }

    #[test]
    fn request_headers_exclude_trailing_nul_for_winhttp() {
        assert!(request_headers_utf16(None).is_empty());
        let encoded = request_headers_utf16(Some("secret-key-123"));
        assert_ne!(encoded.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&encoded).unwrap(),
            "X-KGen-Read-Key: secret-key-123\r\n"
        );
    }

    #[test]
    fn reads_paginated_image_items_from_an_api_envelope() {
        let response: Value = serde_json::from_str(
            r#"{"catalog":{"slug":"cats","name":"Cats"},"items":[{"filename":"a.png","contentType":"image/png","url":"/api/images/a"}],"hasMore":true,"page":1,"limit":100}"#,
        )
        .unwrap();
        let items = image_items(&response);
        assert_eq!(items.len(), 1);
        assert_eq!(image_url(items[0]), Some("/api/images/a"));
        assert_eq!(catalog_title(&response).as_deref(), Some("Cats"));
        assert!(has_more(&response));
        let next = next_page_url("https://host.test/catalog", &response, 2).unwrap();
        assert!(next.contains("limit=100"));
        assert!(next.contains("page=2"));
    }

    #[test]
    fn preview_path_is_distinct_from_a_long_webp_original() {
        let response = serde_json::json!({"items": [{
            "filename": "a".repeat(80) + ".webp",
            "contentType": "image/webp",
            "url": "/images/original",
            "previewUrl": "/images/preview"
        }]});
        let entries = manifest_entries(
            &response,
            "https://host.test/catalog",
            Path::new("cache"),
            0,
        );
        assert_ne!(
            Some(&entries[0].cache_path),
            entries[0].preview_cache_path.as_ref()
        );
    }
}

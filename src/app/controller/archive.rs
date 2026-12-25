use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, OnceLock, TryLockError, Weak,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_TEMPORARY;

use crate::{
    catalog::{is_supported, natural_cmp},
    formats::ARCHIVE_EXTENSIONS,
    i18n::Language,
    imaging::{ImageError, ImageResult},
};

const MAX_ARCHIVE_ENTRIES: usize = 100_000;
const MAX_ARCHIVE_IMAGES: usize = 20_000;
const MAX_ARCHIVE_MEMBER_BYTES: u64 = 512 * 1024 * 1024;
const COPY_BUFFER_BYTES: usize = 128 * 1024;
static TEMP_DIRECTORY_COUNTER: AtomicU64 = AtomicU64::new(0);
type ArchiveStamp = (u64, Option<SystemTime>);

struct ArchiveMember {
    path: PathBuf,
    name: String,
    index: usize,
    size: u64,
    extraction_lock: Arc<Mutex<()>>,
}

#[derive(Clone)]
pub(super) struct ArchiveMemberRef {
    source_path: PathBuf,
    path: PathBuf,
    index: usize,
    size: u64,
    extraction_lock: Arc<Mutex<()>>,
    storage: Arc<ArchiveStorage>,
    source_stamp: ArchiveStamp,
}

pub(super) struct ArchiveSession {
    source_path: PathBuf,
    storage: Arc<ArchiveStorage>,
    source_stamp: ArchiveStamp,
    members: Vec<ArchiveMember>,
    positions: HashMap<PathBuf, usize>,
    names: HashMap<String, usize>,
}

#[derive(Debug)]
struct ArchiveStorage {
    root: PathBuf,
    leases: Mutex<HashMap<PathBuf, Weak<ExtractedFile>>>,
}

#[derive(Debug)]
pub(super) struct ExtractedFile {
    path: PathBuf,
    storage: Arc<ArchiveStorage>,
}

struct ArchiveEntry {
    index: usize,
    name: String,
    extension: String,
    size: u64,
}

pub(super) fn is_comic(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("cbz"))
}

pub(super) fn is_archive_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ARCHIVE_EXTENSIONS
                .iter()
                .any(|supported| extension.eq_ignore_ascii_case(supported))
        })
}

impl ArchiveSession {
    pub fn open(
        source_path: &Path,
        should_cancel: &impl Fn() -> bool,
        language: Language,
    ) -> ImageResult<Self> {
        let _span = crate::diagnostics::Span::new("archive_index");
        if should_cancel() {
            return Err(ImageError("Carga cancelada.".into()));
        }
        let file = File::open(source_path).map_err(ImageError::from)?;
        let source_stamp = file_stamp(&file.metadata().map_err(ImageError::from)?);
        let archive = zip::ZipArchive::new(file)
            .map_err(|error| archive_error(language, &error.to_string()))?;
        if archive.len() > MAX_ARCHIVE_ENTRIES {
            return Err(localized_error(
                language,
                "El ZIP contiene demasiados archivos para abrirlo.",
                "The ZIP archive contains too many files to open.",
            ));
        }

        let mut entries = Vec::with_capacity(archive.len().min(MAX_ARCHIVE_IMAGES));
        for index in 0..archive.len() {
            if should_cancel() {
                return Err(ImageError("Carga cancelada.".into()));
            }
            // The central directory already has the name and the size. Opening each
            // member would also read its local header from the disk.
            let Ok(file) = archive.by_index_data(index) else {
                continue;
            };
            if file.is_dir() {
                continue;
            }
            // Most archives also contain metadata, thumbnails and text files.
            // Check the borrowed name first so those entries do not allocate an
            // enclosed path or a normalized String during indexing.
            let Ok(raw_name) = file.name() else {
                continue;
            };
            if !is_supported(Path::new(raw_name.as_ref()))
                || crate::catalog::is_mac_metadata(Path::new(raw_name.as_ref()))
            {
                continue;
            }
            let Some(member_path) = file.enclosed_name() else {
                continue;
            };
            let Some(extension) = member_path.extension().and_then(|value| value.to_str()) else {
                continue;
            };
            entries.push(ArchiveEntry {
                index,
                name: member_path.to_string_lossy().replace('\\', "/"),
                extension: extension.to_ascii_lowercase(),
                size: file.size(),
            });
            if entries.len() > MAX_ARCHIVE_IMAGES {
                return Err(too_many_archive_images_error(language));
            }
        }
        entries.sort_unstable_by(|left, right| {
            natural_cmp(&left.name, &right.name).then_with(|| left.index.cmp(&right.index))
        });
        if archive_stamp(source_path).map_err(ImageError::from)? != source_stamp {
            return Err(archive_changed_error(language));
        }
        if entries.is_empty() {
            return Err(no_images_error(language));
        }
        let storage = Arc::new(ArchiveStorage {
            root: create_temp_directory().map_err(ImageError::from)?,
            leases: Mutex::new(HashMap::new()),
        });
        let members = entries
            .into_iter()
            .enumerate()
            .map(|(ordinal, entry)| ArchiveMember {
                path: storage
                    .root
                    .join(format!("image-{ordinal:05}.{}", entry.extension)),
                name: entry.name,
                index: entry.index,
                size: entry.size,
                extraction_lock: Arc::new(Mutex::new(())),
            })
            .collect();

        let members: Vec<ArchiveMember> = members;
        let mut positions = HashMap::with_capacity(members.len());
        let mut names = HashMap::with_capacity(members.len());
        for (index, member) in members.iter().enumerate() {
            positions.insert(member.path.clone(), index);
            names
                .entry(member.name.to_ascii_lowercase())
                .or_insert(index);
        }
        remember_archive_reader(source_path, source_stamp, archive, should_cancel, language)?;
        Ok(Self {
            source_path: source_path.to_path_buf(),
            storage,
            source_stamp,
            members,
            positions,
            names,
        })
    }

    pub fn source_path(&self) -> &Path {
        &self.source_path
    }

    pub fn source_is_current(&self) -> bool {
        archive_stamp(&self.source_path).is_ok_and(|stamp| stamp == self.source_stamp)
    }

    pub fn member_count(&self) -> usize {
        self.members.len()
    }

    pub fn member_index(&self, path: &Path) -> Option<usize> {
        self.positions.get(path).copied()
    }

    pub fn member_path_at(&self, index: usize) -> Option<PathBuf> {
        self.members.get(index).map(|member| member.path.clone())
    }

    pub fn member_path_adjacent(&self, index: usize, offset: isize) -> Option<PathBuf> {
        if self.members.len() < 2 {
            return None;
        }
        let next = (index as isize + offset).rem_euclid(self.members.len() as isize) as usize;
        self.member_path_at(next)
    }

    pub fn first_member_path(&self) -> Option<PathBuf> {
        self.member_path_at(0)
    }

    pub fn last_member_path(&self) -> Option<PathBuf> {
        self.member_path_at(self.members.len().checked_sub(1)?)
    }

    pub fn next_member_path_skipping(
        &self,
        index: usize,
        direction: isize,
        mut is_failed: impl FnMut(&Path) -> bool,
    ) -> Option<PathBuf> {
        let direction = direction.signum();
        if direction == 0 || self.members.is_empty() {
            return None;
        }
        (1..=self.members.len()).find_map(|step| {
            let offset = direction.saturating_mul(step as isize);
            let candidate = self.member_path_adjacent(index, offset)?;
            (!is_failed(&candidate)).then_some(candidate)
        })
    }

    pub fn first_member(&self) -> Option<ArchiveMemberRef> {
        self.members
            .first()
            .map(|member| self.make_member_ref(member))
    }

    pub fn member_ref_by_name(&self, name: &str) -> Option<ArchiveMemberRef> {
        let normalized_name = name.replace('\\', "/").to_ascii_lowercase();
        self.names
            .get(&normalized_name)
            .map(|&index| self.make_member_ref(&self.members[index]))
    }

    pub fn contains_path(&self, path: &Path) -> bool {
        self.positions.contains_key(path)
    }
    pub fn member_name(&self, path: &Path) -> Option<&str> {
        self.positions
            .get(path)
            .map(|&i| self.members[i].name.as_str())
    }
    pub fn member_ref(&self, path: &Path) -> Option<ArchiveMemberRef> {
        self.positions
            .get(path)
            .map(|&i| self.make_member_ref(&self.members[i]))
    }

    fn make_member_ref(&self, member: &ArchiveMember) -> ArchiveMemberRef {
        ArchiveMemberRef {
            source_path: self.source_path.clone(),
            path: member.path.clone(),
            index: member.index,
            size: member.size,
            extraction_lock: member.extraction_lock.clone(),
            storage: self.storage.clone(),
            source_stamp: self.source_stamp,
        }
    }
}

impl ArchiveMemberRef {
    pub fn lease(&self) -> Arc<ExtractedFile> {
        let mut leases = self
            .storage
            .leases
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(lease) = leases.get(&self.path).and_then(Weak::upgrade) {
            return lease;
        }
        let lease = Arc::new(ExtractedFile {
            path: self.path.clone(),
            storage: self.storage.clone(),
        });
        leases.insert(self.path.clone(), Arc::downgrade(&lease));
        lease
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn can_prefetch(&self) -> bool {
        archive_member_can_prefetch(&self.path, self.size)
    }

    pub fn extract(
        &self,
        should_cancel: &impl Fn() -> bool,
        language: Language,
    ) -> ImageResult<()> {
        let _span = crate::diagnostics::Span::new("archive_extract");
        let _guard = self.extraction_guard(should_cancel)?;
        if should_cancel() {
            crate::diagnostics::event("archive_extract_cancelled");
            return Err(ImageError("Carga cancelada.".into()));
        }
        if archive_stamp(&self.source_path)? != self.source_stamp {
            return Err(archive_changed_error(language));
        }
        if self.size > MAX_ARCHIVE_MEMBER_BYTES {
            return Err(archive_member_too_large_error(language));
        }
        if let Ok(metadata) = fs::metadata(&self.path)
            && metadata.len() == self.size
        {
            return Ok(());
        }
        let _ = fs::remove_file(&self.path);
        let partial_path = self.path.with_extension("partial");
        let _ = fs::remove_file(&partial_path);

        let extraction = self.extract_to_partial(&partial_path, should_cancel, language);
        if let Err(error) = extraction {
            let _ = fs::remove_file(&partial_path);
            return Err(error);
        }
        fs::rename(&partial_path, &self.path).map_err(ImageError::from)
    }

    fn extraction_guard<'a>(
        &'a self,
        should_cancel: &impl Fn() -> bool,
    ) -> ImageResult<MutexGuard<'a, ()>> {
        let wait_started = crate::diagnostics::enabled().then(std::time::Instant::now);
        loop {
            if should_cancel() {
                if let Some(wait_started) = wait_started {
                    crate::diagnostics::elapsed("archive_member_lock_wait", wait_started.elapsed());
                }
                crate::diagnostics::event("archive_extract_cancelled");
                return Err(ImageError("Carga cancelada.".into()));
            }
            match self.extraction_lock.try_lock() {
                Ok(guard) => {
                    if let Some(wait_started) = wait_started {
                        crate::diagnostics::elapsed(
                            "archive_member_lock_wait",
                            wait_started.elapsed(),
                        );
                    }
                    return Ok(guard);
                }
                Err(TryLockError::Poisoned(poisoned)) => {
                    if let Some(wait_started) = wait_started {
                        crate::diagnostics::elapsed(
                            "archive_member_lock_wait",
                            wait_started.elapsed(),
                        );
                    }
                    return Ok(poisoned.into_inner());
                }
                Err(TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
            }
        }
    }

    fn extract_to_partial(
        &self,
        partial_path: &Path,
        should_cancel: &impl Fn() -> bool,
        language: Language,
    ) -> ImageResult<()> {
        let mut reader = self.archive_reader(should_cancel, language)?;
        let archive = &mut reader
            .as_mut()
            .expect("ZIP reader cache initialized")
            .archive;
        let mut zipped_file = archive
            .by_index(self.index)
            .map_err(|error| archive_error(language, &error.to_string()))?;
        if zipped_file.size() != self.size {
            return Err(localized_error(
                language,
                "El archivo ZIP cambió mientras se estaba leyendo.",
                "The ZIP archive changed while it was being read.",
            ));
        }
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            // Windows keeps it in memory instead of hurrying to write it to the disk.
            .attributes(FILE_ATTRIBUTE_TEMPORARY.0)
            .open(partial_path)
            .map_err(ImageError::from)?;
        let mut image_bytes = 0u64;
        let mut buffer = [0u8; COPY_BUFFER_BYTES];
        let measure_io = crate::diagnostics::enabled();
        let mut zip_read = crate::diagnostics::Accumulator::new("archive_zip_read");
        let mut temp_write = crate::diagnostics::Accumulator::new("archive_temp_write");
        loop {
            if should_cancel() {
                crate::diagnostics::event("archive_extract_cancelled");
                return Err(ImageError("Carga cancelada.".into()));
            }
            let read_started = measure_io.then(std::time::Instant::now);
            let read_result = zipped_file.read(&mut buffer);
            if let Some(read_started) = read_started {
                zip_read.add(read_started.elapsed());
            }
            let count = read_result.map_err(|error| archive_error(language, &error.to_string()))?;
            if count == 0 {
                break;
            }
            image_bytes = image_bytes.saturating_add(count as u64);
            if image_bytes > MAX_ARCHIVE_MEMBER_BYTES {
                return Err(localized_error(
                    language,
                    "Esta imagen del ZIP supera el límite de extracción de 512 MiB.",
                    "This image in the ZIP exceeds the 512 MiB extraction limit.",
                ));
            }
            let write_started = measure_io.then(std::time::Instant::now);
            let write_result = output.write_all(&buffer[..count]);
            if let Some(write_started) = write_started {
                temp_write.add(write_started.elapsed());
            }
            write_result.map_err(ImageError::from)?;
        }
        if image_bytes != self.size {
            return Err(localized_error(
                language,
                "La imagen dentro del ZIP está incompleta o dañada.",
                "The image inside the ZIP is incomplete or damaged.",
            ));
        }
        output.flush().map_err(ImageError::from)
    }

    fn archive_reader(
        &self,
        should_cancel: &impl Fn() -> bool,
        language: Language,
    ) -> ImageResult<MutexGuard<'static, Option<ZipReader>>> {
        let wait_started = crate::diagnostics::enabled().then(std::time::Instant::now);
        loop {
            if should_cancel() {
                if let Some(wait_started) = wait_started {
                    crate::diagnostics::elapsed("archive_reader_wait", wait_started.elapsed());
                }
                crate::diagnostics::event("archive_extract_cancelled");
                return Err(ImageError("Carga cancelada.".into()));
            }
            let mut reader = match zip_reader_cache().try_lock() {
                Ok(reader) => reader,
                Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
                Err(TryLockError::WouldBlock) => {
                    std::thread::sleep(std::time::Duration::from_millis(2));
                    continue;
                }
            };
            if let Some(wait_started) = wait_started {
                crate::diagnostics::elapsed("archive_reader_wait", wait_started.elapsed());
            }
            if reader.as_ref().is_none_or(|cached| {
                cached.path != self.source_path || cached.stamp != self.source_stamp
            }) {
                let file = File::open(&self.source_path).map_err(ImageError::from)?;
                if file_stamp(&file.metadata().map_err(ImageError::from)?) != self.source_stamp {
                    return Err(archive_changed_error(language));
                }
                let _open_span = crate::diagnostics::Span::new("archive_reader_open");
                let archive = zip::ZipArchive::new(file)
                    .map_err(|error| archive_error(language, &error.to_string()))?;
                *reader = Some(ZipReader {
                    path: self.source_path.clone(),
                    stamp: self.source_stamp,
                    archive,
                });
            }
            return Ok(reader);
        }
    }
}

struct ZipReader {
    path: PathBuf,
    stamp: ArchiveStamp,
    archive: zip::ZipArchive<File>,
}

fn zip_reader_cache() -> &'static Mutex<Option<ZipReader>> {
    // Bound parsed ZIP metadata to one shared reader across windows and workers.
    static CACHE: OnceLock<Mutex<Option<ZipReader>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn remember_archive_reader(
    source_path: &Path,
    source_stamp: ArchiveStamp,
    archive: zip::ZipArchive<File>,
    should_cancel: &impl Fn() -> bool,
    language: Language,
) -> ImageResult<()> {
    if should_cancel() {
        return Err(ImageError("Carga cancelada.".into()));
    }
    let mut cache = match zip_reader_cache().try_lock() {
        Ok(cache) => cache,
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
        Err(TryLockError::WouldBlock) => return Ok(()),
    };
    if archive_stamp(source_path).map_err(ImageError::from)? != source_stamp {
        return Err(archive_changed_error(language));
    }
    if cache
        .as_ref()
        .is_none_or(|cached| cached.path != source_path || cached.stamp != source_stamp)
    {
        *cache = Some(ZipReader {
            path: source_path.to_path_buf(),
            stamp: source_stamp,
            archive,
        });
    }
    Ok(())
}

fn archive_member_can_prefetch(path: &Path, size: u64) -> bool {
    crate::imaging::prefetch_source_supported(path, size)
}

#[derive(Default)]
struct CleanupQueue {
    directories: HashSet<PathBuf>,
    files: VecDeque<(PathBuf, Arc<ArchiveStorage>)>,
    active: bool,
}
fn cleanup_queue() -> &'static Arc<(Mutex<CleanupQueue>, Condvar)> {
    static QUEUE: OnceLock<Arc<(Mutex<CleanupQueue>, Condvar)>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let queue = Arc::new((Mutex::new(CleanupQueue::default()), Condvar::new()));
        let worker = queue.clone();
        std::thread::Builder::new()
            .name("kgen-temp-cleanup".into())
            .spawn(move || {
                loop {
                    let (directory, file) = {
                        let mut state = worker.0.lock().unwrap_or_else(|e| e.into_inner());
                        while state.directories.is_empty() && state.files.is_empty() {
                            state = worker.1.wait(state).unwrap_or_else(|e| e.into_inner());
                        }
                        state.active = true;
                        if let Some(path) = state.directories.iter().next().cloned() {
                            state.directories.remove(&path);
                            (Some(path), None)
                        } else {
                            (None, state.files.pop_front())
                        }
                    };
                    if let Some(path) = directory {
                        let _ = fs::remove_dir_all(path);
                    }
                    if let Some((path, storage)) = file {
                        {
                            let mut leases =
                                storage.leases.lock().unwrap_or_else(|e| e.into_inner());
                            if leases
                                .get(&path)
                                .is_none_or(|lease| lease.strong_count() == 0)
                            {
                                leases.remove(&path);
                                let _ = fs::remove_file(&path);
                                let _ = fs::remove_file(path.with_extension("partial"));
                            }
                        }
                        drop(storage);
                    }
                    let mut state = worker.0.lock().unwrap_or_else(|e| e.into_inner());
                    state.active = false;
                    worker.1.notify_all();
                }
            })
            .expect("start temporary cleanup worker");
        queue
    })
}
impl Drop for ExtractedFile {
    fn drop(&mut self) {
        let queue = cleanup_queue();
        let mut state = queue.0.lock().unwrap_or_else(|e| e.into_inner());
        // Overflowed individual cleanup is covered by eventual directory cleanup.
        if state.files.len() < 256 {
            state
                .files
                .push_back((self.path.clone(), self.storage.clone()));
        }
        queue.1.notify_one();
    }
}
impl Drop for ArchiveStorage {
    fn drop(&mut self) {
        let queue = cleanup_queue();
        queue
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .directories
            .insert(self.root.clone());
        queue.1.notify_one();
    }
}

fn create_temp_directory() -> std::io::Result<PathBuf> {
    let root = std::env::temp_dir();
    for _ in 0..32 {
        let id = TEMP_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = root.join(format!("KGenView-{}-archive-{id}", std::process::id()));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "No se pudo crear una carpeta temporal para el ZIP.",
    ))
}

fn file_stamp(metadata: &fs::Metadata) -> ArchiveStamp {
    (metadata.len(), metadata.modified().ok())
}

fn archive_stamp(path: &Path) -> std::io::Result<ArchiveStamp> {
    fs::metadata(path).map(|metadata| file_stamp(&metadata))
}

fn archive_changed_error(language: Language) -> ImageError {
    localized_error(
        language,
        "El ZIP cambi\u{00f3}. Vuelve a abrirlo.",
        "The ZIP archive changed. Open it again.",
    )
}

fn archive_member_too_large_error(language: Language) -> ImageError {
    localized_error(
        language,
        "Esta imagen del ZIP supera el l\u{00ed}mite de extracci\u{00f3}n de 512 MiB.",
        "This image in the ZIP exceeds the 512 MiB extraction limit.",
    )
}

fn no_images_error(language: Language) -> ImageError {
    localized_error(
        language,
        "No se encontraron imágenes compatibles dentro del ZIP.",
        "No supported images were found inside the ZIP archive.",
    )
}

fn too_many_archive_images_error(language: Language) -> ImageError {
    localized_error(
        language,
        "El ZIP contiene demasiadas imágenes para abrirlo de una vez.",
        "The ZIP archive contains too many images to open at once.",
    )
}

fn archive_error(language: Language, detail: &str) -> ImageError {
    if language == Language::Spanish {
        ImageError(format!("No se pudo leer el archivo ZIP: {detail}"))
    } else {
        ImageError(format!("Could not read the ZIP archive: {detail}"))
    }
}

fn localized_error(language: Language, spanish: &str, english: &str) -> ImageError {
    ImageError(if language == Language::Spanish {
        spanish.into()
    } else {
        english.into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn zip_prefetch_allows_bounded_large_members_and_keeps_jxl_tighter() {
        let large_limit = crate::imaging::MAX_PREFETCH_FILE_BYTES;
        let jxl_limit = crate::imaging::MAX_JXL_PREFETCH_FILE_BYTES;
        assert!(archive_member_can_prefetch(
            Path::new("page.png"),
            large_limit
        ));
        assert!(!archive_member_can_prefetch(
            Path::new("page.png"),
            large_limit + 1
        ));
        assert!(archive_member_can_prefetch(
            Path::new("page.jxl"),
            jxl_limit
        ));
        assert!(!archive_member_can_prefetch(
            Path::new("page.jxl"),
            jxl_limit + 1
        ));
        assert!(!archive_member_can_prefetch(Path::new("page.gif"), 1024));
        assert!(archive_member_can_prefetch(
            Path::new("page.svg"),
            512 * 1024
        ));
        assert!(!archive_member_can_prefetch(
            Path::new("page.svg"),
            512 * 1024 + 1
        ));
    }

    fn test_archive_path(label: &str) -> PathBuf {
        let id = TEMP_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "kgen-archive-{label}-{}-{id}.zip",
            std::process::id()
        ))
    }

    #[test]
    fn archive_members_navigate_in_natural_order_and_skip_failed_entries() {
        let path = test_archive_path("navigation");
        let data = include_bytes!("../../../resources/kgen-view-logo.png");
        {
            let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for name in [
                "__MACOSX/pages/._page2.png",
                "pages/page10.png",
                "pages/page2.png",
                "pages/page11.png",
            ] {
                writer.start_file(name, options).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }

        let archive = ArchiveSession::open(&path, &|| false, Language::Spanish).unwrap();
        assert_eq!(archive.member_count(), 3);
        let first = archive.first_member_path().unwrap();
        let first_index = archive.member_index(&first).unwrap();
        assert_eq!(archive.member_name(&first), Some("pages/page2.png"));
        let second = archive.member_path_adjacent(first_index, 1).unwrap();
        assert_eq!(archive.member_name(&second), Some("pages/page10.png"));
        assert_eq!(
            archive.member_name(&archive.member_path_adjacent(first_index, -1).unwrap()),
            Some("pages/page11.png")
        );
        let next_valid = archive
            .next_member_path_skipping(first_index, 1, |candidate| candidate == second)
            .unwrap();
        assert_eq!(archive.member_name(&next_valid), Some("pages/page11.png"));
        assert!(
            archive
                .next_member_path_skipping(first_index, 1, |_| true)
                .is_none()
        );
        drop(archive);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn archive_with_one_member_does_not_reload_current_member() {
        let path = test_archive_path("single-navigation");
        let data = include_bytes!("../../../resources/kgen-view-logo.png");
        {
            let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("only.png", options).unwrap();
            writer.write_all(data).unwrap();
            writer.finish().unwrap();
        }

        let archive = ArchiveSession::open(&path, &|| false, Language::Spanish).unwrap();
        let only = archive.first_member_path().unwrap();
        let index = archive.member_index(&only).unwrap();
        assert!(archive.member_path_adjacent(index, 1).is_none());
        assert!(archive.member_path_adjacent(index, -1).is_none());

        drop(archive);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn extracted_sources_outlive_the_archive_window_and_are_cleaned_after_release() {
        let path = test_archive_path("lease");
        let data = include_bytes!("../../../resources/kgen-view-logo.png");
        {
            let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("image2.png", options).unwrap();
            writer.write_all(data).unwrap();
            writer.start_file("image10.png", options).unwrap();
            writer.write_all(data).unwrap();
            writer.start_file("../outside.png", options).unwrap();
            writer.write_all(data).unwrap();
            writer.finish().unwrap();
        }
        let archive = ArchiveSession::open(&path, &|| false, Language::Spanish).unwrap();
        assert_eq!(archive.member_count(), 2);
        assert!(archive.source_is_current());
        let member = archive.first_member().unwrap();
        let lease = member.lease();
        member.extract(&|| false, Language::Spanish).unwrap();
        let extracted = member.path().to_path_buf();
        let directory = extracted.parent().unwrap().to_path_buf();
        assert_eq!(fs::read(&extracted).unwrap(), data);
        OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(b"changed")
            .unwrap();
        assert!(!archive.source_is_current());
        assert!(member.extract(&|| false, Language::Spanish).is_err());
        drop(member);
        drop(archive);
        assert!(extracted.exists());
        drop(lease);
        let started = Instant::now();
        while directory.exists() && started.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !directory.exists(),
            "temporary directory retained after the last lease"
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn cancelled_archive_extract_removes_partial_file_and_can_retry() {
        let path = test_archive_path("cancelled-extraction");
        let data = vec![b'x'; COPY_BUFFER_BYTES + 1];
        {
            let mut writer = zip::ZipWriter::new(File::create(&path).unwrap());
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("page.png", options).unwrap();
            writer.write_all(&data).unwrap();
            writer.finish().unwrap();
        }

        let archive = ArchiveSession::open(&path, &|| false, Language::English).unwrap();
        let member = archive.first_member().unwrap();
        let checks = AtomicU64::new(0);
        assert!(
            member
                .extract(
                    &|| checks.fetch_add(1, Ordering::Relaxed) >= 4,
                    Language::English,
                )
                .is_err()
        );
        let partial_path = member.path().with_extension("partial");
        assert!(!member.path().exists());
        assert!(!partial_path.exists());

        member.extract(&|| false, Language::English).unwrap();
        assert_eq!(fs::read(member.path()).unwrap(), data);
        drop(member);
        drop(archive);
        fs::remove_file(path).unwrap();
    }
}

use std::ffi::OsString;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::formats::IMAGE_EXTENSIONS;
use crate::formats::PDF_EXTENSIONS;
pub use crate::formats::VIDEO_EXTENSIONS;

#[derive(Default, Debug, Clone)]
pub struct FolderCatalog {
    /// Files that navigation can reach.
    pub files: Arc<Vec<PathBuf>>,
    /// The whole folder while a filter hides part of it.
    all: Option<Arc<Vec<PathBuf>>>,
    positions: Arc<HashMap<String, usize>>,
    pub index: Option<usize>,
    kind: MediaKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MediaKind {
    #[default]
    Image,
    Video,
    Pdf,
}

impl MediaKind {
    pub fn of(path: &Path) -> Self {
        // Only the player opens links by themselves.
        if crate::platform::playback::link(path).is_some() {
            Self::Video
        } else if is_pdf(path) {
            Self::Pdf
        } else if is_video(path) {
            Self::Video
        } else {
            Self::Image
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SortKey {
    /// The order of the Explorer window, or the name without one.
    #[default]
    Explorer,
    Name,
    Date,
    Size,
    Random,
}

impl SortKey {
    pub const ALL: [Self; 5] = [
        Self::Explorer,
        Self::Name,
        Self::Date,
        Self::Size,
        Self::Random,
    ];
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SortOrder {
    pub key: SortKey,
    pub descending: bool,
    /// Keeps a random order when the folder is read again.
    pub seed: u64,
}

impl SortOrder {
    /// A different order each time.
    pub fn random() -> Self {
        use std::hash::{BuildHasher, RandomState};
        Self {
            key: SortKey::Random,
            descending: false,
            // The standard library gives different keys to every hasher.
            seed: RandomState::new().hash_one(0),
        }
    }

    pub fn apply(self, files: Vec<PathBuf>) -> Vec<PathBuf> {
        let metadata = |path: &Path| fs::metadata(path).ok();
        let rank = |path: &Path| match self.key {
            SortKey::Explorer | SortKey::Name => 0,
            SortKey::Date => metadata(path)
                .and_then(|data| data.modified().ok())
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |time| time.as_nanos() as u64),
            SortKey::Size => metadata(path).map_or(0, |data| data.len()),
            SortKey::Random => {
                let mut hasher = std::hash::DefaultHasher::new();
                (self.seed, path_key(path)).hash(&mut hasher);
                hasher.finish()
            }
        };
        let mut entries: Vec<_> = files
            .into_iter()
            .map(|path| (rank(&path), display_name(&path), path))
            .collect();
        entries.sort_unstable_by(|(a_rank, a_name, a_path), (b_rank, b_name, b_path)| {
            a_rank
                .cmp(b_rank)
                .then_with(|| natural_cmp(a_name, b_name))
                .then_with(|| a_path.cmp(b_path))
        });
        entries.into_iter().map(|(_, _, path)| path).collect()
    }
}

impl FolderCatalog {
    pub fn scan_cancellable(
        current: &Path,
        explorer_window: usize,
        order: SortOrder,
        should_cancel: &impl Fn() -> bool,
    ) -> Self {
        let Some(folder) = current.parent() else {
            return Self::default();
        };
        let Ok(read_dir) = fs::read_dir(folder) else {
            return Self::default();
        };
        let kind = MediaKind::of(current);
        let supported = match kind {
            MediaKind::Image => is_supported,
            MediaKind::Video => is_video,
            MediaKind::Pdf => is_pdf,
        };
        let mut entries = Vec::new();
        for entry in read_dir {
            if should_cancel() {
                return Self::default();
            }
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if !supported(&path) || (is_mac_metadata(&path) && !same_path(&path, current)) {
                continue;
            }
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_file() {
                entries.push(path);
            }
        }
        if kind == MediaKind::Image
            && order.key == SortKey::Explorer
            && !should_cancel()
            && let Some(names) =
                crate::platform::explorer::folder_file_names(folder, explorer_window, should_cancel)
            && let Some(mut files) = files_in_view_order(&entries, current, names)
        {
            if order.descending {
                files.reverse();
            }
            return Self::from_files(files, Some(current), kind);
        }
        if should_cancel() {
            return Self::default();
        }
        let mut files = order.apply(entries);
        if order.descending {
            files.reverse();
        }
        if should_cancel() {
            return Self::default();
        }
        Self::from_files(files, Some(current), kind)
    }

    pub fn from_files(files: Vec<PathBuf>, current: Option<&Path>, kind: MediaKind) -> Self {
        let positions: HashMap<_, _> = files
            .iter()
            .enumerate()
            .map(|(index, path)| (path_key(path), index))
            .collect();
        let index = current.and_then(|path| positions.get(&path_key(path)).copied());
        Self {
            files: Arc::new(files),
            all: None,
            positions: Arc::new(positions),
            index,
            kind,
        }
    }

    /// Every file of the folder, also the ones that a filter hides.
    pub fn all_files(&self) -> &[PathBuf] {
        self.all.as_ref().unwrap_or(&self.files)
    }

    /// Hides files without changing the order. The current one always stays, so
    /// navigation has a place to continue from.
    pub fn set_filter(&mut self, keep: Option<&dyn Fn(&Path) -> bool>, current: Option<&Path>) {
        let all = self.all.take();
        let Some(keep) = keep else {
            if let Some(all) = all {
                *self = Self::from_files(Arc::unwrap_or_clone(all), current, self.kind);
            }
            return;
        };
        let all = all.unwrap_or_else(|| self.files.clone());
        let files = all
            .iter()
            .filter(|path| current.is_some_and(|current| same_path(path, current)) || keep(path))
            .cloned()
            .collect();
        *self = Self::from_files(files, current, self.kind);
        self.all = Some(all);
    }

    /// Shows only these files, in this order, and the current one.
    pub fn show_only(&mut self, mut files: Vec<PathBuf>, current: Option<&Path>) {
        let all = self.all.take().unwrap_or_else(|| self.files.clone());
        if let Some(current) = current
            && !files.iter().any(|path| same_path(path, current))
        {
            files.insert(0, current.to_path_buf());
        }
        *self = Self::from_files(files, current, self.kind);
        self.all = Some(all);
    }

    pub fn matches(&self, path: &Path, kind: MediaKind) -> bool {
        self.kind == kind
            && self
                .files
                .first()
                .is_some_and(|entry| entry.parent() == path.parent())
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.positions.contains_key(&path_key(path))
    }

    pub fn remove_all(&mut self, gone: &[PathBuf]) {
        let gone: HashSet<_> = gone.iter().map(|path| path_key(path)).collect();
        let without = |files: &[PathBuf]| -> Vec<PathBuf> {
            files
                .iter()
                .filter(|item| !gone.contains(&path_key(item)))
                .cloned()
                .collect()
        };
        let all = self.all.as_ref().map(|all| Arc::new(without(all)));
        *self = Self::from_files(without(&self.files), None, self.kind);
        self.all = all;
    }

    /// Changes one path without moving it. Returns false when it is not here.
    pub fn rename(&mut self, old: &Path, new: &Path) -> bool {
        let Some(position) = self.positions.get(&path_key(old)).copied() else {
            return false;
        };
        let mut files = self.files.to_vec();
        files[position] = new.to_path_buf();
        let all = self.all.as_ref().map(|all| {
            let renamed = all.iter().map(|path| {
                if same_path(path, old) {
                    new.to_path_buf()
                } else {
                    path.clone()
                }
            });
            Arc::new(renamed.collect())
        });
        *self = Self::from_files(files, Some(new), self.kind);
        self.all = all;
        true
    }

    pub fn same_files(&self, other: &Self) -> bool {
        let mine: HashSet<_> = self.all_files().iter().map(|path| path_key(path)).collect();
        self.kind == other.kind
            && mine.len() == other.all_files().len()
            && other
                .all_files()
                .iter()
                .all(|path| mine.contains(&path_key(path)))
    }

    pub fn update_index(&mut self, current: &Path) {
        self.index = self.positions.get(&path_key(current)).copied();
    }

    pub fn adjacent_wrapped(&self, offset: isize) -> Option<PathBuf> {
        self.adjacent_at(self.index?, offset)
    }

    pub fn adjacent_from(&self, path: &Path, offset: isize) -> Option<PathBuf> {
        self.adjacent_at(*self.positions.get(&path_key(path))?, offset)
    }

    fn adjacent_at(&self, current: usize, offset: isize) -> Option<PathBuf> {
        if self.files.len() < 2 {
            return None;
        }
        let index = (current as isize + offset).rem_euclid(self.files.len() as isize) as usize;
        self.files.get(index).cloned()
    }

    pub fn first(&self) -> Option<PathBuf> {
        self.files.first().cloned()
    }
    pub fn last(&self) -> Option<PathBuf> {
        self.files.last().cloned()
    }
}

fn files_in_view_order(
    entries: &[PathBuf],
    current: &Path,
    names: Vec<OsString>,
) -> Option<Vec<PathBuf>> {
    let mut by_name: HashMap<_, _> = entries
        .iter()
        .filter_map(|path| Some((path.file_name()?, path)))
        .collect();
    let files: Vec<_> = names
        .iter()
        .filter_map(|name| by_name.remove(name.as_os_str()))
        .cloned()
        .collect();
    // A filtered or out-of-date view may omit the open file. Fall back to
    // the folder scan so navigation can still start from that file.
    files
        .iter()
        .any(|path| same_path(path, current))
        .then_some(files)
}

pub fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| {
            IMAGE_EXTENSIONS
                .iter()
                .any(|extension| value.eq_ignore_ascii_case(extension))
        })
}

/// The data that a Mac keeps beside each file in ZIPs and external disks. It has
/// the name of an image, but it is not one.
pub fn is_mac_metadata(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("._"))
}

pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| {
            VIDEO_EXTENSIONS
                .iter()
                .any(|extension| value.eq_ignore_ascii_case(extension))
        })
}

pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| {
            PDF_EXTENSIONS
                .iter()
                .any(|extension| value.eq_ignore_ascii_case(extension))
        })
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn same_path(left: &Path, right: &Path) -> bool {
    left == right
        || left
            .to_string_lossy()
            .eq_ignore_ascii_case(&right.to_string_lossy())
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_ascii_lowercase()
}

pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = 0;
    let mut bi = 0;
    let aa = a.as_bytes();
    let bb = b.as_bytes();
    while ai < aa.len() && bi < bb.len() {
        if aa[ai].is_ascii_digit() && bb[bi].is_ascii_digit() {
            let mut ae = ai;
            let mut be = bi;
            while ae < aa.len() && aa[ae].is_ascii_digit() {
                ae += 1;
            }
            while be < bb.len() && bb[be].is_ascii_digit() {
                be += 1;
            }
            let an = &a[ai..ae].trim_start_matches('0');
            let bn = &b[bi..be].trim_start_matches('0');
            let ord = an.len().cmp(&bn.len()).then_with(|| an.cmp(bn));
            if ord != Ordering::Equal {
                return ord;
            }
            ai = ae;
            bi = be;
        } else {
            let ac = a[ai..].chars().next().unwrap();
            let bc = b[bi..].chars().next().unwrap();
            let ord = if ac.is_ascii() && bc.is_ascii() {
                ac.to_ascii_lowercase().cmp(&bc.to_ascii_lowercase())
            } else {
                ac.to_lowercase().cmp(bc.to_lowercase())
            };
            if ord != Ordering::Equal {
                return ord;
            }
            ai += ac.len_utf8();
            bi += bc.len_utf8();
        }
    }
    (aa.len() - ai)
        .cmp(&(bb.len() - bi))
        .then_with(|| aa.len().cmp(&bb.len()))
        .then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order_is_human_friendly() {
        let mut names = vec!["image10.png", "image2.png", "image01.png", "Image1.png"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec!["Image1.png", "image01.png", "image2.png", "image10.png"]
        );
    }

    #[test]
    fn natural_order_compares_prefixes_ignoring_leading_zeroes() {
        assert_eq!(natural_cmp("a000", "a0b"), Ordering::Less);
    }

    #[test]
    fn explorer_order_filters_the_scan_and_keeps_the_open_file_as_anchor() {
        let files: Vec<_> = ["image1.png", "image2.png", "image10.png", "hidden.png"]
            .into_iter()
            .map(|name| Path::new("photos").join(name))
            .collect();
        let names = [
            "image10.png",
            "video.mp4",
            "image2.png",
            "image2.png",
            "image1.png",
        ]
        .map(OsString::from);
        let ordered = files_in_view_order(&files, &files[1], names.to_vec()).unwrap();
        let catalog = FolderCatalog::from_files(ordered, Some(&files[1]), MediaKind::Image);
        assert_eq!(catalog.adjacent_wrapped(1), Some(files[0].clone()));
        assert_eq!(catalog.adjacent_wrapped(-1), Some(files[2].clone()));
        assert_eq!(catalog.adjacent_from(&files[0], 1), Some(files[2].clone()));
        assert_eq!(catalog.index, Some(1));
        assert_eq!(catalog.files.len(), 3);
        assert!(files_in_view_order(&files, &files[3], names.to_vec()).is_none());
    }

    #[test]
    fn renaming_keeps_the_position_and_recognizes_the_same_files() {
        let list = |names: &[&str], current: &str| {
            FolderCatalog::from_files(
                names.iter().map(PathBuf::from).collect(),
                Some(Path::new(current)),
                MediaKind::Image,
            )
        };
        let mut catalog = list(&["a.png", "b.png", "c.png"], "b.png");
        assert!(catalog.rename(Path::new("B.png"), Path::new("z.png")));
        assert!(!catalog.rename(Path::new("b.png"), Path::new("y.png")));
        assert_eq!(catalog.index, Some(1));
        assert_eq!(catalog.adjacent_wrapped(1), Some("c.png".into()));
        assert!(catalog.same_files(&list(&["a.png", "c.png", "z.png"], "z.png")));
        assert!(!catalog.same_files(&list(&["a.png", "c.png", "d.png"], "a.png")));
    }

    #[test]
    fn folders_can_be_sorted_by_date_size_or_at_random() {
        let folder = std::env::temp_dir().join(format!("kgen-sort-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for (name, bytes, age) in [("a2.png", 30, 10), ("a10.png", 10, 30), ("a1.png", 20, 20)] {
            let path = folder.join(name);
            fs::write(&path, vec![0; bytes]).unwrap();
            let time = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        }
        let names = |key, descending, seed| -> Vec<String> {
            let order = SortOrder {
                key,
                descending,
                seed,
            };
            let current = folder.join("a1.png");
            let catalog = FolderCatalog::scan_cancellable(&current, 0, order, &|| false);
            assert_eq!(catalog.files[catalog.index.unwrap()], current);
            catalog
                .files
                .iter()
                .map(|path| display_name(path))
                .collect()
        };
        assert_eq!(
            names(SortKey::Name, false, 0),
            ["a1.png", "a2.png", "a10.png"]
        );
        assert_eq!(
            names(SortKey::Date, false, 0),
            ["a10.png", "a1.png", "a2.png"]
        );
        assert_eq!(
            names(SortKey::Size, true, 0),
            ["a2.png", "a1.png", "a10.png"]
        );
        let random: Vec<_> = (0..20)
            .map(|seed| names(SortKey::Random, false, seed))
            .collect();
        assert_eq!(random[3], names(SortKey::Random, false, 3));
        assert!(random.iter().any(|order| *order != random[0]));
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn filters_keep_the_open_file_and_can_be_removed() {
        let mut catalog = FolderCatalog::from_files(
            ["a.png", "b.png", "c.png", "d.png"]
                .map(PathBuf::from)
                .into(),
            Some(Path::new("b.png")),
            MediaKind::Image,
        );
        let whole = catalog.clone();
        let only_d = |path: &Path| path == Path::new("d.png");
        catalog.set_filter(Some(&only_d), Some(Path::new("b.png")));
        assert_eq!(*catalog.files, ["b.png", "d.png"].map(PathBuf::from));
        assert_eq!(catalog.index, Some(0));
        assert!(catalog.same_files(&whole));
        assert!(catalog.rename(Path::new("d.png"), Path::new("e.png")));
        catalog.remove_all(&["b.png".into()]);
        catalog.set_filter(None, Some(Path::new("c.png")));
        assert_eq!(
            *catalog.files,
            ["a.png", "c.png", "e.png"].map(PathBuf::from)
        );
        assert_eq!(catalog.index, Some(1));
    }

    #[test]
    fn adjacent_wrapped_cycles_both_directions() {
        let catalog = FolderCatalog::from_files(
            ["a.png", "b.png", "c.png"]
                .into_iter()
                .map(PathBuf::from)
                .collect(),
            Some(Path::new("c.png")),
            MediaKind::Image,
        );
        assert_eq!(catalog.adjacent_wrapped(1), Some(PathBuf::from("a.png")));
        let first = FolderCatalog {
            index: Some(0),
            ..catalog
        };
        assert_eq!(first.adjacent_wrapped(-1), Some(PathBuf::from("c.png")));
    }

    #[test]
    fn adjacent_wrapped_does_not_reload_single_image() {
        let catalog = FolderCatalog::from_files(
            vec![PathBuf::from("only.png")],
            Some(Path::new("only.png")),
            MediaKind::Image,
        );

        assert!(catalog.adjacent_wrapped(1).is_none());
        assert!(catalog.adjacent_wrapped(-1).is_none());
    }

    #[test]
    fn large_catalog_cursors_and_removals_are_independent() {
        let paths = (0..100_000)
            .map(|i| PathBuf::from(format!("C:/photos/image{i:06}.png")))
            .collect();
        let mut first = FolderCatalog::from_files(
            paths,
            Some(Path::new("C:/photos/image099999.png")),
            MediaKind::Image,
        );
        let mut second = first.clone();
        let current_path = Path::new("C:/PHOTOS/IMAGE050000.PNG");
        second.update_index(current_path);
        assert_eq!(first.index, Some(99999));
        assert_eq!(second.index, Some(50000));
        first.remove_all(&["C:/photos/image050000.png".into()]);
        assert!(!first.contains(Path::new("C:/photos/image050000.png")));
        assert!(second.contains(Path::new("C:/photos/image050000.png")));
        assert_eq!(
            second.adjacent_wrapped(1),
            Some(PathBuf::from("C:/photos/image050001.png"))
        );
    }

    #[test]
    fn mixed_folder_has_independent_image_and_video_navigation() {
        let folder =
            std::env::temp_dir().join(format!("kgen-mixed-catalog-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let names = ["01.JPG", "02.MP4", "03.png", "04.webm"];
        for name in names {
            fs::write(folder.join(name), []).unwrap();
        }
        let photos = FolderCatalog::scan_cancellable(
            &folder.join(names[0]),
            0,
            SortOrder::default(),
            &|| false,
        );
        let videos = FolderCatalog::scan_cancellable(
            &folder.join(names[1]),
            0,
            SortOrder::default(),
            &|| false,
        );
        for name in names {
            fs::remove_file(folder.join(name)).unwrap();
        }
        fs::remove_dir(&folder).unwrap();
        assert_eq!(photos.adjacent_wrapped(1), Some(folder.join(names[2])));
        assert_eq!(videos.adjacent_wrapped(1), Some(folder.join(names[3])));
        assert_eq!(photos.first(), Some(folder.join(names[0])));
        assert_eq!(videos.first(), Some(folder.join(names[1])));
        assert!(!photos.matches(&folder.join(names[1]), MediaKind::Video));
    }

    #[test]
    fn pdf_files_have_separate_folder_navigation() {
        let folder = std::env::temp_dir().join(format!("kgen-pdf-catalog-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let names = ["01.pdf", "02.PDF", "03.png"];
        for name in names {
            fs::write(folder.join(name), []).unwrap();
        }
        let catalog = FolderCatalog::scan_cancellable(
            &folder.join(names[1]),
            0,
            SortOrder::default(),
            &|| false,
        );
        for name in names {
            fs::remove_file(folder.join(name)).unwrap();
        }
        fs::remove_dir(&folder).unwrap();
        assert_eq!(catalog.files.len(), 2);
        assert_eq!(catalog.first(), Some(folder.join(names[0])));
        assert_eq!(catalog.adjacent_wrapped(1), Some(folder.join(names[0])));
        assert_eq!(MediaKind::of(Path::new("REPORT.PDF")), MediaKind::Pdf);
        assert!(!is_supported(Path::new("REPORT.PDF")));
    }
}

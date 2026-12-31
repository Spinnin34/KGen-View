//! The queue of videos that the user prepares. It has priority over the folder.
use super::implementation::display_path;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub(super) struct Playlist {
    items: Vec<PathBuf>,
}

impl Playlist {
    pub const LIMIT: usize = 1000;

    pub fn items(&self) -> &[PathBuf] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn position(&self, path: &Path) -> Option<usize> {
        let name = display_path(path);
        self.items
            .iter()
            .position(|item| item.as_os_str().eq_ignore_ascii_case(&name))
    }

    /// Each video is only once in the list. Returns how many are new.
    pub fn add(&mut self, paths: impl IntoIterator<Item = PathBuf>) -> usize {
        let before = self.items.len();
        for path in paths {
            // Windows gives the same file with and without the \\?\ prefix.
            let path = PathBuf::from(display_path(&path));
            if self.items.len() < Self::LIMIT && self.position(&path).is_none() {
                self.items.push(path);
            }
        }
        self.items.len() - before
    }

    pub fn remove(&mut self, index: usize) {
        if index < self.items.len() {
            self.items.remove(index);
        }
    }

    pub fn shift(&mut self, index: usize, offset: isize) {
        if let Some(other) = index.checked_add_signed(offset)
            && index < self.items.len()
            && other < self.items.len()
        {
            self.items.swap(index, other);
        }
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Changes the order at random. The present video goes first, so all the others follow it.
    pub fn shuffle(&mut self, current: Option<&Path>, mut seed: u64) {
        for index in (1..self.items.len()).rev() {
            // SplitMix64.
            seed = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut value = (seed ^ (seed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            value ^= value >> 31;
            self.items
                .swap(index, (value % (index as u64 + 1)) as usize);
        }
        if let Some(index) = current.and_then(|path| self.position(path)) {
            self.items.swap(0, index);
        }
    }

    /// The video before or after this one. The ends are joined only when `wrap` is set.
    pub fn neighbour(&self, path: &Path, offset: isize, wrap: bool) -> Option<&Path> {
        let count = self.items.len() as isize;
        let present = self.position(path)?;
        let target = present as isize + offset;
        let target = if wrap {
            target.rem_euclid(count)
        } else {
            target
        };
        usize::try_from(target)
            .ok()
            .filter(|index| *index != present)
            .and_then(|index| self.items.get(index))
            .map(PathBuf::as_path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(count: usize) -> Playlist {
        let mut list = Playlist::default();
        list.add((0..count).map(|index| PathBuf::from(format!("{index}.mp4"))));
        list
    }

    #[test]
    fn neighbours_follow_the_list_and_wrap_only_on_request() {
        let mut list = list(3);
        assert_eq!(list.add([PathBuf::from("1.mp4")]), 0);
        let (first, last) = (Path::new("0.mp4"), Path::new("2.mp4"));
        assert_eq!(list.neighbour(first, 1, false), Some(Path::new("1.mp4")));
        assert_eq!(list.neighbour(last, 1, false), None);
        assert_eq!(list.neighbour(last, 1, true), Some(first));
        assert_eq!(list.neighbour(first, -1, true), Some(last));
        assert_eq!(list.neighbour(Path::new("other.mp4"), 1, true), None);
        list.add([PathBuf::from(r"\\?\C:\v\a.mp4")]);
        assert_eq!(list.position(Path::new(r"c:\V\a.mp4")), Some(3));
        assert_eq!(list.position(Path::new(r"\\?\C:\v\a.mp4")), Some(3));
        list.remove(3);
        list.shift(0, 1);
        list.shift(0, -1);
        list.shift(2, 1);
        assert_eq!(list.position(first), Some(1));
        list.remove(0);
        list.remove(1);
        assert_eq!(list.neighbour(first, 1, true), None);
    }

    #[test]
    fn shuffling_keeps_every_video_and_starts_with_the_present_one() {
        let mut shuffled = list(20);
        shuffled.shuffle(Some(Path::new("7.mp4")), 42);
        assert_eq!(shuffled.position(Path::new("7.mp4")), Some(0));
        let mut names = shuffled.items().to_vec();
        assert_ne!(names[1..], list(20).items()[1..]);
        names.sort();
        let mut expected = list(20).items().to_vec();
        expected.sort();
        assert_eq!(names, expected);
        Playlist::default().shuffle(None, 1);
    }
}

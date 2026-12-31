//! What KGen View remembers between sessions, in a small JSON file. Several
//! windows can be open, so each one only adds its own changes to the file.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_VIEWS: usize = 1000;
pub(super) const MAX_RECENT: usize = 10;

/// An image on this computer, also inside a ZIP or CBZ file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Item {
    pub path: String,
    pub member: Option<String>,
}

impl Item {
    /// Paths that are not valid Unicode are not remembered.
    pub fn new(path: &Path, member: Option<&str>) -> Option<Self> {
        path.to_str().is_some().then(|| Self {
            path: super::implementation::display_path(path),
            member: member.map(str::to_owned),
        })
    }

    fn read(value: &Value) -> Option<Self> {
        Some(Self {
            path: value["path"].as_str()?.to_owned(),
            member: value["member"].as_str().map(str::to_owned),
        })
    }

    fn write(&self) -> Value {
        json!({ "path": self.path, "member": self.member })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ViewKind {
    Fit,
    Width,
    Actual,
    Custom,
}

/// Zoom and center of an image. The center goes from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct SavedView {
    pub kind: ViewKind,
    pub zoom: f32,
    pub center: (f32, f32),
}

impl SavedView {
    fn read(value: &Value) -> Option<Self> {
        let number = |name: &str, low: f64, high: f64| {
            let value = value[name].as_f64()?;
            Some(value.clamp(low, high) as f32)
        };
        Some(Self {
            kind: match value["kind"].as_str()? {
                "width" => ViewKind::Width,
                "actual" => ViewKind::Actual,
                "custom" => ViewKind::Custom,
                _ => return None,
            },
            zoom: number("zoom", 0.01, 64.0)?,
            center: (number("x", -1.0, 2.0)?, number("y", -1.0, 2.0)?),
        })
    }

    fn write(&self, item: &Item) -> Value {
        let mut value = item.write();
        value["kind"] = match self.kind {
            ViewKind::Fit => "fit",
            ViewKind::Width => "width",
            ViewKind::Actual => "actual",
            ViewKind::Custom => "custom",
        }
        .into();
        value["zoom"] = self.zoom.into();
        value["x"] = self.center.0.into();
        value["y"] = self.center.1.into();
        value
    }
}

/// Newest entries go first.
#[derive(Clone, Debug, Default, PartialEq)]
struct Records {
    recent: Vec<(Item, ())>,
    views: Vec<(Item, SavedView)>,
    /// Last page of each comic.
    pages: Vec<(Item, String)>,
    /// Where each video was left, in milliseconds. Zero forgets it.
    positions: Vec<(Item, i64)>,
}

fn put<T>(list: &mut Vec<(Item, T)>, item: Item, value: T, limit: usize) {
    list.retain(|(known, _)| *known != item);
    list.insert(0, (item, value));
    list.truncate(limit);
}

impl Records {
    fn parse(text: &str) -> Self {
        let value: Value = serde_json::from_str(text).unwrap_or_default();
        let list = |name: &str| value[name].as_array().cloned().unwrap_or_default();
        Self {
            recent: list("recent")
                .iter()
                .filter_map(|value| Some((Item::read(value)?, ())))
                .take(MAX_RECENT)
                .collect(),
            views: list("views")
                .iter()
                .filter_map(|value| Some((Item::read(value)?, SavedView::read(value)?)))
                .take(MAX_VIEWS)
                .collect(),
            pages: list("pages")
                .iter()
                .filter_map(|value| Some((Item::read(value)?, value["page"].as_str()?.to_owned())))
                .take(MAX_VIEWS)
                .collect(),
            positions: list("positions")
                .iter()
                .filter_map(|value| Some((Item::read(value)?, value["ms"].as_i64()?.max(0))))
                .take(MAX_VIEWS)
                .collect(),
        }
    }

    fn text(&self) -> String {
        let recent: Vec<_> = self.recent.iter().map(|(item, ())| item.write()).collect();
        let views: Vec<_> = self
            .views
            .iter()
            .map(|(item, view)| view.write(item))
            .collect();
        let pages: Vec<_> = self
            .pages
            .iter()
            .map(|(item, page)| {
                let mut value = item.write();
                value["page"] = page.as_str().into();
                value
            })
            .collect();
        let positions: Vec<_> = self
            .positions
            .iter()
            .map(|(item, position)| {
                let mut value = item.write();
                value["ms"] = (*position).into();
                value
            })
            .collect();
        json!({
            "version": 1,
            "recent": recent,
            "views": views,
            "pages": pages,
            "positions": positions,
        })
        .to_string()
    }

    fn merge(&mut self, newer: Self) {
        for (item, ()) in newer.recent.into_iter().rev() {
            put(&mut self.recent, item, (), MAX_RECENT);
        }
        for (item, view) in newer.views.into_iter().rev() {
            put(&mut self.views, item, view, MAX_VIEWS);
        }
        for (item, page) in newer.pages.into_iter().rev() {
            put(&mut self.pages, item, page, MAX_VIEWS);
        }
        for (item, position) in newer.positions.into_iter().rev() {
            put(&mut self.positions, item, position, MAX_VIEWS);
        }
        self.positions.retain(|(_, position)| *position > 0);
        // Images that fit the window are the normal case.
        self.views.retain(|(_, view)| view.kind != ViewKind::Fit);
    }
}

#[derive(Default)]
pub(super) struct History {
    file: Option<PathBuf>,
    /// Read from the file when it is needed for the first time.
    known: Option<Records>,
    changes: Records,
}

impl History {
    pub fn new() -> Self {
        Self {
            file: std::env::var_os("LOCALAPPDATA")
                .map(|root| PathBuf::from(root).join("KGenView").join("history.json")),
            ..Default::default()
        }
    }

    fn stored(&self) -> Records {
        let read = |path: &PathBuf| {
            (fs::metadata(path).ok()?.len() <= MAX_FILE_BYTES)
                .then(|| fs::read_to_string(path).ok())
                .flatten()
        };
        self.file
            .as_ref()
            .and_then(read)
            .map(|text| Records::parse(&text))
            .unwrap_or_default()
    }

    fn known(&mut self) -> &Records {
        if self.known.is_none() {
            self.known = Some(self.stored());
        }
        self.known.get_or_insert_default()
    }

    /// Files that the user opened, without the ones reached by navigation.
    pub fn recent(&self) -> Vec<String> {
        // Another window can have changed the list.
        let mut records = self.stored();
        records.merge(self.changes.clone());
        let paths = |(item, ()): &(Item, ())| item.path.clone();
        records.recent.iter().map(paths).collect()
    }

    pub fn add_recent(&mut self, path: &Path) {
        if let Some(item) = Item::new(path, None) {
            put(&mut self.changes.recent, item, (), MAX_RECENT);
        }
    }

    pub fn has_new_files(&self) -> bool {
        !self.changes.recent.is_empty()
    }

    pub fn forget_recent(&mut self, path: Option<&str>) {
        self.update(|records| {
            records
                .recent
                .retain(|(item, ())| path.is_some_and(|path| item.path != path));
        });
    }

    pub fn view(&mut self, item: &Item) -> Option<SavedView> {
        let find = |list: &[(Item, SavedView)]| {
            list.iter()
                .find(|(known, _)| known == item)
                .map(|(_, view)| *view)
        };
        find(&self.changes.views).or_else(|| find(&self.known().views))
    }

    pub fn set_view(&mut self, item: Item, view: SavedView) {
        if self
            .view(&item)
            .map_or(view.kind != ViewKind::Fit, |known| known != view)
        {
            put(&mut self.changes.views, item, view, MAX_VIEWS);
        }
    }

    pub fn page(&self, item: &Item) -> Option<String> {
        // Another window can have read further.
        let mut records = self.stored();
        records.merge(self.changes.clone());
        records
            .pages
            .into_iter()
            .find(|(known, _)| known == item)
            .map(|(_, page)| page)
    }

    pub fn set_page(&mut self, item: Item, page: String) {
        put(&mut self.changes.pages, item, page, MAX_VIEWS);
    }

    /// Where a video was left, in milliseconds.
    pub fn position(&self, item: &Item) -> Option<i64> {
        // Another window can have played it.
        let mut records = self.stored();
        records.merge(self.changes.clone());
        records
            .positions
            .into_iter()
            .find(|(known, _)| known == item)
            .map(|(_, position)| position)
    }

    /// `None` starts the video from the beginning the next time.
    pub fn set_position(&mut self, item: Item, position: Option<i64>) {
        put(
            &mut self.changes.positions,
            item,
            position.unwrap_or(0).max(0),
            MAX_VIEWS,
        );
    }

    pub fn forget_views(&mut self) {
        self.update(|records| records.views.clear());
    }

    /// Adds the changes of this window to the file.
    pub fn save(&mut self) {
        if self.changes != Records::default() {
            self.update(|_| {});
        }
    }

    fn update(&mut self, change: impl FnOnce(&mut Records)) {
        let mut records = self.stored();
        records.merge(std::mem::take(&mut self.changes));
        change(&mut records);
        if let Err(error) = self.write(&records) {
            eprintln!("KGen View could not save its history: {error}");
        }
        self.known = Some(records);
    }

    fn write(&self, records: &Records) -> io::Result<()> {
        let Some(path) = &self.file else {
            return Ok(());
        };
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        fs::write(&temporary, records.text())?;
        fs::rename(&temporary, path).inspect_err(|_| {
            let _ = fs::remove_file(&temporary);
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn history(name: &str) -> (History, PathBuf) {
        let path = std::env::temp_dir().join(format!("kgen-{name}-{}.json", std::process::id()));
        let _ = fs::remove_file(&path);
        let history = History {
            file: Some(path.clone()),
            ..Default::default()
        };
        (history, path)
    }

    fn item(name: &str) -> Item {
        Item::new(Path::new(name), None).unwrap()
    }

    const CLOSE: SavedView = SavedView {
        kind: ViewKind::Custom,
        zoom: 2.5,
        center: (0.25, 0.75),
    };

    #[test]
    fn recent_files_are_unique_and_limited() {
        let (mut history, path) = history("recent");
        for index in 0..14 {
            history.add_recent(Path::new(&format!("{index}.png")));
        }
        history.save();
        history.add_recent(Path::new("8.png"));
        assert!(history.has_new_files());
        let recent = history.recent();
        assert_eq!(recent.len(), MAX_RECENT);
        assert_eq!(recent[..3], ["8.png", "13.png", "12.png"]);
        history.forget_recent(Some("13.png"));
        assert_eq!(history.recent()[..2], ["8.png", "12.png"]);
        history.forget_recent(None);
        assert!(history.recent().is_empty() && !history.has_new_files());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn videos_remember_where_they_were_left() {
        let (mut first, path) = history("positions");
        first.set_position(item("a.mp4"), Some(65_000));
        first.set_position(item("b.mp4"), Some(9_000));
        first.save();
        let mut second = History {
            file: Some(path.clone()),
            ..Default::default()
        };
        assert_eq!(second.position(&item("a.mp4")), Some(65_000));
        second.set_position(item("a.mp4"), None);
        assert_eq!(second.position(&item("a.mp4")), None);
        second.save();
        assert_eq!(first.position(&item("a.mp4")), None);
        assert_eq!(first.position(&item("b.mp4")), Some(9_000));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn views_of_two_windows_end_in_the_same_file() {
        let (mut first, path) = history("views");
        let mut second = History {
            file: Some(path.clone()),
            ..Default::default()
        };
        assert_eq!(second.view(&item("a.png")), None);
        let page = Item::new(Path::new("b.cbz"), Some("1.jpg")).unwrap();
        first.set_view(item("a.png"), CLOSE);
        first.save();
        second.set_view(page.clone(), CLOSE);
        second.save();
        let mut third = History {
            file: Some(path.clone()),
            ..Default::default()
        };
        assert_eq!(third.view(&item("a.png")), Some(CLOSE));
        assert_eq!(third.view(&page), Some(CLOSE));
        let fit = SavedView {
            kind: ViewKind::Fit,
            ..CLOSE
        };
        third.set_view(page.clone(), fit);
        third.save();
        assert_eq!(first.stored().views.len(), 1);
        first.set_page(item("b.cbz"), "2.jpg".into());
        first.set_page(item("b.cbz"), "3.jpg".into());
        first.save();
        assert_eq!(third.page(&item("b.cbz")).as_deref(), Some("3.jpg"));
        third.forget_views();
        assert_eq!(third.view(&item("a.png")), None);
        fs::write(&path, "{\"views\": [1, {\"path\": \"a.png\"}], ").unwrap();
        assert_eq!(first.stored(), Records::default());
        fs::remove_file(path).unwrap();
    }
}

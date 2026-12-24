//! Stars, tags and the filters that shorten the list of the folder.
use super::*;
use crate::platform::{
    tags::{self, Tags},
    text_prompt,
};
use duplicates::{DuplicateFinder, Groups, Progress};
use std::collections::HashMap;
use tag_service::TagService;

/// What the images of the list have in common. The open one always stays.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::app::controller) enum Filter {
    #[default]
    None,
    Stars(u8),
    Keyword(String),
    /// Without a mark when it is `None`.
    Marked(Option<Mark>),
    /// Groups of copies, one after another.
    Duplicates,
}

#[derive(Default)]
pub(in crate::app::controller) struct Library {
    pub(super) filter: Filter,
    pub(super) marks: HashMap<PathBuf, Mark>,
    pub(super) duplicates: Groups,
    pub(super) finder: DuplicateFinder,
    tags: HashMap<PathBuf, Tags>,
    /// Paths whose data can be out of date since the folder changed.
    stale: HashSet<PathBuf>,
    requested: Vec<PathBuf>,
    service: TagService,
}

impl Library {
    pub(super) fn tags(&self, path: &Path) -> Option<&Tags> {
        self.tags.get(path).filter(|tags| !tags.is_empty())
    }

    pub(super) fn mark_stale(&mut self) {
        self.stale.extend(self.tags.keys().cloned());
        self.requested.clear();
    }

    pub(super) fn rename(&mut self, old: &Path, new: &Path) {
        if let Some(tags) = self.tags.remove(old) {
            self.tags.insert(new.to_path_buf(), tags);
        }
        for path in self.duplicates.iter_mut().flatten() {
            if path == old {
                *path = new.to_path_buf();
            }
        }
        if let Some(mark) = self.marks.remove(old) {
            self.marks.insert(new.to_path_buf(), mark);
        }
    }

    pub(super) fn shutdown(&mut self) {
        self.service.shutdown();
        self.finder.shutdown();
    }

    /// The groups that still have copies among these files.
    pub(super) fn current_duplicates(&self, files: &[PathBuf]) -> Groups {
        let files: HashSet<_> = files.iter().collect();
        self.duplicates
            .iter()
            .map(|group| {
                group
                    .iter()
                    .filter(|path| files.contains(path))
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .filter(|group| group.len() > 1)
            .collect()
    }

    fn needs(&self, path: &Path) -> bool {
        !self.tags.contains_key(path) || self.stale.contains(path)
    }

    fn matches(&self, path: &Path) -> bool {
        let tags = self.tags.get(path);
        match &self.filter {
            Filter::None => true,
            Filter::Duplicates => self.duplicates.iter().flatten().any(|copy| copy == path),
            Filter::Stars(minimum) => tags.is_some_and(|tags| tags.stars >= *minimum),
            Filter::Keyword(keyword) => tags.is_some_and(|tags| tags.has_keyword(keyword)),
            Filter::Marked(mark) => self.marks.get(path) == mark.as_ref(),
        }
    }
}

impl Filter {
    /// Filters that read every file of the folder.
    fn uses_tags(&self) -> bool {
        matches!(self, Self::Stars(_) | Self::Keyword(_))
    }

    pub(super) fn label(&self, language: Language) -> Option<String> {
        let label = language.pick("Filtro", "Filter");
        match self {
            Self::None => None,
            Self::Duplicates => Some(language.pick("Duplicados", "Duplicates").into()),
            Self::Stars(5) => Some(format!("{label}: ★5")),
            Self::Stars(minimum) => Some(format!("{label}: ★{minimum}+")),
            Self::Keyword(keyword) => Some(format!("{label}: {keyword}")),
            Self::Marked(mark) => Some(format!(
                "{label}: {}",
                mark.map_or(language.pick("Sin marcar", "Unmarked"), |mark| mark
                    .label(language))
            )),
        }
    }
}

impl AppState {
    /// Files of a folder on this computer: nothing can be written in a ZIP or
    /// in a remote catalog.
    pub(super) fn local_images(&self) -> bool {
        self.shows_images() && self.remote_catalog.is_none() && self.active_archive.is_none()
    }

    /// The image that a command changes: the selected one while the grid is open.
    pub(super) fn chosen_image(&self) -> Option<PathBuf> {
        if !self.local_images() || self.load_started.is_some() {
            return None;
        }
        if self.gallery.open {
            self.nav_path(self.gallery.selected())
        } else {
            self.document.as_ref().map(|document| document.path.clone())
        }
    }

    pub(super) fn require_local_images(&mut self) -> bool {
        let local = self.local_images();
        if !local && self.shows_images() && self.document.is_some() {
            self.update_status(Some(self.lang().pick(
                "Las valoraciones, etiquetas y filtros solo funcionan en carpetas locales.",
                "Ratings, tags and filters only work in local folders.",
            )));
        }
        local
    }

    pub(super) fn rate(&mut self, stars: u8) {
        if !self.require_local_images() {
            return;
        }
        self.change_tags(|tags| tags.stars = stars);
    }

    pub(super) fn edit_keywords(&mut self) {
        if !self.require_local_images() {
            return;
        }
        let Some(path) = self.chosen_image() else {
            return;
        };
        let known = self.known_tags(&path);
        let title = self.lang().pick(
            "Etiquetas, separadas por comas",
            "Tags, separated by commas",
        );
        let text = text_prompt::prompt(self.hwnd, title, &known.keywords.join(", "));
        // The prompt runs a message loop: another image can be open now.
        if let Some(text) = text
            && self.chosen_image().as_ref() == Some(&path)
        {
            self.set_keywords(&text);
        }
    }

    pub(super) fn set_keywords(&mut self, text: &str) {
        let keywords = tags::parse_keywords(text);
        self.change_tags(|tags| tags.keywords = keywords);
    }

    fn known_tags(&mut self, path: &Path) -> Tags {
        if self.library.needs(path) {
            let tags = tags::read(path);
            self.library.tags.insert(path.to_path_buf(), tags);
            self.library.stale.remove(path);
        }
        self.library.tags.get(path).cloned().unwrap_or_default()
    }

    fn change_tags(&mut self, change: impl FnOnce(&mut Tags)) {
        if self.file_busy {
            return;
        }
        let Some(path) = self.chosen_image() else {
            return;
        };
        let previous = self.known_tags(&path);
        let mut tags = previous.clone();
        change(&mut tags);
        if tags == previous {
            return;
        }
        self.file_busy = self.file_service.submit(FileTask::Tag { path, tags });
    }

    pub(super) fn accept_tagged(
        &mut self,
        path: PathBuf,
        tags: Tags,
        result: Result<(), String>,
    ) -> Result<String, String> {
        result?;
        if let Some(document) = self
            .document
            .as_mut()
            .filter(|document| document.path == path)
        {
            // Only the metadata of the file is different. The pixels on screen
            // and the pending edits are still valid.
            document.refresh_source();
            self.view_request = self.view_request.wrapping_add(1);
            self.view_pending = false;
            self.view_key = None;
            self.schedule_view();
        }
        self.cache.retain(|(cached, _)| *cached != path);
        self.cache_bytes = self
            .cache
            .iter()
            .map(|(_, document)| document_bytes(document))
            .sum();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let mut message = format!("{}  {name}", tags.stars_text());
        if !tags.keywords.is_empty() {
            message.push_str(&format!("  ·  {}", tags.keywords.join(", ")));
        }
        self.library.stale.remove(&path);
        self.library.tags.insert(path, tags);
        self.refilter();
        self.invalidate();
        Ok(message)
    }

    pub(super) fn set_filter(&mut self, filter: Filter) {
        if filter != Filter::None && !self.require_local_images() {
            return;
        }
        self.library.filter = filter;
        self.library.requested.clear();
        self.refilter();
        self.schedule_prefetch();
        self.update_status(None);
        if self.library.filter != Filter::None
            && self.library.requested.is_empty()
            && self.catalog.files.len() <= 1
        {
            self.update_status(Some(self.lang().pick(
                "Ninguna otra imagen de la carpeta cumple el filtro.",
                "No other image in the folder matches the filter.",
            )));
        }
    }

    pub(super) fn filter_by_keyword(&mut self) {
        if !self.require_local_images() {
            return;
        }
        let initial = match &self.library.filter {
            Filter::Keyword(keyword) => keyword.clone(),
            _ => String::new(),
        };
        let title = self
            .lang()
            .pick("Mostrar solo la etiqueta", "Show only the tag");
        if let Some(keyword) = text_prompt::prompt(self.hwnd, title, &initial) {
            let keyword = keyword.trim().to_owned();
            self.set_filter(if keyword.is_empty() {
                Filter::None
            } else {
                Filter::Keyword(keyword)
            });
        }
    }

    fn schedule_prefetch(&mut self) {
        if self.prefetch_enabled && self.document.is_some() && self.load_started.is_none() {
            self.loader.invalidate_prefetch();
            self.start_prefetch();
        }
    }

    /// Rebuilds the visible list from every image of the folder.
    pub(super) fn refilter(&mut self) {
        if !self.local_images() {
            return;
        }
        let selected = self.nav_path(self.gallery.selected());
        self.apply_filter();
        self.reselect(selected);
    }

    pub(super) fn replace_catalog(&mut self, catalog: FolderCatalog) {
        let selected = self.nav_path(self.gallery.selected());
        self.catalog = catalog;
        if self.local_images() {
            self.apply_filter();
        }
        self.reselect(selected);
    }

    fn reselect(&mut self, selected: Option<PathBuf>) {
        if self.gallery.open {
            let index = selected
                .and_then(|path| self.catalog.files.iter().position(|file| *file == path))
                .or(self.catalog.index);
            self.select_gallery_item(index.unwrap_or(0));
        }
    }

    fn apply_filter(&mut self) {
        let current = self.current_path().map(Path::to_path_buf);
        if self.library.filter == Filter::None {
            self.catalog.set_filter(None, current.as_deref());
            return;
        }
        if self.library.filter == Filter::Duplicates {
            let groups = self.library.current_duplicates(self.catalog.all_files());
            self.catalog.show_only(groups.concat(), current.as_deref());
            return;
        }
        let library = &self.library;
        self.catalog
            .set_filter(Some(&|path| library.matches(path)), current.as_deref());
        if self.library.filter.uses_tags() {
            let missing: Vec<_> = self
                .catalog
                .all_files()
                .iter()
                .filter(|path| self.library.needs(path))
                .cloned()
                .collect();
            self.request_tags(missing);
        }
    }

    /// Compares every image of the folder, or stops the search in progress.
    pub(super) fn find_duplicates(&mut self) {
        if self.library.finder.cancel() {
            self.update_status(Some(
                self.lang()
                    .pick("Búsqueda de duplicados cancelada.", "Search cancelled."),
            ));
            return;
        }
        if !self.require_local_images() {
            return;
        }
        let files = self.catalog.all_files().to_vec();
        match self.library.finder.start(files, self.hwnd) {
            Ok(()) => self.update_status(Some(
                self.lang()
                    .pick("Buscando duplicados…", "Looking for duplicates…"),
            )),
            Err(error) => self.show_error(&error.to_string()),
        }
    }

    pub(super) fn accept_duplicates(&mut self) {
        let language = self.lang();
        match self.library.finder.take() {
            None => {}
            Some(Progress::Compared(done, total)) => {
                let text = language.pick("Buscando duplicados", "Looking for duplicates");
                self.update_status(Some(&format!("{text}: {done} / {total}")));
            }
            Some(Progress::Done(groups)) => {
                self.library.duplicates = groups;
                let groups = self.library.current_duplicates(self.catalog.all_files());
                if groups.is_empty() || !self.local_images() {
                    if self.library.filter == Filter::Duplicates {
                        self.set_filter(Filter::None);
                    }
                    self.update_status(Some(language.pick(
                        "No hay imágenes duplicadas en esta carpeta.",
                        "There are no duplicate images in this folder.",
                    )));
                    return;
                }
                self.set_filter(Filter::Duplicates);
                if !self.gallery.open {
                    self.toggle_gallery();
                }
                let copies = groups.iter().map(|group| group.len() - 1).sum::<usize>();
                self.update_status(Some(&match language {
                    Language::Spanish => format!(
                        "{} grupos con {copies} copias. La primera imagen de cada grupo es la de más calidad.",
                        groups.len()
                    ),
                    Language::English => format!(
                        "{} groups with {copies} copies. The first image of each group has the best quality.",
                        groups.len()
                    ),
                }));
            }
        }
    }

    /// Leaves only the best image of each group without the discard mark.
    pub(super) fn discard_copies(&mut self) {
        let groups = self.library.current_duplicates(self.catalog.all_files());
        let copies: Vec<_> = groups
            .iter()
            .flat_map(|group| &group[1..])
            .cloned()
            .collect();
        if copies.is_empty() || !self.local_images() {
            self.update_status(Some(self.lang().pick(
                "Primero busca los duplicados de la carpeta.",
                "Look for the duplicates of the folder first.",
            )));
            return;
        }
        let count = copies.len();
        for path in copies {
            self.library.marks.insert(path, Mark::Discard);
        }
        self.refilter();
        self.invalidate();
        self.update_status(Some(&format!(
            "{count} {}",
            self.lang().pick(
                "copias descartadas. Revísalas y muévelas o bórralas desde Selección rápida.",
                "copies discarded. Check them and move or delete them from Quick selection.",
            )
        )));
    }

    /// Position of the group of an image while the duplicates are shown.
    pub(super) fn duplicate_group(&self, path: &Path) -> Option<usize> {
        (self.library.filter == Filter::Duplicates)
            .then(|| {
                self.library
                    .duplicates
                    .iter()
                    .position(|group| group.iter().any(|copy| copy == path))
            })
            .flatten()
    }

    /// Asks for the data of these images once, until the folder changes.
    pub(super) fn request_tags(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() || paths == self.library.requested {
            return;
        }
        self.library.requested = paths.clone();
        self.library.service.request(paths, self.hwnd);
    }

    /// The images in view, unless a filter is already reading all of them.
    pub(super) fn request_visible_tags(&mut self, indices: impl Iterator<Item = usize>) {
        if !self.local_images()
            || (self.library.filter.uses_tags() && !self.library.requested.is_empty())
        {
            return;
        }
        let paths = indices
            .filter_map(|index| self.nav_path(index))
            .filter(|path| self.library.needs(path))
            .collect();
        self.request_tags(paths);
    }

    pub(super) fn accept_tags(&mut self) {
        let found = self.library.service.take();
        if found.is_empty() {
            return;
        }
        for (path, tags) in found {
            self.library.stale.remove(&path);
            self.library.tags.insert(path, tags);
        }
        if self.library.filter.uses_tags() {
            let finished = !self
                .catalog
                .all_files()
                .iter()
                .any(|path| self.library.needs(path));
            if finished {
                self.library.requested.clear();
                self.refilter();
                self.schedule_prefetch();
            }
        } else if !self
            .library
            .requested
            .iter()
            .any(|path| self.library.needs(path))
        {
            self.library.requested.clear();
        }
        self.invalidate();
        // A notice stays until something else happens.
        if self.status_model.position.is_some() {
            self.update_status(None);
        }
    }

    /// Stars, tags and filter for the end of the status bar.
    pub(super) fn library_status(&mut self) -> Option<String> {
        if !self.local_images() {
            return None;
        }
        let path = self.document.as_ref()?.path.clone();
        let mut parts = Vec::new();
        if !self.library.marks.is_empty() {
            // The marks of other folders are still kept.
            let kept = self.marked_files(Mark::Keep).len();
            let discarded = self.marked_files(Mark::Discard).len();
            if kept + discarded > 0 {
                parts.push(format!("✓ {kept}  ✕ {discarded}"));
            }
        }
        if let Some(tags) = self.library.tags(&path) {
            if tags.stars > 0 {
                parts.push(tags.stars_text());
            }
            if !tags.keywords.is_empty() {
                parts.push(tags.keywords.join(", "));
            }
        }
        if let Some(label) = self.library.filter.label(self.lang()) {
            let reading = self.library.filter.uses_tags() && !self.library.requested.is_empty();
            parts.push(if reading {
                format!("{label}…")
            } else {
                label
            });
        }
        if self.library.needs(&path) && self.library.requested.is_empty() {
            self.request_tags(vec![path]);
        }
        (!parts.is_empty()).then(|| parts.join("  ·  "))
    }
}

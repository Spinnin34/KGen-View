use super::*;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};

struct WindowFit {
    work: RECT,
    frame: (i32, i32),
    chrome_height: i32,
    dpi: u32,
}

impl WindowFit {
    fn content_limit(&self) -> (u32, u32) {
        (
            (self.work.right - self.work.left - self.frame.0).max(1) as u32,
            (self.work.bottom - self.work.top - self.frame.1 - self.chrome_height).max(1) as u32,
        )
    }
}

impl AppState {
    pub(super) fn current_path(&self) -> Option<&Path> {
        self.document
            .as_ref()
            .map(|doc| doc.path.as_path())
            .or(self.active_path.as_deref())
    }

    pub(super) fn active_archive_member<'a>(
        &'a self,
        path: &Path,
    ) -> Option<(&'a ArchiveSession, &'a str)> {
        let archive = self.archive_sessions.get(self.active_archive?)?;
        Some((archive, archive.member_name(path)?))
    }

    pub(super) fn display_file_location(&self, path: &Path) -> String {
        if let Some((_, entry)) = self
            .remote_catalog
            .as_ref()
            .and_then(|catalog| catalog.entry_for(path))
        {
            return entry.url.clone();
        }
        self.active_archive_member(path)
            .map(|(archive, member)| format!("{}::{member}", display_path(archive.source_path())))
            .unwrap_or_else(|| display_path(path))
    }

    pub(super) fn image_position(&self) -> Option<(usize, usize)> {
        if let Some(catalog) = &self.remote_catalog {
            return Some((
                catalog.active_index + 1,
                catalog.total_count.max(catalog.entries.len()),
            ));
        }
        if let Some(index) = self.active_archive {
            let archive = self.archive_sessions.get(index)?;
            let cursor = self.archive_cursor?;
            return (cursor < archive.member_count())
                .then_some((cursor + 1, archive.member_count()));
        }
        self.catalog
            .index
            .map(|index| (index + 1, self.catalog.files.len()))
    }

    /// Number of items that navigation can reach right now.
    pub(super) fn nav_len(&self) -> usize {
        if let Some(catalog) = &self.remote_catalog {
            catalog.entries.len()
        } else if let Some(index) = self.active_archive {
            self.archive_sessions
                .get(index)
                .map_or(0, ArchiveSession::member_count)
        } else {
            self.catalog.files.len()
        }
    }

    pub(super) fn nav_index(&self) -> Option<usize> {
        if let Some(catalog) = &self.remote_catalog {
            Some(catalog.active_index)
        } else if self.active_archive.is_some() {
            self.archive_cursor
        } else {
            self.catalog.index
        }
    }

    pub(super) fn nav_path(&self, index: usize) -> Option<PathBuf> {
        if let Some(catalog) = &self.remote_catalog {
            let entry = catalog.entries.get(index)?;
            // Prefer the small preview when the original is not on disk yet.
            return entry
                .preview_cache_path
                .clone()
                .filter(|preview| preview.is_file() && !entry.cache_path.is_file())
                .or_else(|| Some(entry.cache_path.clone()));
        }
        if let Some(archive) = self.active_archive {
            return self.archive_sessions.get(archive)?.member_path_at(index);
        }
        self.catalog.files.get(index).cloned()
    }

    pub(super) fn nav_name(&self, index: usize) -> String {
        if let Some(entry) = self
            .remote_catalog
            .as_ref()
            .and_then(|catalog| catalog.entries.get(index))
        {
            return entry.name.clone();
        }
        let Some(path) = self.nav_path(index) else {
            return String::new();
        };
        self.active_archive_member(&path)
            .map(|(_, member)| member.rsplit('/').next().unwrap_or(member).to_owned())
            .unwrap_or_else(|| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            })
    }

    pub(super) fn adjacent_image_path(&self, offset: isize) -> Option<PathBuf> {
        if let Some(catalog) = &self.remote_catalog {
            let count = catalog.entries.len();
            if count < 2 {
                return None;
            }
            let index =
                (catalog.active_index as isize + offset).rem_euclid(count as isize) as usize;
            return catalog
                .entries
                .get(index)
                .map(|entry| entry.cache_path.clone());
        }
        if let Some(index) = self.active_archive {
            let archive = self.archive_sessions.get(index)?;
            return archive.member_path_adjacent(self.archive_cursor?, offset);
        }
        self.catalog.adjacent_wrapped(offset)
    }

    pub(super) fn edge_image_path(&self, first: bool) -> Option<PathBuf> {
        if let Some(catalog) = &self.remote_catalog {
            let index = if first {
                0
            } else {
                catalog.entries.len().checked_sub(1)?
            };
            return catalog
                .entries
                .get(index)
                .map(|entry| entry.cache_path.clone());
        }
        if let Some(index) = self.active_archive {
            let archive = self.archive_sessions.get(index)?;
            return if first {
                archive.first_member_path()
            } else {
                archive.last_member_path()
            };
        }
        if first {
            self.catalog.first()
        } else {
            self.catalog.last()
        }
    }

    pub(super) fn next_unfailed_image_path(&self, direction: isize) -> Option<PathBuf> {
        if let Some(catalog) = &self.remote_catalog {
            let count = catalog.entries.len();
            if count < 2 {
                return None;
            }
            return (1..=count).find_map(|offset| {
                let index = (catalog.active_index as isize
                    + direction.signum().saturating_mul(offset as isize))
                .rem_euclid(count as isize) as usize;
                catalog
                    .entries
                    .get(index)
                    .filter(|entry| !self.failed_paths.contains(&entry.cache_path))
                    .map(|entry| entry.cache_path.clone())
            });
        }
        if let Some(index) = self.active_archive {
            let archive = self.archive_sessions.get(index)?;
            return archive.next_member_path_skipping(self.archive_cursor?, direction, |path| {
                self.failed_paths.contains(path)
            });
        }
        (1..=self.catalog.files.len()).find_map(|offset| {
            self.catalog
                .adjacent_wrapped(direction.signum().saturating_mul(offset as isize))
                .filter(|candidate| !self.failed_paths.contains(candidate))
        })
    }

    /// Opens a file that the user chose, unlike the ones reached by navigation.
    pub(super) fn open_file(&mut self, path: PathBuf) {
        self.note_opened(&path);
        self.history.save();
        self.request_leave(PendingAction::Load(path));
    }

    pub(super) fn note_opened(&mut self, path: &Path) {
        // The same file always gets the same name in the list.
        if let Ok(path) = path.canonicalize() {
            self.history.add_recent(&path);
        }
    }

    /// Reads the folder again with the new order. The open file stays.
    pub(super) fn sort_folder(&mut self, key: SortKey, descending: bool) {
        Settings::set_sort_order(key, descending);
        self.catalog_loader.set_order(key, descending);
        self.keep_catalog_order = false;
        if self.active_archive.is_none()
            && self.remote_catalog.is_none()
            && let Some(path) = self.current_path().map(Path::to_path_buf)
        {
            self.catalog_loader.submit(self.generation, path, self.hwnd);
        }
    }

    pub(super) fn accept_catalog(&mut self, payload: CatalogPayload) {
        if payload.generation != self.generation {
            return;
        }
        let is_pending_request = self
            .pending_catalog
            .as_ref()
            .is_some_and(|(generation, path)| {
                *generation == payload.generation && path == &payload.path
            });
        let is_active_document = self.current_path() == Some(payload.path.as_path());
        if !is_pending_request && !is_active_document {
            return;
        }
        if is_pending_request {
            self.pending_catalog = None;
        }
        if self.keep_catalog_order && self.catalog.same_files(&payload.catalog) {
            self.catalog.update_index(&payload.path);
        } else {
            self.keep_catalog_order = false;
            self.replace_catalog(payload.catalog);
        }
        self.catalog_stamp = folder_modified(&payload.path);
        if is_pending_request && let Some(error) = self.deferred_load_error.take() {
            self.accept_load(LoadPayload {
                generation: payload.generation,
                path: payload.path,
                result: Err(error),
                archive: None,
            });
            return;
        }
        if self.load_started.is_some() || !is_active_document {
            return;
        }
        if self.video().is_some() {
            self.render_video_panel();
            return;
        }
        if self.pdf.is_some() {
            self.update_pdf_status();
            return;
        }
        self.update_status(None);
        if self.prefetch_enabled {
            self.start_prefetch();
        }
    }

    fn window_fit(&self, video: bool) -> Option<WindowFit> {
        if self.keeps_window_size()
            || unsafe { IsIconic(self.hwnd).as_bool() }
            || !Settings::fits_window()
        {
            return None;
        }
        let monitor = unsafe { MonitorFromWindow(self.hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            return None;
        }
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96);
        let mut frame = RECT::default();
        unsafe {
            AdjustWindowRectExForDpi(
                &mut frame,
                WS_OVERLAPPEDWINDOW,
                false,
                WINDOW_EX_STYLE::default(),
                dpi,
            )
            .ok()?;
        }
        Some(WindowFit {
            work: info.rcWork,
            frame: (frame.right - frame.left, frame.bottom - frame.top),
            chrome_height: if video {
                0
            } else {
                ChromeLayout::chrome_height(dpi) + self.strip_height(dpi as f32 / 96.0) as i32
            },
            dpi,
        })
    }

    pub(super) fn opening_preview_target(&self) -> (u32, u32) {
        self.window_fit(false).map_or_else(
            || {
                let area = self.image_area();
                (
                    (area.right - area.left).max(1) as u32,
                    (area.bottom - area.top).max(1) as u32,
                )
            },
            |fit| fit.content_limit(),
        )
    }

    pub(super) fn fit_open_media(&self, dimensions: (u32, u32), video: bool) {
        let Some(fit) = self.window_fit(video) else {
            return;
        };
        let (image_width, image_height) =
            crate::imaging::fitted_size(dimensions, fit.content_limit(), usize::MAX);
        let (min_width, min_height) = if video {
            ((336 * fit.dpi / 96) as i32, (190 * fit.dpi / 96) as i32)
        } else {
            (220, 160)
        };
        let width =
            ((image_width as i32).max(min_width) + fit.frame.0).min(fit.work.right - fit.work.left);
        let height = ((image_height as i32 + fit.chrome_height).max(min_height) + fit.frame.1)
            .min(fit.work.bottom - fit.work.top);
        let mut current = RECT::default();
        if unsafe { GetWindowRect(self.hwnd, &mut current) }.is_err() {
            return;
        }
        let left = current.left.clamp(fit.work.left, fit.work.right - width);
        let top = current.top.clamp(fit.work.top, fit.work.bottom - height);
        if current
            != (RECT {
                left,
                top,
                right: left + width,
                bottom: top + height,
            })
        {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    left,
                    top,
                    width,
                    height,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
        }
    }

    pub(super) fn update_title(&self) {
        let title = self.active_path.as_deref().map_or_else(
            || "KGen View".into(),
            |path| {
                if let Some(catalog) = &self.remote_catalog
                    && let Some((index, entry)) = catalog.entry_for(path)
                {
                    return format!(
                        "{} — {} / {} — {} — KGen View",
                        catalog.title,
                        index + 1,
                        catalog.total_count.max(catalog.entries.len()),
                        entry.name,
                    );
                }
                if let Some((archive, member)) = self.active_archive_member(path) {
                    let archive_name = archive
                        .source_path()
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy();
                    format!("{archive_name} — {member} — KGen View")
                } else {
                    let name = crate::platform::playback::link(path).map_or_else(
                        || path.file_name().map(|name| name.to_string_lossy()),
                        |link| Some(crate::platform::playback::link_name(link).into()),
                    );
                    name.map_or_else(|| "KGen View".into(), |name| format!("{name} — KGen View"))
                }
            },
        );
        let title = if self.pdf.as_ref().is_some_and(|view| view.modified()) {
            format!("* {title}")
        } else {
            title
        };
        let wide = wide(&title);
        unsafe {
            let _ = SetWindowTextW(self.hwnd, PCWSTR(wide.as_ptr()));
        }
    }

    pub(super) fn navigate(&mut self, offset: isize) {
        self.cancel_wheel_navigation();
        if self.turn_page(offset) {
            return;
        }
        if let Some(path) = self.playlist_neighbour(offset, true) {
            self.request_leave(PendingAction::Load(path));
            return;
        }
        if let Some(path) = self.upcoming_image(offset) {
            self.advance_slides(offset);
            self.prefetch_enabled = true;
            self.navigation_direction = offset.signum();
            self.request_leave(PendingAction::Load(path));
        }
    }

    pub(super) fn navigate_wheel(&mut self, offset: isize) {
        if self.turn_page(offset) {
            return;
        }
        // Coalesce wheel input without moving the cursor used by the arrows,
        // prefetch and the status bar before a load actually starts.
        let pending_target = self.pending_wheel_path.as_deref().and_then(|path| {
            if let Some(index) = self.active_archive {
                let archive = self.archive_sessions.get(index)?;
                archive.member_path_adjacent(archive.member_index(path)?, offset)
            } else {
                self.catalog.adjacent_from(path, offset)
            }
        });
        let Some(path) = pending_target.or_else(|| self.adjacent_image_path(offset)) else {
            return;
        };
        self.prefetch_enabled = true;
        self.navigation_direction = offset.signum();

        if self.active_path.as_ref() == Some(&path) {
            self.cancel_wheel_navigation();
            return;
        }

        let cached = self.cache.iter().any(|(cached, _)| cached == &path);
        let has_unsaved_changes = self
            .document
            .as_ref()
            .is_some_and(|doc| doc.dirty || doc.metadata_dirty);
        if cached || has_unsaved_changes {
            self.cancel_wheel_navigation();
            self.request_leave(PendingAction::Load(path));
            return;
        }

        self.pending_wheel_path = Some(path);
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_WHEEL_NAVIGATION);
            if SetTimer(
                Some(self.hwnd),
                TIMER_WHEEL_NAVIGATION,
                WHEEL_NAVIGATION_COALESCE_MS,
                None,
            ) == 0
            {
                self.flush_wheel_navigation();
            }
        }
    }

    pub(super) fn flush_wheel_navigation(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_WHEEL_NAVIGATION);
        }
        if let Some(path) = self.pending_wheel_path.take() {
            self.request_leave(PendingAction::Load(path));
        }
    }

    pub(super) fn cancel_wheel_navigation(&mut self) {
        self.pending_wheel_path = None;
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_WHEEL_NAVIGATION);
        }
    }

    pub(super) fn navigate_edge(&mut self, first: bool) {
        self.cancel_wheel_navigation();
        let path = self.edge_image_path(first);
        if let Some(path) = path {
            self.prefetch_enabled = true;
            self.navigation_direction = if first { 1 } else { -1 };
            self.request_leave(PendingAction::Load(path));
        }
    }
    pub(super) fn perform_action(&mut self, action: PendingAction) {
        match action {
            PendingAction::Load(path) => self.start_load(path),
            PendingAction::Remote(url) if crate::platform::playback::is_video_link(&url) => {
                self.start_load(PathBuf::from(url.trim()));
            }
            PendingAction::Remote(url) => self.begin_remote_open(url),
            PendingAction::AcceptRemoteResult => self.apply_pending_remote_result(),
            PendingAction::DownloadUpdate => self.download_update(),
            PendingAction::Install(installer) => self.install_after_close(installer),
            PendingAction::Close => {
                if !self.close_video() {
                    unsafe {
                        let _ = DestroyWindow(self.hwnd);
                    }
                }
            }
            PendingAction::Exit => {
                // Leaving closes the captures for now. They stay turned on, so they
                // come back with the viewer or the next time Windows starts.
                crate::platform::screenshot::stop_background();
                if !self.close_video() {
                    unsafe {
                        let _ = DestroyWindow(self.hwnd);
                    }
                }
            }
        }
    }
    pub(super) fn request_leave(&mut self, action: PendingAction) {
        self.cancel_wheel_navigation();
        self.pdf_commit_field();
        let is_remote_result = matches!(&action, PendingAction::AcceptRemoteResult);
        if self.pdf.as_ref().is_some_and(|view| view.saving) {
            self.pending_action = Some(action);
            return;
        }
        if self.file_busy {
            self.pending_action = Some(action);
            return;
        }
        if !self
            .document
            .as_ref()
            .is_some_and(|doc| doc.dirty || doc.metadata_dirty)
            && !self.pdf.as_ref().is_some_and(|view| view.modified())
        {
            self.perform_action(action);
            return;
        }
        if self.assistant.is_some() && crate::mcp::viewer::is_waiting() {
            if self.assistant_discards() {
                self.perform_action(action);
            } else {
                self.show_error(assistant::UNSAVED);
            }
            return;
        }
        let caption = wide(tr(self.lang(), Text::AppTitle));
        let text = wide(tr(self.lang(), Text::SaveChanges));
        let answer = unsafe {
            MessageBoxW(
                Some(self.hwnd),
                PCWSTR(text.as_ptr()),
                PCWSTR(caption.as_ptr()),
                MB_YESNOCANCEL | MB_ICONQUESTION,
            )
        };
        if self.pdf.as_ref().is_some_and(|view| view.modified()) {
            match answer.0 {
                6 => {
                    self.pending_action = Some(action);
                    self.pdf_save();
                }
                7 => self.perform_action(action),
                _ if is_remote_result => self.discard_pending_remote_result(),
                _ => {}
            }
            return;
        }
        match answer.0 {
            6 => {
                if self.save_as_dialog() {
                    self.pending_action = Some(action);
                } else if is_remote_result {
                    self.discard_pending_remote_result();
                }
            }
            7 => self.perform_action(action),
            _ if is_remote_result => self.discard_pending_remote_result(),
            _ => {}
        }
    }
}

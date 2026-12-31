use super::*;

impl AppState {
    pub(super) fn start_load(&mut self, path: PathBuf) {
        self.start_load_with_archive_member(path, None);
    }

    pub(super) fn start_load_archive_member(&mut self, archive_path: PathBuf, member_name: String) {
        self.start_load_with_archive_member(archive_path, Some(member_name));
    }

    pub(super) fn start_load_with_archive_member(
        &mut self,
        path: PathBuf,
        initial_archive_member: Option<String>,
    ) {
        if self.video.as_ref().is_some_and(|view| view.closing) {
            return;
        }
        let initial_archive_member = initial_archive_member.or_else(|| self.last_page(&path));
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_REMOTE_ORIGINAL);
        }
        self.remote_opening = false;
        self.remote_download_busy = false;
        let is_remote_entry = self
            .remote_catalog
            .as_ref()
            .is_some_and(|catalog| catalog.index_of(&path).is_some());
        if is_remote_entry
            && self.remote_preview_only
            && let Some(catalog) = self.remote_catalog.as_ref()
            && let Some(current_path) = self.active_path.as_deref()
            && catalog.is_preview_path(current_path)
            && let Some(index) = catalog.index_of(current_path)
            && let Some(document) = self
                .document
                .as_ref()
                .filter(|document| !document.dirty && !document.metadata_dirty)
                .cloned()
        {
            catalog.cache_decoded_preview(index, current_path.to_path_buf(), document);
        }
        if let Some((pending_index, _)) = self.pending_remote_command
            && self
                .remote_catalog
                .as_ref()
                .and_then(|catalog| catalog.index_of(&path))
                != Some(pending_index)
        {
            self.pending_remote_command = None;
        }
        if !is_remote_entry {
            self.cancel_remote_open_request();
            if let Some(catalog) = self.remote_catalog.take() {
                catalog.cancel();
            }
            self.remote_opening = false;
            self.remote_download_busy = false;
            self.remote_preview_only = false;
            self.pending_remote_command = None;
        }
        self.close_canvas();
        self.leave_picker();
        self.close_compare();
        self.close_loupe();
        self.remember_view();
        self.remember_pdf_place();
        let started = Instant::now();
        self.cancel_wheel_navigation();
        // Keep a completed look-ahead result if its wakeup is still queued
        // when the user navigates again.
        if let Some(payload) = self.loader.take_prefetch() {
            self.accept_prefetch(payload);
            self.loader.ack_prefetch();
        }
        let linked = crate::platform::playback::link(&path).is_some();
        let opening_archive = !linked && archive::is_archive_path(&path);
        let known_archive = if opening_archive {
            None
        } else {
            self.archive_sessions
                .iter()
                .position(|archive| archive.contains_path(&path))
        };
        // Catalog entries have already been normalized by the initial scan.
        // Archive member paths are session identities; canonicalizing them can
        // change their spelling and break that identity on Windows.
        let path = if known_archive.is_some() || is_remote_entry || self.catalog.contains(&path) {
            path
        } else {
            path.canonicalize().unwrap_or(path)
        };
        self.zoom_motion = None;
        self.overview = None;
        self.generation = self.generation.wrapping_add(1);
        self.load_started = Some(started);
        self.loading_path = Some(path.clone());
        self.first_visible_cache_hit = false;
        self.first_visible = None;
        self.first_visible_recorded = false;
        self.fast_preview = None;
        self.fast_preview_bitmap = None;
        self.fast_preview_started = None;
        self.final_preview_started = Some(started);
        self.final_preview_generation = None;
        let generation = self.generation;
        // Invalidate active/queued background work even when this target is
        // already cached and no replacement decode or catalog scan is needed.
        // Only the look-ahead of this same image goes on.
        self.loader.invalidate_for(generation, &path);
        self.catalog_loader.invalidate(generation);
        self.pending_catalog = None;
        self.deferred_load_error = None;
        self.view_pending = false;
        self.view_key = None;
        self.requested_page = 0;
        self.skip_notice = None;

        // The open image stays until another one replaces it, so its list has
        // to come back when nothing else could be opened.
        if self.open_fallback.is_none() && (opening_archive || self.document.is_some()) {
            self.open_fallback = Some(OpenFallback {
                catalog: self.catalog.clone(),
                filter: self.library.filter.clone(),
                active_archive: self.active_archive,
                archive_cursor: self.archive_cursor,
                catalog_stamp: self.catalog_stamp,
            });
        }
        if opening_archive {
            self.library.filter = Filter::None;
        } else {
            self.active_archive = known_archive;
            self.archive_cursor = self.active_archive.and_then(|index| {
                self.archive_sessions
                    .get(index)
                    .and_then(|archive| archive.member_index(&path))
            });
        }
        let archive_member = if opening_archive {
            None
        } else {
            self.active_archive
                .and_then(|index| self.archive_sessions.get(index))
                .and_then(|archive| archive.member_ref(&path))
        };

        let is_archive_member = self.active_archive.is_some();
        let kind = MediaKind::of(&path);
        if !opening_archive && !is_archive_member && is_remote_entry {
            self.catalog.update_index(&path);
        } else if !opening_archive && !is_archive_member {
            if self.catalog.matches(&path, kind) && self.catalog.contains(&path) {
                self.catalog.update_index(&path);
            } else {
                self.library.finder.cancel();
                self.library.duplicates.clear();
                // The filter belongs to the folder where it was chosen.
                self.library.filter = Filter::None;
                self.catalog = FolderCatalog::default();
                self.catalog_stamp = None;
                self.keep_catalog_order = false;
                // A link has no folder around it.
                if !linked {
                    self.pending_catalog = Some((generation, path.clone()));
                    self.catalog_loader
                        .submit(generation, path.clone(), self.hwnd);
                }
            }
        }
        if !opening_archive && !is_archive_member && kind == MediaKind::Video {
            self.pdf = None;
            self.pdf_service.close(generation);
            self.start_video(path);
            return;
        }
        self.stop_video();
        if !opening_archive && !is_archive_member && kind == MediaKind::Pdf {
            self.open_fallback = None;
            self.skipped_file = None;
            self.start_pdf(path, generation);
            return;
        }
        self.pdf = None;
        self.pdf_service.close(generation);

        let cached_remote_preview = self.remote_catalog.as_ref().and_then(|catalog| {
            let index = catalog.index_of(&path)?;
            if index == catalog.active_index {
                return None;
            }
            catalog.take_decoded_preview(index)
        });
        if let Some((cached_path, document)) = cached_remote_preview {
            self.load_time_ms = 0;
            self.first_visible_cache_hit = true;
            self.first_visible = self.load_started.take();
            crate::diagnostics::event("navigation_cache_hit");
            self.accept_load(LoadPayload {
                generation,
                path: cached_path,
                result: Ok(document),
                archive: None,
            });
            return;
        }

        if is_remote_entry && !path.is_file() {
            let Some((index, is_preview, preview_path)) =
                self.remote_catalog.as_ref().and_then(|c| {
                    c.index_of(&path)
                        .map(|index| (index, c.is_preview_path(&path), c.preview_path(index)))
                })
            else {
                return;
            };
            if is_preview {
                self.update_status(Some(tr(self.lang(), Text::RemoteDownloadingPreview)));
                self.start_remote_image_download(path, index, true);
            } else if let Some(preview_path) = preview_path {
                if preview_path.is_file() {
                    self.start_load(preview_path);
                } else {
                    self.update_status(Some(tr(self.lang(), Text::RemoteDownloadingPreview)));
                    self.start_remote_image_download(preview_path, index, true);
                }
            } else {
                self.update_status(Some(tr(self.lang(), Text::RemoteDownloading)));
                self.start_remote_image_download(path, index, false);
            }
            return;
        }

        let cached_index = self.cache.iter().position(|(cached, _)| *cached == path);
        let cached_document = cached_index
            .map(|index| {
                let (_, document) = self.cache.remove(index);
                self.cache_bytes = self.cache_bytes.saturating_sub(document_bytes(&document));
                document
            })
            // Images already seen stay longer than the ones decoded ahead.
            .filter(|document| {
                document
                    .source
                    .as_ref()
                    .is_none_or(|source| source.verify().is_ok())
            });
        if let Some(document) = cached_document {
            self.load_time_ms = 0;
            self.first_visible_cache_hit = true;
            self.first_visible = self.load_started.take();
            crate::diagnostics::event("navigation_cache_hit");
            self.accept_load(LoadPayload {
                generation,
                path,
                result: Ok(document),
                archive: None,
            });
            return;
        }

        crate::diagnostics::event("navigation_cache_miss");
        self.update_status(Some(tr(self.lang(), Text::Loading)));
        self.loader.submit(
            generation,
            path,
            archive_member,
            initial_archive_member,
            self.hwnd,
            self.lang(),
            DecodeRequest::preview(self.opening_preview_target()),
        );
    }

    pub(super) fn accept_fast_preview(&mut self, payload: FastPreviewPayload) {
        if payload.generation != self.generation
            || self.loading_path.as_ref() != Some(&payload.path)
            || payload.preview.width == 0
            || payload.preview.height == 0
            || payload.preview.width > 512
            || payload.preview.height > 512
            || payload.preview.pixels.len()
                != payload.preview.width as usize * payload.preview.height as usize * 4
        {
            return;
        }
        if self.fades() || self.holds_page() {
            // The previous image stays until it can fade into the new one.
            return;
        }
        self.fast_preview_bitmap = None;
        self.bitmaps.clear();
        if !self.first_visible_recorded && self.first_visible.is_none() {
            self.first_visible = self.load_started;
        }
        self.fast_preview_started = Some(payload.queued_at);
        self.fast_preview = Some(payload);
        self.bitmap_dirty = true;
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.present_startup_window();
    }

    pub(super) fn accept_load(&mut self, payload: LoadPayload) {
        if payload.generation != self.generation {
            return;
        }
        self.loading_path = None;
        self.fast_preview = None;
        self.fast_preview_bitmap = None;
        self.fast_preview_started = None;
        self.final_preview_generation = None;
        let LoadPayload {
            path,
            result,
            archive,
            ..
        } = payload;
        if result.is_err() {
            self.final_preview_started = None;
        }
        let result = match result {
            Err(error)
                if self
                    .pending_catalog
                    .as_ref()
                    .is_some_and(|(generation, requested)| {
                        *generation == self.generation && requested == &path
                    }) =>
            {
                // The same catalog drives navigation and recovery from a bad first file.
                self.deferred_load_error = Some(error);
                return;
            }
            result => result,
        };
        let archive_open_error = archive::is_archive_path(&path) && archive.is_none();
        let is_remote_entry = self
            .remote_catalog
            .as_ref()
            .is_some_and(|catalog| catalog.index_of(&path).is_some());
        let is_remote_preview = self
            .remote_catalog
            .as_ref()
            .is_some_and(|catalog| catalog.is_preview_path(&path));
        let loaded_archive_index = if let Some(archive) = archive {
            self.cache.clear();
            self.cache_bytes = 0;
            self.archive_sessions.push(archive);
            Some(self.archive_sessions.len() - 1)
        } else {
            None
        };
        self.active_archive = loaded_archive_index.or_else(|| {
            self.archive_sessions
                .iter()
                .position(|archive| archive.contains_path(&path))
        });
        self.archive_cursor = self.active_archive.and_then(|index| {
            self.archive_sessions
                .get(index)
                .and_then(|archive| archive.member_index(&path))
        });
        if result.is_ok() {
            self.open_fallback = None;
        }
        match result {
            Ok(mut document) => {
                self.final_preview_generation = Some(self.generation);
                // The decoder canonicalizes file paths for I/O. Keep the
                // archive session's exact member path as the document identity
                // so navigation, restart registration and ZIP metadata keep
                // resolving to the active member on Windows.
                if self.active_archive.is_some() {
                    document.path = path.clone();
                }
                if self.load_started.is_some() && !self.first_visible_recorded {
                    self.first_visible = self.load_started;
                }
                if self.load_started.is_some() {
                    self.load_time_ms = self
                        .load_started
                        .take()
                        .map(|started| started.elapsed().as_millis())
                        .unwrap_or(0);
                }
                let is_archive_member = self.active_archive.is_some();
                if is_archive_member {
                    self.catalog = FolderCatalog::default();
                    self.catalog_stamp = None;
                }
                self.failed_paths.remove(&path);
                if let Some(index) = self
                    .remote_catalog
                    .as_ref()
                    .and_then(|catalog| catalog.index_of(&path))
                    && let Some(catalog) = self.remote_catalog.as_mut()
                {
                    catalog.set_active_index(index);
                }
                self.remote_preview_only = is_remote_preview;
                let left = self.active_path.replace(path.clone());
                self.begin_fade();
                let (width, height) = document.view_dimensions();
                self.center = (width as f32 / 2.0, height as f32 / 2.0);
                self.requested_page = document.frame_index;
                let previous = self.document.replace(document);
                self.retain_active_archive_session();
                if let (Some(left), Some(previous)) = (left, previous) {
                    self.keep_seen_image(left, previous);
                }
                self.refresh_restart_registration();
                self.remember_page();
                self.refresh_spread();
                let watched_folder = if self.active_archive.is_some() || is_remote_entry {
                    None
                } else {
                    path.parent().map(Path::to_path_buf)
                };
                if self.folder_watcher.watch(watched_folder.clone()) {
                    self.folder_watch_supported = watched_folder.is_none();
                    self.folder_watch_retry_delay_ms = FOLDER_REFRESH_INTERVAL_MS;
                    self.folder_watch_retry_at = watched_folder.as_ref().map(|_| {
                        Instant::now() + Duration::from_millis(FOLDER_REFRESH_INTERVAL_MS as u64)
                    });
                    if watched_folder.is_none() {
                        unsafe {
                            let _ = KillTimer(Some(self.hwnd), TIMER_FOLDER_REFRESH);
                        }
                    }
                }
                if self.folder_dirty && !is_archive_member && !is_remote_entry {
                    self.folder_dirty = false;
                    self.catalog_loader
                        .submit(self.generation, path.clone(), self.hwnd);
                } else if is_archive_member {
                    self.folder_dirty = false;
                }
                self.restore_view();
                self.crop_selection = None;
                self.bitmaps.clear();
                self.set_animation_timer();
                self.update_title();
                let (_, span) = self.view_span((width, height));
                self.fit_open_media((span.round() as u32, height), false);
                self.invalidate_image();
                self.present_startup_window();
                self.prepare_opened_image_view((width, height));
                if is_remote_entry
                    && let Some((index, _)) = self
                        .remote_catalog
                        .as_ref()
                        .and_then(|catalog| catalog.entry_for(&path))
                {
                    if let Some(catalog) = self.remote_catalog.as_ref() {
                        catalog.prefetch_around(index, self.navigation_direction);
                    }
                    if is_remote_preview
                        && unsafe {
                            SetTimer(
                                Some(self.hwnd),
                                TIMER_REMOTE_ORIGINAL,
                                REMOTE_ORIGINAL_DELAY_MS,
                                None,
                            )
                        } == 0
                    {
                        self.upgrade_remote_preview();
                    }
                    if !is_remote_preview
                        && let Some((pending_index, command)) = self.pending_remote_command
                        && pending_index == index
                    {
                        self.pending_remote_command = None;
                        self.handle_command(command);
                    }
                }
                if self.pending_catalog.is_none() && self.prefetch_enabled && !is_remote_entry {
                    self.start_prefetch();
                }
                self.report_skipped_file();
                // The first image is already visible: writing cannot delay it.
                if self.history.has_new_files() {
                    self.history.save();
                }
            }
            Err(error) => {
                if is_remote_preview
                    && let Some(catalog) = self.remote_catalog.as_ref()
                    && let Some(index) = catalog.index_of(&path)
                    && let Some(original) = catalog.original_path(index)
                {
                    let _ = std::fs::remove_file(&path);
                    self.start_remote_image_download(original, index, false);
                    return;
                }
                if let Some((pending_index, _)) = self.pending_remote_command
                    && self
                        .remote_catalog
                        .as_ref()
                        .and_then(|catalog| catalog.index_of(&path))
                        == Some(pending_index)
                {
                    self.pending_remote_command = None;
                }
                if let Some(started) = self.load_started.take() {
                    self.load_time_ms = started.elapsed().as_millis();
                }
                if archive_open_error {
                    self.restore_open_fallback();
                    self.update_title();
                    self.update_status(None);
                    self.present_startup_window();
                    self.show_error(&error.to_string());
                    return;
                }
                let archive_source_changed = self
                    .active_archive
                    .and_then(|index| self.archive_sessions.get(index))
                    .is_some_and(|archive| !archive.source_is_current());
                if archive_source_changed {
                    self.restore_open_fallback();
                    self.update_title();
                    self.update_status(None);
                    self.present_startup_window();
                    self.show_error(&error.to_string());
                    return;
                }
                if self.active_archive.is_some() {
                    // A ZIP member is never a file in the temporary extraction
                    // directory for navigation or folder-catalog purposes.
                    self.catalog = FolderCatalog::default();
                    self.catalog_stamp = None;
                }
                self.failed_paths.insert(path.clone());
                let extension = path
                    .extension()
                    .and_then(|v| v.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let suffix = if matches!(
                    extension.as_str(),
                    "webp" | "heic" | "heif" | "heics" | "heifs" | "hif" | "avif" | "avifs"
                ) {
                    format!("\n\n{}", tr(self.lang(), Text::CodecMissing))
                } else {
                    String::new()
                };
                if self.skipped_file.is_none() {
                    let name = self.active_archive_member(&path).map_or_else(
                        || {
                            path.file_name()
                                .unwrap_or_default()
                                .to_string_lossy()
                                .into_owned()
                        },
                        |(_, member)| member.to_owned(),
                    );
                    self.skipped_file = Some((name, error.to_string()));
                }
                let next = self.next_unfailed_image_path(self.navigation_direction);
                if let Some(next) = next {
                    self.update_status(Some(if self.lang() == Language::Spanish {
                        "Imagen dañada o incompatible; pasando a la siguiente…"
                    } else {
                        "Damaged or unsupported image; skipping to the next…"
                    }));
                    self.start_load(next);
                } else {
                    self.skipped_file = None;
                    self.restore_open_fallback();
                    self.update_title();
                    self.update_status(Some(tr(self.lang(), Text::Unsupported)));
                    self.present_startup_window();
                    self.show_error(&format!("{}{}", error, suffix));
                }
            }
        }
    }

    /// Says why the open image is not the one that was asked for.
    fn report_skipped_file(&mut self) {
        let Some((name, error)) = self.skipped_file.take() else {
            return;
        };
        let cause = error.lines().next().unwrap_or_default();
        let notice = match self.lang() {
            Language::Spanish => format!("Se omitió «{name}»: {cause}"),
            Language::English => format!("Skipped “{name}”: {cause}"),
        };
        self.skip_notice = Some((Instant::now(), notice));
        self.update_status(None);
    }

    fn prepare_opened_image_view(&self, size: (u32, u32)) {
        let area = self.image_area();
        let target = (
            (area.right - area.left).max(1) as u32,
            (area.bottom - area.top).max(1) as u32,
        );
        let needed = DecodeRequest::preview(target).layout(size).size;
        if self.document.as_ref().is_some_and(|document| {
            let frame = document.current_frame();
            document.rendered_region == (0, 0, size.0, size.1)
                && frame.width.saturating_add(1) >= needed.0
                && frame.height.saturating_add(1) >= needed.1
        }) {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_VIEW);
            }
        } else {
            self.schedule_view();
        }
    }

    /// Reads the folder again if it changed while the window was minimized.
    pub(super) fn refresh_dirty_folder(&mut self) {
        if self.folder_dirty
            && self.load_started.is_none()
            && self.remote_catalog.is_none()
            && let Some(path) = self.current_path()
            && self.active_archive_member(path).is_none()
        {
            self.catalog_loader
                .submit(self.generation, path.to_path_buf(), self.hwnd);
            self.folder_dirty = false;
        }
    }

    /// Lets Windows use the memory of a minimized window. Pages that are needed
    /// again usually come back from memory without reading the disk.
    pub(super) fn trim_memory(&self) {
        use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
        if self.video().is_some() || self.file_busy || self.load_started.is_some() {
            return;
        }
        // Both limits at their maximum mean "empty the working set".
        let trimmed =
            unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
        if let Err(error) = trimmed {
            eprintln!("KGen View could not trim its memory: {error}");
        }
    }

    pub(super) fn start_prefetch(&self) {
        if unsafe { IsIconic(self.hwnd).as_bool() } || self.remote_catalog.is_some() {
            return;
        }
        // As many as fit: the last ones would push out the first.
        let shown = self.document.as_ref().map_or(1, document_bytes).max(1);
        let room = (crate::resources::PREFETCH_CACHE_LIMIT / shown).max(1);
        let mut upcoming: Vec<PathBuf> = Vec::new();
        for path in self.nearby_images().take(room) {
            if self.active_path.as_ref() != Some(&path) && !upcoming.contains(&path) {
                upcoming.push(path);
            }
        }
        let candidates: Vec<DecodeTarget> = upcoming
            .into_iter()
            .filter(|path| !self.cache.iter().any(|(cached, _)| cached == path))
            .filter_map(|path| {
                let archive_member = self
                    .active_archive
                    .and_then(|index| self.archive_sessions.get(index))
                    .and_then(|archive| archive.member_ref(&path));
                if archive_member
                    .as_ref()
                    .is_some_and(|member| !member.can_prefetch())
                {
                    return None;
                }
                Some(DecodeTarget {
                    path,
                    archive_member,
                })
            })
            .collect();
        self.loader.submit_prefetch(
            self.generation,
            candidates,
            self.opening_preview_target(),
            self.hwnd,
            self.lang(),
        );
    }

    /// The images that navigation can reach next, the most likely first.
    fn nearby_images(&self) -> impl Iterator<Item = PathBuf> {
        let direction = if self.navigation_direction < 0 { -1 } else { 1 };
        [1, 2, -1, 3]
            .into_iter()
            .filter_map(move |step: isize| self.upcoming_image(step * direction))
    }

    /// Going back to the image that was on screen must not decode it again.
    fn keep_seen_image(&mut self, path: PathBuf, document: ImageDocument) {
        let (width, height) = document.view_dimensions();
        if self.active_path.as_ref() != Some(&path)
            && self.remote_catalog.is_none()
            && !document.dirty
            && !document.metadata_dirty
            && document.revision == 0
            && document.frame_count() == 1
            && document.rendered_region == (0, 0, width, height)
            && self.nearby_images().any(|near| near == path)
        {
            self.cache_document(path, document);
        }
    }

    pub(super) fn accept_prefetch(&mut self, payload: PrefetchPayload) {
        if payload.generation != self.generation
            || payload.epoch != self.loader.prefetch_epoch()
            || self.cache.iter().any(|(path, _)| *path == payload.path)
        {
            return;
        }
        let Ok(document) = payload.result else { return };
        let path = payload.path.clone();
        self.cache_document(payload.path, document);
        if self.cache.iter().any(|(cached, _)| cached == &path) {
            crate::diagnostics::event("prefetch_cache_insert");
        } else {
            // The next ones are even less likely to fit.
            self.loader.invalidate_prefetch();
        }
    }

    pub(super) fn retain_active_archive_session(&mut self) {
        if let Some(index) = self.active_archive {
            if index < self.archive_sessions.len() {
                let active = self.archive_sessions.remove(index);
                self.archive_sessions.clear();
                self.archive_sessions.push(active);
                self.active_archive = Some(0);
            } else {
                self.archive_sessions.clear();
                self.active_archive = None;
                self.archive_cursor = None;
            }
        } else {
            self.archive_sessions.clear();
            self.archive_cursor = None;
        }
    }

    fn restore_open_fallback(&mut self) {
        if let Some(fallback) = self.open_fallback.take() {
            self.catalog = fallback.catalog;
            self.library.filter = fallback.filter;
            self.active_archive = fallback.active_archive;
            self.archive_cursor = fallback.archive_cursor;
            self.catalog_stamp = fallback.catalog_stamp;
            self.retain_active_archive_session();
        }
    }

    pub(super) fn refresh_restart_registration(&self) {
        let Some(path) = self.current_path() else {
            return;
        };
        let archive_member = self
            .active_archive_member(path)
            .map(|(archive, member)| (archive.source_path(), member));
        updater::register_restart(Some(path), archive_member);
    }

    pub(super) fn cache_document(&mut self, path: PathBuf, document: ImageDocument) {
        const MAX_DOCUMENT_CACHE_BYTES: usize = crate::resources::PREFETCH_LIMIT;
        const MAX_TOTAL_CACHE_BYTES: usize = crate::resources::PREFETCH_CACHE_LIMIT;

        if self.cache.iter().any(|(cached, _)| *cached == path) {
            return;
        }
        let bytes = document_bytes(&document);
        if bytes > MAX_DOCUMENT_CACHE_BYTES {
            return;
        }
        let nearby: Vec<_> = self.nearby_images().collect();
        let distance = |path: &Path| {
            nearby
                .iter()
                .position(|near| near == path)
                .unwrap_or(nearby.len())
        };
        while self.cache.len() >= 8 || self.cache_bytes + bytes > MAX_TOTAL_CACHE_BYTES {
            let Some((index, farthest)) = self
                .cache
                .iter()
                .enumerate()
                .map(|(index, (cached, _))| (index, distance(cached)))
                .rev()
                .max_by_key(|&(_, distance)| distance)
            else {
                break;
            };
            if farthest < distance(&path) {
                return;
            }
            let evicted = self.cache.remove(index);
            self.cache_bytes = self.cache_bytes.saturating_sub(document_bytes(&evicted.1));
            drop(evicted);
        }
        if self.cache_bytes + bytes > MAX_TOTAL_CACHE_BYTES {
            return;
        }
        self.cache.push((path, document));
        self.cache_bytes += bytes;
    }
}

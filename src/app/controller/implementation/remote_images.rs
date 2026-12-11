use super::*;

impl AppState {
    pub(super) fn open_remote_link(&mut self) {
        if self.remote_opening || self.remote_download_busy {
            self.update_status(Some(tr(self.lang(), Text::RemoteWait)));
            return;
        }
        let pasted = read_text(self.hwnd).unwrap_or_default();
        let pasted = pasted.trim();
        let url = if pasted.starts_with("https://") {
            pasted
        } else {
            self.settings.image_api_url.trim()
        };
        if url.is_empty() {
            self.show_error(tr(self.lang(), Text::RemoteNeedUrl));
            return;
        }
        if let Err(error) = remote::validate_https_url(url) {
            self.show_error(&remote::localize_error(self.lang(), &error));
            return;
        }
        self.request_leave(PendingAction::Remote(url.to_owned()));
    }

    pub(super) fn begin_remote_open(&mut self, url: String) {
        self.cancel_remote_open_request();
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_REMOTE_ORIGINAL);
        }
        if let Some(catalog) = self.remote_catalog.take() {
            catalog.cancel();
        }
        self.remote_preview_only = false;
        self.pending_remote_command = None;
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.remote_catalog_generation = generation;
        self.loader.invalidate(generation);
        self.catalog_loader.invalidate(generation);
        self.pending_catalog = None;
        self.deferred_load_error = None;
        self.remote_opening = true;
        self.remote_download_busy = false;
        self.update_status(Some(tr(self.lang(), Text::RemoteReading)));
        let cancelled = Arc::new(AtomicBool::new(false));
        self.remote_open_cancel = Some(cancelled.clone());

        let credential_url = self.settings.image_api_url.clone();
        let api_key = self.settings.image_api_key.clone();
        let cache_dir = std::env::temp_dir()
            .join("KGenView")
            .join(format!("remote-{}-{generation}", std::process::id()));
        let target = self.hwnd.0 as usize;
        let alive = self.alive.clone();
        let result_mailbox = self.remote_result.clone();
        let worker_cancelled = cancelled.clone();
        let spawn = thread::Builder::new()
            .name("kgen-remote-catalog".into())
            .spawn(move || {
                let result = remote::resolve(
                    &url,
                    &credential_url,
                    &api_key,
                    &cache_dir,
                    &worker_cancelled,
                );
                if !alive.load(Ordering::Acquire) {
                    return;
                }
                if result_mailbox.publish(RemotePayload {
                    generation,
                    event: remote::RemoteEvent::Catalog(result),
                }) {
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(target as *mut c_void)),
                            WM_REMOTE_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                }
            });
        if let Err(error) = spawn {
            self.remote_open_cancel = None;
            self.remote_opening = false;
            self.update_status(None);
            self.present_startup_window();
            self.show_error(&format!(
                "{}: {error}",
                tr(self.lang(), Text::RemoteStartFailed)
            ));
        }
    }

    pub(super) fn cancel_remote_open_request(&mut self) {
        if let Some(cancelled) = self.remote_open_cancel.take() {
            cancelled.store(true, Ordering::Release);
        }
    }

    pub(super) fn upgrade_remote_preview(&mut self) {
        if self.remote_preview_only
            && self.load_started.is_none()
            && let Some(catalog) = self.remote_catalog.as_ref()
            && let Some(path) = catalog.original_path(catalog.active_index)
        {
            self.start_remote_image_download(path, catalog.active_index, false);
        }
    }

    pub(super) fn start_remote_image_download(
        &mut self,
        path: PathBuf,
        index: usize,
        preview: bool,
    ) {
        let Some(catalog) = self.remote_catalog.as_ref().cloned() else {
            return;
        };
        if self.remote_download_busy {
            return;
        }
        let generation = self.generation;
        let result_mailbox = self.remote_result.clone();
        let alive = self.alive.clone();
        let target = self.hwnd.0 as usize;
        let preview_unavailable = tr(self.lang(), Text::RemotePreviewUnavailable).to_owned();
        self.remote_download_busy = true;
        self.update_status(Some(tr(self.lang(), Text::RemoteDownloading)));
        let spawn = thread::Builder::new()
            .name("kgen-remote-image".into())
            .spawn(move || {
                let result = if preview {
                    catalog.load_preview(index).and_then(|loaded| {
                        loaded
                            .then_some(())
                            .ok_or_else(|| preview_unavailable.clone())
                    })
                } else {
                    catalog.load_image(index)
                };
                if !alive.load(Ordering::Acquire) {
                    return;
                }
                if result_mailbox.publish(RemotePayload {
                    generation,
                    event: remote::RemoteEvent::ImageReady {
                        path,
                        preview,
                        result,
                    },
                }) {
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(target as *mut c_void)),
                            WM_REMOTE_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                }
            });
        if let Err(error) = spawn {
            self.remote_download_busy = false;
            if self
                .pending_remote_command
                .is_some_and(|(pending_index, _)| pending_index == index)
            {
                self.pending_remote_command = None;
            }
            self.update_status(None);
            self.show_error(&format!(
                "{}: {error}",
                tr(self.lang(), Text::RemoteDownloadStartFailed)
            ));
        }
    }

    fn start_remote_manifest_download(&mut self) {
        let Some(catalog) = self.remote_catalog.as_ref().cloned() else {
            return;
        };
        if !catalog.has_more {
            return;
        }
        let generation = self.remote_catalog_generation;
        let alive = self.alive.clone();
        let target = self.hwnd.0 as usize;
        let result_mailbox = self.remote_manifest_result.clone();
        let spawn = thread::Builder::new()
            .name("kgen-remote-manifest".into())
            .spawn(move || {
                let result = catalog.load_remaining_entries();
                if !alive.load(Ordering::Acquire) {
                    return;
                }
                if result_mailbox.publish(RemotePayload {
                    generation,
                    event: remote::RemoteEvent::CatalogExtended(result),
                }) {
                    let _ = unsafe {
                        PostMessageW(
                            Some(HWND(target as *mut c_void)),
                            WM_REMOTE_CATALOG_DONE,
                            WPARAM(0),
                            LPARAM(0),
                        )
                    };
                }
            });
        if spawn.is_err()
            && let Some(catalog) = self.remote_catalog.as_mut()
        {
            catalog.has_more = false;
        }
    }

    pub(super) fn accept_remote(&mut self, payload: RemotePayload) {
        let is_manifest_extension =
            matches!(&payload.event, remote::RemoteEvent::CatalogExtended(_));
        if (is_manifest_extension && payload.generation != self.remote_catalog_generation)
            || (!is_manifest_extension && payload.generation != self.generation)
        {
            return;
        }
        let replaces_document = match &payload.event {
            remote::RemoteEvent::Catalog(Ok(catalog)) => !catalog.entries.is_empty(),
            remote::RemoteEvent::ImageReady { result: Ok(()), .. } => true,
            _ => false,
        };
        if replaces_document
            && self
                .document
                .as_ref()
                .is_some_and(|document| document.dirty || document.metadata_dirty)
        {
            self.pending_remote_result = Some(payload);
            self.request_leave(PendingAction::AcceptRemoteResult);
            return;
        }
        self.apply_remote(payload);
    }

    pub(super) fn apply_pending_remote_result(&mut self) {
        let Some(payload) = self.pending_remote_result.take() else {
            return;
        };
        let is_manifest_extension =
            matches!(&payload.event, remote::RemoteEvent::CatalogExtended(_));
        if (is_manifest_extension && payload.generation != self.remote_catalog_generation)
            || (!is_manifest_extension && payload.generation != self.generation)
        {
            self.discard_remote_event(payload.event);
            return;
        }
        self.apply_remote(payload);
    }

    pub(super) fn discard_pending_remote_result(&mut self) {
        if let Some(payload) = self.pending_remote_result.take() {
            self.discard_remote_event(payload.event);
        }
        self.remote_opening = false;
        self.remote_download_busy = false;
        self.update_status(None);
    }

    fn discard_remote_event(&mut self, event: remote::RemoteEvent) {
        match event {
            remote::RemoteEvent::Catalog(Ok(catalog)) => catalog.cancel(),
            remote::RemoteEvent::Catalog(_) => {}
            remote::RemoteEvent::ImageReady { .. } => {}
            remote::RemoteEvent::CatalogExtended(_) => {}
        }
        self.remote_opening = false;
        self.remote_download_busy = false;
    }

    fn apply_remote(&mut self, payload: RemotePayload) {
        match payload.event {
            remote::RemoteEvent::Catalog(result) => {
                self.remote_open_cancel = None;
                self.remote_opening = false;
                match result {
                    Ok(mut catalog) => {
                        if catalog.entries.is_empty() {
                            self.update_status(None);
                            self.present_startup_window();
                            self.show_error(tr(self.lang(), Text::RemoteCatalogEmpty));
                            return;
                        }
                        catalog.active_index = 0;
                        let paths = catalog.paths();
                        let first = paths[0].clone();
                        self.remote_catalog = Some(catalog);
                        self.catalog =
                            FolderCatalog::from_files(paths, Some(&first), MediaKind::Image);
                        self.catalog_stamp = None;
                        self.active_archive = None;
                        self.archive_cursor = None;
                        self.archive_fallback = None;
                        self.failed_paths.clear();
                        self.cache.clear();
                        self.cache_bytes = 0;
                        self.start_load(first.clone());
                        if let Some((index, _)) = self
                            .remote_catalog
                            .as_ref()
                            .and_then(|catalog| catalog.entry_for(&first))
                            && let Some(catalog) = self.remote_catalog.as_ref()
                        {
                            catalog.prefetch_around(index, self.navigation_direction);
                        }
                        self.start_remote_manifest_download();
                    }
                    Err(error) => {
                        self.update_status(None);
                        self.present_startup_window();
                        self.show_error(&remote::localize_error(self.lang(), &error));
                    }
                }
            }
            remote::RemoteEvent::CatalogExtended(result) => match result {
                Ok((entries, total_count)) => {
                    let Some(catalog) = self.remote_catalog.as_mut() else {
                        return;
                    };
                    catalog.entries.extend(entries);
                    catalog.total_count = total_count.max(catalog.entries.len());
                    catalog.has_more = false;
                    let paths = catalog.paths();
                    let current = self.current_path().map(Path::to_path_buf);
                    self.catalog =
                        FolderCatalog::from_files(paths, current.as_deref(), MediaKind::Image);
                    self.update_title();
                    if let Some((index, _)) = current
                        .as_deref()
                        .and_then(|path| self.remote_catalog.as_ref()?.entry_for(path))
                        && let Some(catalog) = self.remote_catalog.as_ref()
                    {
                        catalog.prefetch_around(index, self.navigation_direction);
                    }
                }
                Err(_) => {
                    if let Some(catalog) = self.remote_catalog.as_mut() {
                        catalog.has_more = false;
                        catalog.total_count = catalog.entries.len();
                    }
                    self.update_title();
                    self.update_status(Some(tr(self.lang(), Text::RemoteManifestFailed)));
                }
            },
            remote::RemoteEvent::ImageReady {
                path,
                preview,
                result,
            } => {
                self.remote_download_busy = false;
                match result {
                    Ok(()) => self.start_load(path),
                    Err(_) if preview => {
                        let Some((index, _)) = self
                            .remote_catalog
                            .as_ref()
                            .and_then(|catalog| catalog.entry_for(&path))
                        else {
                            return;
                        };
                        if let Some(original) = self
                            .remote_catalog
                            .as_ref()
                            .and_then(|catalog| catalog.original_path(index))
                        {
                            self.start_remote_image_download(original, index, false);
                        }
                    }
                    Err(error) => {
                        if let Some((index, _)) = self.pending_remote_command
                            && self
                                .remote_catalog
                                .as_ref()
                                .and_then(|catalog| catalog.index_of(&path))
                                == Some(index)
                        {
                            self.pending_remote_command = None;
                        }
                        self.failed_paths.insert(path);
                        self.update_status(None);
                        self.present_startup_window();
                        self.show_error(&remote::localize_error(self.lang(), &error));
                    }
                }
            }
        }
    }
}

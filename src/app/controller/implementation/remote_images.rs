use super::*;

impl AppState {
    pub(super) fn open_remote_link(&mut self) {
        if self.remote_opening || self.remote_download_busy {
            self.update_status(Some("Espera a que termine la solicitud de imágenes."));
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
            self.show_error(
                "Copia un enlace HTTPS de imagen o catálogo y vuelve a pulsar Abrir enlace. También puedes configurar un enlace API desde Información de imagen.",
            );
            return;
        }
        if let Err(error) = remote::validate_https_url(url) {
            self.show_error(&error);
            return;
        }
        self.request_leave(PendingAction::Remote(url.to_owned()));
    }

    pub(super) fn begin_remote_open(&mut self, url: String) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.loader.invalidate(generation);
        self.catalog_loader.invalidate(generation);
        self.pending_catalog = None;
        self.deferred_load_error = None;
        self.remote_opening = true;
        self.remote_download_busy = false;
        self.update_status(Some("Leyendo el catálogo remoto…"));

        let credential_url = self.settings.image_api_url.clone();
        let api_key = self.settings.image_api_key.clone();
        let cache_dir = std::env::temp_dir()
            .join("KGenView")
            .join(format!("remote-{}-{generation}", std::process::id()));
        let target = self.hwnd.0 as usize;
        let alive = self.alive.clone();
        let result_mailbox = self.remote_result.clone();
        let spawn = thread::Builder::new()
            .name("kgen-remote-catalog".into())
            .spawn(move || {
                let result = remote::resolve(&url, &credential_url, &api_key, &cache_dir);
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
            self.remote_opening = false;
            self.update_status(None);
            self.show_error(&format!("No se pudo iniciar la lectura remota: {error}"));
        }
    }

    pub(super) fn start_remote_image_download(&mut self, path: PathBuf, index: usize) {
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
        self.remote_download_busy = true;
        self.update_status(Some("Descargando imagen remota…"));
        let spawn = thread::Builder::new()
            .name("kgen-remote-image".into())
            .spawn(move || {
                let result = catalog.load_image(index);
                if !alive.load(Ordering::Acquire) {
                    return;
                }
                if result_mailbox.publish(RemotePayload {
                    generation,
                    event: remote::RemoteEvent::ImageReady { path, result },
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
            self.update_status(None);
            self.show_error(&format!("No se pudo iniciar la descarga: {error}"));
        }
    }

    pub(super) fn accept_remote(&mut self, payload: RemotePayload) {
        if payload.generation != self.generation {
            return;
        }
        match payload.event {
            remote::RemoteEvent::Catalog(result) => {
                self.remote_opening = false;
                match result {
                    Ok(mut catalog) => {
                        if catalog.entries.is_empty() {
                            self.update_status(None);
                            self.show_error("El catálogo remoto no contiene imágenes compatibles.");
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
                        self.start_load(first);
                    }
                    Err(error) => {
                        self.update_status(None);
                        self.show_error(&error);
                    }
                }
            }
            remote::RemoteEvent::ImageReady { path, result } => {
                self.remote_download_busy = false;
                match result {
                    Ok(()) => self.start_load(path),
                    Err(error) => {
                        self.failed_paths.insert(path);
                        self.update_status(None);
                        self.show_error(&error);
                    }
                }
            }
        }
    }
}

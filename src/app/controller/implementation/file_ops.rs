use super::*;

impl AppState {
    pub(super) fn delete_current(&mut self) {
        if self.file_busy || self.loading_path.is_some() || self.remote_catalog.is_some() {
            return;
        }
        let Some(document) = &self.document else {
            return;
        };
        if self.active_archive_member(&document.path).is_some() {
            self.show_error(if self.lang() == Language::Spanish {
                "No se pueden borrar archivos directamente dentro de un ZIP."
            } else {
                "Files inside a ZIP cannot be deleted directly."
            });
            return;
        }
        let Some(source) = document.source.clone() else {
            return;
        };
        let path = document.path.clone();
        if self.settings.confirm_delete || document.dirty || document.metadata_dirty {
            let text = wide(&format!(
                "{}\n\n{}",
                tr(self.lang(), Text::ConfirmDelete),
                display_path(&path)
            ));
            let caption = wide(tr(self.lang(), Text::AppTitle));
            if unsafe {
                MessageBoxW(
                    Some(self.hwnd),
                    PCWSTR(text.as_ptr()),
                    PCWSTR(caption.as_ptr()),
                    MB_YESNO
                        | MB_ICONQUESTION
                        | windows::Win32::UI::WindowsAndMessaging::MB_DEFBUTTON2,
                )
            }
            .0 != 6
            {
                return;
            }
        }
        self.cancel_wheel_navigation();
        self.file_busy = self.file_service.submit(FileTask::Delete(path, source));
        if self.file_busy {
            self.update_status(Some(if self.lang() == Language::Spanish {
                "Enviando a la Papelera…"
            } else {
                "Moving to the Recycle Bin…"
            }));
        }
    }

    pub(super) fn accept_file_result(&mut self, result: FileResult) {
        self.file_busy = false;
        if self.resize_started.is_some() {
            self.resize_finished = Some(Instant::now());
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
        let mut success = true;
        let mut notice: Option<String> = None;
        match result {
            FileResult::Models(result) => {
                match result {
                    Err(error) => self.show_error(&error),
                    Ok(()) => self.update_status(Some(if self.lang() == Language::Spanish {
                        "Modelos instalados y verificados"
                    } else {
                        "Models installed and verified"
                    })),
                }
                return;
            }
            FileResult::Saved {
                id,
                revision,
                result,
            } => match result {
                Ok(document) => {
                    if self
                        .document
                        .as_ref()
                        .is_some_and(|current| current.id == id && current.revision == revision)
                    {
                        self.generation = self.generation.wrapping_add(1);
                        self.loader.invalidate(self.generation);
                        self.catalog_loader.invalidate(self.generation);
                        self.view_pending = false;
                        self.view_key = None;
                        self.requested_page = 0;
                        if self.resize_finished.is_some() {
                            let (w, h) = document.view_dimensions();
                            self.center = (w as f32 / 2., h as f32 / 2.);
                            self.zoom_mode = ZoomMode::Fit;
                            self.crop_selection = None;
                        }
                        self.active_path = Some(document.path.clone());
                        self.catalog = FolderCatalog::default();
                        self.catalog_stamp = None;
                        self.active_archive = None;
                        self.archive_cursor = None;
                        self.cache.clear();
                        self.cache_bytes = 0;
                        self.catalog_loader.submit(
                            self.generation,
                            document.path.clone(),
                            self.hwnd,
                        );
                        self.folder_watcher
                            .watch(document.path.parent().map(Path::to_path_buf));
                        self.document = Some(*document);
                        self.set_animation_timer();
                        self.retain_active_archive_session();
                        self.refresh_restart_registration();
                        self.invalidate_image();
                        self.update_title();
                        self.schedule_view();
                    }
                }
                Err(error) => {
                    success = false;
                    self.show_error(&error);
                }
            },
            FileResult::Exported { path, result } => match result {
                Ok(()) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let saved = self.lang().pick("Copia guardada:", "Copy saved:");
                    notice = Some(format!("{saved} {name}"));
                }
                Err(error) => {
                    success = false;
                    self.show_error(&error);
                }
            },
            FileResult::Renamed { id, path, result } => match result {
                Ok(()) => {
                    if let Some(document) = &mut self.document
                        && document.id == id
                    {
                        let old = document.path.clone();
                        document.relocate_source(path.clone());
                        self.active_path = Some(path.clone());
                        self.generation = self.generation.wrapping_add(1);
                        self.loader.invalidate(self.generation);
                        self.catalog_loader.invalidate(self.generation);
                        self.view_key = None;
                        self.view_pending = false;
                        self.active_archive = None;
                        self.archive_cursor = None;
                        self.gallery.rename(&old, &path);
                        self.library.rename(&old, &path);
                        self.keep_catalog_order = self.catalog.rename(&old, &path);
                        if self.keep_catalog_order {
                            self.catalog_stamp = folder_modified(&path);
                        } else {
                            self.catalog = FolderCatalog::default();
                            self.catalog_stamp = None;
                            self.catalog_loader
                                .submit(self.generation, path.clone(), self.hwnd);
                        }
                        self.refresh_restart_registration();
                        if let Some(edit) = self.pending_properties.take() {
                            self.finish_properties(edit);
                        }
                        self.schedule_view();
                        self.update_title();
                    }
                }
                Err(error) => {
                    success = false;
                    self.pending_properties = None;
                    self.show_error(&error);
                }
            },
            FileResult::Done { result, message } => match result {
                Ok(()) => notice = Some(self.lang().pick(message.0, message.1).into()),
                Err(error) => {
                    success = false;
                    self.show_error(&error);
                }
            },
            FileResult::Relocated {
                gone,
                folder,
                result,
            } => {
                notice = Some(self.accept_relocated(&gone, folder.as_deref()));
                if let Err(error) = result {
                    success = false;
                    self.show_error(&error);
                }
            }
            FileResult::Tagged { path, tags, result } => {
                match self.accept_tagged(path, tags, result) {
                    Ok(message) => notice = Some(message),
                    Err(error) => {
                        success = false;
                        self.show_error(&error);
                    }
                }
            }
            FileResult::Text(result) => match self.accept_text(result) {
                Ok(message) => notice = Some(message),
                Err(error) => {
                    success = false;
                    self.show_error(&error);
                }
            },
            FileResult::Copied(result) => match result.and_then(|image| image.publish(self.hwnd)) {
                Ok(()) => {}
                Err(error) => {
                    success = false;
                    self.show_error(&error);
                }
            },
            FileResult::Histogram {
                id,
                revision,
                result,
            } => {
                let target = self.histogram_target.take();
                if target.is_none_or(|window| {
                    window == self.histogram_window && unsafe { IsWindow(Some(window)) }.as_bool()
                }) && self.pending_action.is_none()
                    && self
                        .document
                        .as_ref()
                        .is_some_and(|doc| doc.id == id && doc.revision == revision)
                {
                    match result {
                        Ok(histogram) => {
                            self.update_status(None);
                            if let Some(window) = target {
                                crate::platform::image_tools::replace_histogram(window, histogram);
                            } else {
                                self.histogram_window =
                                    crate::platform::image_tools::show_histogram(
                                        self.hwnd,
                                        self.lang(),
                                        self.settings.is_dark(),
                                        histogram,
                                    );
                            }
                        }
                        Err(error) => self.show_error(&error),
                    }
                }
            }
            FileResult::Edited {
                id,
                revision,
                result,
            } => {
                let canvas = std::mem::take(&mut self.canvas_edit_dialog);
                let notify_canvas = !canvas.0.is_null()
                    && canvas == self.canvas_window
                    && unsafe { IsWindow(Some(canvas)) }.as_bool();
                let mut canvas_size = None;
                if (canvas.0.is_null() || notify_canvas)
                    && self
                        .document
                        .as_ref()
                        .is_some_and(|doc| doc.id == id && doc.revision == revision)
                {
                    match result {
                        Ok(document) => {
                            let (width, height) = document.view_dimensions();
                            if notify_canvas {
                                self.canvas_last_revision = Some(document.revision);
                                canvas_size = Some((width, height));
                            }
                            self.center = (width as f32 / 2.0, height as f32 / 2.0);
                            self.zoom_mode = ZoomMode::Fit;
                            self.crop_selection = None;
                            self.requested_page = document.frame_index;
                            self.document = Some(*document);
                            self.update_title();
                            self.invalidate_image();
                            self.request_view();
                        }
                        Err(error) => {
                            success = false;
                            self.show_error(&error);
                        }
                    }
                }
                if notify_canvas {
                    crate::platform::image_tools::canvas_result(canvas, canvas_size, false);
                }
            }
            FileResult::Deleted { path, result } => match result {
                Ok(true) => {
                    if self.current_path() != Some(path.as_path()) || self.loading_path.is_some() {
                        self.update_status(None);
                        return;
                    }
                    self.drop_open_files(&[path]);
                }
                Ok(false) => {
                    success = false;
                }
                Err(error) => {
                    success = false;
                    self.show_error(&error);
                }
            },
        }
        self.update_status(notice.as_deref());
        if success {
            if let Some(action) = self.pending_action.take() {
                self.request_leave(action);
            }
        } else {
            if matches!(
                self.pending_action.take(),
                Some(PendingAction::AcceptRemoteResult)
            ) {
                self.discard_pending_remote_result();
            }
        }
    }

    /// Closes the open image after its file is gone, along with others, and
    /// continues with the next one of the list.
    pub(super) fn drop_open_files(&mut self, gone: &[PathBuf]) {
        if let Some(path) = self.current_path().map(Path::to_path_buf) {
            self.catalog.update_index(&path);
        }
        let position = self.catalog.index.unwrap_or(0);
        let index = position
            - self.catalog.files[..position]
                .iter()
                .filter(|path| gone.contains(path))
                .count();
        self.catalog.remove_all(gone);
        self.close_canvas();
        self.document = None;
        self.open_fallback = None;
        self.bitmaps.clear();
        self.fast_preview = None;
        self.fast_preview_bitmap = None;
        self.fast_preview_ack_pending = false;
        self.fast_preview_started = None;
        self.final_preview_started = None;
        self.final_preview_generation = None;
        self.loading_path = None;
        self.active_path = None;
        updater::register_restart(None, None);
        for path in gone {
            self.failed_paths.remove(path);
        }
        self.cache.clear();
        self.cache_bytes = 0;
        self.generation = self.generation.wrapping_add(1);
        self.loader.invalidate(self.generation);
        self.catalog_loader.invalidate(self.generation);
        self.view_pending = false;
        self.view_key = None;
        self.load_started = None;
        self.set_animation_timer();
        if self.catalog.files.is_empty() {
            // The filter only left files that are gone.
            self.library.filter = Filter::None;
            self.catalog.set_filter(None, None);
        }
        if self.pending_action.is_none() && !self.catalog.files.is_empty() {
            let next = self.catalog.files[index.min(self.catalog.files.len() - 1)].clone();
            self.start_load(next);
        } else {
            self.update_title();
            self.invalidate_image();
        }
    }

    pub(super) fn set_wallpaper(&mut self, mode: crate::platform::wallpaper::WallpaperMode) {
        if self.file_busy || !self.shows_images() {
            return;
        }
        let Some(document) = self.document.as_ref().map(ImageDocument::export_snapshot) else {
            return;
        };
        Settings::set_wallpaper_mode(mode);
        self.file_busy = self
            .file_service
            .submit(FileTask::Wallpaper { document, mode });
        if self.file_busy {
            let message = self.lang().pick(
                "Cambiando el fondo de pantalla…",
                "Changing the desktop background…",
            );
            self.update_status(Some(message));
        }
    }

    pub(super) fn copy_path(&self) {
        if let Some(path) = self.current_path() {
            copy_text(self.hwnd, &self.display_file_location(path));
        }
    }

    pub(super) fn copy_image(&mut self) {
        if self.file_busy {
            return;
        }
        if let Some(document) = &self.document {
            self.file_busy = self
                .file_service
                .submit(FileTask::Copy(document.export_snapshot()));
            if self.file_busy {
                self.update_status(Some(if self.lang() == Language::Spanish {
                    "Preparando el portapapeles…"
                } else {
                    "Preparing clipboard…"
                }));
            }
        }
    }

    pub(super) fn open_folder(&self) {
        let Some(current) = self.current_path() else {
            return;
        };
        let path = self
            .active_archive_member(current)
            .map(|(archive, _)| archive.source_path())
            .unwrap_or(current);
        // Explorer does not understand the prefix of canonical paths.
        let argument = format!("/select,\"{}\"", display_path(path));
        let argument = wide(&argument);
        unsafe {
            ShellExecuteW(
                Some(self.hwnd),
                w!("open"),
                w!("explorer.exe"),
                PCWSTR(argument.as_ptr()),
                None,
                SW_SHOWNORMAL,
            );
        }
    }
}

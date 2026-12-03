use super::*;

fn remote_command_needs_original(id: usize) -> bool {
    matches!(
        id,
        cmd::COPY
            | cmd::SAVE_AS
            | cmd::CONVERT_IMAGE
            | cmd::UNDO
            | cmd::REDO
            | cmd::CROP
            | cmd::CANVAS_SIZE
            | cmd::RESIZE
            | cmd::DELETE
            | cmd::ROTATE_LEFT
            | cmd::ROTATE_RIGHT
            | cmd::FLIP_H
            | cmd::FLIP_V
            | cmd::RELOAD
    )
}

impl AppState {
    pub(super) unsafe fn rebuild_menu(&mut self) {
        if let Ok(menu) = ThemedMenu::new(
            self.hwnd,
            self.lang(),
            self.settings.is_dark(),
            self.settings.always_on_top,
            self.auto_advance,
            self.settings.auto_advance_ms,
            self.update_available.is_some(),
        ) {
            self.menu = Some(menu);
            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
        }
    }

    pub(super) fn show_menu(&mut self, index: usize, layout: &ChromeLayout) {
        let Some(item) = layout.menu_items.iter().find(|item| item.index == index) else {
            return;
        };
        let mut anchor = POINT {
            x: item.rect.left.round() as i32,
            y: item.rect.bottom.round() as i32,
        };
        unsafe {
            if matches!(index, 4 | 6)
                && self
                    .menu
                    .as_ref()
                    .is_some_and(ThemedMenu::startup_or_capture_changed)
            {
                self.rebuild_menu();
            }
            let _ = ClientToScreen(self.hwnd, &mut anchor);
            if let Some(menu) = &self.menu {
                if index == 6 {
                    menu.show_all(self.hwnd, anchor.x, anchor.y);
                } else {
                    menu.show_category(self.hwnd, index, anchor.x, anchor.y);
                }
            }
        }
    }

    pub(super) fn handle_command(&mut self, id: usize) {
        if self.remote_preview_only && remote_command_needs_original(id) {
            if let Some(index) = self
                .current_path()
                .and_then(|path| self.remote_catalog.as_ref()?.index_of(path))
            {
                self.pending_remote_command = Some((index, id));
                if let Some(original) = self
                    .remote_catalog
                    .as_ref()
                    .and_then(|catalog| catalog.original_path(index))
                {
                    self.update_status(Some("Cargando la imagen original antes de editar…"));
                    self.start_remote_image_download(original, index, false);
                }
                return;
            }
        } else if matches!(id, cmd::NEXT | cmd::PREVIOUS) {
            self.pending_remote_command = None;
        }
        match id {
            cmd::OPEN => self.open_dialog(),
            cmd::SAVE_AS => {
                self.save_as_dialog();
            }
            cmd::CONVERT_IMAGE => self.convert_dialog(),
            cmd::ALWAYS_ON_TOP => {
                self.settings.always_on_top = !self.settings.always_on_top;
                self.settings.save();
                let insert_after = if self.settings.always_on_top {
                    HWND_TOPMOST
                } else {
                    HWND_NOTOPMOST
                };
                unsafe {
                    let _ = SetWindowPos(
                        self.hwnd,
                        Some(insert_after),
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                    self.rebuild_menu();
                }
            }
            cmd::CAPTURE_TOGGLE => self.toggle_capture(),
            cmd::VIEWER_STARTUP => {
                match Settings::set_viewer_startup(!Settings::viewer_starts_with_windows()) {
                    Ok(()) => unsafe { self.rebuild_menu() },
                    Err(error) => self.show_error(&error),
                }
            }
            cmd::CAPTURE_HOTKEY => self.change_capture_hotkey(),
            cmd::CAPTURE_STARTUP => self.toggle_capture_startup(),
            cmd::CAPTURE_FREEZE => {
                CaptureSettings::toggle_freeze_captures();
                unsafe { self.rebuild_menu() };
            }
            cmd::UPDATE => self.begin_update_install(),
            cmd::CHECK_UPDATE => self.begin_update_check(true),
            cmd::EXIT => self.request_leave(PendingAction::Exit),
            cmd::UNDO => self.edit(|doc| {
                doc.undo();
            }),
            cmd::REDO => self.edit(|doc| {
                doc.redo();
            }),
            cmd::COPY => self.copy_image(),
            cmd::COPY_URL => self.open_remote_link(),
            cmd::CROP => self.crop(),
            cmd::HISTOGRAM => self.open_histogram(),
            cmd::CANVAS_SIZE => self.open_size_tool(crate::platform::image_tools::SizeTool::Canvas),
            cmd::RESIZE => self.open_size_tool(crate::platform::image_tools::SizeTool::Resize),
            cmd::DELETE => self.delete_current(),
            cmd::ROTATE_LEFT => self.edit(ImageDocument::rotate_left),
            cmd::ROTATE_RIGHT => self.edit(ImageDocument::rotate_right),
            cmd::FLIP_H => self.edit(ImageDocument::flip_horizontal),
            cmd::FLIP_V => self.edit(ImageDocument::flip_vertical),
            cmd::PREVIOUS => self.navigate(-1),
            cmd::NEXT => self.navigate(1),
            cmd::ACTUAL => self.set_zoom(ZoomMode::Actual),
            cmd::FIT => self.set_zoom(ZoomMode::Fit),
            cmd::FIT_WIDTH => self.set_zoom(ZoomMode::FitWidth),
            cmd::FULLSCREEN => self.toggle_fullscreen(),
            cmd::SLIDESHOW => self.toggle_slideshow(),
            cmd::AUTO_ADVANCE => self.toggle_auto_advance(),
            cmd::AUTO_INTERVAL_100_MS => self.set_auto_advance_interval(100),
            cmd::AUTO_INTERVAL_250_MS => self.set_auto_advance_interval(250),
            cmd::AUTO_INTERVAL_500_MS => self.set_auto_advance_interval(500),
            cmd::AUTO_INTERVAL_750_MS => self.set_auto_advance_interval(750),
            cmd::AUTO_INTERVAL_1000_MS => self.set_auto_advance_interval(1_000),
            cmd::AUTO_INTERVAL_2000_MS => self.set_auto_advance_interval(2_000),
            cmd::AUTO_INTERVAL_3000_MS => self.set_auto_advance_interval(3_000),
            cmd::AUTO_INTERVAL_5000_MS => self.set_auto_advance_interval(5_000),
            cmd::PAUSE_ANIMATION => {
                if self.video().is_some() {
                    self.video_pause();
                } else {
                    self.animation_playing = !self.animation_playing;
                    self.set_animation_timer();
                    self.update_status(None);
                }
            }
            cmd::RELOAD => {
                if let Some(path) = self.current_path().map(Path::to_path_buf) {
                    self.cache.clear();
                    self.cache_bytes = 0;
                    self.request_leave(PendingAction::Load(path));
                }
            }
            cmd::INFO => self.info(),
            cmd::OPEN_FOLDER => self.open_folder(),
            cmd::COPY_PATH => self.copy_path(),
            cmd::PREVIOUS_FRAME => self.change_frame(-1),
            cmd::NEXT_FRAME => self.change_frame(1),
            cmd::LANGUAGE => {
                self.settings.language = self.settings.language.toggle();
                self.settings.save();
                unsafe {
                    self.rebuild_menu();
                }
                self.update_title();
                self.update_status(None);
            }
            cmd::THEME => {
                self.settings.cycle_theme();
                unsafe {
                    self.apply_theme();
                    self.rebuild_menu();
                }
            }
            cmd::ABOUT => {
                let about = format!(
                    "KGen View {}\n\nVisor nativo para Windows\nRust + WIC + Direct2D\nLicencia MIT\n\nSin telemetría. KGen busca actualizaciones al abrirse y permite comprobarlas en Opciones. En copias portables, el botón abre la descarga de GitHub. Los enlaces e imágenes remotos se consultan mediante conexiones HTTPS.",
                    env!("CARGO_PKG_VERSION")
                );
                let text = wide(&about);
                let caption = wide("KGen View");
                unsafe {
                    MessageBoxW(
                        Some(self.hwnd),
                        PCWSTR(text.as_ptr()),
                        PCWSTR(caption.as_ptr()),
                        MB_OK | MB_ICONINFORMATION,
                    );
                }
            }
            _ => {}
        }
    }

    fn toggle_capture(&mut self) {
        if CaptureSettings::load().enabled {
            CaptureSettings::set_enabled(false);
            crate::platform::screenshot::stop_background();
            unsafe {
                self.rebuild_menu();
            }
            return;
        }

        CaptureSettings::set_enabled(true);
        match crate::platform::screenshot::start_background() {
            Ok(()) => unsafe {
                self.rebuild_menu();
            },
            Err(error) => {
                CaptureSettings::set_enabled(false);
                self.show_capture_error(&error);
            }
        }
    }

    fn change_capture_hotkey(&mut self) {
        let spanish = self.lang() == Language::Spanish;
        let current = CaptureSettings::load().hotkey;
        let selected = crate::platform::screenshot::choose_hotkey(self.hwnd, current, spanish);
        let selected = match selected {
            Ok(Some(value)) => value,
            Ok(None) => return,
            Err(error) => {
                self.show_capture_error(&error);
                return;
            }
        };
        let preferences = CaptureSettings::load();
        if selected == preferences.hotkey {
            return;
        }

        if preferences.enabled {
            crate::platform::screenshot::stop_background();
        }
        CaptureSettings::set_hotkey(selected);
        if preferences.enabled
            && let Err(error) = crate::platform::screenshot::start_background()
        {
            CaptureSettings::set_hotkey(preferences.hotkey);
            let _ = crate::platform::screenshot::start_background();
            self.show_capture_error(&error);
            return;
        }
        unsafe {
            self.rebuild_menu();
        }
    }

    fn toggle_capture_startup(&mut self) {
        let preferences = CaptureSettings::load();
        if !preferences.enabled {
            let text = if self.lang() == Language::Spanish {
                "Activa primero la captura rectangular para iniciar KGen con Windows."
            } else {
                "Enable rectangular capture first to start KGen with Windows."
            };
            let text = wide(text);
            unsafe {
                let _ = MessageBoxW(
                    Some(self.hwnd),
                    PCWSTR(text.as_ptr()),
                    w!("KGen View"),
                    MB_OK | MB_ICONINFORMATION,
                );
            }
            return;
        }
        CaptureSettings::set_start_with_windows(!preferences.start_with_windows);
        unsafe {
            self.rebuild_menu();
        }
    }

    fn show_capture_error(&self, error: &str) {
        let error = wide(error);
        unsafe {
            let _ = MessageBoxW(
                Some(self.hwnd),
                PCWSTR(error.as_ptr()),
                w!("KGen View"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}

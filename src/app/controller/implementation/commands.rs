use super::culling::Destination;
use super::*;
use crate::platform::{menu::ViewerMenu, wallpaper::WallpaperMode};
use crate::{
    pdf::PageColors,
    settings::ViewMemory,
    ui::{color_text::ColorFormat, pdf::Button},
};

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
            | cmd::ADJUST
            | cmd::READ_TEXT
            | cmd::DELETE
            | cmd::ROTATE_LEFT
            | cmd::ROTATE_RIGHT
            | cmd::FLIP_H
            | cmd::FLIP_V
            | cmd::RELOAD
            | cmd::WALLPAPER..=cmd::WALLPAPER_CENTER
    )
}

impl AppState {
    pub(super) fn build_menu(&self, index: usize, anchor: RECT) -> Result<ThemedMenu, WinError> {
        ThemedMenu::new(
            self.hwnd,
            self.lang(),
            self.settings.is_dark(),
            self.settings.beta_icons,
            self.settings.always_on_top,
            self.auto_advance,
            self.settings.auto_advance_ms,
            self.update_available.is_some(),
            self.pdf.is_some(),
            self.document
                .as_ref()
                .is_some_and(|doc| doc.frame_count() > 1),
            self.viewer_menu(),
            index,
            anchor,
        )
    }

    fn viewer_menu(&self) -> ViewerMenu {
        ViewerMenu {
            recent: self.history.recent(),
            gallery: self.gallery.open,
            filmstrip: self.settings.filmstrip,
            comparing: self.compare.is_some(),
            curtain: self.compare_curtain,
            filter: match self.library.filter {
                Filter::None => cmd::FILTER_NONE,
                Filter::Stars(stars) => cmd::FILTER_NONE + usize::from(stars),
                Filter::Keyword(_) => cmd::FILTER_KEYWORD,
                Filter::Marked(Some(Mark::Keep)) => cmd::FILTER_KEPT,
                Filter::Marked(Some(Mark::Discard)) => cmd::FILTER_DISCARDED,
                Filter::Marked(None) => cmd::FILTER_UNMARKED,
                Filter::Duplicates => cmd::FIND_DUPLICATES,
            },
            order: self.catalog_loader.order(),
            slideshow_ms: self.settings.slideshow_ms,
            comic_spread: self.comic.spread(),
            comic_right_to_left: self.comic.right_to_left(),
            searching: self.library.finder.is_running(),
            kept: self.marked_files(Mark::Keep).len(),
            discarded: self.marked_files(Mark::Discard).len(),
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
                    self.update_status(Some(tr(self.lang(), Text::RemotePreviewBeforeEdit)));
                    self.start_remote_image_download(original, index, false);
                }
                return;
            }
        } else if matches!(id, cmd::NEXT | cmd::PREVIOUS) {
            self.pending_remote_command = None;
        }
        if matches!(
            id,
            cmd::SAVE_AS | cmd::COPY | cmd::CONVERT_IMAGE | cmd::WALLPAPER..=cmd::WALLPAPER_CENTER
        ) {
            // What leaves the viewer is what the screen shows.
            self.apply_adjust();
        }
        match id {
            cmd::OPEN => self.open_dialog(),
            cmd::SAVE_AS => {
                self.save_as_dialog();
            }
            cmd::PDF_SEARCH => self.pdf_search(),
            cmd::PDF_COPY_TEXT => self.pdf_copy_text(),
            cmd::PDF_EDIT_FORM => self.pdf_next_field(true),
            cmd::PDF_SINGLE_PAGE => self.pdf_set_facing(false, false),
            cmd::PDF_DOUBLE_PAGE => self.pdf_toggle_facing(),
            cmd::PDF_COVER => self.pdf_toggle_cover(),
            cmd::PDF_GOTO_PAGE => self.pdf_edit_page(),
            cmd::PDF_BOOKMARKS => self.pdf_toggle_tab(Button::Outline),
            cmd::PDF_THUMBNAILS => self.pdf_toggle_tab(Button::Pages),
            cmd::PDF_COPY_IMAGE => self.pdf_copy_page_image(),
            cmd::PDF_SAVE_IMAGE => self.pdf_save_page_image(),
            cmd::PDF_EXTRACT => self.pdf_extract(),
            cmd::PDF_BACK => self.pdf_history(false),
            cmd::PDF_FORWARD => self.pdf_history(true),
            cmd::PDF_COLORS_FIRST..=cmd::PDF_COLORS_LAST => {
                self.pdf_set_colors(PageColors::ALL[id - cmd::PDF_COLORS_FIRST]);
            }
            cmd::PDF_HIGHLIGHT => self.pdf_highlight(),
            cmd::PDF_UNHIGHLIGHT => self.pdf_unhighlight(),
            cmd::PDF_SELECT_ALL => self.pdf_select_all(),
            cmd::PDF_ZOOM_FIRST..=cmd::PDF_ZOOM_LAST => {
                self.pdf_set_zoom(cmd::PDF_ZOOMS[id - cmd::PDF_ZOOM_FIRST]);
            }
            cmd::PDF_OPTION_FIRST..=cmd::PDF_OPTION_LAST => {
                self.pdf_choose_option(id - cmd::PDF_OPTION_FIRST);
            }
            cmd::PDF_PRINT => self.pdf_print(),
            cmd::PDF_ROTATE_LEFT => self.pdf_rotate(-1),
            cmd::PDF_ROTATE_RIGHT => self.pdf_rotate(1),
            cmd::CONVERT_IMAGE => self.convert_dialog(),
            cmd::BETA_ICONS => {
                self.settings.beta_icons = !self.settings.beta_icons;
                self.settings.save();
                unsafe {
                    let _ = InvalidateRect(Some(self.hwnd), None, false);
                }
            }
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
                }
            }
            cmd::CAPTURE_TOGGLE => self.toggle_capture(),
            cmd::VIEWER_STARTUP => {
                if let Err(error) =
                    Settings::set_viewer_startup(!Settings::viewer_starts_with_windows())
                {
                    self.show_error(&error);
                }
            }
            cmd::CAPTURE_FOLDER => {
                if let Err(error) = crate::platform::screenshot::Folder::Captures.choose(self.hwnd)
                {
                    self.show_capture_error(&error.to_string());
                }
            }
            cmd::CAPTURE_HOTKEY => self.change_capture_hotkey(),
            cmd::MUSIC_ONLY | cmd::MUSIC_CORNER => {
                if id == cmd::MUSIC_ONLY {
                    Settings::set_music_only(!Settings::music_only());
                } else {
                    Settings::set_music_corner(!Settings::music_corner());
                }
                if let Err(error) = crate::platform::music::refresh() {
                    self.show_error(&error);
                }
            }
            cmd::MUSIC_OVERLAY => {
                if let Err(error) = crate::platform::music::toggle() {
                    self.show_error(&error);
                }
            }
            cmd::RECORD_SCREEN => {
                if let Err(error) = crate::platform::screenshot::open_recorder() {
                    self.show_capture_error(&error);
                }
            }
            cmd::RECORD_SETTINGS => {
                if let Err(error) = crate::platform::image_tools::edit_recording_settings(
                    self.hwnd,
                    self.lang(),
                    self.settings.is_dark(),
                ) {
                    self.show_capture_error(&error);
                }
            }
            cmd::DEFAULT_APPS => {
                let result = unsafe {
                    ShellExecuteW(
                        Some(self.hwnd),
                        w!("open"),
                        w!("ms-settings:defaultapps?registeredAppUser=KGen%20View"),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    )
                };
                if result.0 as isize <= 32 {
                    self.show_error("No se pudo abrir la configuración de aplicaciones predeterminadas de Windows.");
                }
            }
            cmd::CAPTURE_STARTUP => self.toggle_capture_startup(),
            cmd::CAPTURE_FREEZE => {
                CaptureSettings::toggle_freeze_captures();
            }
            cmd::UPDATE => self.begin_update_install(),
            cmd::CHECK_UPDATE => self.begin_update_check(true),
            cmd::EXIT => self.request_leave(PendingAction::Exit),
            cmd::UNDO if self.pdf_is_active() => self.pdf_undo(),
            cmd::UNDO => self.edit(|doc| {
                doc.undo();
            }),
            cmd::REDO => self.edit(|doc| {
                doc.redo();
            }),
            cmd::COPY if self.pdf_is_active() => self.pdf_copy_text(),
            cmd::COPY => self.copy_image(),
            cmd::COPY_URL => self.open_remote_link(),
            cmd::CROP => self.crop(),
            cmd::ADJUST => self.open_adjust(),
            cmd::READ_TEXT => self.start_picker(Picker::Text),
            cmd::HISTOGRAM => self.open_histogram(),
            cmd::CANVAS_SIZE => self.open_size_tool(crate::platform::image_tools::SizeTool::Canvas),
            cmd::RESIZE => self.open_size_tool(crate::platform::image_tools::SizeTool::Resize),
            cmd::DELETE => self.delete_current(),
            cmd::ROTATE_LEFT if self.pdf_is_active() => self.pdf_rotate(-1),
            cmd::ROTATE_RIGHT if self.pdf_is_active() => self.pdf_rotate(1),
            cmd::ROTATE_LEFT => self.edit(ImageDocument::rotate_left),
            cmd::ROTATE_RIGHT => self.edit(ImageDocument::rotate_right),
            cmd::FLIP_H => self.edit(ImageDocument::flip_horizontal),
            cmd::FLIP_V => self.edit(ImageDocument::flip_vertical),
            cmd::PREVIOUS => self.navigate(-1),
            cmd::NEXT => self.navigate(1),
            cmd::ACTUAL if self.pdf_is_active() => {
                self.pdf_set_zoom_mode(super::pdf::PdfZoomMode::Actual)
            }
            cmd::FIT if self.pdf_is_active() => {
                self.pdf_set_zoom_mode(super::pdf::PdfZoomMode::FitPage)
            }
            cmd::FIT_WIDTH if self.pdf_is_active() => {
                self.pdf_set_zoom_mode(super::pdf::PdfZoomMode::FitWidth)
            }
            cmd::ACTUAL => self.set_zoom(ZoomMode::Actual),
            cmd::FIT => self.set_zoom(ZoomMode::Fit),
            cmd::FIT_WIDTH => self.set_zoom(ZoomMode::FitWidth),
            cmd::STRIP_METADATA => Settings::set_strip_metadata(!Settings::strip_metadata()),
            cmd::RENAME => self.rename_dialog(),
            cmd::WALLPAPER => self.set_wallpaper(Settings::wallpaper_mode()),
            cmd::WALLPAPER_FILL => self.set_wallpaper(WallpaperMode::Fill),
            cmd::WALLPAPER_FIT => self.set_wallpaper(WallpaperMode::Fit),
            cmd::WALLPAPER_CENTER => self.set_wallpaper(WallpaperMode::Center),
            cmd::RATE_NONE..=cmd::RATE_FIVE => self.rate((id - cmd::RATE_NONE) as u8),
            cmd::KEYWORDS => self.edit_keywords(),
            cmd::FILTER_NONE => self.set_filter(Filter::None),
            cmd::FILTER_ONE..=cmd::FILTER_FIVE => {
                self.set_filter(Filter::Stars((id - cmd::FILTER_NONE) as u8));
            }
            cmd::FILTER_KEYWORD => self.filter_by_keyword(),
            cmd::FILTER_KEPT => self.set_filter(Filter::Marked(Some(Mark::Keep))),
            cmd::FILTER_DISCARDED => self.set_filter(Filter::Marked(Some(Mark::Discard))),
            cmd::FILTER_UNMARKED => self.set_filter(Filter::Marked(None)),
            cmd::MARK_KEEP => self.mark_image(Some(Mark::Keep)),
            cmd::MARK_DISCARD => self.mark_image(Some(Mark::Discard)),
            cmd::MARK_NONE => self.mark_image(None),
            cmd::MOVE_KEPT => self.finish_culling(Mark::Keep, Destination::Folder),
            cmd::MOVE_DISCARDED => self.finish_culling(Mark::Discard, Destination::Folder),
            cmd::RECYCLE_DISCARDED => {
                self.finish_culling(Mark::Discard, Destination::RecycleBin);
            }
            cmd::CLEAR_MARKS => self.clear_marks(),
            cmd::FIND_DUPLICATES => self.find_duplicates(),
            cmd::DISCARD_COPIES => self.discard_copies(),
            cmd::RECENT_FIRST..=cmd::RECENT_LAST => self.open_recent(id - cmd::RECENT_FIRST),
            cmd::CLEAR_RECENT => self.history.forget_recent(None),
            cmd::PICK_COLOR => self.start_picker(Picker::Color),
            cmd::COLOR_FORMAT..=cmd::COLOR_FORMAT_LAST => {
                self.set_color_format(ColorFormat::ALL[id - cmd::COLOR_FORMAT]);
            }
            cmd::COMIC_SPREAD if self.shows_images() => self.toggle_spread(),
            cmd::COMIC_RIGHT_TO_LEFT if self.shows_images() => self.toggle_right_to_left(),
            cmd::SLIDES_FADE => Settings::set_slideshow_fade(!Settings::slideshow_fade()),
            cmd::SLIDES_RANDOM => {
                Settings::set_slideshow_random(!Settings::slideshow_random());
                self.prepare_slides();
            }
            cmd::SLIDES_SUBFOLDERS => {
                Settings::set_slideshow_subfolders(!Settings::slideshow_subfolders());
                self.prepare_slides();
            }
            cmd::SLIDES_INTERVAL..=cmd::SLIDES_INTERVAL_LAST => {
                self.set_slideshow_interval(cmd::SLIDES_SECONDS[id - cmd::SLIDES_INTERVAL] * 1000);
            }
            cmd::SORT_EXPLORER..=cmd::SORT_RANDOM => {
                let descending = self.catalog_loader.order().descending;
                self.sort_folder(SortKey::ALL[id - cmd::SORT_EXPLORER], descending);
            }
            cmd::SORT_DESCENDING => {
                let order = self.catalog_loader.order();
                self.sort_folder(order.key, !order.descending);
            }
            cmd::LOUPE => {
                if !self.close_loupe() {
                    self.open_loupe(false);
                }
            }
            cmd::FORGET_VIEW..=cmd::REMEMBER_SESSION_VIEW => {
                self.set_view_memory(ViewMemory::ALL[id - cmd::FORGET_VIEW]);
            }
            cmd::COMPARE if self.shows_images() => self.toggle_compare(),
            cmd::COMPARE_FILE => self.compare_with_file(),
            cmd::COMPARE_CURTAIN if self.shows_images() => self.toggle_curtain(),
            cmd::GALLERY => self.toggle_gallery(),
            cmd::FILMSTRIP => self.toggle_filmstrip(),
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
            cmd::INFO if self.pdf_is_active() => self.pdf_toggle_tab(Button::Info),
            cmd::INFO => self.info(),
            cmd::OPEN_FOLDER => self.open_folder(),
            cmd::COPY_PATH => self.copy_path(),
            cmd::PREVIOUS_FRAME if self.pdf_is_active() => self.pdf_navigate_page(-1),
            cmd::NEXT_FRAME if self.pdf_is_active() => self.pdf_navigate_page(1),
            cmd::PREVIOUS_FRAME => self.change_frame(-1),
            cmd::NEXT_FRAME => self.change_frame(1),
            cmd::LANGUAGE => {
                self.settings.language = self.settings.language.toggle();
                self.settings.save();
                self.update_title();
                self.update_status(None);
            }
            cmd::THEME => {
                self.settings.cycle_theme();
                unsafe {
                    self.apply_theme();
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
            return;
        }

        CaptureSettings::set_enabled(true);
        if let Err(error) = crate::platform::screenshot::start_background() {
            CaptureSettings::set_enabled(false);
            self.show_capture_error(&error);
        }
    }

    fn change_capture_hotkey(&mut self) {
        let current = CaptureSettings::load().hotkey;
        let selected = crate::platform::image_tools::choose_hotkey(
            self.hwnd,
            current,
            self.lang(),
            self.settings.is_dark(),
        );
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
        }
    }

    fn toggle_capture_startup(&mut self) {
        let preferences = CaptureSettings::load();
        if !preferences.enabled {
            let text = if self.lang() == Language::Spanish {
                "Activa primero la captura y grabación de pantalla para iniciar KGen con Windows."
            } else {
                "Enable screen capture and recording first to start KGen with Windows."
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

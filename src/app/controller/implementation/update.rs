use super::*;
use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, MB_YESNO, SW_RESTORE};

impl AppState {
    pub(super) fn begin_update_check(&mut self, manual: bool) {
        if self.update_download_busy
            || self.install_on_exit.is_some()
            || matches!(self.pending_action, Some(PendingAction::Install(_)))
        {
            return;
        }
        if manual {
            self.update_status(Some(tr(self.lang(), Text::CheckingUpdate)));
        }
        if let Some(check) = &mut self.update_check {
            if manual && *check == UpdateCheck::Automatic {
                *check = UpdateCheck::Manual;
            }
            return;
        }
        if !manual
            && self
                .update_last_check
                .is_some_and(|last| last.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.update_last_check = Some(Instant::now());
        match updater::start_check(self.hwnd, self.alive.clone(), self.update_events.clone()) {
            Ok(()) => {
                self.update_check = Some(if manual {
                    UpdateCheck::Manual
                } else {
                    UpdateCheck::Automatic
                })
            }
            Err(error) => {
                self.schedule_update_retry();
                if manual {
                    self.update_status(None);
                    self.show_error(&error);
                } else {
                    eprintln!("KGen View update check: {error}");
                }
            }
        }
    }

    /// Without a connection every attempt waits twice as long as the last one.
    fn schedule_update_retry(&mut self) {
        let delay = self.update_retry_ms;
        self.update_retry_ms = delay.saturating_mul(2).min(UPDATE_CHECK_INTERVAL_MS);
        self.schedule_update_check(delay);
    }

    fn schedule_update_check(&self, interval_ms: u32) {
        if unsafe { SetTimer(Some(self.hwnd), TIMER_UPDATE_CHECK, interval_ms, None) } == 0 {
            eprintln!("KGen View could not schedule the next update check.");
        }
    }

    pub(super) fn accept_update_event(&mut self) {
        let Some(event) = self.update_events.take() else {
            return;
        };
        match event {
            UpdateEvent::CheckComplete(result) => {
                let intent = self.update_check.take().unwrap_or(UpdateCheck::Automatic);
                self.update_last_check = Some(Instant::now());
                if intent != UpdateCheck::Automatic {
                    self.update_status(None);
                }
                match result {
                    Ok(update) => {
                        self.update_retry_ms = UPDATE_CHECK_RETRY_MS;
                        self.schedule_update_check(UPDATE_CHECK_INTERVAL_MS);
                        let changed = self
                            .update_available
                            .as_ref()
                            .map(|previous| &previous.release_url)
                            != update.as_ref().map(|current| &current.release_url);
                        self.update_available = update;
                        if changed {
                            self.layout_video_panel();
                            if self.update_available.is_some() {
                                self.reveal_video_panel();
                            }
                            let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
                        }
                        if intent == UpdateCheck::Install && self.update_available.is_some() {
                            self.begin_update_install();
                        } else if intent != UpdateCheck::Automatic {
                            self.show_update_result();
                        }
                    }
                    Err(error) => {
                        self.schedule_update_retry();
                        if intent == UpdateCheck::Install && self.update_available.is_some() {
                            self.begin_update_install();
                        } else if intent != UpdateCheck::Automatic {
                            let message = if self.lang() == Language::Spanish {
                                "No se pudieron comprobar las actualizaciones."
                            } else {
                                "Could not check for updates."
                            };
                            self.show_error(&format!("{message}\n\n{error}"));
                        } else {
                            eprintln!("KGen View update check: {error}");
                        }
                    }
                }
            }
            UpdateEvent::DownloadComplete(result) => {
                self.update_download_busy = false;
                self.update_status(None);
                match result {
                    Ok(Some(installer)) => {
                        // The changes were saved or given up before the download.
                        if self.file_busy || self.pdf.as_ref().is_some_and(|view| view.saving) {
                            self.request_leave(PendingAction::Install(installer));
                        } else {
                            self.install_after_close(installer);
                        }
                    }
                    Ok(None) => self.show_after_update(),
                    Err(error) => {
                        self.show_after_update();
                        self.schedule_update_retry();
                        self.show_error(&error);
                    }
                }
            }
        }
    }

    /// The card brings the window back, unless something ended it by force.
    fn show_after_update(&self) {
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    fn show_update_result(&mut self) {
        let spanish = self.lang() == Language::Spanish;
        let (text, buttons) = if let Some(update) = &self.update_available {
            let version = update.display_version();
            let question = match (spanish, updater::is_installed_copy()) {
                (true, true) => "¿Descargar e instalar ahora?",
                (true, false) => "¿Abrir la página de descarga?",
                (false, true) => "Download and install now?",
                (false, false) => "Open the download page?",
            };
            (format!("KGen View {version}\n\n{question}"), MB_YESNO)
        } else {
            let text = if spanish {
                "KGen View está actualizado."
            } else {
                "KGen View is up to date."
            };
            (text.to_owned(), MB_OK)
        };
        let text = wide(&text);
        let reply = unsafe {
            MessageBoxW(
                Some(self.hwnd),
                PCWSTR(text.as_ptr()),
                w!("KGen View"),
                buttons | MB_ICONINFORMATION,
            )
        };
        if reply.0 == 6 {
            self.begin_update_install();
        }
    }

    pub(super) fn install_after_close(&mut self, installer: updater::VerifiedInstaller) {
        let path = self.current_path();
        let member = path
            .and_then(|path| self.active_archive_member(path))
            .map(|(archive, member)| (archive.source_path(), member));
        let install = match installer.reopen(path, member) {
            Ok(install) => install,
            Err(error) => {
                self.show_error(&error);
                return;
            }
        };
        self.install_on_exit = Some(install);
        self.update_status(Some(tr(self.lang(), Text::InstallingUpdate)));
        self.perform_action(PendingAction::Close);
    }

    pub(super) fn begin_update_install(&mut self) {
        if self.update_download_busy
            || self.install_on_exit.is_some()
            || matches!(self.pending_action, Some(PendingAction::Install(_)))
        {
            return;
        }
        let Some(update) = self.update_available.clone() else {
            return;
        };
        if self.update_check.is_some() {
            self.update_check = Some(UpdateCheck::Install);
            self.update_status(Some(tr(self.lang(), Text::CheckingUpdate)));
            return;
        }
        if !updater::is_installed_copy() {
            let url = wide(&update.release_url);
            let result = unsafe {
                ShellExecuteW(
                    None,
                    w!("open"),
                    PCWSTR(url.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                )
            };
            if result.0 as isize <= 32 {
                self.show_error("No se pudo abrir la página de descargas de GitHub.");
            }
            return;
        }
        // The download hides the window, so the changes come first.
        self.request_leave(PendingAction::DownloadUpdate);
    }

    pub(super) fn download_update(&mut self) {
        let Some(update) = self.update_available.clone() else {
            return;
        };
        self.update_download_busy = true;
        let message = format!(
            "{} {}",
            tr(self.lang(), Text::DownloadingUpdate),
            update.display_version(),
        );
        self.update_status(Some(&message));
        if let Err(error) = updater::start_download(
            self.hwnd,
            self.alive.clone(),
            self.update_events.clone(),
            update,
            self.lang(),
        ) {
            self.update_download_busy = false;
            self.update_status(None);
            self.show_error(&error);
        }
    }
}

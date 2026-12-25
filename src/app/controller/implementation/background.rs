//! Menu commands that wait for another process or for a disk. The window stays usable meanwhile.

use std::sync::{Mutex, PoisonError, mpsc};

use super::*;
use crate::{platform::screenshot, settings::CaptureHotkey};

/// The capture process starts and stops one command at a time.
static CAPTURE_WORK: Mutex<()> = Mutex::new(());

pub(in super::super) enum BackgroundResult {
    CaptureFailed(String),
    /// A recent file was looked for on its disk, which can be far away.
    Recent {
        request: u64,
        generation: u64,
        path: String,
        found: bool,
    },
}

pub(in super::super) struct Background {
    sender: mpsc::Sender<BackgroundResult>,
    results: mpsc::Receiver<BackgroundResult>,
    /// Only the last recent file that was chosen opens.
    recent: u64,
}

impl Background {
    pub(super) fn new() -> Self {
        let (sender, results) = mpsc::channel();
        Self {
            sender,
            results,
            recent: 0,
        }
    }

    fn run(
        &self,
        hwnd: HWND,
        job: impl FnOnce() -> Option<BackgroundResult> + Send + 'static,
    ) -> Result<(), String> {
        let sender = self.sender.clone();
        let address = hwnd.0 as usize;
        std::thread::Builder::new()
            .name("kgen-menu-work".into())
            .spawn(move || {
                if let Some(result) = job()
                    && sender.send(result).is_ok()
                {
                    let hwnd = HWND(address as *mut c_void);
                    let _ = unsafe {
                        PostMessageW(Some(hwnd), WM_BACKGROUND_DONE, WPARAM(0), LPARAM(0))
                    };
                }
            })
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// Lets the capture process finish starting or stopping before the program ends.
pub(super) fn finish_capture_work() {
    drop(CAPTURE_WORK.lock().unwrap_or_else(PoisonError::into_inner));
}

/// Leaves the capture process as the saved preferences say.
fn apply_capture() -> Result<(), String> {
    if !CaptureSettings::load().enabled {
        screenshot::stop_background();
        return Ok(());
    }
    screenshot::start_background().inspect_err(|_| CaptureSettings::set_enabled(false))
}

/// Starts the capture process again with `hotkey`, or with `previous` when it is taken.
fn apply_hotkey(hotkey: CaptureHotkey, previous: CaptureHotkey) -> Result<(), String> {
    screenshot::stop_background();
    CaptureSettings::set_hotkey(hotkey);
    screenshot::start_background().inspect_err(|_| {
        CaptureSettings::set_hotkey(previous);
        let _ = screenshot::start_background();
    })
}

impl AppState {
    fn capture_work(&self, job: impl FnOnce() -> Result<(), String> + Send + 'static) {
        let started = self.background.run(self.hwnd, move || {
            let _turn = CAPTURE_WORK.lock().unwrap_or_else(PoisonError::into_inner);
            job().err().map(BackgroundResult::CaptureFailed)
        });
        if let Err(error) = started {
            self.show_capture_error(&error);
        }
    }

    pub(super) fn toggle_capture(&mut self) {
        // The menu already shows the new state the next time it opens.
        CaptureSettings::set_enabled(!CaptureSettings::load().enabled);
        self.capture_work(apply_capture);
    }

    pub(super) fn restart_capture(&self, hotkey: CaptureHotkey, previous: CaptureHotkey) {
        self.capture_work(move || apply_hotkey(hotkey, previous));
    }

    pub(super) fn open_recorder(&self) {
        self.capture_work(screenshot::open_recorder);
    }

    /// Looks for the file before opening it. A disk of the network can take many seconds.
    pub(super) fn open_recent(&mut self, index: usize) {
        let Some(path) = self.history.recent().into_iter().nth(index) else {
            return;
        };
        self.background.recent += 1;
        let (request, generation) = (self.background.recent, self.generation);
        let started = self.background.run(self.hwnd, move || {
            let found = Path::new(&path).is_file();
            Some(BackgroundResult::Recent {
                request,
                generation,
                path,
                found,
            })
        });
        if let Err(error) = started {
            self.show_error(&error);
        }
    }

    pub(super) fn accept_background_results(&mut self) {
        while let Ok(result) = self.background.results.try_recv() {
            match result {
                BackgroundResult::CaptureFailed(error) => self.show_capture_error(&error),
                BackgroundResult::Recent {
                    request,
                    generation,
                    path,
                    found,
                } => {
                    // Something else was opened while the disk answered.
                    if request != self.background.recent || generation != self.generation {
                        continue;
                    }
                    if found {
                        self.open_file(path.into());
                        continue;
                    }
                    self.history.forget_recent(Some(&path));
                    let message = self
                        .lang()
                        .pick("El archivo ya no está en", "The file is no longer in");
                    self.update_status(Some(&format!("{message} {path}")));
                }
            }
        }
    }
}

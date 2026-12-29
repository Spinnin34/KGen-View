//! Connects the recording bar, the recorder and the resident process. The host
//! only owns this small state; a video uses its own threads while it lasts.
use std::{cell::RefCell, fs, path::Path, time::Instant};

use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT},
    Graphics::{
        Dwm::DwmFlush,
        Gdi::{
            GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
            MONITORINFO, MonitorFromPoint, MonitorFromRect,
        },
    },
    System::SystemInformation::GetSystemTime,
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::{GetCursorPos, KillTimer, MSG, SetForegroundWindow, SetTimer},
    },
};

use crate::{
    i18n::Language,
    platform::{
        image_tools, recording,
        recording::{Recording, Target},
        sounds,
    },
    settings::{RecordingSettings, Settings},
    ui::{
        recording::{Action, RecorderBar, RegionFrame, Status},
        screenshot::ToolbarResources,
    },
};

use super::{Folder, notify, show_error, unique_path};

pub(super) const TIMER: usize = 0x4b4c;
const ANIMATION_MS: u32 = 15;
const CLOCK_MS: u32 = 250;

struct Active {
    id: usize,
    recording: Recording,
    since: Instant,
    _frame: Option<RegionFrame>,
}

#[derive(Default)]
pub(super) struct Recorder {
    host: HWND,
    bar: Option<RecorderBar>,
    timer_ms: u32,
    active: Option<Active>,
    /// Stopped recordings whose file is still being completed.
    closing: Vec<(usize, Recording)>,
    settings: HWND,
    last_id: usize,
}

thread_local! {
    // The window procedure must reach it when Windows ends the session.
    static RECORDER: RefCell<Recorder> = RefCell::default();
}

pub(super) fn with<T>(work: impl FnOnce(&mut Recorder) -> T) -> Option<T> {
    RECORDER.with(|recorder| recorder.try_borrow_mut().ok().map(|mut it| work(&mut it)))
}

struct Monitor {
    handle: HMONITOR,
    bounds: RECT,
    work: RECT,
    dpi: u32,
}

fn describe(handle: HMONITOR) -> Result<Monitor, String> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(handle, &mut info) }.as_bool() {
        return Err("Windows no informó del tamaño de la pantalla.".into());
    }
    let (mut dpi, mut vertical) = (96, 96);
    let _ = unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut dpi, &mut vertical) };
    Ok(Monitor {
        handle,
        bounds: info.rcMonitor,
        work: info.rcWork,
        dpi,
    })
}

fn pointer_monitor() -> Result<Monitor, String> {
    let mut point = POINT::default();
    let _ = unsafe { GetCursorPos(&mut point) };
    describe(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY) })
}

impl Recorder {
    pub(super) fn attach(&mut self, host: HWND) {
        self.host = host;
    }

    /// Shows the bar ready to record.
    pub(super) fn open(&mut self, resources: &mut ToolbarResources) {
        if self.active.is_some() || self.bar.as_ref().is_some_and(|bar| !bar.is_leaving()) {
            return;
        }
        let result = pointer_monitor().and_then(|monitor| self.show_bar(&monitor, resources));
        if let Err(error) = result {
            show_error(&error);
        }
    }

    fn show_bar(
        &mut self,
        monitor: &Monitor,
        resources: &mut ToolbarResources,
    ) -> Result<(), String> {
        let spanish = Settings::saved_language() == Language::Spanish;
        let bar = RecorderBar::new(
            self.host,
            monitor.work,
            monitor.dpi,
            spanish,
            self.status(),
            resources,
        )
        .map_err(|error| format!("No se pudo mostrar la barra de grabación: {error}"))?;
        self.bar = Some(bar);
        self.schedule();
        Ok(())
    }

    fn status(&self) -> Status {
        let settings = RecordingSettings::load();
        Status {
            recording_since: self.active.as_ref().map(|active| active.since),
            microphone: settings.microphone && !settings.gif,
            microphone_available: self
                .active
                .as_ref()
                .is_none_or(|active| active.recording.microphone_available()),
            system_audio: settings.system_audio && !settings.gif,
        }
    }

    /// A drawing failure only removes the bar, never the recording.
    fn update_bar(&mut self, change: impl FnOnce(&mut RecorderBar) -> windows::core::Result<bool>) {
        let keep = self.bar.as_mut().is_none_or(|bar| {
            change(bar).unwrap_or_else(|error| {
                eprintln!("KGen View could not update the recording bar: {error}");
                false
            })
        });
        if !keep {
            self.bar = None;
        }
        self.schedule();
    }

    fn refresh(&mut self) {
        let status = self.status();
        self.update_bar(|bar| bar.set_status(status).map(|()| true));
    }

    /// Runs the timer only as fast as the bar needs it, and not at all when idle.
    fn schedule(&mut self) {
        let interval = match &self.bar {
            Some(bar) if bar.animating() => ANIMATION_MS,
            Some(_) if self.active.is_some() => CLOCK_MS,
            _ => 0,
        };
        if interval == self.timer_ms {
            return;
        }
        self.timer_ms = interval;
        unsafe {
            if interval == 0 {
                let _ = KillTimer(Some(self.host), TIMER);
            } else {
                SetTimer(Some(self.host), TIMER, interval, None);
            }
        }
    }

    pub(super) fn tick(&mut self) {
        if self.active.is_some() && self.timer_ms == CLOCK_MS {
            self.refresh();
        }
        self.update_bar(RecorderBar::tick);
    }

    /// The shortcut: starts at once, or stops.
    pub(super) fn toggle(&mut self, resources: &mut ToolbarResources) {
        if self.active.is_some() {
            self.stop();
        } else {
            self.start(None, resources);
        }
    }

    pub(super) fn start(&mut self, region: Option<RECT>, resources: &mut ToolbarResources) {
        if let Err(error) = self.try_start(region, resources) {
            self.bar = None;
            self.schedule();
            show_error(&error);
        }
    }

    fn try_start(
        &mut self,
        region: Option<RECT>,
        resources: &mut ToolbarResources,
    ) -> Result<(), String> {
        if self.active.is_some() {
            return Ok(());
        }
        self.close_settings();
        let monitor = match &region {
            Some(area) => describe(unsafe { MonitorFromRect(area, MONITOR_DEFAULTTONEAREST) })?,
            None => pointer_monitor()?,
        };
        let directory = Folder::Recordings.path()?;
        fs::create_dir_all(&directory)
            .map_err(|error| format!("No se pudo crear {}: {error}", directory.display()))?;
        let now = unsafe { GetSystemTime() };
        let settings = RecordingSettings::load();
        let path = unique_path(&directory, "Grabación", settings.extension(), now);
        self.last_id = self.last_id.wrapping_add(1);
        let id = self.last_id;
        let target = Target {
            monitor: monitor.handle,
            region,
        };
        let recording = Recording::start(target, settings, path, self.host, id)?;
        let frame = region.and_then(|_| {
            let area = recording::recorded_area(monitor.bounds, region);
            RegionFrame::new(self.host, area, resources).ok()
        });
        self.active = Some(Active {
            id,
            recording,
            since: Instant::now(),
            _frame: frame,
        });
        // The video does not depend on the bar.
        if self.bar.as_ref().is_some_and(|bar| !bar.is_leaving()) {
            self.refresh();
        } else if let Err(error) = self.show_bar(&monitor, resources) {
            eprintln!("{error}");
        }
        Ok(())
    }

    pub(super) fn stop(&mut self) {
        let Some(active) = self.active.take() else {
            return;
        };
        active.recording.stop();
        self.closing.push((active.id, active.recording));
        self.leave();
    }

    fn leave(&mut self) {
        if let Some(bar) = &mut self.bar {
            bar.leave();
        }
        self.schedule();
    }

    /// Returns true when the user wants to select a region.
    pub(super) fn input(
        &mut self,
        message: u32,
        position: LPARAM,
        resources: &mut ToolbarResources,
    ) -> bool {
        let mut action = None;
        self.update_bar(|bar| {
            action = bar.input(message, position)?;
            Ok(true)
        });
        let Some(action) = action else {
            return false;
        };
        let settings = RecordingSettings::load();
        match action {
            Action::Toggle => self.toggle(resources),
            // GIF files have no sound to change.
            Action::Microphone | Action::SystemAudio if settings.gif => {}
            Action::Microphone => {
                RecordingSettings::set_microphone(!settings.microphone);
                if let Some(active) = &self.active {
                    active.recording.set_microphone(!settings.microphone);
                }
                self.refresh();
            }
            Action::SystemAudio => {
                RecordingSettings::set_system_audio(!settings.system_audio);
                if let Some(active) = &self.active {
                    active.recording.set_system_audio(!settings.system_audio);
                }
                self.refresh();
            }
            Action::Region => {
                self.close_settings();
                self.bar = None;
                self.schedule();
                return true;
            }
            Action::Settings => self.show_settings(),
            Action::Exit => {
                self.close_settings();
                self.leave();
            }
        }
        false
    }

    fn show_settings(&mut self) {
        if self.settings.0.is_null() {
            let settings = Settings::load();
            self.settings = image_tools::show_recording_settings(
                self.host,
                settings.language,
                settings.is_dark(),
            );
        }
        if !self.settings.0.is_null() {
            let _ = unsafe { SetForegroundWindow(self.settings) };
        }
    }

    fn close_settings(&mut self) {
        image_tools::close_tool(std::mem::take(&mut self.settings));
    }

    pub(super) fn settings_window(&self) -> HWND {
        self.settings
    }

    pub(super) fn settings_closed(&mut self, window: HWND) {
        if self.settings == window {
            self.settings = HWND::default();
        }
        self.refresh();
    }

    /// A worker finished. It also happens without a stop request after an error.
    pub(super) fn finished(&mut self, message: &MSG) {
        let id = message.wParam.0;
        if let Some(active) = self.active.take_if(|active| active.id == id) {
            self.closing.push((id, active.recording));
            self.leave();
        }
        if let Some(index) = self.closing.iter().position(|(closing, _)| *closing == id) {
            report(self.closing.swap_remove(index).1);
        }
    }

    /// Completes every file before the process ends.
    pub(super) fn shut_down(&mut self) {
        self.stop();
        self.close_settings();
        self.bar = None;
        self.schedule();
        for (_, recording) in self.closing.drain(..) {
            if let Err(error) = recording.finish() {
                eprintln!("{error}");
            }
        }
    }
}

fn report(recording: Recording) {
    match recording.finish() {
        Ok(path) => {
            sounds::play(sounds::Sound::Capture);
            let spanish = Settings::saved_language() == Language::Spanish;
            // The notification service can be slow to answer.
            let notice = std::thread::Builder::new()
                .name("recording-notice".into())
                .spawn(move || notify_recording(spanish, &path));
            if let Err(error) = notice {
                eprintln!("KGen View could not notify the recording: {error}");
            }
        }
        Err(error) => show_error(&error),
    }
}

fn notify_recording(spanish: bool, path: &Path) {
    let title = if spanish {
        "Grabación guardada"
    } else {
        "Recording saved"
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // A click on the notification opens the video.
    notify(title, &name, &file_url(path));
}

pub(super) fn file_url(path: &Path) -> String {
    let mut url = String::from("file:///");
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'\\' => url.push('/'),
            b'/' | b':' | b'-' | b'_' | b'.' | b'~' => url.push(char::from(byte)),
            _ if byte.is_ascii_alphanumeric() => url.push(char::from(byte)),
            _ => url.push_str(&format!("%{byte:02X}")),
        }
    }
    url
}

/// Lets the live desktop show again before the first frame of the video.
pub(super) fn settle_desktop() {
    let _ = unsafe { DwmFlush() };
}

#[test]
fn notification_links_escape_names_with_spaces_and_accents() {
    assert_eq!(
        file_url(Path::new("C:\\Vídeos & más\\a b.mp4")),
        "file:///C:/V%C3%ADdeos%20%26%20m%C3%A1s/a%20b.mp4"
    );
}

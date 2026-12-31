use super::*;
use crate::settings::WindowPlace;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetSystemMetrics, IsWindowVisible, SM_CYCAPTION, SW_HIDE, SW_SHOWDEFAULT,
    SW_SHOWMAXIMIZED, SW_SHOWMINIMIZED, WPF_RESTORETOMAXIMIZED,
};
mod wndproc;
use wndproc::window_proc;

pub fn run() -> Result<(), WinError> {
    open(None)
}

/// Opens an empty window that an assistant controls, in a thread of its own.
pub(crate) fn run_for_assistant(inbox: crate::mcp::viewer::Inbox) -> Result<(), WinError> {
    open(Some(inbox))
}

fn open(assistant: Option<crate::mcp::viewer::Inbox>) -> Result<(), WinError> {
    let assisted = assistant.is_some();
    let _com_apartment = ComApartment::initialize()?;
    let launch_window = unsafe { GetForegroundWindow() };
    let module = unsafe { GetModuleHandleW(None)? };
    let instance = HINSTANCE(module.0);
    // Win32 encodes integer resource identifiers in the low word of a pointer.
    #[allow(clippy::manual_dangling_ptr)]
    let icon = unsafe {
        LoadIconW(Some(instance), PCWSTR(1usize as *const u16))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))?
    };
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW)? };
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: windows::Win32::UI::WindowsAndMessaging::CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(window_proc),
        hInstance: instance,
        hIcon: icon,
        hIconSm: icon,
        hCursor: cursor,
        lpszClassName: VIEWER_WINDOW_CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        // An assistant can open the window again after the user closes it.
        let error = WinError::from_thread();
        if error.code() != windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
            return Err(error);
        }
    }
    let settings = Settings::load();
    let capture_enabled = !assisted && CaptureSettings::load().enabled;
    let (remote_url, paths) = if assisted {
        (None, Vec::new())
    } else {
        (command_line_remote_url(), command_line_paths())
    };
    let restored = (!assisted).then(restored_archive_member).flatten();
    let initial_archive_selection = restored.or_else(|| {
        paths
            .first()
            .and_then(|path| resolve_explorer_archive_selection(path, launch_window))
    });
    let opening_pdf = initial_archive_selection.is_none()
        && paths
            .first()
            .is_some_and(|path| MediaKind::of(path) == MediaKind::Pdf);
    let fits_window = Settings::fits_window();
    let place = (!fits_window)
        .then(Settings::window_place)
        .flatten()
        .map(|place| place.apart_from(&open_windows()));
    // Creating it there gives the window the scale of the right monitor.
    let (left, top, width, height) = place
        .map_or((CW_USEDEFAULT, CW_USEDEFAULT, 760, 620), |place| {
            (place.left, place.top, place.width, place.height)
        });
    let fit_on_startup = !opening_pdf
        && fits_window
        && (remote_url.is_some() || initial_archive_selection.is_some() || !paths.is_empty());
    let always_on_top = settings.always_on_top;
    let raw_state = Box::into_raw(Box::new(AppState::new(settings)?));
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            VIEWER_WINDOW_CLASS,
            w!("KGen View"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            left,
            top,
            width,
            height,
            None,
            None,
            Some(instance),
            Some(raw_state.cast()),
        )
    };
    let hwnd = match hwnd {
        Ok(value) => value,
        Err(error) => {
            unsafe {
                drop(Box::from_raw(raw_state));
            }
            return Err(error);
        }
    };
    unsafe {
        if always_on_top {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        let state = state_mut(hwnd);
        state.catalog_loader.prefer_explorer_window(launch_window);
        state.startup_window_pending = fit_on_startup
            && SetTimer(
                Some(hwnd),
                TIMER_STARTUP_WINDOW,
                STARTUP_WINDOW_DELAY_MS,
                None,
            ) != 0;
        if SetTimer(
            Some(hwnd),
            TIMER_UPDATE_CHECK,
            UPDATE_CHECK_INTERVAL_MS,
            None,
        ) == 0
        {
            eprintln!("KGen View could not start the periodic update check timer.");
        }
        if let Some(place) = place {
            // Unlike the creation, this also brings back a window that would be
            // on a monitor that is no longer there.
            let _ = SetWindowPlacement(hwnd, &place.to_placement());
        }
        if place.is_some_and(|place| place.maximized) {
            let _ = ShowWindow(hwnd, SW_SHOWMAXIMIZED);
        } else if !state.startup_window_pending && (!opening_pdf || !fits_window) {
            show_main_window(hwnd);
        }
    }
    updater::register_restart(
        paths.first().map(PathBuf::as_path),
        initial_archive_selection.as_ref().map(|selection| {
            (
                selection.archive_path.as_path(),
                selection.member_name.as_str(),
            )
        }),
    );
    if let Some(inbox) = assistant {
        unsafe {
            // The first call of a process uses the state of its creator, which hides servers.
            let maximized = place.is_some_and(|place| place.maximized);
            let _ = ShowWindow(
                hwnd,
                if maximized {
                    SW_SHOWMAXIMIZED
                } else {
                    SW_SHOWNORMAL
                },
            );
            let _ = SetForegroundWindow(hwnd);
        }
        inbox.opened(hwnd);
        unsafe { state_mut(hwnd).assistant = Some(Assistant::new(inbox)) };
    }
    if let Some(selection) = initial_archive_selection {
        let state = unsafe { state_mut(hwnd) };
        state.note_opened(&selection.archive_path);
        state.start_load_archive_member(selection.archive_path, selection.member_name);
    } else if let Some(path) = paths.first() {
        let state = unsafe { state_mut(hwnd) };
        state.note_opened(path);
        state.start_load(path.clone());
    } else if let Some(url) = remote_url {
        unsafe {
            state_mut(hwnd).begin_remote_open(url);
        }
    }
    unsafe {
        let state = state_mut(hwnd);
        if state.startup_window_pending && state.load_started.is_some() {
            // Initialize Direct2D while the worker decodes the opening image.
            let _ = state.ensure_target();
        }
        state.begin_update_check(false);
    }
    if !assisted {
        // Starting other processes must not delay the first image.
        let starter = std::thread::Builder::new()
            .name("kgen-companions".into())
            .spawn(|| {
                crate::platform::whats_new::show_after_update();
                if Settings::music_overlay()
                    && let Err(error) = crate::platform::music::start()
                {
                    eprintln!("KGen View could not start the music overlay: {error}");
                }
            });
        if let Err(error) = starter {
            eprintln!("KGen View could not start the companion windows: {error}");
        }
    }
    if capture_enabled {
        // Starting the resident process can take seconds on a busy PC. The window
        // must stay usable meanwhile.
        let starter = std::thread::Builder::new()
            .name("capture-start".into())
            .spawn(|| {
                if let Err(error) = crate::platform::screenshot::start_background() {
                    fatal_error(&error);
                }
            });
        if let Err(error) = starter {
            eprintln!("KGen View could not start the capture process: {error}");
        }
    }
    if paths.len() > 1
        && let Ok(executable) = std::env::current_exe()
    {
        for path in paths.iter().skip(1) {
            let _ = std::process::Command::new(&executable).arg(path).spawn();
        }
    }
    let mut message = MSG::default();
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.as_bool() {
        let (tools, conversion) = unsafe {
            let state = &*raw_state;
            (
                [
                    state.histogram_window,
                    state.canvas_window,
                    state.adjust_window,
                    state.resize_window,
                    state.properties_window,
                ],
                state.conversion_window,
            )
        };
        if crate::platform::conversion_dialog::tool_message(conversion, &message)
            || tools
                .into_iter()
                .any(|window| crate::platform::image_tools::tool_message(window, &message))
        {
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    let mut state = unsafe { Box::from_raw(raw_state) };
    let install = state.install_on_exit.take();
    drop(state);
    if assisted {
        // Without a window there is nothing to open again after an update.
        updater::forget_restart();
    }
    if let Some(install) = install {
        match install.launch() {
            // The installer needs the program closed.
            Ok(_) if assisted => std::process::exit(0),
            Ok(_) => {}
            Err(error) => fatal_error(&error),
        }
    }
    Ok(())
}

fn show_main_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWDEFAULT);
        let _ = UpdateWindow(hwnd);
    }
}

impl WindowPlace {
    fn to_placement(self) -> WINDOWPLACEMENT {
        WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            showCmd: SW_HIDE.0 as u32,
            rcNormalPosition: RECT {
                left: self.left,
                top: self.top,
                right: self.left + self.width,
                bottom: self.top + self.height,
            },
            ..Default::default()
        }
    }

    fn of(hwnd: HWND) -> Option<Self> {
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        unsafe { GetWindowPlacement(hwnd, &mut placement) }.ok()?;
        let area = placement.rcNormalPosition;
        let minimized = placement.showCmd == SW_SHOWMINIMIZED.0 as u32;
        Some(Self {
            left: area.left,
            top: area.top,
            width: area.right - area.left,
            height: area.bottom - area.top,
            maximized: placement.showCmd == SW_SHOWMAXIMIZED.0 as u32
                || (minimized && placement.flags.contains(WPF_RESTORETOMAXIMIZED)),
        })
    }

    /// Moves down a step for each window that is already there, so that a new
    /// one does not hide it.
    fn apart_from(mut self, others: &[Self]) -> Self {
        let step = unsafe { GetSystemMetrics(SM_CYCAPTION) }.max(16);
        for _ in others {
            if self.maximized
                || !others
                    .iter()
                    .any(|other| (other.left, other.top) == (self.left, self.top))
            {
                break;
            }
            self.left += step;
            self.top += step;
        }
        self
    }
}

/// Where the other viewers are.
fn open_windows() -> Vec<WindowPlace> {
    let mut places = Vec::new();
    let mut previous = None;
    while let Ok(window) =
        unsafe { FindWindowExW(None, previous, VIEWER_WINDOW_CLASS, PCWSTR::null()) }
    {
        if unsafe { IsWindowVisible(window) }.as_bool() {
            places.extend(WindowPlace::of(window));
        }
        previous = Some(window);
    }
    places
}

impl AppState {
    /// Notes the size and the place for the next window. The full screen notes
    /// them before it starts.
    pub(super) fn remember_window(&self) {
        if !self.fullscreen
            && !self.video_is_mini()
            && !Settings::fits_window()
            && let Some(place) = WindowPlace::of(self.hwnd)
        {
            Settings::set_window_place(place);
        }
    }

    pub(super) fn set_fits_window(&self, fits: bool) {
        Settings::set_fits_window(fits);
        self.remember_window();
    }

    pub(super) fn present_startup_window(&mut self) {
        if std::mem::take(&mut self.startup_window_pending) {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_STARTUP_WINDOW);
            }
            show_main_window(self.hwnd);
        }
    }
}

struct ComApartment;

impl ComApartment {
    pub(super) fn initialize() -> Result<Self, WinError> {
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub fn fatal_error(message: &str) {
    let message = wide(message);
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            w!("KGen View"),
            MB_OK | MB_ICONERROR,
        );
    }
}

impl Drop for AppState {
    fn drop(&mut self) {
        self.alive.store(false, Ordering::Release);
        super::background::finish_capture_work();
        self.remember_view();
        self.remember_pdf_place();
        self.history.save();
        self.cancel_remote_open_request();
        if let Some(catalog) = &self.remote_catalog {
            catalog.cancel();
        }
        self.stop_slides();
        self.gallery.shutdown();
        self.aux.shutdown();
        self.library.shutdown();
        self.file_service.shutdown();
        self.pdf_service.shutdown();
        self.loader.shutdown();
        self.catalog_loader.shutdown();
        self.folder_watcher.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_window_does_not_hide_the_open_ones() {
        let place = WindowPlace {
            left: 100,
            top: 80,
            width: 900,
            height: 700,
            maximized: false,
        };
        assert_eq!(place.apart_from(&[]), place);
        let second = place.apart_from(&[place]);
        assert!(second.left > place.left && second.top > place.top);
        assert_eq!((second.width, second.height), (900, 700));
        let third = place.apart_from(&[second, place]);
        assert!(third.left > second.left);
        let maximized = WindowPlace {
            maximized: true,
            ..place
        };
        assert_eq!(maximized.apart_from(&[place]), maximized);
    }
}

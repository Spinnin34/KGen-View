use super::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWDEFAULT;
mod wndproc;
use wndproc::window_proc;

pub fn run() -> Result<(), WinError> {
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
        return Err(WinError::empty());
    }
    let settings = Settings::load();
    let capture_enabled = CaptureSettings::load().enabled;
    let remote_url = command_line_remote_url();
    let paths = command_line_paths();
    let initial_archive_selection = restored_archive_member().or_else(|| {
        paths
            .first()
            .and_then(|path| resolve_explorer_archive_selection(path, launch_window))
    });
    let opening_pdf = initial_archive_selection.is_none()
        && paths
            .first()
            .is_some_and(|path| MediaKind::of(path) == MediaKind::Pdf);
    let fit_on_startup = !opening_pdf
        && settings.auto_resize
        && (remote_url.is_some() || initial_archive_selection.is_some() || !paths.is_empty());
    let always_on_top = settings.always_on_top;
    let raw_state = Box::into_raw(Box::new(AppState::new(settings)?));
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            VIEWER_WINDOW_CLASS,
            w!("KGen View"),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            760,
            620,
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
        if !state.startup_window_pending && !opening_pdf {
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
    if std::env::args().any(|arg| arg == "--mcp") {
        unsafe {
            state_mut(hwnd).mcp_requests = Some(crate::mcp::start(hwnd.0 as isize));
        }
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
    if Settings::music_overlay()
        && let Err(error) = crate::platform::music::start()
    {
        eprintln!("KGen View could not start the music overlay: {error}");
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
    if let Some(install) = install
        && let Err(error) = install.launch()
    {
        fatal_error(&error);
    }
    Ok(())
}

fn show_main_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWDEFAULT);
        let _ = UpdateWindow(hwnd);
    }
}

impl AppState {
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

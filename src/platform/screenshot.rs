//! Optional, event-driven rectangular screen capture.

use std::{
    fs,
    io::Write,
    mem::size_of,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    sync::Mutex,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use windows::{
    Data::Xml::Dom::XmlDocument,
    UI::Notifications::{ToastNotification, ToastNotificationManager},
    Win32::{
        Foundation::{
            CloseHandle, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM,
            LRESULT, SYSTEMTIME, WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM,
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree},
            LibraryLoader::GetModuleHandleW,
            Recovery::{RESTART_NO_REBOOT, RegisterApplicationRestart},
            SystemInformation::GetSystemTime,
            Threading::{
                ABOVE_NORMAL_PRIORITY_CLASS, CreateMutexW, GetCurrentProcess,
                PROCESS_POWER_THROTTLING_CURRENT_VERSION, PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
                PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling, ReleaseMutex,
                SetPriorityClass, SetProcessInformation, SetProcessWorkingSetSize,
                WaitForSingleObject,
            },
            Time::SystemTimeToTzSpecificLocalTime,
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
        UI::{
            HiDpi::GetDpiForSystem,
            Input::KeyboardAndMouse::{
                HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN,
                RegisterHotKey, UnregisterHotKey,
            },
            Shell::{FOLDERID_Pictures, FOLDERID_Videos, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    i18n::Language,
    platform::{
        clipboard::PreparedImage, image_tools::WM_IMAGE_TOOL, recording::WM_RECORDING_FINISHED,
        tray,
    },
    settings::{CaptureHotkey, CaptureSettings, Settings},
    ui::{screenshot::ToolbarResources, video::WM_CAPTURE_TOOLBAR_INPUT},
};

mod hook;
mod shortcut;
pub use shortcut::run_shortcut_helper;
mod overlay;
mod pixels;
mod recorder;
use overlay::{CaptureSession, Completion};
use pixels::CapturePixels;

/// Runs an opt-in developer probe against a specific screen-capture backend.
pub(crate) fn benchmark_capture(backend: &str) -> Result<(), String> {
    pixels::benchmark_capture(backend)
}

/// Left, top, right and bottom of each screen, from left to right.
pub(crate) fn screens() -> Vec<[i32; 4]> {
    use windows::{
        Win32::{
            Foundation::{LPARAM, RECT},
            Graphics::Gdi::{EnumDisplayMonitors, HDC, HMONITOR},
        },
        core::BOOL,
    };
    unsafe extern "system" fn add(_: HMONITOR, _: HDC, area: *mut RECT, list: LPARAM) -> BOOL {
        // Windows gives back the list that `screens` keeps alive during the call.
        let (list, area) = unsafe { (&mut *(list.0 as *mut Vec<[i32; 4]>), *area) };
        list.push([area.left, area.top, area.right, area.bottom]);
        true.into()
    }
    let mut list: Vec<[i32; 4]> = Vec::new();
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add), LPARAM(&raw mut list as isize)) };
    list.sort_unstable();
    list
}

/// Width, height and BGRA pixels of a part of the desktop, or of every screen.
pub(crate) fn capture_screen(area: Option<[i32; 4]>) -> Result<(u32, u32, Vec<u8>), String> {
    let screens = screens();
    let desktop = screens
        .iter()
        .copied()
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })
        .ok_or("No hay ninguna pantalla disponible.")?;
    let [left, top, right, bottom] = area.unwrap_or(desktop);
    let rect = windows::Win32::Foundation::RECT {
        left: left.max(desktop[0]),
        top: top.max(desktop[1]),
        right: right.min(desktop[2]),
        bottom: bottom.min(desktop[3]),
    };
    if rect.left >= rect.right || rect.top >= rect.bottom {
        return Err("Esa parte queda fuera de las pantallas.".into());
    }
    let pixels = pixels::DesktopFrame::grab(rect, false)?.into_pixels(rect)?;
    Ok((pixels.width, pixels.height, pixels.bgra))
}

const HOST_CLASS: PCWSTR = w!("KGenView.CaptureHost");
const HOST_TITLE: PCWSTR = w!("KGen View Capture Background");
const HOST_MUTEX: PCWSTR = w!("Local\\KGenView.CaptureHost");
const LAUNCH_MUTEX: PCWSTR = w!("Local\\KGenView.CaptureLaunch");
const HOST_HOTKEY_ID: i32 = 0x4b47;
const BACKUP_HOTKEY_ID: i32 = 0x4b48;
const RECORD_HOTKEY_ID: i32 = 0x4b4a;
// WM_HOTKEY normally carries a nonzero virtual key in the high word.
// Mark protocol activations so they can open but never cancel a selection.
const SCREENCLIP_REQUEST: isize = -1;
const WM_CAPTURE_QUERY: u32 = WM_APP + 70;
const WM_CAPTURE_SAVED: u32 = WM_APP + 71;
const WM_CAPTURE_CANCEL: u32 = WM_APP + 74;
const WM_OPEN_RECORDER: u32 = WM_APP + 77;
const WM_OPEN_VIEWER: u32 = WM_APP + 73;
// A slow PC that is still signing in can need several seconds to load the host.
const HOST_START_TIMEOUT: Duration = Duration::from_secs(6);
// Bounds the pixels held by captures that are still being written to disk.
const MAX_PENDING_SAVES: usize = 3;
const HOST_RUN_ARGUMENT: &str = "--capture-background";
const APP_USER_MODEL_ID: &str = "KGen.View";
const CAPTURE_PREFIX: &str = "Captura";
const DESKTOP_SHADE_ALPHA: u8 = 120;

struct CaptureMutex(HANDLE);

impl CaptureMutex {
    fn acquire(name: PCWSTR, timeout_ms: u32) -> Result<Option<Self>, String> {
        let handle =
            unsafe { CreateMutexW(None, false, name) }.map_err(|error| error.to_string())?;
        let failure = match unsafe { WaitForSingleObject(handle, timeout_ms) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => return Ok(Some(Self(handle))),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(windows::core::Error::from_thread().to_string()),
        };
        let _ = unsafe { CloseHandle(handle) };
        failure
    }
}

impl Drop for CaptureMutex {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

/// The resident process waits for messages. Only startup polls for readiness.
pub fn start_background() -> Result<(), String> {
    if crate::platform::updater::is_installed_copy()
        && let Err(error) = CaptureSettings::repair_startup()
    {
        eprintln!("KGen View could not repair the start of the captures: {error}");
    }
    if find_host().is_some_and(|hwnd| host_message(hwnd, WM_CAPTURE_QUERY) == Some(1)) {
        return Ok(());
    }
    let _launch = CaptureMutex::acquire(LAUNCH_MUTEX, 2_500)?
        .ok_or("El proceso de capturas ya se está iniciando.")?;
    if !CaptureSettings::load().enabled {
        return Ok(());
    }
    let mut child = if find_host().is_none() {
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        Some(
            std::process::Command::new(executable)
                .arg(HOST_RUN_ARGUMENT)
                .arg("--quiet")
                .spawn()
                .map_err(|error| {
                    format!("No se pudo iniciar la captura en segundo plano: {error}")
                })?,
        )
    } else {
        None
    };
    let deadline = Instant::now() + HOST_START_TIMEOUT;
    while Instant::now() < deadline {
        if let Some(hwnd) = find_host() {
            if host_message(hwnd, WM_CAPTURE_QUERY) == Some(1) {
                return Ok(());
            }
        } else if child
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten())
            .is_some_and(|status| !status.success())
        {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    Err("Windows no pudo registrar o consultar el atajo global de captura.".into())
}

pub fn open_screenclip() -> Result<(), String> {
    if !CaptureSettings::load().enabled {
        return Err(
            "Activa Opciones → Captura y grabación de pantalla en KGen View para usar MS-SCREENCLIP.".into(),
        );
    }
    start_background()?;
    let host = find_host().ok_or("No se encontró el proceso de capturas.")?;
    let mut pid = 0;
    unsafe {
        GetWindowThreadProcessId(host, Some(&mut pid));
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        PostMessageW(
            Some(host),
            WM_HOTKEY,
            WPARAM(HOST_HOTKEY_ID as usize),
            LPARAM(SCREENCLIP_REQUEST),
        )
    }
    .map_err(|e| format!("No se pudo abrir la captura: {e}"))
}

/// Shows the recording bar of the resident process, starting it if needed.
pub fn open_recorder() -> Result<(), String> {
    let enabled = CaptureSettings::load().enabled;
    if !enabled {
        CaptureSettings::set_enabled(true);
    }
    start_background().inspect_err(|_| {
        if !enabled {
            CaptureSettings::set_enabled(false);
        }
    })?;
    let host = find_host().ok_or("No se encontró el proceso de capturas.")?;
    unsafe { PostMessageW(Some(host), WM_OPEN_RECORDER, WPARAM(0), LPARAM(0)) }
        .map_err(|error| format!("No se pudo abrir la grabación: {error}"))
}

fn register_backup(hwnd: HWND, reserved: bool) -> bool {
    reserved
        && unsafe {
            RegisterHotKey(
                Some(hwnd),
                BACKUP_HOTKEY_ID,
                MOD_CONTROL | MOD_WIN | MOD_NOREPEAT,
                u32::from(b'Z'),
            )
        }
        .is_ok()
}

pub fn stop_background() {
    if let Some(hwnd) = find_host() {
        // Keep the normal stop synchronous so changing the hotkey can immediately
        // register its replacement. A stale process cannot hang the viewer.
        if host_message(hwnd, WM_CLOSE).is_none() {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
    }
}

fn host_message(hwnd: HWND, message: u32) -> Option<usize> {
    let mut reply = 0;
    let sent = unsafe {
        SendMessageTimeoutW(
            hwnd,
            message,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            350,
            Some(&mut reply),
        )
    };
    (sent.0 != 0).then_some(reply)
}

pub fn run_background() -> Result<(), String> {
    let Some(singleton) = CaptureMutex::acquire(HOST_MUTEX, 1_000)? else {
        return Ok(());
    };
    let capture = CaptureSettings::load();
    if !capture.enabled || find_host().is_some() {
        return Ok(());
    }
    keep_responsive();
    restart_after_panic();
    let module = unsafe { GetModuleHandleW(None) }.map_err(|error| error.to_string())?;
    let instance = HINSTANCE(module.0);
    register_window_class(
        HOST_CLASS,
        Some(host_window_proc),
        instance,
        IDC_ARROW,
        Default::default(),
    )?;
    CaptureSession::register(instance)?;
    let hwnd = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            HOST_CLASS,
            HOST_TITLE,
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )
    }
    .map_err(|error| error.to_string())?;
    let shortcut = capture.hotkey;
    let reserved_shortcut =
        capture.screenshots && shortcut.key == 0x53 && shortcut.modifiers == 0x0c;
    // A custom capture shortcut may already use the recording keys.
    let taken =
        capture.screenshots && shortcut.key == hook::RECORD_KEY && shortcut.modifiers == 0x0c;
    let records = capture.recordings && !taken;
    hook::configure(hwnd, reserved_shortcut, records);
    let keyboard = match hook::KeyboardHook::start(instance) {
        Ok(keyboard) => keyboard,
        Err(error) => {
            hook::configure(HWND::default(), false, false);
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(format!(
                "No se pudo registrar el control global de captura: {error}"
            ));
        }
    };
    if capture.screenshots && !reserved_shortcut {
        let modifiers = register_modifiers(shortcut.modifiers) | MOD_NOREPEAT;
        if let Err(error) =
            unsafe { RegisterHotKey(Some(hwnd), HOST_HOTKEY_ID, modifiers, shortcut.key) }
        {
            drop(keyboard);
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(format!("No se pudo registrar el atajo global: {error}"));
        }
    }
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
        let _ = RegisterApplicationRestart(w!("--capture-background --quiet"), RESTART_NO_REBOOT);
    }
    let backup = register_backup(hwnd, reserved_shortcut);
    add_tray_icon(hwnd);
    // The folder picker of the recording settings needs an apartment.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    recorder::with(|recorder| recorder.attach(hwnd));

    // Load what the first capture needs while the PC is idle, not on the shortcut.
    let mut resources = ToolbarResources::default();
    if let Err(error) = resources.prepare(unsafe { GetDpiForSystem() }) {
        eprintln!("KGen View could not prepare the capture toolbar: {error}");
    }

    const EXIT_TIMER: usize = 0x4b49;
    let mut exiting: Option<crate::ui::screenshot::CaptureToolbar> = None;
    let mut session: Option<CaptureSession> = None;
    let mut selecting_region = false;
    let mut viewer_starting = None;
    let mut jobs: Vec<(usize, SaveJob)> = Vec::new();
    let mut job_id = 0usize;
    let mut message = MSG::default();
    let result = loop {
        match unsafe { GetMessageW(&mut message, None, 0, 0) }.0 {
            0 => break Ok(()),
            -1 => {
                break Err(format!(
                    "No se pudo leer un mensaje de captura: {}",
                    windows::core::Error::from_thread()
                ));
            }
            _ => {}
        }
        let settings = recorder::with(|recorder| recorder.settings_window()).unwrap_or_default();
        if crate::platform::image_tools::tool_message(settings, &message) {
            continue;
        }
        match message.message {
            WM_TIMER if message.hwnd == hwnd && message.wParam.0 == recorder::TIMER => {
                recorder::with(recorder::Recorder::tick);
            }
            WM_RECORDING_FINISHED if message.hwnd == hwnd => {
                recorder::with(|recorder| recorder.finished(&message));
            }
            WM_IMAGE_TOOL if message.hwnd == hwnd => {
                let window = HWND(message.wParam.0 as *mut _);
                recorder::with(|recorder| recorder.settings_closed(window));
            }
            WM_OPEN_RECORDER if message.hwnd == hwnd => {
                selecting_region = false;
                drop(session.take());
                recorder::with(|recorder| recorder.open(&mut resources));
            }
            WM_HOTKEY if message.hwnd == hwnd && message.wParam.0 == RECORD_HOTKEY_ID as usize => {
                selecting_region = false;
                if let Some(overlay) = session.take() {
                    // Never film the dimmed selection that was open.
                    drop(overlay);
                    recorder::settle_desktop();
                }
                recorder::with(|recorder| recorder.toggle(&mut resources));
            }
            WM_CAPTURE_TOOLBAR_INPUT if message.hwnd == hwnd => {
                let region = recorder::with(|recorder| {
                    recorder.input(message.wParam.0 as u32, message.lParam, &mut resources)
                });
                if region == Some(true) {
                    let spanish = Settings::saved_language() == Language::Spanish;
                    drop(session.take());
                    match CaptureSession::new(hwnd, instance, spanish, false, None) {
                        Ok(overlay) => {
                            session = Some(overlay);
                            selecting_region = true;
                        }
                        Err(error) => show_error(&error),
                    }
                }
            }
            WM_TIMER if message.hwnd == hwnd && message.wParam.0 == EXIT_TIMER => {
                if !exiting
                    .as_mut()
                    .is_some_and(|bar| bar.exit_frame().unwrap_or(false))
                {
                    exiting = None;
                    let _ = unsafe { KillTimer(Some(hwnd), EXIT_TIMER) };
                }
            }
            WM_OPEN_VIEWER if message.hwnd == hwnd => {
                if let Err(error) = tray::open_viewer(&mut viewer_starting) {
                    show_error(&error);
                }
            }
            WM_HOTKEY
                if message.hwnd == hwnd
                    && (message.wParam.0 == HOST_HOTKEY_ID as usize
                        || (backup && message.wParam.0 == BACKUP_HOTKEY_ID as usize)) =>
            {
                exiting = None;
                if session.is_some() {
                    if message.lParam.0 != SCREENCLIP_REQUEST {
                        selecting_region = false;
                        drop(session.take());
                    }
                } else {
                    let spanish = Settings::saved_language() == Language::Spanish;
                    match CaptureSession::new(
                        hwnd,
                        instance,
                        spanish,
                        CaptureSettings::freeze_captures(),
                        Some(&mut resources),
                    ) {
                        Ok(overlay) => session = Some(overlay),
                        Err(error) => show_error(&error),
                    }
                }
            }
            WM_CAPTURE_TOOLBAR_INPUT
                if session
                    .as_ref()
                    .is_some_and(|overlay| overlay.window() == message.hwnd) =>
            {
                if let Some(overlay) = &mut session
                    && let Err(error) =
                        overlay.toolbar_input(message.wParam.0 as u32, message.lParam)
                {
                    drop(session.take());
                    show_error(&error);
                }
            }
            WM_CAPTURE_CANCEL if message.hwnd == hwnd => {
                selecting_region = false;
                drop(session.take());
            }
            WM_CAPTURE_SAVED if message.hwnd == hwnd => {
                if let Some(index) = jobs.iter().position(|(id, _)| *id == message.wParam.0) {
                    report_job(jobs.swap_remove(index).1);
                }
            }
            _ => unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            },
        }
        if let Some(point) = session
            .as_ref()
            .and_then(CaptureSession::take_sample_request)
            && let Some(overlay) = &mut session
            && let Err(error) = overlay.sample_at(point)
        {
            show_error(&error);
        }
        if let Some(completion) = session.as_ref().and_then(CaptureSession::completion)
            && let Some(mut overlay) = session.take()
        {
            let region = std::mem::take(&mut selecting_region);
            match completion {
                Completion::Save(rect) if region => {
                    drop(overlay);
                    recorder::settle_desktop();
                    recorder::with(|recorder| recorder.start(Some(rect), &mut resources));
                }
                Completion::Save(rect) => {
                    let now = unsafe { GetSystemTime() };
                    job_id = job_id.wrapping_add(1);
                    let exit = overlay.exit_toolbar();
                    let captured = overlay.capture(rect);
                    if let Some(mut bar) = exit
                        && unsafe { SetTimer(Some(hwnd), EXIT_TIMER, 15, None) } != 0
                    {
                        bar.start_exit();
                        exiting = Some(bar);
                    }
                    while jobs.len() >= MAX_PENDING_SAVES {
                        report_job(jobs.remove(0).1);
                    }
                    let result = captured.and_then(|pixels| {
                        let spanish = Settings::saved_language() == Language::Spanish;
                        start_save(hwnd, job_id, pixels, now, spanish)
                    });
                    match result {
                        Ok(worker) => jobs.push((job_id, worker)),
                        Err(error) => show_error(&error),
                    }
                }
                Completion::Record => {
                    drop(overlay);
                    recorder::with(|recorder| recorder.open(&mut resources));
                }
                Completion::Cancel => {}
            }
        }
        if let Some(overlay) = &mut session {
            overlay.sync_toolbar();
        }
    };
    drop(session);
    drop(keyboard);
    // A video file is only valid once it is closed, so wait for it.
    recorder::with(recorder::Recorder::shut_down);
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        let _ = unsafe { DestroyWindow(hwnd) };
    }
    drop(singleton);
    // A normal stop lets the last PNG finish even if the viewer is already gone.
    for (_, job) in jobs {
        let _ = job.join();
    }
    result
}

/// The host sleeps for hours and must still react at once. Windows otherwise
/// slows background processes down and pages them out on small PCs.
fn keep_responsive() {
    let throttling = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    unsafe {
        let process = GetCurrentProcess();
        let results = [
            SetProcessInformation(
                process,
                ProcessPowerThrottling,
                (&raw const throttling).cast(),
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            ),
            SetPriorityClass(process, ABOVE_NORMAL_PRIORITY_CLASS),
            // A soft minimum: Windows can still reclaim it when memory runs out.
            SetProcessWorkingSetSize(process, 24 << 20, 256 << 20),
        ];
        for error in results.into_iter().filter_map(Result::err) {
            eprintln!("KGen View could not tune the capture process: {error}");
        }
    }
}

/// Release builds abort on panic. Relaunch the listener so a single failure does
/// not leave the shortcut dead until the next sign-in.
fn restart_after_panic() {
    let started = Instant::now();
    let report = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        report(info);
        // Only a process that had been working is relaunched, never a crash loop.
        if started.elapsed() > Duration::from_secs(60)
            && let Ok(executable) = std::env::current_exe()
        {
            let _ = std::process::Command::new(executable)
                .args([HOST_RUN_ARGUMENT, "--quiet"])
                .spawn();
        }
    }));
}

fn add_tray_icon(hwnd: HWND) {
    if let Err(error) = tray::add(hwnd) {
        eprintln!("{error}");
    }
}

type SaveJob = JoinHandle<Result<(), String>>;

fn start_save(
    host: HWND,
    job_id: usize,
    pixels: CapturePixels,
    captured_at: SYSTEMTIME,
    spanish: bool,
) -> Result<SaveJob, String> {
    let host = host.0 as usize;
    thread::Builder::new()
        .name("capture-save".into())
        .spawn(move || {
            let owner = HWND(host as *mut _);
            let result = save_capture(owner, job_id, pixels, captured_at, spanish);
            let _ =
                unsafe { PostMessageW(Some(owner), WM_CAPTURE_SAVED, WPARAM(job_id), LPARAM(0)) };
            result
        })
        .map_err(|error| format!("No se pudo iniciar el guardado de la captura: {error}"))
}

fn report_job(job: SaveJob) {
    match job.join() {
        Ok(Ok(())) => {}
        Ok(Err(error)) => show_error(&error),
        Err(_) => show_error("El guardado de la captura se interrumpió."),
    }
}

fn register_window_class(
    name: PCWSTR,
    procedure: WNDPROC,
    instance: HINSTANCE,
    cursor_name: PCWSTR,
    style: WNDCLASS_STYLES,
) -> Result<(), String> {
    let cursor = unsafe { LoadCursorW(None, cursor_name) }.map_err(|error| error.to_string())?;
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style,
        lpfnWndProc: procedure,
        hInstance: instance,
        hCursor: cursor,
        lpszClassName: name,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0
        && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS
    {
        return Err("No se pudo registrar la ventana de captura.".into());
    }
    Ok(())
}

unsafe extern "system" fn host_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let taskbar_created = tray::taskbar_created_message();
    if taskbar_created != 0 && message == taskbar_created {
        if unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } != 0 {
            add_tray_icon(hwnd);
        }
        return LRESULT(0);
    }
    match message {
        shortcut::QUERY_RESERVED => {
            LRESULT(isize::from(hook::reserved()) | isize::from(hook::recording()) << 1)
        }
        WM_CAPTURE_QUERY => LRESULT(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) }),
        tray::WM_TRAY_ICON => {
            match lparam.0 as u32 {
                WM_LBUTTONUP => {
                    let _ =
                        unsafe { PostMessageW(Some(hwnd), WM_OPEN_VIEWER, WPARAM(0), LPARAM(0)) };
                }
                WM_RBUTTONUP => {
                    match tray::show_context_menu(
                        hwnd,
                        Settings::saved_language(),
                        shortcut::menu_state(),
                    ) {
                        Ok(tray::ADMIN_SHORTCUT_COMMAND) => {
                            if let Err(error) = shortcut::request(hwnd) {
                                show_error(&error);
                            }
                        }
                        Ok(command @ (tray::SHOW_WINDOW_COMMAND | tray::STOP_CAPTURE_COMMAND)) => {
                            let _ = unsafe {
                                PostMessageW(Some(hwnd), WM_COMMAND, WPARAM(command), LPARAM(0))
                            };
                        }
                        Ok(tray::RECORD_COMMAND) => {
                            let _ = unsafe {
                                PostMessageW(Some(hwnd), WM_OPEN_RECORDER, WPARAM(0), LPARAM(0))
                            };
                        }
                        Ok(_) => {}
                        Err(error) => eprintln!("{error}"),
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_COMMAND if wparam.0 & 0xFFFF == tray::SHOW_WINDOW_COMMAND => {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_OPEN_VIEWER, WPARAM(0), LPARAM(0)) };
            LRESULT(0)
        }
        WM_COMMAND if wparam.0 & 0xFFFF == tray::STOP_CAPTURE_COMMAND => {
            CaptureSettings::set_enabled(false);
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_ENDSESSION if wparam.0 != 0 && lparam.0 & ENDSESSION_CLOSEAPP as isize == 0 => {
            // Windows ends the process right after this message.
            recorder::with(recorder::Recorder::shut_down);
            LRESULT(0)
        }
        WM_ENDSESSION if wparam.0 != 0 => {
            let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                if GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0 {
                    tray::remove(hwnd);
                    let _ = UnregisterHotKey(Some(hwnd), HOST_HOTKEY_ID);
                    let _ = UnregisterHotKey(Some(hwnd), BACKUP_HOTKEY_ID);
                }
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn find_host() -> Option<HWND> {
    unsafe { FindWindowW(HOST_CLASS, HOST_TITLE) }.ok()
}

/// Captures taken in quick succession save in parallel. An older one that ends
/// late must not replace the newer image in the clipboard.
fn copy_capture(owner: HWND, job_id: usize, pixels: &CapturePixels) -> Result<(), String> {
    static LATEST: Mutex<usize> = Mutex::new(0);
    let mut clipboard = PreparedImage::new(pixels.width, pixels.height, &pixels.bgra)?;
    for attempt in 0.. {
        let mut latest = LATEST.lock().unwrap_or_else(|error| error.into_inner());
        if *latest > job_id {
            return Ok(());
        }
        match clipboard.try_publish(owner) {
            Ok(()) => {
                *latest = job_id;
                break;
            }
            Err(error) if attempt == 8 => return Err(error),
            Err(_) => {
                drop(latest);
                thread::sleep(Duration::from_millis(35));
            }
        }
    }
    Ok(())
}

fn save_capture(
    owner: HWND,
    job_id: usize,
    mut pixels: CapturePixels,
    captured_at: SYSTEMTIME,
    spanish: bool,
) -> Result<(), String> {
    // Paste works right away, even when the disk is slow.
    let copied = copy_capture(owner, job_id, &pixels);
    let saved: Result<PathBuf, String> = (|| {
        let destination = Folder::Captures.path()?;
        fs::create_dir_all(&destination)
            .map_err(|error| format!("No se pudo crear {}: {error}", destination.display()))?;
        let path = unique_path(&destination, CAPTURE_PREFIX, "png", captured_at);
        save_png(
            &path,
            pixels.width,
            pixels.height,
            &mut pixels.bgra,
            &capture_author(),
            captured_at,
        )?;
        Ok(path)
    })();
    drop(pixels);
    // Independent of UI feedback and of the notification service.
    if saved.is_ok() || copied.is_ok() {
        super::sounds::play(super::sounds::Sound::Capture);
    }
    match (saved, copied) {
        (Ok(path), copied) => {
            notify_capture(spanish, copied.is_ok(), &path);
            Ok(())
        }
        (Err(error), Ok(())) => {
            let copied = if spanish {
                "Se copió al portapapeles."
            } else {
                "Copied to the clipboard."
            };
            Err(format!("{error}\n\n{copied}"))
        }
        (Err(error), Err(clipboard)) => Err(format!("{error}\n\n{clipboard}")),
    }
}

fn save_png(
    path: &std::path::Path,
    width: u32,
    height: u32,
    bgra: &mut [u8],
    author: &str,
    captured_at: SYSTEMTIME,
) -> Result<(), String> {
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| format!("No se pudo crear {}: {error}", path.display()))?;
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let result = (|| {
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        encoder.set_filter(png::Filter::NoFilter);
        let creation_time = format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
            captured_at.wYear,
            captured_at.wMonth,
            captured_at.wDay,
            captured_at.wHour,
            captured_at.wMinute,
            captured_at.wSecond,
            captured_at.wMilliseconds,
        );
        let software = format!("KGen View {}", env!("CARGO_PKG_VERSION"));
        for (keyword, value) in [
            ("Title", "Captura de pantalla de KGen View".to_owned()),
            ("Author", author.to_owned()),
            ("Description", "Captura rectangular de pantalla".to_owned()),
            ("Creation Time", creation_time),
            ("Software", software),
            ("Source", "Escritorio de Windows".to_owned()),
            ("Comment", "Captura creada con KGen View".to_owned()),
        ] {
            encoder
                .add_itxt_chunk(keyword.to_owned(), value)
                .map_err(|error| format!("No se pudieron añadir los metadatos PNG: {error}"))?;
        }
        let mut writer = encoder
            .write_header()
            .map_err(|error| format!("No se pudo iniciar PNG: {error}"))?;
        let time_chunk = [
            (captured_at.wYear >> 8) as u8,
            captured_at.wYear as u8,
            captured_at.wMonth as u8,
            captured_at.wDay as u8,
            captured_at.wHour as u8,
            captured_at.wMinute as u8,
            captured_at.wSecond as u8,
        ];
        writer
            .write_chunk(png::chunk::tIME, &time_chunk)
            .map_err(|error| format!("No se pudo guardar la fecha PNG: {error}"))?;
        let output = (|| {
            let mut stream = writer.stream_writer()?;
            stream.write_all(bgra)?;
            stream.finish()?;
            writer.finish()
        })();
        output.map_err(|error| format!("No se pudo guardar la captura: {error}"))
    })();
    for pixel in bgra.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

fn notify_capture(spanish: bool, copied: bool, path: &std::path::Path) {
    let (title, body) = match (spanish, copied) {
        (true, true) => ("Captura guardada", "Copiada al portapapeles"),
        (false, true) => ("Screenshot saved", "Copied to clipboard"),
        (true, false) => ("Captura guardada", "No se pudo copiar al portapapeles"),
        (false, false) => ("Screenshot saved", "Could not copy to the clipboard"),
    };
    // A click on the notification opens the image. Only the installer registers
    // the links of KGen View, so a portable copy uses the default program.
    let link = super::updater::is_installed_copy()
        .then(|| capture_link(path))
        .flatten()
        .unwrap_or_else(|| recorder::file_url(path));
    notify(title, body, &link);
}

const CAPTURE_LINK: &str = "kgen-view://capture?file=";

fn capture_link(path: &std::path::Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    is_capture_name(name).then(|| format!("{CAPTURE_LINK}{name}"))
}

/// The capture that a notification asks for. Any web page can use these links,
/// so they only carry a name and never leave the folder of the captures.
pub fn linked_capture(argument: &str) -> Option<PathBuf> {
    let name = linked_capture_name(argument)?;
    Some(Folder::Captures.path().ok()?.join(name))
}

fn linked_capture_name(argument: &str) -> Option<&str> {
    // Windows can add a slash after the host.
    let name = argument
        .strip_prefix(CAPTURE_LINK)
        .or_else(|| argument.strip_prefix("kgen-view://capture/?file="))?;
    is_capture_name(name).then_some(name)
}

fn is_capture_name(name: &str) -> bool {
    name.strip_prefix(CAPTURE_PREFIX)
        .and_then(|rest| rest.strip_suffix(".png"))
        .is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

/// Shows a Windows notification. A click opens `link`, which must be a URL.
fn notify(title: &str, body: &str, link: &str) {
    let escape = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('"', "&quot;")
    };
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        return;
    }
    let notification = (|| {
        let (title, body, link) = (escape(title), escape(body), escape(link));
        let xml = format!(
            "<toast activationType=\"protocol\" launch=\"{link}\"><visual><binding template=\"ToastGeneric\"><text>{title}</text><text>{body}</text></binding></visual><audio silent=\"true\"/></toast>"
        );
        let document = XmlDocument::new()?;
        document.LoadXml(&windows::core::HSTRING::from(xml))?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        let app_id = windows::core::HSTRING::from(APP_USER_MODEL_ID);
        ToastNotificationManager::CreateToastNotifierWithId(&app_id)?.Show(&toast)
    })();
    unsafe { RoUninitialize() };
    let _ = notification;
}

/// Where each kind of file is saved. Users can move both.
#[derive(Clone, Copy)]
pub enum Folder {
    Captures,
    Recordings,
}

impl Folder {
    fn key(self) -> &'static str {
        match self {
            Self::Captures => "CaptureFolder",
            Self::Recordings => "RecordingFolder",
        }
    }

    pub fn path(self) -> Result<PathBuf, String> {
        crate::settings::read_string(self.key())
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .map_or_else(|| self.default_path(), Ok)
    }

    fn default_path(self) -> Result<PathBuf, String> {
        let (folder, name) = match self {
            Self::Captures => (&FOLDERID_Pictures, "Imágenes"),
            Self::Recordings => (&FOLDERID_Videos, "Vídeos"),
        };
        let raw = unsafe { SHGetKnownFolderPath(folder, KNOWN_FOLDER_FLAG(0), None) }
            .map_err(|error| format!("No se pudo encontrar la carpeta {name}: {error}"))?;
        if raw.0.is_null() {
            return Err(format!("Windows no devolvió la carpeta {name}."));
        }
        let path = std::ffi::OsString::from_wide(unsafe { raw.as_wide() });
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        Ok(PathBuf::from(path).join("KGen"))
    }

    pub fn choose(self, owner: HWND) -> windows::core::Result<()> {
        choose_folder(owner, self.key())
    }
}

fn choose_folder(owner: HWND, key: &str) -> windows::core::Result<()> {
    use windows::{Win32::Foundation::E_FAIL, core::Error};
    let Some(path) = crate::platform::shell_files::pick_folder(owner, None)? else {
        return Ok(());
    };
    let path = path.to_string_lossy().into_owned();
    crate::settings::write_string(key, &path);
    if crate::settings::read_string(key).as_ref() != Some(&path) {
        return Err(Error::new(E_FAIL, "No se pudo guardar la carpeta elegida."));
    }
    Ok(())
}

fn capture_author() -> String {
    ["USERNAME", "USER"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok())
        .map(|name| {
            name.chars()
                .filter(|character| !character.is_control())
                .collect::<String>()
                .trim()
                .to_owned()
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Unknown".to_owned())
}

fn unique_path(
    directory: &std::path::Path,
    prefix: &str,
    extension: &str,
    utc: SYSTEMTIME,
) -> PathBuf {
    let mut local = Default::default();
    let local = if unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) }.is_ok() {
        local
    } else {
        utc
    };
    let base = format!(
        "{prefix}-{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
        local.wYear,
        local.wMonth,
        local.wDay,
        local.wHour,
        local.wMinute,
        local.wSecond,
        local.wMilliseconds
    );
    for suffix in 0..1000u32 {
        let name = if suffix == 0 {
            format!("{base}.{extension}")
        } else {
            format!("{base}-{suffix}.{extension}")
        };
        let path = directory.join(name);
        if !path.exists() {
            return path;
        }
    }
    directory.join(format!("{base}-overflow.{extension}"))
}

/// Reports from another thread: an open dialog must not stop the shortcut.
fn show_error(message: &str) {
    let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
    let dialog = thread::Builder::new()
        .name("capture-error".into())
        .spawn(move || unsafe {
            MessageBoxW(
                None,
                PCWSTR(text.as_ptr()),
                w!("KGen View - Captura"),
                MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST,
            )
        });
    if let Err(error) = dialog {
        eprintln!("{message}: {error}");
    }
}

/// Converts hotkey modifier bits from the settings UI to RegisterHotKey flags.
pub fn register_modifiers(modifiers: u32) -> HOT_KEY_MODIFIERS {
    let mut result = 0u32;
    if modifiers & 1 != 0 {
        result |= MOD_ALT.0;
    }
    if modifiers & 2 != 0 {
        result |= MOD_CONTROL.0;
    }
    if modifiers & 4 != 0 {
        result |= MOD_SHIFT.0;
    }
    if modifiers & 8 != 0 {
        result |= MOD_WIN.0;
    }
    HOT_KEY_MODIFIERS(result)
}

pub fn hotkey_text(hotkey: CaptureHotkey, spanish: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if hotkey.modifiers & 2 != 0 {
        parts.push("Ctrl".into());
    }
    if hotkey.modifiers & 1 != 0 {
        parts.push("Alt".into());
    }
    if hotkey.modifiers & 4 != 0 {
        parts.push("Shift".into());
    }
    if hotkey.modifiers & 8 != 0 {
        parts.push("Win".into());
    }
    let key = match hotkey.key {
        0x2c => if spanish { "Impr Pant" } else { "Print Screen" }.to_owned(),
        0x70..=0x87 => format!("F{}", hotkey.key - 0x6f),
        0x30..=0x39 | 0x41..=0x5a => char::from_u32(hotkey.key).unwrap().to_string(),
        _ => format!("VK-{:02X}", hotkey.key),
    };
    parts.push(key);
    parts.join(" + ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backup_respects_custom_shortcuts_and_existing_registrations() {
        let hwnd = HWND::default();
        assert!(!register_backup(hwnd, false));
        // A thread hotkey is valid for this test even without a window.
        if register_backup(hwnd, true) {
            let collision = unsafe {
                RegisterHotKey(
                    None,
                    BACKUP_HOTKEY_ID + 1,
                    MOD_CONTROL | MOD_WIN,
                    u32::from(b'Z'),
                )
            };
            unsafe { UnregisterHotKey(None, BACKUP_HOTKEY_ID) }.unwrap();
            assert!(collision.is_err());
        }
    }

    #[test]
    fn notification_links_only_open_captures() {
        let name = unique_path(
            std::path::Path::new("C:\\Imágenes\\KGen"),
            CAPTURE_PREFIX,
            "png",
            unsafe { GetSystemTime() },
        );
        let link = capture_link(&name).unwrap();
        let expected = name.file_name().unwrap().to_str();
        assert_eq!(linked_capture_name(&link), expected);
        let with_slash = link.replace("capture?", "capture/?");
        assert_eq!(linked_capture_name(&with_slash), expected);
        for other in [
            "Captura-1/../../secreto.png",
            "Captura-..\\secreto.png",
            "Captura-1.png:flujo.png",
            "Captura-%2e%2e%5csecreto.png",
            "Captura.png",
            "foto.png",
            "C:\\Captura-1.png",
        ] {
            assert!(linked_capture_name(&format!("{CAPTURE_LINK}{other}")).is_none());
        }
    }

    #[test]
    fn streamed_png_preserves_color_and_clipboard_pixels() {
        let captured_at = unsafe { GetSystemTime() };
        let path = unique_path(&std::env::temp_dir(), "Captura", "png", captured_at);
        let mut pixels = [14, 42, 238, 255, 170, 32, 7, 255];
        let original = pixels;
        save_png(&path, 2, 1, &mut pixels, "KGen test", captured_at).unwrap();
        let file = fs::read(&path);
        fs::remove_file(&path).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(file.unwrap()))
            .read_info()
            .unwrap();
        let mut rgba = [0; 8];
        let output = reader.next_frame(&mut rgba).unwrap();
        assert_eq!((output.width, output.height), (2, 1));
        assert_eq!(rgba, [238, 42, 14, 255, 7, 32, 170, 255]);
        assert_eq!(pixels, original);
    }
}

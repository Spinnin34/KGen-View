//! Optional, event-driven rectangular screen capture.

use std::{
    cell::Cell,
    ffi::c_void,
    fs,
    io::Write,
    mem::size_of,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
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
            Com::CoTaskMemFree,
            LibraryLoader::GetModuleHandleW,
            Recovery::{RESTART_NO_REBOOT, RegisterApplicationRestart},
            SystemInformation::GetSystemTime,
            Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject},
            Time::SystemTimeToTzSpecificLocalTime,
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
        UI::{
            Controls::{
                BST_CHECKED, HKM_GETHOTKEY, HKM_SETHOTKEY, HOTKEY_CLASS, HOTKEYF_ALT,
                HOTKEYF_CONTROL, HOTKEYF_SHIFT, ICC_HOTKEY_CLASS, INITCOMMONCONTROLSEX,
                InitCommonControlsEx,
            },
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT,
                MOD_WIN, RegisterHotKey, UnregisterHotKey,
            },
            Shell::{FOLDERID_Pictures, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use crate::{
    i18n::Language,
    platform::{clipboard::PreparedImage, tray},
    settings::{CaptureHotkey, CaptureSettings, Settings},
    ui::video::WM_CAPTURE_TOOLBAR_INPUT,
};

mod shortcut;
pub use shortcut::run_shortcut_helper;
mod overlay;
mod pixels;
use overlay::{CaptureSession, Completion};
use pixels::CapturePixels;

/// Runs an opt-in developer probe against a specific screen-capture backend.
pub(crate) fn benchmark_capture(backend: &str) -> Result<(), String> {
    pixels::benchmark_capture(backend)
}

const HOST_CLASS: PCWSTR = w!("KGenView.CaptureHost");
const HOST_TITLE: PCWSTR = w!("KGen View Capture Background");
const HOTKEY_DIALOG_CLASS: PCWSTR = w!("KGenView.CaptureHotkeyDialog");
const HOST_MUTEX: PCWSTR = w!("Local\\KGenView.CaptureHost");
const LAUNCH_MUTEX: PCWSTR = w!("Local\\KGenView.CaptureLaunch");
const HOST_HOTKEY_ID: i32 = 0x4b47;
const BACKUP_HOTKEY_ID: i32 = 0x4b48;
// WM_HOTKEY normally carries a nonzero virtual key in the high word.
// Mark protocol activations so they can open but never cancel a selection.
const SCREENCLIP_REQUEST: isize = -1;
const WM_CAPTURE_QUERY: u32 = WM_APP + 70;
const WM_CAPTURE_SAVED: u32 = WM_APP + 71;
const WM_CAPTURE_CANCEL: u32 = WM_APP + 74;
const WM_OPEN_VIEWER: u32 = WM_APP + 73;
const HOST_RUN_ARGUMENT: &str = "--capture-background";
const APP_USER_MODEL_ID: &str = "KGen.View";
const DESKTOP_SHADE_ALPHA: u8 = 120;

thread_local! {
    static CAPTURE_HOOK_HOST: Cell<usize> = const { Cell::new(0) };
    static CAPTURE_HOOK_PRESSED: Cell<bool> = const { Cell::new(false) };
    static CAPTURE_HOOK_S_ENABLED: Cell<bool> = const { Cell::new(false) };
    static CAPTURE_SESSION_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static CAPTURE_ESCAPE_PRESSED: Cell<bool> = const { Cell::new(false) };
}

// Windows reserves Win+Shift+S, so intercept its S key before the shell sees it.
// The hook does no capture work: it only posts to the host's normal message loop.
unsafe extern "system" fn capture_keyboard_hook(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        let event = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        if event.vkCode == 0x1b {
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let up = matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP);
            if up && CAPTURE_ESCAPE_PRESSED.replace(false) {
                return LRESULT(1);
            }
            if down && CAPTURE_SESSION_ACTIVE.get() {
                if !CAPTURE_ESCAPE_PRESSED.replace(true) {
                    let host = CAPTURE_HOOK_HOST.get();
                    if host != 0 {
                        let _ = unsafe {
                            PostMessageW(
                                Some(HWND(host as *mut _)),
                                WM_CAPTURE_CANCEL,
                                WPARAM(0),
                                LPARAM(0),
                            )
                        };
                    }
                }
                return LRESULT(1);
            }
        }
        if event.vkCode == 0x53 && CAPTURE_HOOK_S_ENABLED.get() {
            let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
            let up = matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP);
            if up && CAPTURE_HOOK_PRESSED.replace(false) {
                return LRESULT(1);
            }
            if down {
                if CAPTURE_HOOK_PRESSED.get() {
                    return LRESULT(1);
                }
                let pressed = |key| unsafe { GetAsyncKeyState(key) } < 0;
                if (pressed(0x5b) || pressed(0x5c))
                    && pressed(0x10)
                    && !pressed(0x11)
                    && !pressed(0x12)
                {
                    let host = CAPTURE_HOOK_HOST.get();
                    if host != 0
                        && unsafe {
                            PostMessageW(
                                Some(HWND(host as *mut _)),
                                WM_HOTKEY,
                                WPARAM(HOST_HOTKEY_ID as usize),
                                LPARAM(0),
                            )
                        }
                        .is_ok()
                    {
                        CAPTURE_HOOK_PRESSED.set(true);
                        return LRESULT(1);
                    }
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

struct HotkeyDialogState {
    hotkey_control: HWND,
    windows_key_control: HWND,
    initial: CaptureHotkey,
    result: Option<CaptureHotkey>,
    done: bool,
    spanish: bool,
}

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
    let deadline = Instant::now() + Duration::from_secs(2);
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
            "Activa Opciones → Captura rectangular en KGen View para usar MS-SCREENCLIP.".into(),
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
    let Some(singleton) = CaptureMutex::acquire(HOST_MUTEX, 0)? else {
        return Ok(());
    };
    let capture = CaptureSettings::load();
    if !capture.enabled || find_host().is_some() {
        return Ok(());
    }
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
    let reserved_shortcut = shortcut.key == 0x53 && shortcut.modifiers == 0x0c;
    CAPTURE_HOOK_HOST.set(hwnd.0 as usize);
    CAPTURE_HOOK_S_ENABLED.set(reserved_shortcut);
    let hook = match unsafe {
        SetWindowsHookExW(
            WH_KEYBOARD_LL,
            Some(capture_keyboard_hook),
            Some(instance),
            0,
        )
    } {
        Ok(hook) => Some(hook),
        Err(error) => {
            CAPTURE_HOOK_HOST.set(0);
            CAPTURE_HOOK_S_ENABLED.set(false);
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(format!(
                "No se pudo registrar el control global de captura: {error}"
            ));
        }
    };
    if !reserved_shortcut {
        let modifiers = register_modifiers(shortcut.modifiers) | MOD_NOREPEAT;
        if let Err(error) =
            unsafe { RegisterHotKey(Some(hwnd), HOST_HOTKEY_ID, modifiers, shortcut.key) }
        {
            if let Some(hook) = hook {
                let _ = unsafe { UnhookWindowsHookEx(hook) };
            }
            CAPTURE_HOOK_HOST.set(0);
            CAPTURE_HOOK_S_ENABLED.set(false);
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

    const EXIT_TIMER: usize = 0x4b49;
    let mut exiting: Option<crate::ui::screenshot::CaptureToolbar> = None;
    let mut session: Option<CaptureSession> = None;
    let mut viewer_starting = None;
    let mut job: Option<JoinHandle<Result<(), String>>> = None;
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
        match message.message {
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
                if job.as_ref().is_some_and(JoinHandle::is_finished) {
                    report_job(job.take());
                }
                if session.is_some() {
                    if message.lParam.0 != SCREENCLIP_REQUEST {
                        drop(session.take());
                    }
                } else if job.is_none() {
                    let spanish = Settings::saved_language() == Language::Spanish;
                    match CaptureSession::new(
                        hwnd,
                        instance,
                        spanish,
                        CaptureSettings::freeze_captures(),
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
                drop(session.take());
            }
            WM_CAPTURE_SAVED if message.hwnd == hwnd => {
                // A notification may still be queued after the hotkey has reaped
                // the previous job. Never join a new job on that stale message.
                if job_id == message.wParam.0 {
                    report_job(job.take());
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
            && let Completion::Save(rect) = completion
        {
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
            let result = captured.and_then(|pixels| {
                let spanish = Settings::saved_language() == Language::Spanish;
                start_save(hwnd, job_id, pixels, now, spanish)
            });
            match result {
                Ok(worker) => job = Some(worker),
                Err(error) => show_error(&error),
            }
        }
        if let Some(overlay) = &mut session
            && let Err(error) = overlay.sync_toolbar()
        {
            drop(session.take());
            show_error(&error);
        }
    };
    drop(session);
    if let Some(hook) = hook {
        let _ = unsafe { UnhookWindowsHookEx(hook) };
        CAPTURE_HOOK_HOST.set(0);
        CAPTURE_HOOK_PRESSED.set(false);
        CAPTURE_HOOK_S_ENABLED.set(false);
    }
    if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        let _ = unsafe { DestroyWindow(hwnd) };
    }
    drop(singleton);
    // A normal stop lets the last PNG finish even if the viewer is already gone.
    if let Some(job) = job {
        let _ = job.join();
    }
    result
}

fn add_tray_icon(hwnd: HWND) {
    if let Err(error) = tray::add(hwnd) {
        eprintln!("{error}");
    }
}

fn start_save(
    host: HWND,
    job_id: usize,
    pixels: CapturePixels,
    captured_at: SYSTEMTIME,
    spanish: bool,
) -> Result<JoinHandle<Result<(), String>>, String> {
    let host = host.0 as usize;
    thread::Builder::new()
        .name("capture-save".into())
        .spawn(move || {
            let owner = HWND(host as *mut _);
            let result = save_capture(owner, pixels, captured_at, spanish);
            let _ =
                unsafe { PostMessageW(Some(owner), WM_CAPTURE_SAVED, WPARAM(job_id), LPARAM(0)) };
            result
        })
        .map_err(|error| format!("No se pudo iniciar el guardado de la captura: {error}"))
}

fn report_job(job: Option<JoinHandle<Result<(), String>>>) {
    if let Some(job) = job {
        match job.join() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => show_error(&error),
            Err(_) => show_error("El guardado de la captura se interrumpió."),
        }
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
        shortcut::QUERY_RESERVED => LRESULT(isize::from(CAPTURE_HOOK_S_ENABLED.get())),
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
        WM_ENDSESSION if wparam.0 != 0 && lparam.0 & ENDSESSION_CLOSEAPP as isize != 0 => {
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

fn save_capture(
    owner: HWND,
    mut pixels: CapturePixels,
    captured_at: SYSTEMTIME,
    spanish: bool,
) -> Result<(), String> {
    let saved = (|| {
        let destination = crate::settings::read_string(CAPTURE_FOLDER)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .map_or_else(pictures_capture_dir, Ok)?;
        fs::create_dir_all(&destination)
            .map_err(|error| format!("No se pudo crear {}: {error}", destination.display()))?;
        let path = unique_capture_path(&destination, captured_at);
        save_png(
            &path,
            pixels.width,
            pixels.height,
            &mut pixels.bgra,
            &capture_author(),
            captured_at,
        )
    })();
    let copied = (|| {
        let mut clipboard = PreparedImage::new(pixels.width, pixels.height, &pixels.bgra)?;
        for _ in 0..4 {
            match clipboard.try_publish(owner) {
                Ok(()) => return Ok(()),
                Err(_) => thread::sleep(Duration::from_millis(35)),
            }
        }
        clipboard.try_publish(owner)
    })();
    // Independent of UI feedback and of the notification service.
    if saved.is_ok() || copied.is_ok() {
        super::sounds::play(super::sounds::Sound::Capture);
    }
    match (saved, copied) {
        (Ok(()), copied) => {
            notify_capture(spanish, copied.is_ok());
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

fn notify_capture(spanish: bool, copied: bool) {
    if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
        return;
    }
    let notification = (|| {
        let (title, body) = match (spanish, copied) {
            (true, true) => ("Captura guardada", "Copiada al portapapeles"),
            (false, true) => ("Screenshot saved", "Copied to clipboard"),
            (true, false) => ("Captura guardada", "No se pudo copiar al portapapeles"),
            (false, false) => ("Screenshot saved", "Could not copy to the clipboard"),
        };
        let xml = format!(
            "<toast><visual><binding template=\"ToastGeneric\"><text>{title}</text><text>{body}</text></binding></visual><audio silent=\"true\"/></toast>"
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

const CAPTURE_FOLDER: &str = "CaptureFolder";

pub fn choose_folder(owner: HWND) -> windows::core::Result<()> {
    use windows::Win32::{
        Foundation::{E_FAIL, ERROR_CANCELLED},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog, IFileOpenDialog,
            SIGDN_FILESYSPATH,
        },
    };
    use windows::core::Error;
    let path = unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        if let Err(error) = dialog.Show(Some(owner)) {
            if error.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(());
            }
            return Err(error);
        }
        let raw = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let value = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        value.map_err(|e| Error::new(E_FAIL, e.to_string()))?
    };
    crate::settings::write_string(CAPTURE_FOLDER, &path);
    if crate::settings::read_string(CAPTURE_FOLDER).as_ref() != Some(&path) {
        return Err(Error::new(
            E_FAIL,
            "No se pudo guardar la carpeta de capturas.",
        ));
    }
    Ok(())
}

fn pictures_capture_dir() -> Result<PathBuf, String> {
    let raw = unsafe { SHGetKnownFolderPath(&FOLDERID_Pictures, KNOWN_FOLDER_FLAG(0), None) }
        .map_err(|error| format!("No se pudo encontrar la carpeta Imágenes: {error}"))?;
    if raw.0.is_null() {
        return Err("Windows no devolvió la carpeta Imágenes.".into());
    }
    let mut length = 0usize;
    unsafe {
        while *raw.0.add(length) != 0 {
            length += 1;
        }
    }
    let path = unsafe { std::ffi::OsString::from_wide(std::slice::from_raw_parts(raw.0, length)) };
    unsafe {
        CoTaskMemFree(Some(raw.0.cast()));
    }
    Ok(PathBuf::from(path).join("KGen"))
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

fn unique_capture_path(directory: &std::path::Path, utc: SYSTEMTIME) -> PathBuf {
    let mut local = Default::default();
    let local = if unsafe { SystemTimeToTzSpecificLocalTime(None, &utc, &mut local) }.is_ok() {
        local
    } else {
        utc
    };
    let base = format!(
        "Captura-{:04}{:02}{:02}-{:02}{:02}{:02}-{:03}",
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
            format!("{base}.png")
        } else {
            format!("{base}-{suffix}.png")
        };
        let path = directory.join(name);
        if !path.exists() {
            return path;
        }
    }
    directory.join(format!("{base}-overflow.png"))
}

fn show_error(message: &str) {
    let message: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(message.as_ptr()),
            w!("KGen View - Captura"),
            windows::Win32::UI::WindowsAndMessaging::MB_OK
                | windows::Win32::UI::WindowsAndMessaging::MB_ICONERROR,
        );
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

pub fn choose_hotkey(
    owner: HWND,
    current: CaptureHotkey,
    spanish: bool,
) -> Result<Option<CaptureHotkey>, String> {
    let controls = INITCOMMONCONTROLSEX {
        dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_HOTKEY_CLASS,
    };
    if !unsafe { InitCommonControlsEx(&controls) }.as_bool() {
        return Err("No se pudo inicializar el control para elegir el atajo.".into());
    }
    let module = unsafe { GetModuleHandleW(None) }.map_err(|error| error.to_string())?;
    let instance = HINSTANCE(module.0);
    register_window_class(
        HOTKEY_DIALOG_CLASS,
        Some(hotkey_dialog_proc),
        instance,
        IDC_ARROW,
        CS_HREDRAW | CS_VREDRAW,
    )?;

    let mut state = Box::new(HotkeyDialogState {
        hotkey_control: HWND::default(),
        windows_key_control: HWND::default(),
        initial: current,
        result: None,
        done: false,
        spanish,
    });
    let state_pointer = &mut *state as *mut HotkeyDialogState;
    let title: Vec<u16> = if spanish {
        "KGen View - Atajo de captura"
            .encode_utf16()
            .chain(Some(0))
            .collect()
    } else {
        "KGen View - Capture shortcut"
            .encode_utf16()
            .chain(Some(0))
            .collect()
    };
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(owner) }.max(96);
    let px = |v: i32| (v * dpi as i32 + 48) / 96;
    let mut owner_rect = windows::Win32::Foundation::RECT::default();
    unsafe {
        let _ = GetWindowRect(owner, &mut owner_rect);
    }
    let (width, height) = (px(410), px(236));
    let dialog = unsafe {
        CreateWindowExW(
            windows::Win32::UI::WindowsAndMessaging::WS_EX_DLGMODALFRAME
                | windows::Win32::UI::WindowsAndMessaging::WS_EX_CONTROLPARENT,
            HOTKEY_DIALOG_CLASS,
            PCWSTR(title.as_ptr()),
            WS_CAPTION | WS_SYSMENU | WS_POPUP,
            (owner_rect.left + owner_rect.right - width) / 2,
            (owner_rect.top + owner_rect.bottom - height) / 2,
            width,
            height,
            Some(owner),
            None,
            Some(instance),
            Some(state_pointer.cast()),
        )
    }
    .map_err(|error| error.to_string())?;
    if state.hotkey_control.0.is_null() {
        unsafe {
            let _ = DestroyWindow(dialog);
        }
        return Err("No se pudo crear el control para elegir el atajo.".into());
    }
    use windows::Win32::Graphics::Gdi::*;
    let font = unsafe {
        CreateFontW(
            -px(14),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    };
    unsafe {
        let mut next = GetWindow(dialog, GW_CHILD);
        while let Ok(child) = next {
            let bounds = match GetDlgCtrlID(child) {
                1001 => [22, 48, 350, 32],
                1002 => [22, 88, 350, 27],
                1 => [152, 137, 106, 34],
                2 => [266, 137, 106, 34],
                _ => [22, 18, 350, 25],
            };
            let [x, y, w, h] = bounds.map(px);
            let _ = MoveWindow(child, x, y, w, h, false);
            SendMessageW(child, WM_SETFONT, Some(WPARAM(font.0 as usize)), None);
            next = GetWindow(child, GW_HWNDNEXT);
        }
    }
    unsafe {
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(owner, false);
        let _ = ShowWindow(dialog, windows::Win32::UI::WindowsAndMessaging::SW_SHOW);
        let _ = SetForegroundWindow(dialog);
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(state.hotkey_control));
    }

    let mut message = MSG::default();
    let mut result = Ok(());
    loop {
        if state.done {
            break;
        }
        match unsafe { GetMessageW(&mut message, None, 0, 0) }.0 {
            0 => {
                unsafe { PostQuitMessage(message.wParam.0 as i32) };
                break;
            }
            -1 => {
                result = Err(windows::core::Error::from_thread().to_string());
                break;
            }
            _ => {}
        }
        if unsafe { IsDialogMessageW(dialog, &message) }.as_bool() {
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    unsafe {
        let _ = DestroyWindow(dialog);
        let _ = DeleteObject(HGDIOBJ(font.0));
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow(owner, true);
        let _ = SetForegroundWindow(owner);
    }
    result.map(|()| state.result)
}

unsafe extern "system" fn hotkey_dialog_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        let state = unsafe { (*create).lpCreateParams as *mut HotkeyDialogState };
        if !state.is_null() {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize) };
        }
    }
    let state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut HotkeyDialogState };
    match message {
        WM_ERASEBKGND => {
            use windows::Win32::Graphics::Gdi::*;
            unsafe {
                let mut rect = windows::Win32::Foundation::RECT::default();
                let _ = GetClientRect(hwnd, &mut rect);
                FillRect(
                    HDC(wparam.0 as *mut _),
                    &rect,
                    GetSysColorBrush(COLOR_BTNFACE),
                );
            }
            LRESULT(1)
        }

        windows::Win32::UI::WindowsAndMessaging::WM_CREATE => {
            if state.is_null() {
                return LRESULT(-1);
            }
            let state = unsafe { &mut *state };
            let instance = unsafe { GetModuleHandleW(None) }
                .map(|module| HINSTANCE(module.0))
                .unwrap_or_default();
            let instruction: Vec<u16> = if state.spanish {
                "Pulsa la combinación para hacer una captura"
                    .encode_utf16()
                    .chain(Some(0))
                    .collect()
            } else {
                "Press the shortcut to take a screenshot"
                    .encode_utf16()
                    .chain(Some(0))
                    .collect()
            };
            let _ = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    PCWSTR(instruction.as_ptr()),
                    WS_CHILD | WS_VISIBLE,
                    18,
                    14,
                    345,
                    24,
                    Some(hwnd),
                    None,
                    Some(instance),
                    None,
                )
            };
            state.hotkey_control = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    HOTKEY_CLASS,
                    w!(""),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                    18,
                    42,
                    345,
                    28,
                    Some(hwnd),
                    Some(HMENU(1001usize as *mut c_void)),
                    Some(instance),
                    None,
                )
            }
            .unwrap_or_default();
            let windows_key_text: Vec<u16> = if state.spanish {
                "Incluir la tecla Windows"
                    .encode_utf16()
                    .chain(Some(0))
                    .collect()
            } else {
                "Include the Windows key"
                    .encode_utf16()
                    .chain(Some(0))
                    .collect()
            };
            state.windows_key_control = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("BUTTON"),
                    PCWSTR(windows_key_text.as_ptr()),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_AUTOCHECKBOX as u32,
                        ),
                    18,
                    78,
                    180,
                    26,
                    Some(hwnd),
                    Some(HMENU(1002usize as *mut c_void)),
                    Some(instance),
                    None,
                )
            }
            .unwrap_or_default();
            if state.initial.modifiers & 8 != 0 {
                let _ = unsafe {
                    windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                        state.windows_key_control,
                        BM_SETCHECK,
                        Some(WPARAM(BST_CHECKED.0 as usize)),
                        Some(LPARAM(0)),
                    )
                };
            }
            let save_text: Vec<u16> = if state.spanish {
                "Guardar".encode_utf16().chain(Some(0)).collect()
            } else {
                "Save".encode_utf16().chain(Some(0)).collect()
            };
            let cancel_text: Vec<u16> = if state.spanish {
                "Cancelar".encode_utf16().chain(Some(0)).collect()
            } else {
                "Cancel".encode_utf16().chain(Some(0)).collect()
            };
            let _ = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("BUTTON"),
                    PCWSTR(save_text.as_ptr()),
                    WS_CHILD
                        | WS_TABSTOP
                        | WS_VISIBLE
                        | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
                            BS_DEFPUSHBUTTON as u32,
                        ),
                    190,
                    122,
                    80,
                    30,
                    Some(hwnd),
                    Some(HMENU(std::ptr::with_exposed_provenance_mut::<c_void>(1))),
                    Some(instance),
                    None,
                )
            };
            let _ = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("BUTTON"),
                    PCWSTR(cancel_text.as_ptr()),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                    280,
                    122,
                    83,
                    30,
                    Some(hwnd),
                    Some(HMENU(std::ptr::with_exposed_provenance_mut::<c_void>(2))),
                    Some(instance),
                    None,
                )
            };
            let mut flags = 0u32;
            if state.initial.modifiers & 1 != 0 {
                flags |= HOTKEYF_ALT;
            }
            if state.initial.modifiers & 2 != 0 {
                flags |= HOTKEYF_CONTROL;
            }
            if state.initial.modifiers & 4 != 0 {
                flags |= HOTKEYF_SHIFT;
            }
            let code = (state.initial.key & 0xff) | (flags << 8);
            let _ = unsafe {
                windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    state.hotkey_control,
                    HKM_SETHOTKEY,
                    Some(WPARAM(code as usize)),
                    Some(LPARAM(0)),
                )
            };
            LRESULT(0)
        }
        WM_COMMAND => {
            if state.is_null() {
                return LRESULT(0);
            }
            let state = unsafe { &mut *state };
            match wparam.0 & 0xffff {
                1 => {
                    let encoded = unsafe {
                        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                            state.hotkey_control,
                            HKM_GETHOTKEY,
                            Some(WPARAM(0)),
                            Some(LPARAM(0)),
                        )
                    }
                    .0 as u32;
                    let key = encoded & 0xff;
                    let flags = (encoded >> 8) & 0xff;
                    if key == 0 || key == 0x7b {
                        let text = if state.spanish {
                            "Elige una tecla disponible distinta de F12."
                        } else {
                            "Choose an available key other than F12."
                        };
                        let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
                        unsafe {
                            let _ = MessageBoxW(
                                Some(hwnd),
                                PCWSTR(text.as_ptr()),
                                w!("KGen View"),
                                windows::Win32::UI::WindowsAndMessaging::MB_OK
                                    | windows::Win32::UI::WindowsAndMessaging::MB_ICONWARNING,
                            );
                        }
                        return LRESULT(0);
                    }
                    let mut modifiers = 0u32;
                    if flags & HOTKEYF_ALT != 0 {
                        modifiers |= 1;
                    }
                    if flags & HOTKEYF_CONTROL != 0 {
                        modifiers |= 2;
                    }
                    if flags & HOTKEYF_SHIFT != 0 {
                        modifiers |= 4;
                    }
                    let windows_checked = unsafe {
                        windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                            state.windows_key_control,
                            BM_GETCHECK,
                            Some(WPARAM(0)),
                            Some(LPARAM(0)),
                        )
                    }
                    .0 == BST_CHECKED.0 as isize;
                    if windows_checked {
                        modifiers |= 8;
                    }
                    state.result = Some(CaptureHotkey { key, modifiers });
                    state.done = true;
                    LRESULT(0)
                }
                2 => {
                    state.done = true;
                    LRESULT(0)
                }
                _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
            }
        }
        WM_CLOSE => {
            if !state.is_null() {
                unsafe {
                    (*state).done = true;
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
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
    fn streamed_png_preserves_color_and_clipboard_pixels() {
        let captured_at = unsafe { GetSystemTime() };
        let path = unique_capture_path(&std::env::temp_dir(), captured_at);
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

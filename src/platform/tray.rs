use std::{
    mem::size_of,
    process::{Child, Command},
    sync::OnceLock,
};

use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, POINT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AllowSetForegroundWindow, AppendMenuW, CreatePopupMenu, DestroyMenu, FindWindowW,
                GetCursorPos, IDI_APPLICATION, IsIconic, IsWindowVisible, LoadIconW, MF_CHECKED,
                MF_GRAYED, MF_STRING, PostMessageW, RegisterWindowMessageW, SW_RESTORE,
                SetForegroundWindow, ShowWindowAsync, TPM_RETURNCMD, TPM_RIGHTBUTTON,
                TrackPopupMenu, WM_APP, WM_NULL,
            },
        },
    },
    core::{PCWSTR, w},
};

use crate::{app::VIEWER_WINDOW_CLASS, i18n::Language, platform::text::wide};

pub const WM_TRAY_ICON: u32 = WM_APP + 20;
pub const SHOW_WINDOW_COMMAND: usize = 0x7f01;
pub const ADMIN_SHORTCUT_COMMAND: usize = 0x7f03;
pub const STOP_CAPTURE_COMMAND: usize = 0x7f02;
pub const RECORD_COMMAND: usize = 0x7f04;

const TRAY_ICON_ID: u32 = 1;
static TASKBAR_CREATED_MESSAGE: OnceLock<u32> = OnceLock::new();

pub fn taskbar_created_message() -> u32 {
    *TASKBAR_CREATED_MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

pub fn add(hwnd: HWND) -> Result<(), String> {
    let module = unsafe { GetModuleHandleW(None) }.map_err(|error| error.to_string())?;
    #[allow(clippy::manual_dangling_ptr)]
    let icon = unsafe {
        LoadIconW(Some(HINSTANCE(module.0)), PCWSTR(1usize as *const u16))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
    }
    .map_err(|error| error.to_string())?;
    let mut data = icon_data(hwnd);
    data.hIcon = icon;
    data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    data.uCallbackMessage = WM_TRAY_ICON;
    let tip = wide("KGen View");
    let tip_length = tip.len().min(data.szTip.len());
    data.szTip[..tip_length].copy_from_slice(&tip[..tip_length]);

    if unsafe { Shell_NotifyIconW(NIM_ADD, &data) }.as_bool() {
        Ok(())
    } else {
        Err("No se pudo crear el icono de KGen View en la bandeja del sistema.".into())
    }
}

pub fn remove(hwnd: HWND) {
    let data = icon_data(hwnd);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &data);
    }
}

pub fn activate_viewer() -> bool {
    if let Ok(viewer) = unsafe { FindWindowW(VIEWER_WINDOW_CLASS, PCWSTR::null()) } {
        unsafe {
            if IsIconic(viewer).as_bool() || !IsWindowVisible(viewer).as_bool() {
                let _ = ShowWindowAsync(viewer, SW_RESTORE);
            }
            let _ = SetForegroundWindow(viewer);
        }
        return true;
    }
    false
}

pub fn open_viewer(starting: &mut Option<Child>) -> Result<(), String> {
    if activate_viewer() {
        *starting = None;
        return Ok(());
    }

    if let Some(child) = starting
        && child
            .try_wait()
            .map_err(|error| error.to_string())?
            .is_none()
    {
        return Ok(());
    }
    let executable = std::env::current_exe().map_err(|error| error.to_string())?;
    let child = Command::new(executable)
        .spawn()
        .map_err(|error| error.to_string())?;
    let _ = unsafe { AllowSetForegroundWindow(child.id()) };
    *starting = Some(child);
    Ok(())
}

pub fn show_context_menu(
    hwnd: HWND,
    language: Language,
    admin_shortcut: Option<bool>,
) -> Result<usize, String> {
    let menu = unsafe { CreatePopupMenu() }.map_err(|error| error.to_string())?;
    let (show, exit) = if language == Language::Spanish {
        ("Abrir KGen View", "Detener capturas y grabación")
    } else {
        ("Open KGen View", "Stop capture and recording")
    };
    let show_text = wide(show);
    let exit_text = wide(exit);
    let result = unsafe {
        (|| {
            AppendMenuW(
                menu,
                MF_STRING,
                SHOW_WINDOW_COMMAND,
                PCWSTR(show_text.as_ptr()),
            )
            .map_err(|error| error.to_string())?;
            let record = if language == Language::Spanish {
                w!("Grabar pantalla...")
            } else {
                w!("Record screen...")
            };
            AppendMenuW(menu, MF_STRING, RECORD_COMMAND, record)
                .map_err(|error| error.to_string())?;
            if let Some(active) = admin_shortcut {
                let label = if language == Language::Spanish {
                    w!("Usar los atajos en aplicaciones de administrador")
                } else {
                    w!("Use the shortcuts in administrator apps")
                };
                let flags = if active {
                    MF_STRING | MF_CHECKED | MF_GRAYED
                } else {
                    MF_STRING
                };
                AppendMenuW(menu, flags, ADMIN_SHORTCUT_COMMAND, label)
                    .map_err(|e| e.to_string())?;
            }
            AppendMenuW(
                menu,
                MF_STRING,
                STOP_CAPTURE_COMMAND,
                PCWSTR(exit_text.as_ptr()),
            )
            .map_err(|error| error.to_string())?;
            let _ = SetForegroundWindow(hwnd);
            let mut point = POINT::default();
            GetCursorPos(&mut point).map_err(|error| error.to_string())?;
            let selected = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD,
                point.x,
                point.y,
                None,
                hwnd,
                None,
            );
            PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0))
                .map_err(|error| error.to_string())?;
            Ok(selected.0 as usize)
        })()
    };
    unsafe {
        let _ = DestroyMenu(menu);
    }
    result
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    }
}

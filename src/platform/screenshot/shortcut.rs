//! Only the reserved shortcuts need an optional higher-integrity listener.
//! The existing non-elevated host owns the overlay, files and clipboard.
use super::{
    CaptureMutex, find_host,
    hook::{self, KeyboardHook},
    host_message,
};
use std::{
    cell::RefCell,
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
};
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
        },
        UI::{
            Shell::{IsUserAnAdmin, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

pub(super) const QUERY_RESERVED: u32 = WM_APP + 75;
thread_local! {
    static HELPER: RefCell<Option<OwnedHandle>> = const { RefCell::new(None) };
}

pub(super) fn menu_state() -> Option<bool> {
    if !(hook::reserved() || hook::recording()) || unsafe { IsUserAnAdmin() }.as_bool() {
        return None;
    }
    Some(HELPER.with_borrow(|slot| {
        slot.as_ref().is_some_and(|child| {
            let status = unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), 0) };
            status == WAIT_TIMEOUT
        })
    }))
}

pub(super) fn request(hwnd: HWND) -> Result<(), String> {
    if menu_state() != Some(false) {
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let path: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut launch = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(path.as_ptr()),
        lpParameters: w!("--capture-shortcut"),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    if let Err(error) = unsafe { ShellExecuteExW(&mut launch) } {
        if error.code() == ERROR_CANCELLED.to_hresult() {
            return Ok(());
        }
        return Err(format!(
            "No se pudo activar el atajo para aplicaciones de administrador: {error}"
        ));
    }
    if launch.hProcess.is_invalid() {
        return Err("Windows no inició el proceso del atajo.".into());
    }
    // SEE_MASK_NOCLOSEPROCESS transfers the process handle to this caller.
    HELPER.set(Some(unsafe {
        OwnedHandle::from_raw_handle(launch.hProcess.0)
    }));
    Ok(())
}

pub fn run_shortcut_helper() -> Result<(), String> {
    if !unsafe { IsUserAnAdmin() }.as_bool() {
        return Err("El atajo necesita autorización de Windows.".into());
    }
    let Some(host) = find_host() else {
        return Ok(());
    };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(host, Some(&mut pid)) };
    let shortcuts = host_message(host, QUERY_RESERVED).unwrap_or(0);
    if pid == 0 || shortcuts == 0 {
        return Ok(());
    }
    let process =
        unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) }.map_err(|e| e.to_string())?;
    let process = unsafe { OwnedHandle::from_raw_handle(process.0) };
    let Some(_guard) = CaptureMutex::acquire(w!(r"Local\KGenView.CaptureShortcut"), 0)? else {
        return Ok(());
    };
    if find_host() != Some(host) {
        return Ok(());
    }
    let module = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
    hook::configure(host, shortcuts & 1 != 0, shortcuts & 2 != 0);
    let _keyboard = KeyboardHook::start(module.into())?;
    wait_for_host(&process)
}

fn wait_for_host(process: &OwnedHandle) -> Result<(), String> {
    let handles = [HANDLE(process.as_raw_handle())];
    let mut message = MSG::default();
    loop {
        let signal =
            unsafe { MsgWaitForMultipleObjects(Some(&handles), false, INFINITE, QS_ALLINPUT) };
        if signal == WAIT_OBJECT_0 {
            return Ok(());
        }
        if signal.0 != WAIT_OBJECT_0.0 + 1 {
            return Err(windows::core::Error::from_thread().to_string());
        }
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            if message.message == WM_QUIT {
                return Ok(());
            }
            unsafe { DispatchMessageW(&message) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn elevation_needs_a_reserved_shortcut() {
        hook::configure(HWND::default(), false, false);
        assert!(menu_state().is_none());
    }
    #[test]
    fn helper_stops_when_host_exits() -> Result<(), String> {
        let mut host =
            std::process::Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
                .args(["--list", "--exact", "nonexistent"])
                .stdout(std::process::Stdio::null())
                .spawn()
                .map_err(|e| e.to_string())?;
        use std::os::windows::io::AsHandle;
        let process = host
            .as_handle()
            .try_clone_to_owned()
            .map_err(|e| e.to_string())?;
        wait_for_host(&process)?;
        assert!(host.wait().map_err(|e| e.to_string())?.success());
        Ok(())
    }
}

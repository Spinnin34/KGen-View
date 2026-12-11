use std::sync::OnceLock;

use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{EnableWindow, SetFocus},
            WindowsAndMessaging::{
                BS_DEFPUSHBUTTON, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT,
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL,
                GWLP_USERDATA, GetMessageW, GetWindowLongPtrW, GetWindowTextLengthW,
                GetWindowTextW, IDC_ARROW, IsDialogMessageW, LoadCursorW, MSG, RegisterClassExW,
                SW_SHOWNORMAL, SetWindowLongPtrW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE,
                WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_NCCREATE, WM_NCDESTROY,
                WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE,
                WS_EX_DLGMODALFRAME, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
            },
        },
    },
    core::{PCWSTR, w},
};

const CLASS_NAME: windows::core::PCWSTR = w!("KGenView.TextPrompt");
const ID_EDIT: usize = 1;
const ID_OK: usize = 2;
const ID_CANCEL: usize = 3;
static REGISTERED: OnceLock<bool> = OnceLock::new();

struct State {
    edit: HWND,
    done: bool,
    accepted: bool,
    result: String,
    initial: Vec<u16>,
    ok: Vec<u16>,
    cancel: Vec<u16>,
}

pub fn prompt(owner: HWND, title: &str, initial: &str) -> Option<String> {
    if !register_class() {
        return None;
    }
    let instance = unsafe { GetModuleHandleW(None).ok()? };
    let mut state = Box::new(State {
        edit: HWND::default(),
        done: false,
        accepted: false,
        result: String::new(),
        initial: wide(initial),
        ok: wide("OK"),
        cancel: wide("Cancel"),
    });
    let pointer = (&mut *state) as *mut State;
    let title = wide(title);
    let window = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            CLASS_NAME,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            460,
            154,
            Some(owner),
            None,
            Some(HINSTANCE(instance.0)),
            Some(pointer.cast()),
        )
    }
    .ok()?;
    unsafe {
        let _ = EnableWindow(owner, false);
        let _ = ShowWindow(window, SW_SHOWNORMAL);
        let _ = SetFocus(Some(state.edit));
    }
    let mut message = MSG::default();
    loop {
        if state.done {
            break;
        }
        let status = unsafe { GetMessageW(&mut message, Some(window), 0, 0) };
        if status.0 <= 0 {
            break;
        }
        if !unsafe { IsDialogMessageW(window, &message) }.as_bool() {
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    unsafe {
        let _ = EnableWindow(owner, true);
        let _ = SetFocus(Some(owner));
    }
    state.accepted.then_some(state.result)
}

fn register_class() -> bool {
    *REGISTERED.get_or_init(|| {
        let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
            return false;
        };
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW).ok() };
        let class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(prompt_proc),
            hInstance: HINSTANCE(module.0),
            hCursor: cursor.unwrap_or_default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        unsafe { RegisterClassExW(&class) != 0 }
    })
}

unsafe extern "system" fn prompt_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        let state = unsafe { (*create).lpCreateParams as *mut State };
        if !state.is_null() {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize);
            }
        }
    }
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut State };
    if pointer.is_null() {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let state = unsafe { &mut *pointer };
    match message {
        WM_CREATE => {
            let instance = unsafe { GetModuleHandleW(None) }
                .ok()
                .map(|module| HINSTANCE(module.0));
            let edit = unsafe {
                CreateWindowExW(
                    WS_EX_CLIENTEDGE,
                    w!("EDIT"),
                    PCWSTR(state.initial.as_ptr()),
                    WS_CHILD
                        | WS_VISIBLE
                        | WS_TABSTOP
                        | WS_BORDER
                        | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                    12,
                    18,
                    420,
                    28,
                    Some(hwnd),
                    Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                        ID_EDIT as *mut _,
                    )),
                    instance,
                    None,
                )
            };
            if let Ok(edit) = edit {
                state.edit = edit;
            }
            let _ = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("BUTTON"),
                    PCWSTR(state.ok.as_ptr()),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
                    268,
                    65,
                    78,
                    28,
                    Some(hwnd),
                    Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                        ID_OK as *mut _,
                    )),
                    instance,
                    None,
                )
            };
            let _ = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("BUTTON"),
                    PCWSTR(state.cancel.as_ptr()),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                    354,
                    65,
                    78,
                    28,
                    Some(hwnd),
                    Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                        ID_CANCEL as *mut _,
                    )),
                    instance,
                    None,
                )
            };
            unsafe {
                let _ = SetFocus(Some(state.edit));
            }
            LRESULT(0)
        }
        WM_COMMAND if wparam.0 as u16 as usize == ID_OK => {
            let length = unsafe { GetWindowTextLengthW(state.edit) }.max(0) as usize;
            let mut buffer = vec![0u16; length + 1];
            let count = unsafe { GetWindowTextW(state.edit, &mut buffer) }.max(0) as usize;
            state.result = String::from_utf16_lossy(&buffer[..count]);
            state.accepted = true;
            state.done = true;
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND if wparam.0 as u16 as usize == ID_CANCEL => {
            state.done = true;
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            state.done = true;
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

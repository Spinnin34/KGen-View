use std::sync::OnceLock;

use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_BTNFACE, CreateFontW, DEFAULT_CHARSET,
            DeleteObject, FW_NORMAL, GetSysColorBrush, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::EM_SETSEL,
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow},
            Input::KeyboardAndMouse::{EnableWindow, SetFocus},
            WindowsAndMessaging::{
                BS_DEFPUSHBUTTON, CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, CreateWindowExW,
                DefWindowProcW, DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, GW_OWNER,
                GWLP_USERDATA, GetMessageW, GetWindow, GetWindowLongPtrW, GetWindowRect,
                GetWindowTextLengthW, GetWindowTextW, IDC_ARROW, IsDialogMessageW, IsWindow,
                LoadCursorW, MSG, PostQuitMessage, RegisterClassExW, SW_SHOWNORMAL, SendMessageW,
                SetWindowLongPtrW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
                WM_CLOSE, WM_COMMAND, WM_CREATE, WM_NCCREATE, WM_NCDESTROY, WM_SETFONT,
                WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE,
                WS_EX_DLGMODALFRAME, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
            },
        },
    },
    core::{PCWSTR, w},
};

use crate::{i18n::Language, settings::Settings};

const CLASS_NAME: windows::core::PCWSTR = w!("KGenView.TextPrompt");
// Enter and Escape arrive as the standard IDOK and IDCANCEL commands.
const ID_OK: usize = 1;
const ID_CANCEL: usize = 2;
const ID_EDIT: usize = 100;
const CLIENT: (i32, i32) = (444, 106);
static REGISTERED: OnceLock<bool> = OnceLock::new();

struct State {
    edit: HWND,
    done: bool,
    accepted: bool,
    result: String,
    initial: Vec<u16>,
    ok: Vec<u16>,
    cancel: Vec<u16>,
    dpi: u32,
    font: HFONT,
}

impl State {
    fn px(&self, value: i32) -> i32 {
        (value * self.dpi as i32 + 48) / 96
    }
}

impl Drop for State {
    fn drop(&mut self) {
        let _ = unsafe { DeleteObject(HGDIOBJ(self.font.0)) };
    }
}

pub fn prompt(owner: HWND, title: &str, initial: &str) -> Option<String> {
    if !register_class() {
        return None;
    }
    let instance = unsafe { GetModuleHandleW(None).ok()? };
    let dpi = unsafe { GetDpiForWindow(owner) }.max(96);
    let spanish = Settings::saved_language() == Language::Spanish;
    let mut state = Box::new(State {
        edit: HWND::default(),
        done: false,
        accepted: false,
        result: String::new(),
        initial: wide(initial),
        ok: wide("OK"),
        cancel: wide(if spanish { "Cancelar" } else { "Cancel" }),
        dpi,
        font: unsafe {
            CreateFontW(
                -((9 * dpi as i32 + 36) / 72),
                0,
                0,
                0,
                FW_NORMAL.0 as i32,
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
        },
    });
    let pointer = (&mut *state) as *mut State;
    let title = wide(title);
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU;
    let mut frame = RECT {
        right: state.px(CLIENT.0),
        bottom: state.px(CLIENT.1),
        ..Default::default()
    };
    let mut parent = RECT::default();
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut frame, style, false, WS_EX_DLGMODALFRAME, dpi);
        let _ = GetWindowRect(owner, &mut parent);
    }
    let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
    let window = unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            CLASS_NAME,
            PCWSTR(title.as_ptr()),
            style,
            parent.left + (parent.right - parent.left - width) / 2,
            parent.top + (parent.bottom - parent.top - height) / 2,
            width,
            height,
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
        let status = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if status.0 <= 0 {
            if status.0 == 0 {
                unsafe { PostQuitMessage(message.wParam.0 as i32) };
            }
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
        if IsWindow(Some(window)).as_bool() {
            close(window);
        }
        let _ = EnableWindow(owner, true);
        let _ = SetFocus(Some(owner));
    }
    state.accepted.then(|| std::mem::take(&mut state.result))
}

/// The owner must accept the focus before the prompt disappears.
fn close(hwnd: HWND) {
    unsafe {
        if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
            let _ = EnableWindow(owner, true);
        }
        let _ = DestroyWindow(hwnd);
    }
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
            hbrBackground: unsafe { GetSysColorBrush(COLOR_BTNFACE) },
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
                    state.px(12),
                    state.px(18),
                    state.px(420),
                    state.px(28),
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
            let accept = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("BUTTON"),
                    PCWSTR(state.ok.as_ptr()),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_DEFPUSHBUTTON as u32),
                    state.px(268),
                    state.px(65),
                    state.px(78),
                    state.px(28),
                    Some(hwnd),
                    Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                        ID_OK as *mut _,
                    )),
                    instance,
                    None,
                )
            };
            let cancel = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("BUTTON"),
                    PCWSTR(state.cancel.as_ptr()),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP,
                    state.px(354),
                    state.px(65),
                    state.px(78),
                    state.px(28),
                    Some(hwnd),
                    Some(windows::Win32::UI::WindowsAndMessaging::HMENU(
                        ID_CANCEL as *mut _,
                    )),
                    instance,
                    None,
                )
            };
            unsafe {
                for control in [Ok(state.edit), accept, cancel].into_iter().flatten() {
                    SendMessageW(
                        control,
                        WM_SETFONT,
                        Some(WPARAM(state.font.0 as usize)),
                        Some(LPARAM(1)),
                    );
                }
                // Start with the current value selected, ready to be replaced.
                SendMessageW(state.edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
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
            close(hwnd);
            LRESULT(0)
        }
        WM_COMMAND if wparam.0 as u16 as usize == ID_CANCEL => {
            state.done = true;
            close(hwnd);
            LRESULT(0)
        }
        WM_CLOSE => {
            state.done = true;
            close(hwnd);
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

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::{
        Input::KeyboardAndMouse::{IsWindowEnabled, VK_ESCAPE, VK_RETURN},
        WindowsAndMessaging::{FindWindowW, GetDlgItem, PostMessageW, WM_KEYDOWN, WS_POPUP},
    };

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn enter_accepts_and_escape_cancels() -> windows::core::Result<()> {
        let owner = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("owner"),
                WS_POPUP | WS_VISIBLE,
                300,
                300,
                600,
                400,
                None,
                None,
                None,
                None,
            )?
        };
        for (key, expected) in [(VK_RETURN, Some("page 3")), (VK_ESCAPE, None)] {
            let typist = std::thread::spawn(move || {
                for _ in 0..200 {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    unsafe {
                        if let Ok(window) = FindWindowW(CLASS_NAME, None)
                            && let Ok(edit) = GetDlgItem(Some(window), ID_EDIT as i32)
                        {
                            let key = WPARAM(usize::from(key.0));
                            return PostMessageW(Some(edit), WM_KEYDOWN, key, LPARAM(0));
                        }
                    }
                }
                Ok(())
            });
            assert_eq!(prompt(owner, "Test", "page 3").as_deref(), expected);
            assert!(unsafe { IsWindowEnabled(owner) }.as_bool());
            typist.join().expect("typist thread")?;
        }
        unsafe { DestroyWindow(owner) }
    }
}

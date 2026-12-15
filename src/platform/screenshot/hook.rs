//! Global keyboard listener. It owns a thread whose only job is to answer Windows:
//! a low-level hook that replies late delays typing and is eventually removed.
use std::{
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use windows::Win32::{
    Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
    System::Threading::{
        GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
    },
    UI::{Input::KeyboardAndMouse::GetAsyncKeyState, WindowsAndMessaging::*},
};

use super::{HOST_HOTKEY_ID, RECORD_HOTKEY_ID, WM_CAPTURE_CANCEL};

static HOST: AtomicUsize = AtomicUsize::new(0);
static RESERVED: AtomicBool = AtomicBool::new(false);
static RECORDING: AtomicBool = AtomicBool::new(false);
/// Whether the capture and the recording key are held down.
static PRESSED: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];
static SESSION_ACTIVE: AtomicBool = AtomicBool::new(false);
static ESCAPE_PRESSED: AtomicBool = AtomicBool::new(false);

/// R, for the fixed Win+Shift+R combination.
pub(super) const RECORD_KEY: u32 = 0x52;

/// Windows removes a hook silently after repeated timeouts, for example while
/// the PC is paging. Renewing it bounds how long the shortcut can stay dead.
const RENEW_INTERVAL_MS: u32 = 30_000;

pub(super) fn configure(host: HWND, reserved: bool, recording: bool) {
    HOST.store(host.0 as usize, Relaxed);
    RESERVED.store(reserved, Relaxed);
    RECORDING.store(recording, Relaxed);
    for pressed in &PRESSED {
        pressed.store(false, Relaxed);
    }
}

/// Whether the reserved Win+Shift+S combination is the active shortcut.
pub(super) fn reserved() -> bool {
    RESERVED.load(Relaxed)
}

/// Whether Win+Shift+R starts and stops recordings.
pub(super) fn recording() -> bool {
    RECORDING.load(Relaxed)
}

pub(super) fn set_session_active(active: bool) {
    SESSION_ACTIVE.store(active, Relaxed);
}

fn post(message: u32, wparam: usize) -> bool {
    let host = HOST.load(Relaxed);
    host != 0
        && unsafe {
            PostMessageW(
                Some(HWND(host as *mut _)),
                message,
                WPARAM(wparam),
                LPARAM(0),
            )
        }
        .is_ok()
}

// Windows reserves Win+Shift+S and Win+Shift+R, so intercept the letter before
// the shell sees it.
// The hook does no capture work: it only posts to the host's normal message loop.
pub(super) unsafe extern "system" fn keyboard_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code == HC_ACTION as i32 && lparam.0 != 0 {
        let event = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        let down = matches!(wparam.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        let up = matches!(wparam.0 as u32, WM_KEYUP | WM_SYSKEYUP);
        if event.vkCode == 0x1b {
            if up && ESCAPE_PRESSED.swap(false, Relaxed) {
                return LRESULT(1);
            }
            // Keep swallowing the repeats of the Escape that closed the selection,
            // so holding it does not also reach the window underneath.
            if down && (SESSION_ACTIVE.load(Relaxed) || ESCAPE_PRESSED.load(Relaxed)) {
                if !ESCAPE_PRESSED.swap(true, Relaxed) {
                    post(WM_CAPTURE_CANCEL, 0);
                }
                return LRESULT(1);
            }
        }
        let shortcut = match event.vkCode {
            0x53 if reserved() => Some((&PRESSED[0], HOST_HOTKEY_ID)),
            RECORD_KEY if recording() => Some((&PRESSED[1], RECORD_HOTKEY_ID)),
            _ => None,
        };
        if let Some((held, hotkey)) = shortcut {
            if up && held.swap(false, Relaxed) {
                return LRESULT(1);
            }
            if down {
                if held.load(Relaxed) {
                    return LRESULT(1);
                }
                let pressed = |key| unsafe { GetAsyncKeyState(key) } < 0;
                if (pressed(0x5b) || pressed(0x5c))
                    && pressed(0x10)
                    && !pressed(0x11)
                    && !pressed(0x12)
                    && post(WM_HOTKEY, hotkey as usize)
                {
                    held.store(true, Relaxed);
                    return LRESULT(1);
                }
            }
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

fn install(instance: HINSTANCE) -> windows::core::Result<HHOOK> {
    unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(instance), 0) }
}

pub(super) struct KeyboardHook {
    thread: Option<JoinHandle<()>>,
    thread_id: u32,
}

impl KeyboardHook {
    pub(super) fn start(instance: HINSTANCE) -> Result<Self, String> {
        let module = instance.0 as usize;
        let (ready, started) = mpsc::sync_channel(1);
        let thread = thread::Builder::new()
            .name("capture-keyboard".into())
            .spawn(move || listen(HINSTANCE(module as *mut _), &ready))
            .map_err(|error| error.to_string())?;
        match started.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                thread: Some(thread),
                thread_id,
            }),
            Ok(Err(error)) => Err(error),
            Err(error) => Err(error.to_string()),
        }
    }
}

fn listen(instance: HINSTANCE, ready: &mpsc::SyncSender<Result<u32, String>>) {
    let mut message = MSG::default();
    let mut hook = match install(instance) {
        Ok(hook) => hook,
        Err(error) => {
            let _ = ready.send(Err(error.to_string()));
            return;
        }
    };
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        // Create the queue before publishing the thread identifier.
        let _ = PeekMessageW(&mut message, None, WM_USER, WM_USER, PM_NOREMOVE);
        SetTimer(None, 0, RENEW_INTERVAL_MS, None);
        let _ = ready.send(Ok(GetCurrentThreadId()));
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            // Callbacks only run while this thread waits, so no key is seen twice.
            if message.message == WM_TIMER
                && let Ok(renewed) = install(instance)
            {
                let _ = UnhookWindowsHookEx(hook);
                hook = renewed;
            }
        }
        let _ = UnhookWindowsHookEx(hook);
    }
}

impl Drop for KeyboardHook {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take()
            && unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
        {
            let _ = thread.join();
        }
        configure(HWND::default(), false, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_escape_never_reaches_the_window_under_a_closed_selection() {
        let mut event = KBDLLHOOKSTRUCT {
            vkCode: 0x1b,
            ..Default::default()
        };
        let mut send = |message: u32| {
            let event = std::ptr::from_mut(&mut event);
            unsafe {
                keyboard_proc(
                    HC_ACTION as i32,
                    WPARAM(message as usize),
                    LPARAM(event as isize),
                )
            }
        };
        set_session_active(true);
        assert_eq!(send(WM_KEYDOWN), LRESULT(1));
        set_session_active(false);
        assert_eq!(send(WM_KEYDOWN), LRESULT(1));
        assert_eq!(send(WM_KEYUP), LRESULT(1));
        assert!(!ESCAPE_PRESSED.load(Relaxed));
    }
}

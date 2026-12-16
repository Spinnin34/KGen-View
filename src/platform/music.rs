//! Optional music controls. A single background instance serves all viewer windows.
use std::{
    sync::{Arc, mpsc},
    thread,
};

use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT,
            WPARAM,
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Recovery::{RESTART_NO_REBOOT, RegisterApplicationRestart},
            Threading::CreateMutexW,
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
        UI::WindowsAndMessaging::*,
    },
    core::{Error, Result, w},
};

use crate::{
    settings::Settings,
    ui::{music::Bar, video::WM_CAPTURE_TOOLBAR_INPUT},
};

mod player;
mod session;
pub(crate) use session::COVER;

const CLASS: windows::core::PCWSTR = w!("KGenView.MusicHost");
const UPDATE: u32 = WM_APP + 81;
const CONFIG: u32 = WM_APP + 82;
pub(crate) const TIMER: usize = 0x4b51;
pub(crate) const CORNER_TIMER: usize = 0x4b52;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Action {
    Previous,
    Toggle,
    Next,
    Open,
}

#[derive(PartialEq, Eq)]
pub(crate) struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<Vec<u8>>,
}

#[derive(Clone)]
pub(crate) struct View {
    pub track: Arc<Track>,
    pub playing: bool,
    pub enabled: [bool; 3],
}

enum Event {
    Sessions,
    Playback,
    Filter,
    Track,
    Command(Action, Arc<Track>),
    Stop,
}

pub(crate) fn toggle() -> std::result::Result<(), String> {
    let enabled = !Settings::music_overlay();
    Settings::set_music_overlay(enabled);
    if Settings::music_overlay() != enabled {
        return Err("No se pudo guardar la preferencia de música.".into());
    }
    if enabled {
        start().inspect_err(|_| Settings::set_music_overlay(false))
    } else {
        refresh()
    }
}

pub(crate) fn refresh() -> std::result::Result<(), String> {
    if let Ok(host) = unsafe { FindWindowW(CLASS, None) } {
        unsafe { PostMessageW(Some(host), CONFIG, WPARAM(1), LPARAM(0)) }
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub(crate) fn start() -> std::result::Result<(), String> {
    if unsafe { FindWindowW(CLASS, None) }.is_ok() {
        return Ok(());
    }
    std::env::current_exe()
        .and_then(|path| {
            std::process::Command::new(path)
                .arg("--music-overlay")
                .spawn()
        })
        .map(|_| ())
        .map_err(|e| format!("No se pudo iniciar la barra de música: {e}"))
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_DPICHANGED => {
            let _ = unsafe { PostMessageW(Some(hwnd), CONFIG, WPARAM(0), LPARAM(0)) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

pub(crate) fn run() -> Result<()> {
    let singleton = unsafe { CreateMutexW(None, false, w!("Local\\KGenView.MusicHost"))? };
    let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let result = if exists || !Settings::music_overlay() {
        Ok(())
    } else {
        host()
    };
    let _ = unsafe { CloseHandle(singleton) };
    result
}

fn host() -> Result<()> {
    let hwnd = unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS,
            lpfnWndProc: Some(procedure),
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            CLASS,
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )?;
        let _ = RegisterApplicationRestart(w!("--music-overlay"), RESTART_NO_REBOOT);
        hwnd
    };
    if !Settings::music_overlay() {
        return Ok(());
    }
    let (events, rx) = mpsc::channel();
    let (updates, views) = mpsc::channel();
    let tx = events.clone();
    let address = hwnd.0 as usize;
    thread::Builder::new()
        .name("music-sessions".into())
        .spawn(move || {
            let publish = |view| {
                if updates.send(view).is_ok() {
                    let _ = unsafe {
                        PostMessageW(Some(HWND(address as *mut _)), UPDATE, WPARAM(0), LPARAM(0))
                    };
                }
            };
            let result = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.and_then(|()| {
                let result = session::listen(tx, rx, |view| publish(Ok(view)));
                unsafe { RoUninitialize() };
                result
            });
            if let Err(error) = result {
                publish(Err(error));
            }
        })
        .map_err(|_| Error::from(windows::Win32::Foundation::E_FAIL))?;

    let mut bar: Option<Bar> = None;
    let mut message = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut message, None, 0, 0) }.0 {
            -1 => return Err(Error::from_thread()),
            0 => break,
            _ => {}
        }
        match message.message {
            UPDATE if message.hwnd == hwnd => {
                if let Some(view) = views.try_iter().last() {
                    let view = view?;
                    if view.is_some() && bar.is_none() {
                        bar = Some(Bar::new(hwnd)?);
                    }
                    if let Some(bar) = &mut bar {
                        bar.update(view)?;
                    }
                }
            }
            CONFIG if message.hwnd == hwnd => {
                if !Settings::music_overlay() {
                    break;
                }
                if message.wParam.0 != 0 {
                    let _ = events.send(Event::Filter);
                }
                if let Some(bar) = &mut bar {
                    bar.relayout()?;
                }
            }
            WM_TIMER if message.hwnd == hwnd && message.wParam.0 == CORNER_TIMER => {
                if let Some(bar) = &mut bar {
                    bar.check_corner()?;
                }
            }
            WM_TIMER if message.hwnd == hwnd && message.wParam.0 == TIMER => {
                if let Some(bar) = &mut bar {
                    bar.tick()?;
                }
            }
            WM_CAPTURE_TOOLBAR_INPUT if message.hwnd == hwnd => {
                if let Some(bar) = &mut bar
                    && let Some((action, track)) =
                        bar.input(message.wParam.0 as u32, message.lParam)?
                {
                    let _ = events.send(Event::Command(action, track));
                }
            }
            _ => unsafe {
                DispatchMessageW(&message);
            },
        }
    }
    let _ = events.send(Event::Stop);
    Ok(())
}

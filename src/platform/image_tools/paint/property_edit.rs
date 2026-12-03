use std::cell::Cell;

use super::*;
use windows::Win32::UI::{
    Controls::{EM_GETFIRSTVISIBLELINE, EM_GETLINECOUNT, EM_GETRECT, EM_LINESCROLL},
    Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
    Shell::RemoveWindowSubclass,
};

struct EditFrame {
    dark: bool,
    rail: i32,
    line_height: i32,
    wheel_delta: Cell<i32>,
    drag_offset: Cell<Option<i32>>,
}

pub(in crate::platform::image_tools) fn install(
    hwnd: HWND,
    dark: bool,
    multiline: bool,
    rail: i32,
) {
    if hwnd.0.is_null() {
        return;
    }
    let frame = Box::new(EditFrame {
        dark,
        rail: if multiline { rail.max(4) } else { 0 },
        line_height: if multiline { line_height(hwnd) } else { 1 },
        wheel_delta: Cell::new(0),
        drag_offset: Cell::new(None),
    });
    let data = Box::into_raw(frame);
    unsafe {
        if !SetWindowSubclass(hwnd, Some(edit_proc), 1, data as usize).as_bool() {
            drop(Box::from_raw(data));
            let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
            SetWindowLongPtrW(hwnd, GWL_STYLE, style | WS_BORDER.0 as isize);
        }
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let frame = unsafe { &*(data as *const EditFrame) };
    match message {
        WM_NCDESTROY => unsafe {
            let _ = RemoveWindowSubclass(hwnd, Some(edit_proc), id);
            drop(Box::from_raw(data as *mut EditFrame));
            DefSubclassProc(hwnd, message, wparam, lparam)
        },
        WM_NCCALCSIZE => {
            let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
            // Both forms of WM_NCCALCSIZE start with the new client rectangle.
            if let Some(client) = unsafe { (lparam.0 as *mut RECT).as_mut() } {
                client.left += 1;
                client.top += 1;
                client.right = (client.right - frame.rail - 1).max(client.left);
                client.bottom = (client.bottom - 1).max(client.top);
            }
            result
        }
        WM_NCPAINT => {
            let dc = unsafe { GetWindowDC(Some(hwnd)) };
            if !dc.0.is_null() {
                paint_frame(hwnd, dc, frame);
                unsafe { ReleaseDC(Some(hwnd), dc) };
            }
            LRESULT(0)
        }
        WM_PRINT => {
            let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
            if lparam.0 & PRF_NONCLIENT as isize != 0 {
                paint_frame(hwnd, HDC(wparam.0 as *mut c_void), frame);
            }
            result
        }
        WM_MOUSEWHEEL if frame.rail > 0 => {
            let delta = frame.wheel_delta.get() + (wparam.0 >> 16) as i16 as i32;
            frame.wheel_delta.set(delta % WHEEL_DELTA as i32);
            let steps = delta / WHEEL_DELTA as i32;
            if steps != 0 {
                let mut lines = 3u32;
                let _ = unsafe {
                    SystemParametersInfoW(
                        SPI_GETWHEELSCROLLLINES,
                        0,
                        Some(std::ptr::from_mut(&mut lines).cast()),
                        Default::default(),
                    )
                };
                // SPI_GETWHEELSCROLLLINES uses UINT_MAX for page scrolling.
                let lines = if lines == u32::MAX {
                    visible_lines(hwnd, frame.line_height)
                } else {
                    lines.min(i32::MAX as u32) as i32
                };
                scroll(hwnd, (-steps).saturating_mul(lines));
            }
            LRESULT(0)
        }
        WM_NCHITTEST if rail_hit(hwnd, frame.rail, lparam).is_some() => LRESULT(HTBORDER as isize),
        WM_NCLBUTTONDOWN if frame.rail > 0 => {
            if let Some((y, rect)) = rail_hit(hwnd, frame.rail, lparam)
                && let Some(metrics) = scrollbar(hwnd, frame, rect)
            {
                if y >= metrics.thumb.top && y < metrics.thumb.bottom {
                    frame.drag_offset.set(Some(y - metrics.thumb.top));
                    unsafe { SetCapture(hwnd) };
                } else {
                    let pages = if y < metrics.thumb.top { -1 } else { 1 };
                    scroll(hwnd, pages * visible_lines(hwnd, frame.line_height));
                }
                LRESULT(0)
            } else {
                unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
            }
        }
        WM_MOUSEMOVE if frame.drag_offset.get().is_some() => {
            let mut bounds = RECT::default();
            if let Some(offset) = frame.drag_offset.get()
                && unsafe { GetWindowRect(hwnd, &mut bounds) }.is_ok()
                && let Some(metrics) = scrollbar(hwnd, frame, frame_rect(bounds))
                && metrics.travel > 0
            {
                let y = (lparam.0 >> 16) as i16 as i32 + 1;
                let position = (y - offset - 3).clamp(0, metrics.travel);
                let target = (i64::from(position) * i64::from(metrics.max_first)
                    / i64::from(metrics.travel)) as i32;
                scroll(hwnd, target - metrics.first);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP if frame.drag_offset.take().is_some() => {
            let _ = unsafe { ReleaseCapture() };
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            frame.drag_offset.set(None);
            unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
        }
        _ => {
            let refresh = matches!(message, WM_SETFOCUS | WM_KILLFOCUS)
                || (frame.rail > 0
                    && matches!(
                        message,
                        WM_KEYDOWN | WM_CHAR | WM_LBUTTONUP | WM_SETTEXT | WM_PASTE | WM_CUT
                    ));
            let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
            if refresh {
                refresh_frame(hwnd);
            }
            result
        }
    }
}

fn scroll(hwnd: HWND, lines: i32) {
    if lines != 0 {
        unsafe {
            SendMessageW(hwnd, EM_LINESCROLL, None, Some(LPARAM(lines as isize)));
        }
        refresh_frame(hwnd);
    }
}

fn refresh_frame(hwnd: HWND) {
    let _ = unsafe { RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_FRAME) };
}

fn frame_rect(bounds: RECT) -> RECT {
    RECT {
        right: bounds.right - bounds.left,
        bottom: bounds.bottom - bounds.top,
        ..Default::default()
    }
}

fn rail_hit(hwnd: HWND, rail: i32, point: LPARAM) -> Option<(i32, RECT)> {
    if rail == 0 {
        return None;
    }
    let mut bounds = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut bounds) }.ok()?;
    let x = point.0 as i16 as i32;
    let y = (point.0 >> 16) as i16 as i32;
    (x >= bounds.right - rail - 1
        && x < bounds.right - 1
        && y > bounds.top
        && y < bounds.bottom - 1)
        .then(|| (y - bounds.top, frame_rect(bounds)))
}

fn paint_frame(hwnd: HWND, dc: HDC, frame: &EditFrame) {
    let mut bounds = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut bounds) }.is_err() {
        return;
    }
    let rect = frame_rect(bounds);
    let (_, input) = colors(frame.dark);
    let tone = if unsafe { GetFocus() } == hwnd {
        if frame.dark { 0x00e5b163 } else { 0x00955f00 }
    } else if frame.dark {
        0x00676767
    } else {
        0x00aeaeae
    };
    if frame.rail > 0 {
        fill(
            dc,
            &RECT {
                left: rect.right - frame.rail - 1,
                right: rect.right - 1,
                top: 1,
                bottom: rect.bottom - 1,
            },
            input.0,
        );
        if let Some(metrics) = scrollbar(hwnd, frame, rect) {
            fill(
                dc,
                &metrics.thumb,
                if frame.dark { 0x00777777 } else { 0x00909090 },
            );
        }
    }
    shape_frame(dc, rect, tone);
}

fn line_height(hwnd: HWND) -> i32 {
    let mut metrics = TEXTMETRICW::default();
    unsafe {
        let dc = GetDC(Some(hwnd));
        if !dc.0.is_null() {
            let old = SelectObject(dc, HGDIOBJ(send(hwnd, WM_GETFONT, 0) as *mut c_void));
            let _ = GetTextMetricsW(dc, &mut metrics);
            SelectObject(dc, old);
            ReleaseDC(Some(hwnd), dc);
        }
    }
    metrics.tmHeight.max(1)
}

fn visible_lines(hwnd: HWND, line_height: i32) -> i32 {
    let mut area = RECT::default();
    unsafe {
        SendMessageW(
            hwnd,
            EM_GETRECT,
            None,
            Some(LPARAM(std::ptr::from_mut(&mut area) as isize)),
        );
    }
    ((area.bottom - area.top) / line_height).max(1)
}

struct Scrollbar {
    thumb: RECT,
    first: i32,
    travel: i32,
    max_first: i32,
}

fn scrollbar(hwnd: HWND, frame: &EditFrame, rect: RECT) -> Option<Scrollbar> {
    let count = send(hwnd, EM_GETLINECOUNT, 0) as i32;
    let visible = visible_lines(hwnd, frame.line_height);
    let track = rect.bottom - 6;
    if count <= visible || track < 8 {
        return None;
    }
    let max_first = count - visible;
    let first = (send(hwnd, EM_GETFIRSTVISIBLELINE, 0) as i32).clamp(0, max_first);
    let height = ((i64::from(track) * i64::from(visible)) / i64::from(count)) as i32;
    let height = height.clamp(8, track);
    let travel = track - height;
    let top = 3 + ((i64::from(travel) * i64::from(first)) / i64::from(max_first)) as i32;
    let x = rect.right - 1 - frame.rail / 2;
    Some(Scrollbar {
        thumb: RECT {
            left: x - 1,
            right: x + 2,
            top,
            bottom: top + height,
        },
        first,
        travel,
        max_first,
    })
}

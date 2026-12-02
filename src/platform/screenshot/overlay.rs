use std::{cell::Cell, mem::size_of};

use windows::{
    Win32::{
        Foundation::{COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BLACK_BRUSH, BeginPaint, CombineRgn, CreateRectRgn, DeleteObject, EndPaint, FillRect,
            FrameRect, GetMonitorInfoW, GetStockObject, HBRUSH, HGDIOBJ, HRGN, InvalidateRect,
            InvalidateRgn, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, PAINTSTRUCT,
            RGN_DIFF, RGN_ERROR, RGN_XOR, SetWindowRgn, UpdateWindow, WHITE_BRUSH,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{
                GetCapture, ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE, VK_RETURN,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use super::{
    DESKTOP_SHADE_ALPHA,
    pixels::{CapturePixels, DesktopFrame, dimensions, intersect},
    register_window_class,
};
use crate::ui::screenshot::{Action, CaptureToolbar};

const CLASS: PCWSTR = w!("KGenView.CaptureOverlay");
const NON_FULLSCREEN: PCWSTR = w!("NonRudeHWND");
const REDRAW_TIMER: usize = 0x4b48;
const REDRAW_INTERVAL_MS: u32 = 16;

#[derive(Clone, Copy)]
struct Drag {
    start: POINT,
    end: POINT,
}

fn selection(desktop: RECT, drag: Drag) -> Option<RECT> {
    let rect = intersect(
        desktop,
        RECT {
            left: drag.start.x.min(drag.end.x),
            top: drag.start.y.min(drag.end.y),
            right: drag.start.x.max(drag.end.x).saturating_add(1),
            bottom: drag.start.y.max(drag.end.y).saturating_add(1),
        },
    );
    let (width, height) = dimensions(rect);
    (width >= 2 && height >= 2).then_some(rect)
}

struct OverlayState {
    desktop: RECT,
    monitor: RECT,
    frame: Option<DesktopFrame>,
    drag: Cell<Option<Drag>>,
    displayed: Cell<Option<RECT>>,
    timer_active: Cell<bool>,
    completed: Cell<Option<Completion>>,
}

#[derive(Clone, Copy)]
pub(super) enum Completion {
    Save(RECT),
    Cancel,
}

pub(super) struct CaptureSession {
    hwnd: HWND,
    toolbar: Option<CaptureToolbar>,
    state: Box<OverlayState>,
}

impl CaptureSession {
    pub(super) fn register(instance: HINSTANCE) -> Result<(), String> {
        register_window_class(
            CLASS,
            Some(window_proc),
            instance,
            IDC_CROSS,
            Default::default(),
        )
    }

    pub(super) fn new(
        owner: HWND,
        instance: HINSTANCE,
        spanish: bool,
        freeze: bool,
    ) -> Result<Self, String> {
        let left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
        let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
        if width <= 0 || height <= 0 {
            return Err("Windows no informó del tamaño de la pantalla.".into());
        }
        let desktop = RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        let monitor =
            unsafe { MonitorFromPoint(cursor().unwrap_or_default(), MONITOR_DEFAULTTOPRIMARY) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
            info.rcMonitor = desktop;
            info.rcWork = desktop;
        }
        let mut dpi = 96;
        let mut dpi_y = 96;
        let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) };
        let mut state = Box::new(OverlayState {
            desktop,
            monitor: intersect(desktop, info.rcMonitor),
            frame: freeze
                .then(|| DesktopFrame::grab(desktop, true))
                .transpose()?,
            drag: Cell::new(None),
            displayed: Cell::new(None),
            timer_active: Cell::new(false),
            completed: Cell::new(None),
        });
        let mut style = WS_EX_TOOLWINDOW;
        if !freeze {
            style |= WS_EX_LAYERED;
        }
        let hwnd = unsafe {
            CreateWindowExW(
                style,
                CLASS,
                w!("KGen View Screen Capture"),
                WS_POPUP,
                left,
                top,
                width,
                height,
                Some(owner),
                None,
                Some(instance),
                Some((&mut *state as *mut OverlayState).cast()),
            )
        }
        .map_err(|error| error.to_string())?;
        let mut session = Self {
            hwnd,
            toolbar: None,
            state,
        };
        unsafe {
            // Opt out of Explorer's full-screen detection before showing the overlay.
            SetPropW(
                hwnd,
                NON_FULLSCREEN,
                Some(HANDLE(std::ptr::without_provenance_mut(1))),
            )
            .map_err(|error| error.to_string())?;
            if !freeze {
                SetLayeredWindowAttributes(hwnd, COLORREF(0), DESKTOP_SHADE_ALPHA, LWA_ALPHA)
                    .map_err(|error| error.to_string())?;
            }
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                left,
                top,
                width,
                height,
                SWP_SHOWWINDOW | SWP_NOACTIVATE,
            )
            .map_err(|error| error.to_string())?;
            let _ = UpdateWindow(hwnd);
            let _ = SetForegroundWindow(hwnd);
            if GetForegroundWindow() == hwnd {
                let _ = SetFocus(Some(hwnd));
            }
        }
        session.toolbar = Some(
            CaptureToolbar::new(hwnd, info.rcWork, dpi, spanish, freeze)
                .map_err(|error| format!("No se pudo abrir la barra de captura: {error}"))?,
        );
        Ok(session)
    }

    pub(super) fn window(&self) -> HWND {
        self.hwnd
    }

    pub(super) fn completion(&self) -> Option<Completion> {
        self.state.completed.get()
    }

    pub(super) fn sync_toolbar(&mut self) -> Result<(), String> {
        if let Some(toolbar) = &mut self.toolbar {
            toolbar
                .set_selecting(self.state.displayed.get().is_some())
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    pub(super) fn toolbar_input(&mut self, command: u32, point: LPARAM) -> Result<(), String> {
        if self.completion().is_none()
            && let Some(toolbar) = &mut self.toolbar
        {
            match toolbar
                .input(command, point)
                .map_err(|error| error.to_string())?
            {
                Some(Action::FullScreen) => self
                    .state
                    .finish(self.hwnd, Completion::Save(self.state.monitor)),
                Some(Action::Cancel) => self.state.finish(self.hwnd, Completion::Cancel),
                None => {}
            }
        }
        Ok(())
    }

    pub(super) fn capture(mut self, rect: RECT) -> Result<CapturePixels, String> {
        // Hide both capture surfaces before reading the live desktop. A frozen
        // selection always reads the frame taken before either window existed.
        self.close();
        if let Some(frame) = self.state.frame.take() {
            return frame.pixels(rect);
        }
        let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
        DesktopFrame::grab(rect, false)?.pixels(rect)
    }

    fn close(&mut self) {
        self.toolbar = None;
        let hwnd = std::mem::take(&mut self.hwnd);
        if unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        self.close();
    }
}

fn cursor() -> Option<POINT> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.ok().map(|()| point)
}

impl OverlayState {
    fn event_point(&self, packed: LPARAM) -> Option<POINT> {
        let (width, height) = dimensions(self.desktop);
        if width > i32::from(i16::MAX) || height > i32::from(i16::MAX) {
            return cursor();
        }
        Some(POINT {
            x: self.desktop.left + i32::from(packed.0 as i16),
            y: self.desktop.top + i32::from((packed.0 >> 16) as i16),
        })
    }

    fn finish(&self, hwnd: HWND, completion: Completion) {
        if self.completed.get().is_none() {
            self.completed.set(Some(completion));
            self.stop_drag(hwnd);
        }
    }

    fn stop_drag(&self, hwnd: HWND) {
        self.drag.set(None);
        self.stop_timer(hwnd);
        unsafe {
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
        }
    }

    fn stop_timer(&self, hwnd: HWND) {
        if self.timer_active.replace(false) {
            let _ = unsafe { KillTimer(Some(hwnd), REDRAW_TIMER) };
        }
    }

    fn visual_selection(&self, hwnd: HWND, next: Option<RECT>) {
        let next = next.map(|rect| to_client(rect, self.desktop));
        let previous = self.displayed.replace(next);
        if previous == next {
            return;
        }
        if self.frame.is_some() {
            // Repaint the highlight change plus the old and new outlines.
            if let (Some(a), Some(b)) = (previous, next) {
                let a = Region::new(a);
                let b = Region::new(b);
                unsafe {
                    if a.combine(&b, RGN_XOR) {
                        let _ = InvalidateRgn(hwnd, Some(a.0), false);
                    } else {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            } else if let Some(rect) = previous.or(next) {
                let _ = unsafe { InvalidateRect(Some(hwnd), Some(&rect), false) };
            }
        } else {
            let (width, height) = dimensions(self.desktop);
            let region = Region::new(RECT {
                right: width,
                bottom: height,
                ..RECT::default()
            });
            let changed = next.is_none_or(|rect| region.combine(&Region::new(rect), RGN_DIFF));
            if changed
                && !region.0.is_invalid()
                && unsafe { SetWindowRgn(hwnd, Some(region.0), true) } != 0
            {
                // Windows owns the region after SetWindowRgn succeeds.
                std::mem::forget(region);
            }
        }
        for rect in [previous, next].into_iter().flatten() {
            invalidate_outline(hwnd, rect);
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_NCCREATE {
        let create = lparam.0 as *const CREATESTRUCTW;
        let state = unsafe { (*create).lpCreateParams };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, state as isize) };
    }
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const OverlayState;
    let Some(state) = (unsafe { ptr.as_ref() }) else {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    };
    match message {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            unsafe {
                let hdc = BeginPaint(hwnd, &mut paint);
                let rect = state.displayed.get();
                if let Some(frame) = &state.frame {
                    frame.paint(hdc, paint.rcPaint, rect);
                } else {
                    let _ = FillRect(hdc, &paint.rcPaint, HBRUSH(GetStockObject(BLACK_BRUSH).0));
                }
                if let Some(rect) = rect {
                    let _ = FrameRect(hdc, &expand(rect, 2), HBRUSH(GetStockObject(BLACK_BRUSH).0));
                    let _ = FrameRect(hdc, &expand(rect, 1), HBRUSH(GetStockObject(WHITE_BRUSH).0));
                }
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if state.completed.get().is_none()
                && state.drag.get().is_none()
                && let Some(point) = state.event_point(lparam)
            {
                state.drag.set(Some(Drag {
                    start: point,
                    end: point,
                }));
                unsafe { SetCapture(hwnd) };
                if unsafe { GetCapture() } != hwnd {
                    state.finish(hwnd, Completion::Cancel);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(mut drag) = state.drag.get()
                && let Some(point) = state.event_point(lparam)
                && drag.end != point
            {
                drag.end = point;
                state.drag.set(Some(drag));
                if !state.timer_active.get() {
                    let timer =
                        unsafe { SetTimer(Some(hwnd), REDRAW_TIMER, REDRAW_INTERVAL_MS, None) };
                    state.timer_active.set(timer != 0);
                    if timer == 0 {
                        state.visual_selection(hwnd, selection(state.desktop, drag));
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == REDRAW_TIMER => {
            state.stop_timer(hwnd);
            state.visual_selection(
                hwnd,
                state
                    .drag
                    .get()
                    .and_then(|drag| selection(state.desktop, drag)),
            );
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(mut drag) = state.drag.get() {
                if let Some(point) = state.event_point(lparam) {
                    drag.end = point;
                }
                if let Some(rect) = selection(state.desktop, drag) {
                    state.finish(hwnd, Completion::Save(rect));
                } else {
                    state.stop_drag(hwnd);
                    state.visual_selection(hwnd, None);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == VK_RETURN.0 as usize => {
            if state.drag.get().is_none() {
                state.finish(hwnd, Completion::Save(state.monitor));
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == VK_ESCAPE.0 as usize => {
            state.finish(hwnd, Completion::Cancel);
            LRESULT(0)
        }
        WM_RBUTTONUP | WM_CANCELMODE | WM_CLOSE | WM_DISPLAYCHANGE => {
            state.finish(hwnd, Completion::Cancel);
            LRESULT(0)
        }
        WM_CAPTURECHANGED if state.drag.get().is_some() => {
            state.finish(hwnd, Completion::Cancel);
            LRESULT(0)
        }
        WM_ACTIVATE if wparam.0 & 0xffff == WA_INACTIVE as usize => {
            state.finish(hwnd, Completion::Cancel);
            LRESULT(0)
        }
        WM_NCDESTROY => {
            state.finish(hwnd, Completion::Cancel);
            unsafe {
                let _ = RemovePropW(hwnd, NON_FULLSCREEN);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

fn to_client(rect: RECT, desktop: RECT) -> RECT {
    RECT {
        left: rect.left - desktop.left,
        top: rect.top - desktop.top,
        right: rect.right - desktop.left,
        bottom: rect.bottom - desktop.top,
    }
}

fn expand(rect: RECT, pixels: i32) -> RECT {
    RECT {
        left: rect.left - pixels,
        top: rect.top - pixels,
        right: rect.right + pixels,
        bottom: rect.bottom + pixels,
    }
}

fn invalidate_outline(hwnd: HWND, rect: RECT) {
    let RECT {
        left,
        top,
        right,
        bottom,
    } = rect;
    let strips = [
        RECT {
            left: left - 2,
            top: top - 2,
            right: right + 2,
            bottom: top + 2,
        },
        RECT {
            left: left - 2,
            top: bottom - 2,
            right: right + 2,
            bottom: bottom + 2,
        },
        RECT {
            left: left - 2,
            top,
            right: left + 2,
            bottom,
        },
        RECT {
            left: right - 2,
            top,
            right: right + 2,
            bottom,
        },
    ];
    for strip in strips {
        let _ = unsafe { InvalidateRect(Some(hwnd), Some(&strip), false) };
    }
}

struct Region(HRGN);

impl Region {
    fn new(rect: RECT) -> Self {
        Self(unsafe { CreateRectRgn(rect.left, rect.top, rect.right, rect.bottom) })
    }

    fn combine(
        &self,
        other: &Self,
        operation: windows::Win32::Graphics::Gdi::RGN_COMBINE_MODE,
    ) -> bool {
        !self.0.is_invalid()
            && !other.0.is_invalid()
            && unsafe { CombineRgn(Some(self.0), Some(self.0), Some(other.0), operation) }
                != RGN_ERROR
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selection_includes_the_last_pixel_in_either_drag_direction() {
        let desktop = RECT {
            left: -1920,
            top: -180,
            right: 1920,
            bottom: 1080,
        };
        let first = POINT {
            x: desktop.left,
            y: desktop.top,
        };
        let last = POINT {
            x: desktop.right - 1,
            y: desktop.bottom - 1,
        };
        assert_eq!(
            selection(
                desktop,
                Drag {
                    start: first,
                    end: last
                }
            ),
            Some(desktop)
        );
        assert_eq!(
            selection(
                desktop,
                Drag {
                    start: last,
                    end: first
                }
            ),
            Some(desktop)
        );
        assert_eq!(
            selection(
                desktop,
                Drag {
                    start: first,
                    end: first
                }
            ),
            None
        );
    }
}

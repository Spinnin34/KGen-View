use std::{
    cell::Cell,
    mem::size_of,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{COLORREF, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BLACK_BRUSH, BeginPaint, DC_BRUSH, EndPaint, ExcludeClipRect, FillRect, FrameRect,
            GetMonitorInfoW, GetStockObject, HBRUSH, InvalidateRect, MONITOR_DEFAULTTOPRIMARY,
            MONITORINFO, MonitorFromPoint, PAINTSTRUCT, RestoreDC, SaveDC, SetDCBrushColor,
            UpdateWindow,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, GetCapture, ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE,
                VK_LBUTTON, VK_RBUTTON, VK_RETURN,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

use super::{
    DESKTOP_SHADE_ALPHA,
    pixels::{CapturePixels, DesktopFrame, color_hex, dimensions, intersect, sample_color},
    register_window_class,
};
use crate::ui::screenshot::{Action, CaptureToolbar, ToolbarResources};

const CLASS: PCWSTR = w!("KGenView.CaptureOverlay");
const NON_FULLSCREEN: PCWSTR = w!("NonRudeHWND");
const RELEASE_TIMER: usize = 0x4b49;
const RELEASE_DELAY: Duration = Duration::from_millis(55);

fn primary_down() -> bool {
    unsafe {
        let key = if GetSystemMetrics(SM_SWAPBUTTON) != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        GetAsyncKeyState(key.0 as i32) < 0
    }
}

const ENTRANCE_TIMER: usize = 0x4b48;
const CLEAR_KEY: COLORREF = COLORREF(0x00ff00ff);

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

struct PickerCursor(HCURSOR);
impl Drop for PickerCursor {
    fn drop(&mut self) {
        unsafe {
            if GetCursor() == self.0 {
                let _ = SetCursor(LoadCursorW(None, IDC_ARROW).ok());
            }
            let _ = DestroyCursor(self.0);
        }
    }
}

struct OverlayState {
    picker_cursor: PickerCursor,
    desktop: RECT,
    monitor: RECT,
    frame: Option<DesktopFrame>,
    release: Cell<Option<(Instant, Drag)>>,
    drag: Cell<Option<Drag>>,
    displayed: Cell<Option<RECT>>,
    painted_at: Cell<Instant>,
    pending: Cell<Option<RECT>>,
    completed: Cell<Option<Completion>>,
    eyedropper: Cell<bool>,
    eyedropper_click: Cell<bool>,
    preview_point: Cell<Option<POINT>>,
    sample_requested: Cell<Option<POINT>>,
    hiding_for_capture: Cell<bool>,
}

#[derive(Clone, Copy)]
pub(super) enum Completion {
    Save(RECT),
    Record,
    Cancel,
}

pub(super) struct CaptureSession {
    hwnd: HWND,
    owner: HWND,
    toolbar: Option<CaptureToolbar>,
    picker_frame: Option<DesktopFrame>,
    state: Box<OverlayState>,
}

fn show_sample(
    toolbar: &mut CaptureToolbar,
    point: POINT,
    desktop: RECT,
    pixel: [u8; 4],
) -> Result<(), String> {
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let bounds = if unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        info.rcMonitor
    } else {
        desktop
    };
    let [b, g, r, _] = pixel;
    toolbar
        .show_color(
            point,
            bounds,
            u32::from_be_bytes([0, r, g, b]),
            &color_hex(pixel),
        )
        .map_err(|e| e.to_string())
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

    /// Without `resources` the overlay only selects and shows no toolbar.
    pub(super) fn new(
        owner: HWND,
        instance: HINSTANCE,
        spanish: bool,
        freeze: bool,
        resources: Option<&mut ToolbarResources>,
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
        let cursor_size = (24 * dpi.max(96) / 96) as i32;
        let picker = unsafe {
            CreateIconFromResourceEx(
                include_bytes!(concat!(env!("OUT_DIR"), "/picker.cursor")),
                false,
                0x30000,
                cursor_size,
                cursor_size,
                LR_DEFAULTCOLOR,
            )
        }
        .map_err(|e| e.to_string())?;
        // Without memory for a still copy, a live selection is better than none.
        let frame = freeze
            .then(|| DesktopFrame::grab(desktop, true).ok())
            .flatten();
        let freeze = frame.is_some();
        let mut state = Box::new(OverlayState {
            picker_cursor: PickerCursor(HCURSOR(picker.0)),
            desktop,
            monitor: intersect(desktop, info.rcMonitor),
            frame,
            release: Cell::new(None),
            drag: Cell::new(None),
            displayed: Cell::new(None),
            painted_at: Cell::new(Instant::now()),
            pending: Cell::new(None),
            completed: Cell::new(None),
            eyedropper: Cell::new(false),
            eyedropper_click: Cell::new(false),
            preview_point: Cell::new(None),
            sample_requested: Cell::new(None),
            hiding_for_capture: Cell::new(false),
        });
        let style = WS_EX_TOOLWINDOW | WS_EX_LAYERED;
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
            owner,
            toolbar: None,
            picker_frame: None,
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
            session.set_opacity(freeze)?;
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
        super::hook::set_session_active(true);
        // Selecting still works if the toolbar cannot be drawn.
        match resources
            .map(|shared| CaptureToolbar::new(hwnd, info.rcWork, dpi, spanish, freeze, shared))
            .transpose()
        {
            Ok(toolbar) => session.toolbar = toolbar,
            Err(error) => eprintln!("KGen View could not open the capture toolbar: {error}"),
        }
        if let Some(toolbar) = &mut session.toolbar
            && toolbar.entering()
            && unsafe { SetTimer(Some(hwnd), ENTRANCE_TIMER, 15, None) } == 0
            && toolbar.finish_entrance().is_err()
        {
            session.toolbar = None;
        }
        Ok(session)
    }

    pub(super) fn window(&self) -> HWND {
        self.hwnd
    }

    pub(super) fn completion(&self) -> Option<Completion> {
        self.state.completed.get()
    }

    /// A drawing failure only removes the toolbar, never the selection in progress.
    pub(super) fn sync_toolbar(&mut self) {
        if let Err(error) = self.update_toolbar() {
            eprintln!("KGen View could not update the capture toolbar: {error}");
            self.toolbar = None;
        }
    }

    fn update_toolbar(&mut self) -> Result<(), String> {
        if let Some(toolbar) = &mut self.toolbar {
            if let Some(point) = self.state.preview_point.take()
                && self.state.eyedropper.get()
                && let Ok(pixel) = sample_color(
                    self.state.frame.as_ref().or(self.picker_frame.as_ref()),
                    point,
                )
            {
                show_sample(toolbar, point, self.state.desktop, pixel)?;
            }
            let entering = toolbar.entering();
            toolbar
                .set_selecting(
                    self.state.drag.get().is_some(),
                    self.state.pending.get().map(dimensions),
                )
                .map_err(|error| error.to_string())?;
            if entering && !toolbar.entering() {
                let _ = unsafe { KillTimer(Some(self.hwnd), ENTRANCE_TIMER) };
            }
        }
        Ok(())
    }

    pub(super) fn toolbar_input(&mut self, command: u32, point: LPARAM) -> Result<(), String> {
        if self.completion().is_some() || self.state.drag.get().is_some() {
            return Ok(());
        }
        let action = self
            .toolbar
            .as_mut()
            .map(|toolbar| toolbar.input(command, point))
            .transpose()
            .map_err(|error| error.to_string())?
            .flatten();
        match action {
            Some(Action::FullScreen) => {
                self.set_picker(false)?;
                self.state.monitor_click(self.hwnd);
            }
            Some(Action::Cancel) => self.state.finish(self.hwnd, Completion::Cancel),
            Some(Action::Record) => self.state.finish(self.hwnd, Completion::Record),
            Some(Action::Freeze) => self.toggle_frozen()?,
            Some(Action::Eyedropper | Action::Region) => {
                self.state.pending.set(None);
                self.state.visual_selection(self.hwnd, None);
                self.set_picker(
                    action == Some(Action::Eyedropper) && !self.state.eyedropper.get(),
                )?;
            }
            None => {}
        }
        Ok(())
    }

    pub(super) fn take_sample_request(&self) -> Option<POINT> {
        self.state.sample_requested.take()
    }

    pub(super) fn sample_at(&mut self, point: POINT) -> Result<(), String> {
        let pixel = sample_color(
            self.state.frame.as_ref().or(self.picker_frame.as_ref()),
            point,
        )?;
        crate::platform::clipboard::try_copy_text(self.owner, &color_hex(pixel))?;
        crate::platform::sounds::play(crate::platform::sounds::Sound::Capture);
        // Close without starting a screenshot save job once the clipboard owns the color.
        self.state.finish(self.hwnd, Completion::Cancel);
        Ok(())
    }

    fn set_picker(&mut self, active: bool) -> Result<(), String> {
        if self.state.eyedropper.get() == active {
            return Ok(());
        }
        self.state.preview_point.set(None);
        if self.state.frame.is_none() {
            if active {
                // Keep the dimmer visible while reading the original desktop pixels.
                let excluded = self.exclude_overlay();
                if !excluded {
                    // Older Windows versions can only mask the overlay with black.
                    let _ = unsafe { SetWindowDisplayAffinity(self.hwnd, WDA_NONE) };
                    self.picker_frame = Some(self.capture_hidden(self.state.desktop, false)?);
                }
            } else if self.picker_frame.take().is_none() {
                unsafe { SetWindowDisplayAffinity(self.hwnd, WDA_NONE) }
                    .map_err(|e| e.to_string())?;
            }
        }
        self.state.eyedropper.set(active);
        if let Some(toolbar) = &mut self.toolbar {
            toolbar.set_eyedropper(active).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn exclude_overlay(&self) -> bool {
        let mut affinity = 0;
        unsafe {
            SetWindowDisplayAffinity(self.hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok()
                && GetWindowDisplayAffinity(self.hwnd, &mut affinity).is_ok()
                && affinity == WDA_EXCLUDEFROMCAPTURE.0
        }
    }

    fn toggle_frozen(&mut self) -> Result<(), String> {
        self.set_picker(false)?;
        let frozen = self.state.frame.is_none();
        let next_frame = if frozen {
            Some(if self.exclude_overlay() {
                let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
                let frame = DesktopFrame::grab(self.state.desktop, true);
                let _ = unsafe { SetWindowDisplayAffinity(self.hwnd, WDA_NONE) };
                frame?
            } else {
                let _ = unsafe { SetWindowDisplayAffinity(self.hwnd, WDA_NONE) };
                self.capture_hidden(self.state.desktop, true)?
            })
        } else {
            None
        };
        // Avoid presenting an opaque black desktop when returning to live mode.
        if !frozen {
            self.set_opacity(false)?;
        }
        self.state.frame = next_frame;
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
            let _ = UpdateWindow(self.hwnd);
        }
        if frozen {
            self.set_opacity(true)?;
        }
        if let Some(toolbar) = &mut self.toolbar {
            toolbar
                .set_frozen(frozen)
                .map_err(|error| error.to_string())?;
        }
        crate::settings::CaptureSettings::set_freeze_captures(frozen);
        Ok(())
    }

    fn capture_hidden(&mut self, desktop: RECT, frozen: bool) -> Result<DesktopFrame, String> {
        let toolbar_was_visible = self
            .toolbar
            .as_ref()
            .is_some_and(CaptureToolbar::is_visible);
        if toolbar_was_visible && let Some(toolbar) = &mut self.toolbar {
            toolbar.hide();
        }
        self.state.hiding_for_capture.set(true);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = windows::Win32::Graphics::Dwm::DwmFlush();
        }
        let frame = DesktopFrame::grab(desktop, frozen);
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        self.state.hiding_for_capture.set(false);
        if toolbar_was_visible && let Some(toolbar) = &mut self.toolbar {
            toolbar.show().map_err(|error| error.to_string())?;
        }
        frame
    }

    fn set_opacity(&self, frozen: bool) -> Result<(), String> {
        unsafe {
            SetLayeredWindowAttributes(
                self.hwnd,
                CLEAR_KEY,
                if frozen { 255 } else { DESKTOP_SHADE_ALPHA },
                if frozen {
                    LWA_ALPHA
                } else {
                    LWA_ALPHA | LWA_COLORKEY
                },
            )
        }
        .map_err(|e| e.to_string())
    }

    pub(super) fn exit_toolbar(&mut self) -> Option<CaptureToolbar> {
        let mut bar = self.toolbar.take()?;
        bar.detach_for_exit().then_some(bar)
    }

    pub(super) fn capture(mut self, rect: RECT) -> Result<CapturePixels, String> {
        // Hide both capture surfaces before reading the live desktop. A frozen
        // selection always reads the frame taken before either window existed.
        self.close();
        if let Some(frame) = self.state.frame.take() {
            return frame.into_pixels(rect);
        }
        let _ = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() };
        DesktopFrame::grab(rect, false)?.pixels(rect)
    }

    fn close(&mut self) {
        super::hook::set_session_active(false);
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

    fn monitor_click(&self, hwnd: HWND) {
        if self.pending.get().is_some() {
            self.finish(hwnd, Completion::Save(self.monitor));
        } else {
            self.pending.set(Some(self.monitor));
            self.visual_selection(hwnd, Some(self.monitor));
        }
    }

    fn finish(&self, hwnd: HWND, completion: Completion) {
        if self.completed.get().is_none() {
            self.completed.set(Some(completion));
            self.stop_drag(hwnd);
        }
    }

    fn clear_release(&self, hwnd: HWND) {
        if self.release.take().is_some() {
            unsafe {
                let _ = KillTimer(Some(hwnd), RELEASE_TIMER);
            }
        }
    }

    fn verify_release(&self, hwnd: HWND, now: Instant, down: bool) {
        let Some((at, drag)) = self.release.get() else {
            return;
        };
        if unsafe { GetCapture() } != hwnd || self.drag.get().is_none() {
            self.clear_release(hwnd);
            self.stop_drag(hwnd);
            self.visual_selection(hwnd, None);
        } else if down {
            self.clear_release(hwnd);
        } else if now.duration_since(at) >= RELEASE_DELAY {
            self.finish(
                hwnd,
                selection(self.desktop, drag).map_or(Completion::Cancel, Completion::Save),
            );
        }
    }

    fn stop_drag(&self, hwnd: HWND) {
        self.clear_release(hwnd);
        self.drag.set(None);
        unsafe {
            if GetCapture() == hwnd {
                let _ = ReleaseCapture();
            }
        }
    }

    fn visual_selection(&self, hwnd: HWND, next: Option<RECT>) {
        let next = next.map(|rect| to_client(rect, self.desktop));
        let previous = self.displayed.replace(next);
        if previous == next {
            return;
        }
        // Only the moving edges and the pixels swept by them change. The
        // stationary sides of a large selection should not enlarge rcPaint.
        for strip in changed_strips(previous, next).into_iter().flatten() {
            let _ = unsafe { InvalidateRect(Some(hwnd), Some(&strip), false) };
        }
        // WM_PAINT is low priority. Keep a busy input queue from starving it.
        if self.painted_at.get().elapsed() >= Duration::from_millis(8) {
            let _ = unsafe { UpdateWindow(hwnd) };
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
        WM_SETCURSOR if state.eyedropper.get() => {
            unsafe { SetCursor(Some(state.picker_cursor.0)) };
            LRESULT(1)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut paint = PAINTSTRUCT::default();
            unsafe {
                state.painted_at.set(Instant::now());
                let hdc = BeginPaint(hwnd, &mut paint);
                let rect = state.displayed.get();
                if let Some(frame) = &state.frame {
                    frame.paint(hdc, paint.rcPaint, rect);
                } else {
                    let black = HBRUSH(GetStockObject(BLACK_BRUSH).0);
                    // Never paint black over the clear part before keying it out.
                    // Keep the entire surface hit-testable after the drag ends.
                    let clear = rect.filter(|_| state.drag.get().is_some());
                    let saved = clear.map_or(0, |_| SaveDC(hdc));
                    if let Some(area) = clear
                        && saved != 0
                    {
                        ExcludeClipRect(hdc, area.left, area.top, area.right, area.bottom);
                        FillRect(hdc, &paint.rcPaint, black);
                        let _ = RestoreDC(hdc, saved);
                        SetDCBrushColor(hdc, CLEAR_KEY);
                        FillRect(hdc, &area, HBRUSH(GetStockObject(DC_BRUSH).0));
                    } else {
                        FillRect(hdc, &paint.rcPaint, black);
                    }
                }
                if let Some(rect) = rect {
                    let _ = FrameRect(hdc, &expand(rect, 2), HBRUSH(GetStockObject(BLACK_BRUSH).0));
                    SetDCBrushColor(hdc, COLORREF(0x00ffffff));
                    FrameRect(hdc, &expand(rect, 1), HBRUSH(GetStockObject(DC_BRUSH).0));
                }
                let _ = EndPaint(hwnd, &paint);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == RELEASE_TIMER => {
            state.verify_release(hwnd, Instant::now(), primary_down());
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            // A bouncing switch may send up/down without ending the drag.
            state.clear_release(hwnd);
            if state.completed.get().is_none()
                && state.eyedropper.get()
                && !state.eyedropper_click.replace(true)
            {
                unsafe { SetCapture(hwnd) };
                if unsafe { GetCapture() } != hwnd {
                    state.eyedropper_click.set(false);
                    state.finish(hwnd, Completion::Cancel);
                }
                return LRESULT(0);
            }
            if state.completed.get().is_none()
                && !state.eyedropper.get()
                && state.drag.get().is_none()
                && let Some(point) = state.event_point(lparam)
            {
                state.pending.set(None);
                state.visual_selection(hwnd, None);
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
        WM_MOUSEMOVE if state.eyedropper.get() => {
            state.preview_point.set(state.event_point(lparam));
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if state.release.get().is_some() {
                if !primary_down() {
                    return LRESULT(0);
                }
                state.clear_release(hwnd);
            }
            if let Some(mut drag) = state.drag.get()
                && let Some(point) = state.event_point(lparam)
                && drag.end != point
            {
                drag.end = point;
                state.drag.set(Some(drag));
                state.visual_selection(hwnd, selection(state.desktop, drag));
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == ENTRANCE_TIMER => LRESULT(0),
        WM_LBUTTONUP => {
            if state.eyedropper_click.replace(false) {
                if let Some(point) = state.event_point(lparam) {
                    state.sample_requested.set(Some(point));
                }
                unsafe {
                    if GetCapture() == hwnd {
                        let _ = ReleaseCapture();
                    }
                }
                return LRESULT(0);
            }
            if let Some(mut drag) = state.drag.get() {
                if let Some(point) = state.event_point(lparam) {
                    drag.end = point;
                }
                // Freeze the release coordinates while checking for a spurious up.
                if state.release.get().is_none() && unsafe { GetCapture() } == hwnd {
                    state.release.set(Some((Instant::now(), drag)));
                    if unsafe {
                        SetTimer(
                            Some(hwnd),
                            RELEASE_TIMER,
                            RELEASE_DELAY.as_millis() as u32,
                            None,
                        )
                    } == 0
                    {
                        state.finish(hwnd, Completion::Cancel);
                    }
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == VK_RETURN.0 as usize => {
            if state.drag.get().is_none() && lparam.0 & (1 << 30) == 0 && !state.eyedropper.get() {
                state.monitor_click(hwnd);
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
        WM_CAPTURECHANGED if state.drag.take().is_some() => {
            state.clear_release(hwnd);
            state.visual_selection(hwnd, None);
            LRESULT(0)
        }
        WM_CAPTURECHANGED if state.eyedropper_click.replace(false) => LRESULT(0),
        WM_ACTIVATE
            if wparam.0 & 0xffff == WA_INACTIVE as usize && !state.hiding_for_capture.get() =>
        {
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

fn changed_strips(previous: Option<RECT>, next: Option<RECT>) -> [Option<RECT>; 4] {
    let mut strips = [None; 4];
    let (Some(a), Some(b)) = (previous, next) else {
        strips[0] = previous.or(next).map(|rect| expand(rect, 2));
        return strips;
    };
    let left = a.left.min(b.left) - 2;
    let right = a.right.max(b.right) + 2;
    let top = a.top.min(b.top) - 2;
    let bottom = a.bottom.max(b.bottom) + 2;
    let vertical = |x: i32, y: i32| {
        (x != y).then_some(RECT {
            left: x.min(y) - 2,
            right: x.max(y) + 2,
            top,
            bottom,
        })
    };
    let horizontal = |x: i32, y: i32| {
        (x != y).then_some(RECT {
            left,
            right,
            top: x.min(y) - 2,
            bottom: x.max(y) + 2,
        })
    };
    [
        vertical(a.left, b.left),
        vertical(a.right, b.right),
        horizontal(a.top, b.top),
        horizontal(a.bottom, b.bottom),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moving_one_edge_only_invalidates_the_swept_strip() {
        let a = RECT {
            left: 10,
            top: 10,
            right: 1700,
            bottom: 900,
        };
        let b = RECT { right: 1704, ..a };
        let strips = changed_strips(Some(a), Some(b));
        assert_eq!(strips.iter().flatten().count(), 1);
        assert_eq!(
            strips[1],
            Some(RECT {
                left: 1698,
                top: 8,
                right: 1706,
                bottom: 902
            })
        );
        assert_eq!(changed_strips(Some(b), Some(a)), strips);
    }
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn live_drag_saves_on_release() -> Result<(), String> {
        let instance = HINSTANCE(
            unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(None) }
                .map_err(|e| e.to_string())?
                .0,
        );
        CaptureSession::register(instance)?;
        let mut session = CaptureSession::new(
            HWND::default(),
            instance,
            true,
            false,
            Some(&mut ToolbarResources::default()),
        )?;
        let hwnd = session.window();
        let send = |msg, x: isize, y: isize| unsafe {
            SendMessageW(hwnd, msg, Some(WPARAM(0)), Some(LPARAM((y << 16) | x)))
        };
        send(WM_LBUTTONDOWN, 10, 10);
        send(WM_LBUTTONUP, 10, 10);
        session
            .state
            .verify_release(hwnd, Instant::now() + RELEASE_DELAY, false);
        assert!(matches!(
            session.state.completed.take(),
            Some(Completion::Cancel)
        ));
        session.state.monitor_click(hwnd);
        assert!(session.completion().is_none());
        session.state.monitor_click(hwnd);
        assert!(
            matches!(session.state.completed.take(),Some(Completion::Save(r)) if r==session.state.monitor)
        );
        session.state.pending.set(None);
        session.state.visual_selection(hwnd, None);
        session.set_picker(true)?;
        for x in [30, 40] {
            send(WM_MOUSEMOVE, x, 50);
            session.update_toolbar()?;
            send(WM_LBUTTONDOWN, x, 50);
            send(WM_LBUTTONUP, x, 50);
            assert!(session.take_sample_request().is_some());
            assert!(session.state.eyedropper.get());
            assert!(session.state.drag.get().is_none());
            assert!(session.completion().is_none());
            assert!(
                session
                    .toolbar
                    .as_ref()
                    .is_some_and(CaptureToolbar::is_visible)
            );
        }
        session.set_picker(false)?;
        send(WM_LBUTTONDOWN, 10, 10);
        session.update_toolbar()?;
        let start = Instant::now();
        for n in 1..=100 {
            send(WM_MOUSEMOVE, 10 + n * 12, 10 + n * 7);
            let _ = unsafe { UpdateWindow(hwnd) };
            assert!(session.state.displayed.get().is_some());
        }
        println!("100 live selection repaints: {:?}", start.elapsed());
        send(WM_LBUTTONUP, 80, 80);
        assert!(session.completion().is_none());
        session
            .state
            .verify_release(hwnd, Instant::now() + RELEASE_DELAY, true);
        assert!(session.completion().is_none());
        send(WM_LBUTTONUP, 90, 90);
        send(WM_LBUTTONDOWN, 91, 91);
        session
            .state
            .verify_release(hwnd, Instant::now() + RELEASE_DELAY, false);
        assert!(session.completion().is_none());
        send(WM_LBUTTONUP, 110, 110);
        session
            .state
            .verify_release(hwnd, Instant::now() + RELEASE_DELAY, false);
        assert!(
            matches!(session.completion(),Some(Completion::Save(rect)) if dimensions(rect)==(101,101))
        );
        let mut exit = session.exit_toolbar();
        drop(session);
        if let Some(bar) = &mut exit {
            bar.exit_frame().map_err(|e| e.to_string())?;
        }
        println!("Animated exit available: {}", exit.is_some());
        Ok(())
    }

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

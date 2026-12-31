//! The small window without borders that stays over the others.
use super::*;
use windows::Win32::UI::WindowsAndMessaging::{
    HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
    WMSZ_BOTTOM, WMSZ_LEFT, WMSZ_RIGHT, WMSZ_TOP, WMSZ_TOPLEFT, WMSZ_TOPRIGHT, WS_MINIMIZEBOX,
    WS_SYSMENU, WS_THICKFRAME,
};

/// Longest side at 100 % scale.
const SIDE: f32 = 400.0;
const MARGIN: f32 = 20.0;
const RESIZE_EDGE: f32 = 7.0;

/// How the window was before.
pub(super) struct MiniWindow {
    rect: RECT,
    style: WINDOW_STYLE,
    placement: Option<WINDOWPLACEMENT>,
}

fn mini_size((width, height): (u32, u32), side: f32) -> (i32, i32) {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let factor = side / width.max(height);
    // Very long pictures still leave place for the controls.
    let fit = |value: f32| (value * factor).max(side * 0.4).round() as i32;
    (fit(width), fit(height))
}

fn resize_edge(point: POINT, area: RECT, edge: i32) -> u32 {
    let left = point.x < area.left + edge;
    let right = point.x >= area.right - edge;
    let top = point.y < area.top + edge;
    let bottom = point.y >= area.bottom - edge;
    match (left, right, top, bottom) {
        (true, _, true, _) => HTTOPLEFT,
        (_, true, true, _) => HTTOPRIGHT,
        (true, _, _, true) => HTBOTTOMLEFT,
        (_, true, _, true) => HTBOTTOMRIGHT,
        (true, ..) => HTLEFT,
        (_, true, ..) => HTRIGHT,
        (_, _, true, _) => HTTOP,
        (.., true) => HTBOTTOM,
        _ => HTCLIENT,
    }
}

/// Keeps the proportions of the video while its window changes size.
fn proportional(mut area: RECT, side: u32, (width, height): (u32, u32), least: i32) -> RECT {
    let ratio = f64::from(width.max(1)) / f64::from(height.max(1));
    let by_height = matches!(side, WMSZ_TOP | WMSZ_BOTTOM);
    let (mut wide, mut tall) = (area.right - area.left, area.bottom - area.top);
    if by_height {
        tall = tall.max(least);
        wide = ((f64::from(tall) * ratio).round() as i32).max(least);
    } else {
        wide = wide.max(least);
        tall = ((f64::from(wide) / ratio).round() as i32).max(least);
    }
    if matches!(side, WMSZ_LEFT | WMSZ_TOPLEFT)
        || side == windows::Win32::UI::WindowsAndMessaging::WMSZ_BOTTOMLEFT
    {
        area.left = area.right - wide;
    } else {
        area.right = area.left + wide;
    }
    if matches!(side, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
        area.top = area.bottom - tall;
    } else {
        area.bottom = area.top + tall;
    }
    debug_assert!(side != WMSZ_RIGHT || area.left <= area.right);
    area
}

impl AppState {
    pub(in super::super) fn video_is_mini(&self) -> bool {
        self.video
            .as_deref()
            .is_some_and(|view| view.mini.is_some())
    }

    pub(in super::super) fn toggle_mini_video(&mut self) {
        if self.video_is_mini() {
            self.leave_mini_video();
        } else {
            self.enter_mini_video();
        }
    }

    fn enter_mini_video(&mut self) {
        if self
            .video()
            .is_none_or(|view| view.closing || view.failed())
        {
            return;
        }
        if self.fullscreen {
            self.toggle_fullscreen();
        }
        self.remember_window();
        let hwnd = self.hwnd;
        let mut mini = MiniWindow {
            rect: RECT::default(),
            style: WINDOW_STYLE(unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) } as u32),
            placement: None,
        };
        let mut placement = WINDOWPLACEMENT {
            length: size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            if GetWindowRect(hwnd, &mut mini.rect).is_err()
                || !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info)
                    .as_bool()
            {
                return;
            }
            mini.placement = (IsZoomed(hwnd).as_bool()
                && GetWindowPlacement(hwnd, &mut placement).is_ok())
            .then_some(placement);
        }
        let scale = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
        let Some(view) = self.video.as_deref_mut() else {
            return;
        };
        let (width, height) = mini_size(view.status.dimensions.unwrap_or((16, 9)), SIDE * scale);
        let margin = (MARGIN * scale) as i32;
        // The messages of the change already need to know it.
        view.mini = Some(mini);
        unsafe {
            SetWindowLongPtrW(
                hwnd,
                GWL_STYLE,
                (WS_POPUP
                    | WS_VISIBLE
                    | WS_CLIPCHILDREN
                    | WS_THICKFRAME
                    | WS_SYSMENU
                    | WS_MINIMIZEBOX)
                    .0 as isize,
            );
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                info.rcWork.right - width - margin,
                info.rcWork.bottom - height - margin,
                width,
                height,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            );
        }
        self.finish_mini_change();
    }

    pub(in super::super) fn leave_mini_video(&mut self) {
        let Some(mini) = self.video.as_deref_mut().and_then(|view| view.mini.take()) else {
            return;
        };
        let above = if self.settings.always_on_top {
            HWND_TOPMOST
        } else {
            HWND_NOTOPMOST
        };
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, mini.style.0 as isize);
            let _ = SetWindowPos(
                self.hwnd,
                Some(above),
                mini.rect.left,
                mini.rect.top,
                mini.rect.right - mini.rect.left,
                mini.rect.bottom - mini.rect.top,
                SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            );
            if let Some(placement) = &mini.placement {
                let _ = SetWindowPlacement(self.hwnd, placement);
            }
        }
        self.finish_mini_change();
    }

    fn finish_mini_change(&mut self) {
        self.close_video_menu();
        self.layout_video();
        self.reveal_video_panel();
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    /// The part of the window under the pointer. Its edges change the size.
    pub(in super::super) fn mini_video_hit(&self, screen: POINT) -> u32 {
        let mut area = RECT::default();
        let scale = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32 / 96.0;
        if unsafe { GetWindowRect(self.hwnd, &mut area) }.is_err() {
            return HTCLIENT;
        }
        resize_edge(screen, area, (RESIZE_EDGE * scale) as i32)
    }

    pub(in super::super) fn mini_video_sizing(&self, side: u32, area: RECT) -> RECT {
        let dimensions = self
            .video()
            .and_then(|view| view.status.dimensions)
            .unwrap_or((16, 9));
        let scale = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32 / 96.0;
        proportional(area, side, dimensions, (120.0 * scale) as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: RECT = RECT {
        left: 100,
        top: 100,
        right: 500,
        bottom: 325,
    };

    #[test]
    fn the_small_window_has_the_shape_of_the_video() {
        assert_eq!(mini_size((1920, 1080), 400.0), (400, 225));
        assert_eq!(mini_size((1080, 1920), 400.0), (225, 400));
        assert_eq!(mini_size((4000, 100), 400.0), (400, 160));
    }

    #[test]
    fn edges_change_the_size_and_the_rest_belongs_to_the_player() {
        let hit = |x, y| resize_edge(POINT { x, y }, AREA, 7);
        assert_eq!(hit(101, 101), HTTOPLEFT);
        assert_eq!(hit(499, 324), HTBOTTOMRIGHT);
        assert_eq!(hit(300, 324), HTBOTTOM);
        assert_eq!(hit(300, 200), HTCLIENT);
    }

    #[test]
    fn changing_the_size_keeps_the_opposite_side_in_place() {
        let taller = RECT { top: 0, ..AREA };
        let area = proportional(taller, WMSZ_TOP, (16, 9), 50);
        assert_eq!((area.left, area.bottom), (100, 325));
        assert_eq!(area.right - area.left, 578);
        let wider = RECT { left: 20, ..AREA };
        let area = proportional(wider, WMSZ_TOPLEFT, (16, 9), 50);
        assert_eq!((area.right, area.bottom), (500, 325));
        assert_eq!(area.bottom - area.top, 270);
    }
}

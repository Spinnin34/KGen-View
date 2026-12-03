use std::mem::size_of;

use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, POINT, RECT},
        Graphics::{
            Dwm::{
                DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL,
                DwmSetWindowAttribute,
            },
            Gdi::{
                ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
                MonitorFromWindow,
            },
        },
        System::Threading::GetCurrentThreadId,
        UI::WindowsAndMessaging::{
            EnumThreadWindows, GetClassNameW, GetClientRect, GetMenuBarInfo, GetWindowRect, HMENU,
            IsWindowVisible, MENUBARINFO, OBJID_CLIENT, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
            SetWindowPos,
        },
    },
    core::{BOOL, w},
};

#[derive(Clone, Copy)]
pub(super) struct MenuBounds(RECT);

impl MenuBounds {
    pub(super) fn new(hwnd: HWND, anchor: RECT) -> Option<Self> {
        let mut client = RECT::default();
        let mut origin = POINT::default();
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            GetClientRect(hwnd, &mut client).ok()?;
            if !ClientToScreen(hwnd, &mut origin).as_bool()
                || !GetMonitorInfoW(monitor, &mut info).as_bool()
            {
                return None;
            }
        }
        let mut bounds = RECT {
            left: origin.x.max(info.rcWork.left) + 2,
            right: (origin.x + client.right).min(info.rcWork.right) - 2,
            top: origin.y.max(info.rcWork.top) + 2,
            bottom: (origin.y + client.bottom).min(info.rcWork.bottom) - 2,
        };
        if anchor.bottom > anchor.top && bounds.bottom - anchor.bottom >= 60 {
            bounds.top = bounds.top.max(anchor.bottom);
        }
        (bounds.right - bounds.left >= 72 && bounds.bottom - bounds.top >= 60)
            .then_some(Self(bounds))
    }

    pub(super) fn max_height(self) -> u32 {
        (self.0.bottom - self.0.top - 8) as u32
    }

    pub(super) fn max_width(self, dpi: i32, cascades: bool) -> i32 {
        let width = self.0.right - self.0.left;
        // Windows adds a frame and an arrow column outside the measured width.
        let extra = (22 * dpi + 48) / 96;
        let column = if cascades && width < (510 * dpi) / 96 {
            (width - 4) / 2
        } else {
            width
        };
        (column - extra).max(28)
    }
}

pub struct MenuFrame {
    pub(super) menu: HMENU,
    pub(super) parent: HMENU,
    pub(super) has_child: bool,
    pub(super) bounds: Option<MenuBounds>,
    pub(super) border: Option<COLORREF>,
}

impl MenuFrame {
    pub fn apply(self) {
        let mut windows = PopupWindows {
            handles: [self.menu, self.parent],
            visible: [HWND::default(); 2],
        };
        unsafe {
            let _ = EnumThreadWindows(
                GetCurrentThreadId(),
                Some(find_popups),
                LPARAM(std::ptr::from_mut(&mut windows) as isize),
            );
        }
        let [popup, parent] = windows.visible;
        let mut rect = RECT::default();
        if popup.0.is_null() || unsafe { GetWindowRect(popup, &mut rect) }.is_err() {
            return;
        }
        if let Some(bounds) = self.bounds {
            let mut parent_rect = RECT::default();
            let parent_rect = (!parent.0.is_null()
                && unsafe { GetWindowRect(parent, &mut parent_rect) }.is_ok())
            .then_some(parent_rect);
            let position = place(bounds.0, rect, parent_rect, self.has_child);
            if position.x != rect.left || position.y != rect.top {
                let _ = unsafe {
                    SetWindowPos(
                        popup,
                        None,
                        position.x,
                        position.y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
            }
        }
        if let Some(border) = self.border {
            let corners = DWMWCP_ROUNDSMALL;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    popup,
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    std::ptr::from_ref(&corners).cast(),
                    size_of_val(&corners) as u32,
                );
                let _ = DwmSetWindowAttribute(
                    popup,
                    DWMWA_BORDER_COLOR,
                    std::ptr::from_ref(&border).cast(),
                    size_of_val(&border) as u32,
                );
            }
        }
    }
}

struct PopupWindows {
    handles: [HMENU; 2],
    visible: [HWND; 2],
}

unsafe extern "system" fn find_popups(hwnd: HWND, data: LPARAM) -> BOOL {
    let windows = unsafe { &mut *(data.0 as *mut PopupWindows) };
    let mut class = [0; 8];
    let name = w!("#32768");
    let length = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
    if &class[..length] != unsafe { name.as_wide() } || !unsafe { IsWindowVisible(hwnd) }.as_bool()
    {
        return true.into();
    }
    let mut info = MENUBARINFO {
        cbSize: size_of::<MENUBARINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMenuBarInfo(hwnd, OBJID_CLIENT, 0, &mut info) }.is_ok()
        && let Some(index) = windows.handles.iter().position(|menu| *menu == info.hMenu)
    {
        windows.visible[index] = hwnd;
    }
    (windows.visible[0].0.is_null()
        || (!windows.handles[1].0.is_null() && windows.visible[1].0.is_null()))
    .into()
}

fn place(bounds: RECT, rect: RECT, parent: Option<RECT>, has_child: bool) -> POINT {
    const GAP: i32 = 3;
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    let max_x = (bounds.right - width).max(bounds.left);
    let natural = rect.left.clamp(bounds.left, max_x);
    let x = if let Some(parent) = parent {
        let right = parent.right + GAP;
        let left = parent.left - GAP - width;
        // Preserve the side chosen by Windows when both sides have room.
        match (right <= max_x, left >= bounds.left) {
            (true, true) if rect.left < parent.left => left,
            (true, _) => right,
            (_, true) => left,
            _ => natural,
        }
    } else if has_child {
        let reserve = ((bounds.right - bounds.left) / 2).min(184);
        if natural - bounds.left >= reserve + GAP {
            natural
        } else {
            natural.min((max_x - reserve - GAP).max(bounds.left))
        }
    } else {
        natural
    };
    POINT {
        x,
        y: rect
            .top
            .clamp(bounds.top, (bounds.bottom - height).max(bounds.top)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascade_stays_inside_and_avoids_covering_the_parent() {
        let bounds = RECT {
            left: 20,
            top: 50,
            right: 520,
            bottom: 350,
        };
        let child = RECT {
            left: 470,
            top: 290,
            right: 600,
            bottom: 450,
        };
        let parent = RECT {
            left: 310,
            top: 50,
            right: 476,
            bottom: 250,
        };
        let placed = place(bounds, child, Some(parent), false);
        assert_eq!(placed.x + 130 + 3, parent.left);
        assert_eq!(placed.y + 160, bounds.bottom);
    }
}

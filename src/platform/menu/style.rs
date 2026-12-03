use std::mem::size_of;

use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, POINT, RECT, SIZE},
        Graphics::{
            Dwm::{
                DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL,
                DwmSetWindowAttribute,
            },
            Gdi::{
                CreateFontIndirectW, CreateSolidBrush, DC_BRUSH, DC_PEN, DeleteObject, FillRect,
                GetDC, GetStockObject, GetTextExtentPoint32W, GetTextMetricsW, HBRUSH, HDC, HFONT,
                HGDIOBJ, IntersectClipRect, LOGFONTW, NULL_PEN, Polyline, ReleaseDC, RestoreDC,
                RoundRect, SaveDC, SelectObject, SetBkMode, SetDCBrushColor, SetDCPenColor,
                SetTextColor, TEXTMETRICW, TRANSPARENT, TextOutW,
            },
        },
        System::Threading::GetCurrentThreadId,
        UI::{
            Controls::{DRAWITEMSTRUCT, ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_SELECTED},
            HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi},
            WindowsAndMessaging::{
                EnumThreadWindows, GetMenuBarInfo, HMENU, MENUBARINFO, NONCLIENTMETRICSW,
                OBJID_CLIENT, SPI_GETNONCLIENTMETRICS,
            },
        },
    },
    core::BOOL,
};

use crate::ui::theme::MenuPalette;

const LABEL_INSET: i32 = 28;
const END_INSET: i32 = 24;
const SHORTCUT_GAP: i32 = 24;

pub(super) struct MenuLabel {
    name: Vec<u16>,
    shortcut: Vec<u16>,
}

impl MenuLabel {
    pub(super) fn new(value: &str) -> Self {
        let (name, shortcut) = value.split_once('\t').unwrap_or((value, ""));
        Self {
            name: name.encode_utf16().collect(),
            shortcut: shortcut.encode_utf16().collect(),
        }
    }
}

pub(super) struct PopupStyle {
    pub(super) background: HBRUSH,
    font: HFONT,
    palette: MenuPalette,
    dpi: i32,
}

impl PopupStyle {
    pub(super) fn new(hwnd: HWND, dark: bool) -> Option<Self> {
        let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as i32;
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        let mut font_spec = if unsafe {
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&mut metrics as *mut NONCLIENTMETRICSW).cast()),
                0,
                dpi as u32,
            )
        }
        .is_ok()
        {
            metrics.lfMenuFont
        } else {
            let mut font_spec = LOGFONTW::default();
            for (dest, ch) in font_spec
                .lfFaceName
                .iter_mut()
                .zip("Segoe UI".encode_utf16())
            {
                *dest = ch;
            }
            font_spec.lfHeight = -13 * dpi / 96;
            font_spec
        };
        if font_spec.lfHeight < 0 {
            font_spec.lfHeight = font_spec.lfHeight.min(-13 * dpi / 96);
        }
        let palette = MenuPalette::for_dark(dark);
        let style = Self {
            background: unsafe { CreateSolidBrush(colorref(palette.surface)) },
            font: unsafe { CreateFontIndirectW(&font_spec) },
            palette,
            dpi,
        };
        (!style.background.0.is_null() && !style.font.0.is_null()).then_some(style)
    }

    fn px(&self, dip: i32) -> i32 {
        (dip * self.dpi + 48 * dip.signum()) / 96
    }

    pub(super) fn measure(&self, hwnd: HWND, label: &MenuLabel) -> (u32, u32) {
        if label.name.is_empty() {
            return (0, self.px(9) as u32);
        }
        let mut width = self.px(144);
        let mut height = self.px(29);
        let dc = unsafe { GetDC(Some(hwnd)) };
        if !dc.0.is_null() {
            let previous = unsafe { SelectObject(dc, HGDIOBJ(self.font.0)) };
            let shortcut_width = if label.shortcut.is_empty() {
                0
            } else {
                self.px(SHORTCUT_GAP) + text_width(dc, &label.shortcut)
            };
            width = width.max(
                self.px(LABEL_INSET + END_INSET) + text_width(dc, &label.name) + shortcut_width,
            );
            height = height.max(font_height(dc) + self.px(10));
            unsafe {
                SelectObject(dc, previous);
                ReleaseDC(Some(hwnd), dc);
            }
        }
        (width as u32, height as u32)
    }

    pub(super) fn draw(&self, item: &DRAWITEMSTRUCT, label: &MenuLabel) {
        let dc = item.hDC;
        let saved = unsafe { SaveDC(dc) };
        if saved == 0 {
            return;
        }
        let rect = item.rcItem;
        unsafe {
            IntersectClipRect(dc, rect.left, rect.top, rect.right, rect.bottom);
            FillRect(dc, &rect, self.background);
        }
        let middle = rect.top + (rect.bottom - rect.top) / 2;
        if label.name.is_empty() {
            let rule = RECT {
                left: rect.left + self.px(10),
                right: rect.right - self.px(10),
                top: middle,
                bottom: middle + self.px(1),
            };
            unsafe {
                SetDCBrushColor(dc, colorref(self.palette.border));
                FillRect(dc, &rule, HBRUSH(GetStockObject(DC_BRUSH).0));
            }
        } else {
            self.draw_label(item, label, middle);
        }
        let _ = unsafe { RestoreDC(dc, saved) };
    }

    pub(super) fn style_frame(&self, menu: HMENU) {
        let frame = MenuFrame {
            menu,
            border: colorref(self.palette.border),
        };
        unsafe {
            let _ = EnumThreadWindows(
                GetCurrentThreadId(),
                Some(style_menu_window),
                LPARAM(std::ptr::from_ref(&frame) as isize),
            );
        }
    }

    fn draw_label(&self, item: &DRAWITEMSTRUCT, label: &MenuLabel, middle: i32) {
        let dc = item.hDC;
        let rect = item.rcItem;
        let state = item.itemState.0;
        let disabled = state & (ODS_DISABLED.0 | ODS_GRAYED.0) != 0;
        unsafe {
            if state & ODS_SELECTED.0 != 0 && !disabled {
                let inset_x = self.px(4);
                let inset_y = self.px(1);
                let diameter = self.px(8);
                SelectObject(dc, GetStockObject(DC_BRUSH));
                SelectObject(dc, GetStockObject(NULL_PEN));
                SetDCBrushColor(dc, colorref(self.palette.hover));
                let _ = RoundRect(
                    dc,
                    rect.left + inset_x,
                    rect.top + inset_y,
                    rect.right - inset_x,
                    rect.bottom - inset_y,
                    diameter,
                    diameter,
                );
            }
            if state & ODS_CHECKED.0 != 0 {
                let x = rect.left + self.px(14);
                let point = |dx, dy| POINT {
                    x: x + self.px(dx),
                    y: middle + self.px(dy),
                };
                SelectObject(dc, GetStockObject(DC_PEN));
                SetDCPenColor(
                    dc,
                    colorref(if disabled {
                        self.palette.muted
                    } else {
                        self.palette.accent
                    }),
                );
                let _ = Polyline(dc, &[point(-4, 0), point(-1, 3), point(5, -3)]);
            }

            SelectObject(dc, HGDIOBJ(self.font.0));
            SetBkMode(dc, TRANSPARENT);
            SetTextColor(
                dc,
                colorref(if disabled {
                    self.palette.muted
                } else {
                    self.palette.text
                }),
            );
            let y = middle - font_height(dc) / 2;
            let _ = TextOutW(dc, rect.left + self.px(LABEL_INSET), y, &label.name);
            if !label.shortcut.is_empty() {
                let x = rect.right - self.px(END_INSET) - text_width(dc, &label.shortcut);
                SetTextColor(dc, colorref(self.palette.muted));
                let _ = TextOutW(dc, x, y, &label.shortcut);
            }
        }
    }
}

struct MenuFrame {
    menu: HMENU,
    border: COLORREF,
}

unsafe extern "system" fn style_menu_window(hwnd: HWND, data: LPARAM) -> BOOL {
    let frame = unsafe { &*(data.0 as *const MenuFrame) };
    let mut info = MENUBARINFO {
        cbSize: size_of::<MENUBARINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMenuBarInfo(hwnd, OBJID_CLIENT, 0, &mut info) }.is_err()
        || info.hMenu != frame.menu
    {
        return true.into();
    }

    let corners = DWMWCP_ROUNDSMALL;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&corners).cast(),
            size_of_val(&corners) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            std::ptr::from_ref(&frame.border).cast(),
            size_of_val(&frame.border) as u32,
        );
    }
    false.into()
}

impl Drop for PopupStyle {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.font.0));
            let _ = DeleteObject(HGDIOBJ(self.background.0));
        }
    }
}

fn text_width(dc: HDC, text: &[u16]) -> i32 {
    let mut size = SIZE::default();
    let _ = unsafe { GetTextExtentPoint32W(dc, text, &mut size) };
    size.cx
}

fn font_height(dc: HDC) -> i32 {
    let mut metrics = TEXTMETRICW::default();
    let _ = unsafe { GetTextMetricsW(dc, &mut metrics) };
    metrics.tmHeight
}

fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 0xff) << 16) | (rgb & 0xff00) | (rgb >> 16))
}

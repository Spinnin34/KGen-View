use std::mem::size_of;

use windows::Win32::{
    Foundation::{COLORREF, HWND, RECT, SIZE},
    Graphics::Gdi::{
        CreateCompatibleDC, CreateFontIndirectW, CreateSolidBrush, DC_BRUSH, DT_END_ELLIPSIS,
        DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject, DrawTextW, FillRect,
        GetStockObject, GetTextExtentPoint32W, GetTextMetricsW, HBRUSH, HDC, HFONT, HGDIOBJ,
        IntersectClipRect, LOGFONTW, NULL_PEN, RestoreDC, RoundRect, SaveDC, SelectObject,
        SetBkMode, SetDCBrushColor, SetTextColor, TEXTMETRICW, TRANSPARENT, TextOutW,
    },
    UI::{
        Controls::{DRAWITEMSTRUCT, ODS_CHECKED, ODS_DISABLED, ODS_GRAYED, ODS_SELECTED},
        HiDpi::{GetDpiForWindow, SystemParametersInfoForDpi},
        WindowsAndMessaging::{NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS},
    },
};

use super::frame::MenuBounds;
use crate::ui::theme::MenuPalette;

const LABEL_INSET: i32 = 28;
const END_INSET: i32 = 24;
const SHORTCUT_GAP: i32 = 18;
/// Leaves room for the arrow, so a value such as "1 s" does not touch it.
const SUBMENU_END_INSET: i32 = 30;

pub(super) struct MenuLabel {
    name: Vec<u16>,
    shortcut: Vec<u16>,
    name_width: i32,
    shortcut_width: i32,
    submenu: bool,
    pub(super) size: (u32, u32),
}

pub(super) struct PopupStyle {
    pub(super) background: HBRUSH,
    font: HFONT,
    measurement: HDC,
    max_width: i32,
    compact: bool,
    line_height: i32,
    palette: MenuPalette,
    dpi: i32,
}

impl PopupStyle {
    pub(super) fn new(
        hwnd: HWND,
        dark: bool,
        bounds: Option<MenuBounds>,
        cascades: bool,
    ) -> Option<Self> {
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
        let mut style = Self {
            background: unsafe { CreateSolidBrush(colorref(palette.surface)) },
            font: unsafe { CreateFontIndirectW(&font_spec) },
            palette,
            dpi,
            measurement: unsafe { CreateCompatibleDC(None) },
            max_width: bounds.map_or(i32::MAX, |bounds| bounds.max_width(dpi, cascades)),
            compact: bounds.is_some_and(|bounds| bounds.max_height() < (350 * dpi / 96) as u32),
            line_height: 0,
        };
        if style.background.0.is_null() || style.font.0.is_null() || style.measurement.0.is_null() {
            return None;
        }
        unsafe { SelectObject(style.measurement, HGDIOBJ(style.font.0)) };
        style.line_height = font_height(style.measurement);
        Some(style)
    }

    fn px(&self, dip: i32) -> i32 {
        (dip * self.dpi + 48 * dip.signum()) / 96
    }

    pub(super) fn label(&self, value: &str, submenu: bool) -> MenuLabel {
        let (name, shortcut) = value.split_once('\t').unwrap_or((value, ""));
        let name: Vec<u16> = name.encode_utf16().collect();
        let shortcut: Vec<u16> = shortcut.encode_utf16().collect();
        let name_width = text_width(self.measurement, &name);
        let shortcut_width = text_width(self.measurement, &shortcut);
        let size = if name.is_empty() {
            (0, self.px(8) as u32)
        } else {
            let end = if submenu && !shortcut.is_empty() {
                SUBMENU_END_INSET
            } else {
                END_INSET
            };
            let width = self.px(LABEL_INSET + end)
                + name_width
                + if shortcut.is_empty() {
                    0
                } else {
                    self.px(SHORTCUT_GAP) + shortcut_width
                };
            let width = width
                .max(self.px(if submenu { 126 } else { 118 }))
                .min(self.max_width);
            let height = if self.compact {
                (self.line_height + self.px(5)).max(self.px(24))
            } else {
                (self.line_height + self.px(8)).max(self.px(27))
            };
            (width as u32, height as u32)
        };
        MenuLabel {
            name,
            shortcut,
            name_width,
            shortcut_width,
            submenu,
            size,
        }
    }

    pub(super) fn border(&self) -> COLORREF {
        colorref(self.palette.border)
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
            let y = middle - self.line_height / 2;
            if state & ODS_CHECKED.0 != 0 {
                let _ = TextOutW(dc, rect.left + self.px(9), y, &[0x2713]);
            }

            let left = rect.left + self.px(LABEL_INSET);
            let right = rect.right
                - self.px(if label.submenu && !label.shortcut.is_empty() {
                    SUBMENU_END_INSET
                } else {
                    END_INSET
                });
            let has_shortcut =
                !label.shortcut.is_empty() && right - left >= label.shortcut_width + self.px(38);
            let name_right = if has_shortcut {
                right - label.shortcut_width - self.px(8)
            } else {
                right
            };
            if label.name_width <= name_right - left {
                let _ = TextOutW(dc, left, y, &label.name);
            } else if name_right > left {
                let mut name = label.name.clone();
                let mut clip = RECT {
                    left,
                    right: name_right,
                    ..rect
                };
                DrawTextW(
                    dc,
                    &mut name,
                    &mut clip,
                    DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
                );
            }
            if has_shortcut {
                SetTextColor(dc, colorref(self.palette.muted));
                let _ = TextOutW(dc, right - label.shortcut_width, y, &label.shortcut);
            }
        }
    }
}

impl Drop for PopupStyle {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.measurement);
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

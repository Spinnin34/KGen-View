use std::cell::Cell;
use std::mem::size_of;

use windows::{
    Win32::{
        Foundation::{
            COLORREF, ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT,
            SIZE, WPARAM,
        },
        Graphics::{
            Direct2D::{
                Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
                D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, ID2D1DCRenderTarget, ID2D1Factory,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{
                AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
                CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
                HBITMAP, HDC, HGDIOBJ, SelectObject,
            },
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{
                GetCapture, IsWindowEnabled, ReleaseCapture, SetCapture, TME_LEAVE,
                TRACKMOUSEEVENT, TrackMouseEvent,
            },
            Shell::{DragAcceptFiles, DragFinish, HDROP},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, Result, w},
};

pub const WM_PANEL_INPUT: u32 = WM_APP + 13;
pub const WM_VOLUME_INPUT: u32 = WM_APP + 14;
pub const WM_VIDEO_MENU_INPUT: u32 = WM_APP + 15;
pub(crate) const WM_CAPTURE_TOOLBAR_INPUT: u32 = WM_APP + 72;
pub(crate) const WM_CAPTURE_TOOLBAR_LEAVE: u32 = 0x02a3; // WM_MOUSELEAVE
const CLASS: windows::core::PCWSTR = w!("KGenView.VideoControls");

thread_local! {
    static VIDEO_CURSOR_HIDDEN: Cell<bool> = const { Cell::new(false) };
}

pub fn set_video_cursor_hidden(hidden: bool) {
    let changed = VIDEO_CURSOR_HIDDEN.with(|value| value.replace(hidden) != hidden);
    if changed {
        unsafe {
            let cursor = if hidden {
                None
            } else {
                LoadCursorW(None, IDC_ARROW).ok()
            };
            let _ = SetCursor(cursor);
        }
    }
}

pub fn video_cursor_hidden() -> bool {
    VIDEO_CURSOR_HIDDEN.with(Cell::get)
}

pub enum LayerKind {
    Controls,
    Menu,
    Volume,
    Progress,
    Capture,
    ColorHint,
}

type PixelFilter<'a> = dyn FnMut(&mut [u8]) + 'a;

pub struct Layer {
    hwnd: HWND,
    target: ID2D1DCRenderTarget,
    bitmap: Option<LayerBitmap>,
    topmost: bool,
    pub visible: bool,
}

impl Layer {
    pub fn new(owner: HWND, factory: &ID2D1Factory, kind: LayerKind) -> Result<Self> {
        unsafe {
            let instance = HINSTANCE(GetModuleHandleW(None)?.0);
            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                hInstance: instance,
                lpszClassName: CLASS,
                lpfnWndProc: Some(window_proc),
                hCursor: LoadCursorW(None, IDC_ARROW)?,
                ..Default::default()
            };
            if RegisterClassExW(&class) == 0 {
                let error = Error::from_thread();
                if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
                    return Err(error);
                }
            }
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let (title, route, extra_style) = match kind {
                LayerKind::Controls => (
                    w!("KGen View Video Controls"),
                    WM_PANEL_INPUT,
                    WINDOW_EX_STYLE::default(),
                ),
                LayerKind::Menu => (
                    w!("KGen View Video Menu"),
                    WM_VIDEO_MENU_INPUT,
                    WINDOW_EX_STYLE::default(),
                ),
                LayerKind::Volume => (
                    w!("KGen View Video Volume"),
                    WM_VOLUME_INPUT,
                    WINDOW_EX_STYLE::default(),
                ),
                LayerKind::Progress => (w!("KGen View Video Progress"), 0, WS_EX_TRANSPARENT),
                LayerKind::ColorHint => {
                    (w!("KGen View Color"), 0, WS_EX_TRANSPARENT | WS_EX_TOPMOST)
                }
                LayerKind::Capture => (
                    w!("KGen View Capture Toolbar"),
                    WM_CAPTURE_TOOLBAR_INPUT,
                    WS_EX_TOPMOST,
                ),
            };
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | extra_style,
                CLASS,
                title,
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(owner),
                None,
                Some(instance),
                None,
            )?;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, route as isize);
            if matches!(kind, LayerKind::ColorHint | LayerKind::Capture) {
                // The readout may cross the next point sampled on a fast sweep.
                let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            }
            if route != 0 && route != WM_CAPTURE_TOOLBAR_INPUT {
                DragAcceptFiles(hwnd, true);
            }
            Ok(Self {
                hwnd,
                target,
                bitmap: None,
                topmost: extra_style.contains(WS_EX_TOPMOST),
                visible: false,
            })
        }
    }

    pub(crate) fn window(&self) -> HWND {
        self.hwnd
    }

    pub(crate) fn target(&self) -> &ID2D1DCRenderTarget {
        &self.target
    }

    pub fn render(
        &mut self,
        origin: POINT,
        size: SIZE,
        draw: impl FnOnce(&ID2D1DCRenderTarget) -> Result<()>,
    ) -> Result<()> {
        self.render_filtered(origin, size, draw, None)
    }

    pub(crate) fn render_filtered(
        &mut self,
        origin: POINT,
        size: SIZE,
        draw: impl FnOnce(&ID2D1DCRenderTarget) -> Result<()>,
        filter: Option<&mut PixelFilter<'_>>,
    ) -> Result<()> {
        if self
            .bitmap
            .as_ref()
            .is_none_or(|bitmap| bitmap.size != size)
        {
            let bitmap = LayerBitmap::new(size)?;
            unsafe {
                self.target.BindDC(
                    bitmap.dc,
                    &RECT {
                        left: 0,
                        top: 0,
                        right: size.cx,
                        bottom: size.cy,
                    },
                )?;
            }
            self.bitmap = Some(bitmap);
        }
        let bitmap = self.bitmap.as_ref().unwrap();
        unsafe {
            self.target.BeginDraw();
            self.target.Clear(None);
            let drawn = draw(&self.target);
            self.target.EndDraw(None, None)?;
            drawn?;
            if let Some(filter) = filter {
                // EndDraw and GdiFlush finish writes before accessing the top-down
                // 32-bit DIB. Only this layer owns the buffer until presentation.
                windows::Win32::Graphics::Gdi::GdiFlush().ok()?;
                let bytes = std::slice::from_raw_parts_mut(
                    bitmap.pixels,
                    size.cx as usize * size.cy as usize * 4,
                );
                filter(bytes);
            }
            UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&origin),
                Some(&size),
                Some(bitmap.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                }),
                ULW_ALPHA,
            )?;
            if !self.visible {
                if self.topmost {
                    let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                } else {
                    self.show_above_owner();
                }
                self.visible = true;
            }
        }
        Ok(())
    }

    /// Shows the layer right above its owner. `ShowWindow` would raise it over
    /// unrelated windows that partly cover an inactive viewer.
    fn show_above_owner(&self) {
        unsafe {
            let is_topmost =
                |window: HWND| GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
            let after = GetWindow(self.hwnd, GW_OWNER)
                .ok()
                .and_then(|owner| {
                    GetWindow(owner, GW_HWNDPREV)
                        .ok()
                        .filter(|&above| is_topmost(above) == is_topmost(owner))
                })
                .unwrap_or(HWND_TOP);
            let flags = SWP_NOMOVE
                | SWP_NOSIZE
                | SWP_NOACTIVATE
                | SWP_NOOWNERZORDER
                | SWP_SHOWWINDOW
                | if after == self.hwnd {
                    SWP_NOZORDER
                } else {
                    SET_WINDOW_POS_FLAGS(0)
                };
            if SetWindowPos(self.hwnd, Some(after), 0, 0, 0, 0, flags).is_err() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            unsafe {
                if GetCapture() == self.hwnd {
                    let _ = ReleaseCapture();
                }
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
    }

    pub fn reset(&mut self) {
        self.hide();
        self.bitmap = None;
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

struct LayerBitmap {
    size: SIZE,
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut u8,
}

impl LayerBitmap {
    fn new(size: SIZE) -> Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err(Error::from_thread());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size.cx,
                    biHeight: -size.cy,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = std::ptr::null_mut();
            let bitmap =
                match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0) {
                    Ok(bitmap) => bitmap,
                    Err(error) => {
                        let _ = DeleteDC(dc);
                        return Err(error);
                    }
                };
            let previous = SelectObject(dc, HGDIOBJ(bitmap.0));
            if previous.is_invalid() || pixels.is_null() {
                let error = Error::from_thread();
                let _ = DeleteDC(dc);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                return Err(error);
            }
            Ok(Self {
                pixels: pixels.cast(),
                size,
                dc,
                bitmap,
                previous,
            })
        }
    }
}

impl Drop for LayerBitmap {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    unsafe {
        match msg {
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_SETCURSOR
                if GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32 == WM_CAPTURE_TOOLBAR_INPUT =>
            {
                // Capture controls stay usable even over a player hiding its cursor.
                if let Ok(arrow) = LoadCursorW(None, IDC_ARROW) {
                    let _ = SetCursor(Some(arrow));
                    return LRESULT(1);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_SETCURSOR if video_cursor_hidden() => {
                let _ = SetCursor(None);
                LRESULT(1)
            }
            WM_MOUSEMOVE | WM_CAPTURE_TOOLBAR_LEAVE
                if GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32 == WM_CAPTURE_TOOLBAR_INPUT =>
            {
                if msg == WM_MOUSEMOVE {
                    let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    });
                }
                if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                    let _ = PostMessageW(
                        Some(owner),
                        WM_CAPTURE_TOOLBAR_INPUT,
                        WPARAM(msg as usize),
                        lparam,
                    );
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CAPTURECHANGED => {
                let route = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as u32;
                if route == 0 {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                if msg == WM_LBUTTONDOWN {
                    // The layer itself never activates. Bring its viewer forward so
                    // the keyboard follows a click on controls shown without focus.
                    if route != WM_CAPTURE_TOOLBAR_INPUT
                        && let Ok(owner) = GetWindow(hwnd, GW_OWNER)
                        && GetForegroundWindow() != owner
                        && IsWindowEnabled(owner).as_bool()
                    {
                        let _ = SetForegroundWindow(owner);
                    }
                    SetCapture(hwnd);
                }
                if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                    let _ = PostMessageW(Some(owner), route, WPARAM(msg as usize), lparam);
                }
                if msg == WM_LBUTTONUP {
                    let _ = ReleaseCapture();
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL | WM_DROPFILES => {
                let sent = GetWindow(hwnd, GW_OWNER)
                    .and_then(|owner| PostMessageW(Some(owner), msg, wparam, lparam));
                if sent.is_err() && msg == WM_DROPFILES {
                    DragFinish(HDROP(wparam.0 as *mut _));
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

//! What changed since the version that was installed before.
//!
//! The build script stores the latest commits in the program, so the window
//! needs no connection and covers every version that an update skipped. It
//! runs in a process of its own and stays when the viewer closes.
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT,
            POINT, RECT, WPARAM,
        },
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED,
                    D2D1_PIXEL_FORMAT,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
                D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
                D2D1_RENDER_TARGET_PROPERTIES, D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory,
                ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_TEXT_METRICS, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
                IDWriteTextLayout,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{
                GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
                MonitorFromWindow, ScreenToClient, ValidateRect,
            },
        },
        System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{
            Input::KeyboardAndMouse::{
                ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN,
                VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN, VK_SPACE, VK_UP,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EnumWindows,
                GetClassNameW, GetForegroundWindow, GetMessageW, HTCAPTION, HTCLIENT,
                HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, LoadIconW, MSG,
                PostQuitMessage, RegisterClassW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE,
                SWP_NOSIZE, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, WM_CLOSE,
                WM_DESTROY, WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
                WM_MOUSEWHEEL, WM_NCHITTEST, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_APPWINDOW,
                WS_POPUP,
            },
        },
    },
    core::{BOOL, Error, PCWSTR, Result, w},
};

use super::{
    text::wide,
    update_window::{COLOURED_LAYERS, place, scale},
    updater,
};
use crate::{
    i18n::Language,
    settings::Settings,
    ui::{
        icons::render_icons,
        layout::PxRect,
        overlay::{color, ellipse, text},
        screenshot::animations_enabled,
    },
};

pub const ARGUMENT: &str = "--whats-new";
pub const CLASS: PCWSTR = w!("KGenView.WhatsNew");
/// `git log` of the latest commits, see build.rs: the identifier and the
/// message are separated by 0x1f and every commit ends with 0x1e.
const HISTORY: &str = include_str!(concat!(env!("OUT_DIR"), "/history.txt"));

const WM_MOUSELEAVE: u32 = 0x02A3;
const WIDTH: f32 = 580.0;
const HEIGHT: f32 = 620.0;
const MARGIN: f32 = 36.0;
const HEADER: f32 = 112.0;
const FOOTER: f32 = 82.0;
const LOGO: f32 = 64.0;
const BUTTON: (f32, f32) = (124.0, 36.0);
const BULLET: f32 = 18.0;
const LINE: f32 = 56.0;
const BACKGROUND: u32 = 0x0b0a0c;
const EDGE: u32 = 0x2b292d;
const ACCENT: u32 = 0xff5a1f;
const ACCENT_HOT: u32 = 0xff7a48;
const INK: u32 = 0xf4efe8;
const BODY: u32 = 0xcbc6ca;
const MUTED: u32 = 0x9d989d;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Title,
    Section,
    Item,
    Paragraph,
}

/// The commits after `previous`, newest first. An unknown one is older than
/// the stored history.
fn since<'a>(history: &'a str, previous: &str) -> Vec<&'a str> {
    commits(history)
        .take_while(|(id, _)| *id != previous)
        .map(|(_, message)| message)
        .collect()
}

fn commits(history: &str) -> impl Iterator<Item = (&str, &str)> {
    history
        .split('\x1e')
        .filter_map(|commit| commit.trim().split_once('\x1f'))
}

/// The lines of a commit message, without its Markdown marks.
fn lines(message: &str) -> Vec<(Kind, String)> {
    let mut result = Vec::new();
    for (index, line) in message.lines().enumerate() {
        let line = line.trim();
        let lower = line.to_lowercase();
        if line.is_empty()
            || lower.starts_with("co-authored-by:")
            || lower.starts_with("claude-session:")
        {
            continue;
        }
        let (kind, words) = if index == 0 {
            (Kind::Title, line)
        } else if line.starts_with('#') {
            (Kind::Section, line.trim_start_matches('#'))
        } else if let Some(item) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            (Kind::Item, item)
        } else {
            (Kind::Paragraph, line)
        };
        let words = words.replace("**", "").replace('`', "");
        result.push((kind, words.trim().to_owned()));
    }
    result
}

/// Opens the window once per update, from the first viewer that starts.
pub fn show_after_update() {
    let build = env!("KGEN_BUILD_ID");
    if build == "local" || !updater::is_installed_copy() {
        return;
    }
    // The installer opens several viewers at once.
    let Ok(turn) = (unsafe { CreateMutexW(None, false, w!("Local\\KGenView.WhatsNew.Turn")) })
    else {
        return;
    };
    let taken = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let previous = Settings::last_build();
    if !taken && previous.as_deref() != Some(build) {
        // Versions without this window did not write down their build.
        let since = previous.or_else(|| Settings::used_before().then(|| "3".to_owned()));
        Settings::set_last_build(build);
        if let Some(since) = since
            && let Err(error) = open(&since)
        {
            eprintln!("KGen View could not show the changes: {error}");
        }
    }
    let _ = unsafe { CloseHandle(turn) };
}

/// `since` is the previous build, or how many commits to show.
pub fn open(since: &str) -> std::io::Result<()> {
    std::process::Command::new(std::env::current_exe()?)
        .args([ARGUMENT, since])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
}

struct Fonts {
    heading: IDWriteTextFormat,
    title: IDWriteTextFormat,
    section: IDWriteTextFormat,
    body: IDWriteTextFormat,
    button: IDWriteTextFormat,
}

struct Block {
    kind: Kind,
    layout: IDWriteTextLayout,
    top: f32,
    height: f32,
}

struct Surface {
    target: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
    logo: ID2D1Bitmap,
}

struct News {
    hwnd: HWND,
    language: Language,
    factory: ID2D1Factory,
    fonts: Fonts,
    blocks: Vec<Block>,
    content: f32,
    /// In device-independent pixels, like the rest of the measures.
    height: f32,
    scroll: f32,
    goal: f32,
    /// Distance from the top of the scroll thumb to the pointer.
    dragging: Option<f32>,
    hot: bool,
    pressed: bool,
    animated: bool,
    last_frame: Instant,
    surface: Option<Surface>,
}

thread_local! {
    // A message that arrives while another one is handled finds it borrowed.
    static NEWS: RefCell<Option<News>> = const { RefCell::new(None) };
}

fn with_news<T>(action: impl FnOnce(&mut News) -> T) -> Option<T> {
    NEWS.with(|news| news.try_borrow_mut().ok()?.as_mut().map(action))
}

impl News {
    fn new(hwnd: HWND, language: Language, height: f32, messages: &[&str]) -> Result<Self> {
        let write: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let font = |size: f32, weight: DWRITE_FONT_WEIGHT| unsafe {
            write.CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("es"),
            )
        };
        let fonts = Fonts {
            heading: font(26.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            title: font(16.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            section: font(13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
            body: font(14.0, DWRITE_FONT_WEIGHT_NORMAL)?,
            button: font(14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        };
        unsafe {
            fonts
                .button
                .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            fonts
                .button
                .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        let mut blocks = Vec::new();
        let mut bottom = 0.0;
        for (kind, words) in messages.iter().flat_map(|message| lines(message)) {
            let (format, indent, gap) = match kind {
                Kind::Title => (&fonts.title, 0.0, 30.0),
                Kind::Section => (&fonts.section, 0.0, 18.0),
                Kind::Item => (&fonts.body, BULLET, 8.0),
                Kind::Paragraph => (&fonts.body, 0.0, 8.0),
            };
            let units: Vec<u16> = words.encode_utf16().collect();
            let mut metrics = DWRITE_TEXT_METRICS::default();
            // Leaves room for the scroll bar.
            let width = WIDTH - 2.0 * MARGIN - indent - 10.0;
            let layout = unsafe {
                let layout = write.CreateTextLayout(&units, format, width, 10_000.0)?;
                layout.GetMetrics(&mut metrics)?;
                layout
            };
            let top = if blocks.is_empty() {
                16.0
            } else {
                bottom + gap
            };
            bottom = top + metrics.height;
            blocks.push(Block {
                kind,
                layout,
                top,
                height: metrics.height,
            });
        }
        Ok(Self {
            hwnd,
            language,
            factory: unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? },
            fonts,
            blocks,
            content: bottom + 20.0,
            height,
            scroll: 0.0,
            goal: 0.0,
            dragging: None,
            hot: false,
            pressed: false,
            animated: animations_enabled(),
            last_frame: Instant::now(),
            surface: None,
        })
    }

    fn view(&self) -> f32 {
        self.height - HEADER - FOOTER
    }

    fn button(&self) -> PxRect {
        let bottom = self.height - (FOOTER - BUTTON.1) / 2.0;
        let right = WIDTH - MARGIN;
        PxRect::new(right - BUTTON.0, bottom - BUTTON.1, right, bottom)
    }

    /// The scroll thumb, when the text does not fit.
    fn thumb(&self) -> Option<PxRect> {
        let view = self.view();
        let hidden = self.content - view;
        if hidden <= 0.0 {
            return None;
        }
        let length = (view * view / self.content).max(32.0);
        let top = HEADER + (view - length) * self.scroll / hidden;
        Some(PxRect::new(WIDTH - 20.0, top, WIDTH - 16.0, top + length))
    }

    fn scroll_to(&mut self, goal: f32, at_once: bool) {
        self.goal = goal.clamp(0.0, (self.content - self.view()).max(0.0));
        if at_once || !self.animated {
            self.scroll = self.goal;
        } else if self.goal != self.scroll {
            self.last_frame = Instant::now();
            let _ = unsafe { SetTimer(Some(self.hwnd), 1, 15, None) };
        }
        self.repaint();
    }

    fn animate(&mut self) {
        let seconds = self.last_frame.elapsed().as_secs_f32().min(0.1);
        self.last_frame = Instant::now();
        self.scroll += (self.goal - self.scroll) * (1.0 - (-18.0 * seconds).exp());
        if (self.goal - self.scroll).abs() < 0.5 {
            self.scroll = self.goal;
            let _ = unsafe { KillTimer(Some(self.hwnd), 1) };
        }
        self.repaint();
    }

    fn repaint(&self) {
        let _ = unsafe { InvalidateRect(Some(self.hwnd), None, false) };
    }

    fn point(&self, position: LPARAM) -> (f32, f32) {
        let scale = scale(self.hwnd);
        let part = |shift: u32| f32::from((position.0 >> shift) as i16) / scale;
        (part(0), part(16))
    }

    fn press(&mut self, position: LPARAM) {
        let (x, y) = self.point(position);
        self.pressed = inside(self.button(), x, y);
        if let Some(thumb) = self.thumb()
            && x >= thumb.left - 10.0
            && (HEADER..HEADER + self.view()).contains(&y)
        {
            let length = thumb.bottom - thumb.top;
            let grip = if (thumb.top..thumb.bottom).contains(&y) {
                y - thumb.top
            } else {
                length / 2.0
            };
            self.dragging = Some(grip);
            self.drag(y);
        }
        unsafe { SetCapture(self.hwnd) };
        self.repaint();
    }

    fn drag(&mut self, y: f32) {
        if let (Some(grip), Some(thumb)) = (self.dragging, self.thumb()) {
            let room = self.view() - (thumb.bottom - thumb.top);
            let part = (y - grip - HEADER) / room.max(1.0);
            self.scroll_to(part * (self.content - self.view()), true);
        }
    }

    fn hover(&mut self, position: LPARAM) {
        let (x, y) = self.point(position);
        self.drag(y);
        let hot = inside(self.button(), x, y);
        if hot != self.hot {
            self.hot = hot;
            self.repaint();
        }
        let mut leave = TRACKMOUSEEVENT {
            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        let _ = unsafe { TrackMouseEvent(&mut leave) };
    }

    /// Returns true when the button was clicked.
    fn release(&mut self, position: LPARAM) -> bool {
        let (x, y) = self.point(position);
        self.dragging = None;
        std::mem::take(&mut self.pressed) && inside(self.button(), x, y)
    }

    /// Returns true for the keys that close the window.
    fn key(&mut self, key: u16) -> bool {
        let page = self.view() - LINE;
        let goal = match key {
            key if key == VK_ESCAPE.0 || key == VK_RETURN.0 => return true,
            key if key == VK_UP.0 => self.goal - LINE,
            key if key == VK_DOWN.0 => self.goal + LINE,
            key if key == VK_PRIOR.0 => self.goal - page,
            key if key == VK_NEXT.0 || key == VK_SPACE.0 => self.goal + page,
            key if key == VK_HOME.0 => 0.0,
            key if key == VK_END.0 => self.content,
            _ => return false,
        };
        self.scroll_to(goal, false);
        false
    }

    fn surface(&self) -> Result<Surface> {
        let scale = scale(self.hwnd);
        let format = |alpha| D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: alpha,
        };
        let cell = (LOGO * scale).round() as u32;
        let pixels = render_icons(&COLOURED_LAYERS, cell)?;
        let width = cell * COLOURED_LAYERS.len() as u32;
        unsafe {
            let target = self.factory.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES {
                    pixelFormat: format(D2D1_ALPHA_MODE_IGNORE),
                    dpiX: 96.0 * scale,
                    dpiY: 96.0 * scale,
                    ..Default::default()
                },
                &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd: self.hwnd,
                    pixelSize: D2D_SIZE_U {
                        width: (WIDTH * scale).round() as u32,
                        height: (self.height * scale).round() as u32,
                    },
                    ..Default::default()
                },
            )?;
            Ok(Surface {
                brush: target.CreateSolidColorBrush(&color(INK, 1.0), None)?,
                logo: target.CreateBitmap(
                    D2D_SIZE_U {
                        width,
                        height: cell,
                    },
                    Some(pixels.as_ptr().cast()),
                    width * 4,
                    &D2D1_BITMAP_PROPERTIES {
                        pixelFormat: format(D2D1_ALPHA_MODE_PREMULTIPLIED),
                        dpiX: 96.0,
                        dpiY: 96.0,
                    },
                )?,
                target,
            })
        }
    }

    fn draw(&mut self) -> Result<()> {
        if self.surface.is_none() {
            self.surface = Some(self.surface()?);
        }
        let Some(Surface {
            target,
            brush,
            logo,
        }) = &self.surface
        else {
            return Ok(());
        };
        let set = |value: u32| unsafe { brush.SetColor(&color(value, 1.0)) };
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&color(BACKGROUND, 1.0)));
            let size = logo.GetPixelSize();
            let cell = size.height as f32;
            // The picture has an empty margin around the logo.
            let (left, top) = (MARGIN - LOGO * 43.0 / 512.0, 26.0);
            for index in 0..COLOURED_LAYERS.len() {
                target.DrawBitmap(
                    logo,
                    Some(&D2D_RECT_F {
                        left,
                        top,
                        right: left + LOGO,
                        bottom: top + LOGO,
                    }),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    Some(&D2D_RECT_F {
                        left: index as f32 * cell,
                        top: 0.0,
                        right: (index + 1) as f32 * cell,
                        bottom: cell,
                    }),
                );
            }
        }
        let caption = PxRect::new(MARGIN + LOGO + 6.0, 26.0, WIDTH - MARGIN, 62.0);
        set(INK);
        let heading = self.language.pick("Novedades", "What's new");
        text(target, brush, &self.fonts.heading, heading, caption);
        set(MUTED);
        let version = format!("KGen View {}", updater::current_version());
        let below = PxRect::new(caption.left + 1.0, 62.0, caption.right, 84.0);
        text(target, brush, &self.fonts.body, &version, below);

        let view = PxRect::new(0.0, HEADER, WIDTH, HEADER + self.view());
        unsafe {
            target.PushAxisAlignedClip(&view.as_d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            for block in &self.blocks {
                let top = HEADER + block.top - self.scroll;
                if top > view.bottom || top + block.height < view.top {
                    continue;
                }
                let mut left = MARGIN;
                if block.kind == Kind::Item {
                    set(ACCENT);
                    target.FillEllipse(&ellipse(left + 4.0, top + 10.0, 2.5), brush);
                    left += BULLET;
                }
                set(match block.kind {
                    Kind::Title => INK,
                    Kind::Section => ACCENT,
                    Kind::Item | Kind::Paragraph => BODY,
                });
                target.DrawTextLayout(
                    ellipse(left, top, 0.0).point,
                    &block.layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
            target.PopAxisAlignedClip();
            set(EDGE);
            for y in [HEADER - 1.0, view.bottom] {
                target.FillRectangle(
                    &PxRect::new(MARGIN, y, WIDTH - MARGIN, y + 1.0).as_d2d(),
                    brush,
                );
            }
            if let Some(thumb) = self.thumb() {
                set(if self.dragging.is_some() {
                    MUTED
                } else {
                    0x5a555b
                });
                target.FillRoundedRectangle(&thumb.as_rounded(2.0), brush);
            }
            set(if self.hot { ACCENT_HOT } else { ACCENT });
            target.FillRoundedRectangle(&self.button().as_rounded(8.0), brush);
        }
        set(BACKGROUND);
        let accept = self.language.pick("Entendido", "Got it");
        text(target, brush, &self.fonts.button, accept, self.button());
        if unsafe { target.EndDraw(None, None) }.is_err() {
            self.surface = None;
            self.repaint();
        }
        Ok(())
    }
}

fn inside(rect: PxRect, x: f32, y: f32) -> bool {
    (rect.left..rect.right).contains(&x) && (rect.top..rect.bottom).contains(&y)
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let close = match msg {
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            with_news(|news| news.draw().is_err()).unwrap_or(false)
        }
        WM_TIMER => {
            with_news(News::animate);
            false
        }
        WM_MOUSEWHEEL => {
            let notches = f32::from((wp.0 >> 16) as i16) / 120.0;
            with_news(|news| news.scroll_to(news.goal - notches * 2.0 * LINE, false));
            false
        }
        WM_MOUSEMOVE => {
            with_news(|news| news.hover(lp));
            false
        }
        WM_MOUSELEAVE => {
            with_news(|news| {
                news.hot = false;
                news.repaint();
            });
            false
        }
        WM_LBUTTONDOWN => {
            with_news(|news| news.press(lp));
            false
        }
        WM_LBUTTONUP => {
            let clicked = with_news(|news| {
                news.repaint();
                news.release(lp)
            });
            let _ = unsafe { ReleaseCapture() };
            clicked.unwrap_or(false)
        }
        WM_KEYDOWN => with_news(|news| news.key(wp.0 as u16)).unwrap_or(false),
        WM_CLOSE => true,
        WM_NCHITTEST => {
            // The header drags the window, which has no title bar.
            let mut point = POINT {
                x: i32::from(lp.0 as i16),
                y: i32::from((lp.0 >> 16) as i16),
            };
            let _ = unsafe { ScreenToClient(hwnd, &mut point) };
            let header = (point.y as f32) < HEADER * scale(hwnd);
            return LRESULT(if header { HTCAPTION } else { HTCLIENT } as isize);
        }
        WM_DPICHANGED => {
            let area = unsafe { *(lp.0 as *const RECT) };
            place(hwnd, area);
            with_news(|news| {
                news.surface = None;
                news.repaint();
            });
            false
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            false
        }
        _ => return unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    };
    if close {
        let _ = unsafe { DestroyWindow(hwnd) };
    }
    LRESULT(0)
}

/// The card of the update closes when the new viewer appears.
fn wait_for_update_card() {
    unsafe extern "system" fn find(hwnd: HWND, found: LPARAM) -> BOOL {
        let mut class = [0; 64];
        let length = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
        if String::from_utf16_lossy(&class[..length]).starts_with("KGenView.Update.") {
            unsafe { *(found.0 as *mut bool) = true };
        }
        true.into()
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        let mut found = false;
        let _ = unsafe { EnumWindows(Some(find), LPARAM(&raw mut found as isize)) };
        if !found {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

pub fn run(since_build: &str) -> std::result::Result<(), String> {
    let messages = match since_build.parse::<usize>() {
        Ok(count) if since_build.len() <= 3 => commits(HISTORY)
            .take(count)
            .map(|(_, message)| message)
            .collect(),
        _ => since(HISTORY, since_build),
    };
    if messages.is_empty() {
        return Ok(());
    }
    wait_for_update_card();
    show(&messages).map_err(|error| error.to_string())
}

fn show(messages: &[&str]) -> Result<()> {
    let language = Settings::saved_language();
    let title = wide(&format!(
        "KGen View: {}",
        language.pick("Novedades", "What's new")
    ));
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let hwnd = unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: CLASS,
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1)))?,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
        GetMonitorInfoW(
            MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY),
            &mut monitor,
        )
        .ok()?;
        CreateWindowExW(
            WS_EX_APPWINDOW,
            CLASS,
            PCWSTR(title.as_ptr()),
            WS_POPUP,
            monitor.rcWork.left,
            monitor.rcWork.top,
            1,
            1,
            None,
            None,
            Some(instance),
            None,
        )?
    };
    let scale = scale(hwnd);
    let work = monitor.rcWork;
    let room = (work.bottom - work.top) as f32 / scale - 32.0;
    let height = HEIGHT.min(room).max(HEADER + FOOTER + LINE);
    let size = ((WIDTH * scale).round(), (height * scale).round());
    let left = (work.left + work.right - size.0 as i32) / 2;
    let top = (work.top + work.bottom - size.1 as i32) / 2;
    place(
        hwnd,
        RECT {
            left,
            top,
            right: left + size.0 as i32,
            bottom: top + size.1 as i32,
        },
    );
    let mut news = News::new(hwnd, language, height, messages)?;
    news.draw()?;
    NEWS.with(|slot| *slot.borrow_mut() = Some(news));
    let mut message = MSG::default();
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        // Above the viewers that open at the same time, but not always on top.
        for order in [HWND_TOPMOST, HWND_NOTOPMOST] {
            let _ = SetWindowPos(
                hwnd,
                Some(order),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        let _ = SetForegroundWindow(hwnd);
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
    NEWS.with(|slot| slot.borrow_mut().take());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "ccc\x1fThird\n\n- One\n\x1e\nbbb\x1fSecond\n\x1e\naaa\x1fFirst\n\x1e\n";

    #[test]
    fn an_update_that_skips_versions_shows_all_of_them() {
        assert_eq!(since(SAMPLE, "aaa"), ["Third\n\n- One", "Second"]);
        assert_eq!(since(SAMPLE, "ccc"), [""; 0]);
        assert_eq!(since(SAMPLE, "unknown").len(), 3);
    }

    #[test]
    fn messages_lose_their_marks_and_signatures() {
        let message =
            "Title\n\n## Section\n\n- **Bold** and `code`\nPlain\n\nCo-Authored-By: X <x@x>";
        let expected = [
            (Kind::Title, "Title"),
            (Kind::Section, "Section"),
            (Kind::Item, "Bold and code"),
            (Kind::Paragraph, "Plain"),
        ]
        .map(|(kind, words)| (kind, words.to_owned()));
        assert_eq!(lines(message), expected);
    }
}

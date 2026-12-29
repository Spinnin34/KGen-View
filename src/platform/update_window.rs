//! The card that follows an update from the download to the new version.
//!
//! The installer replaces the program, so the card runs from a temporary copy
//! that outlives the viewer. The viewer reports through the standard input of
//! that copy and the installer through window messages. The card only shows
//! what it is told: it never downloads nor runs anything.
use std::{
    cell::RefCell,
    fs,
    io::{BufRead, Write},
    os::windows::process::ExitStatusExt,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{
            CloseHandle, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WAIT_TIMEOUT, WPARAM,
        },
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED,
                    D2D1_PIXEL_FORMAT,
                },
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
                D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
                D2D1_RENDER_TARGET_PROPERTIES, D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory,
                ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWriteCreateFactory,
                IDWriteFactory, IDWriteTextFormat,
            },
            Dwm::{
                DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
                DwmSetWindowAttribute,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{
                CreateRoundRectRgn, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO,
                MonitorFromWindow, SetWindowRgn, ValidateRect,
            },
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
                PROCESS_SYNCHRONIZE, WaitForSingleObject,
            },
        },
        UI::{
            HiDpi::GetDpiForWindow,
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                ENDSESSION_CLOSEAPP, EnumWindows, FindWindowW, GetClassNameW, GetClientRect,
                GetMessageW, HTCAPTION, IDC_ARROW, IsIconic, IsWindowVisible, LoadCursorW,
                LoadIconW, MSG, PostMessageW, PostQuitMessage, RegisterClassW, SMTO_ABORTIFHUNG,
                SW_HIDE, SW_RESTORE, SW_SHOWMINNOACTIVE, SW_SHOWNORMAL, SWP_NOACTIVATE,
                SWP_NOZORDER, SendMessageTimeoutW, SetForegroundWindow, SetTimer, SetWindowPos,
                SetWindowTextW, ShowWindow, ShowWindowAsync, WM_APP, WM_CLOSE, WM_DESTROY,
                WM_DPICHANGED, WM_NCHITTEST, WM_PAINT, WM_QUERYENDSESSION, WM_TIMER, WNDCLASSW,
                WS_EX_APPWINDOW, WS_POPUP,
            },
        },
    },
    core::{BOOL, Error, PCWSTR, Result, w},
};

use crate::{
    app::VIEWER_WINDOW_CLASS,
    i18n::Language,
    platform::{text::wide, whats_new},
    ui::{
        icons::render_icons,
        layout::PxRect,
        overlay::{color, text},
        screenshot::animations_enabled,
    },
};

pub const ARGUMENT: &str = "--update-window";
/// Exit code of a card that was closed to cancel the download.
const CANCELLED: i32 = 2;

// The installer script posts this message. Keep both sides in step.
const WM_INSTALLER: u32 = WM_APP + 1;
const WM_STEP: u32 = WM_APP + 2;
const WM_FOLLOW: u32 = WM_APP + 3;
const WM_VIEWER_GONE: u32 = WM_APP + 4;

pub(super) const WIDTH: f32 = 460.0;
pub(super) const HEIGHT: f32 = 270.0;
pub(super) const MARGIN: f32 = 44.0;
pub(super) const LOGO: f32 = 150.0;
pub(super) const LOGO_TOP: f32 = 24.0;
pub(super) const BAR_TOP: f32 = 198.0;
pub(super) const BAR_HEIGHT: f32 = 4.0;
pub(super) const FRAME_MS: u32 = 15;
pub(super) const BACKGROUND: u32 = 0x0b0a0c;
pub(super) const TRACK: u32 = 0x2b292d;
pub(super) const ACCENT: u32 = 0xff5a1f;
pub(super) const INK: u32 = 0xf4efe8;
pub(super) const MUTED: u32 = 0x9d989d;

/// The installer closes every viewer, so a visible one is the new version.
const START_TIMEOUT: Duration = Duration::from_secs(12);
const FAILURE_TIME: Duration = Duration::from_secs(8);

/// The viewer's end of the card.
pub struct UpdateWindow {
    child: Child,
    input: ChildStdin,
    last: u32,
}

pub enum Report {
    Shown,
    Cancelled,
    Lost,
}

impl UpdateWindow {
    pub fn open(copy: PathBuf, viewer: usize, language: Language) -> std::io::Result<Self> {
        fs::copy(std::env::current_exe()?, &copy)?;
        Self::spawn(&copy, viewer, language).inspect_err(|_| {
            let _ = fs::remove_file(&copy);
        })
    }

    fn spawn(program: &Path, viewer: usize, language: Language) -> std::io::Result<Self> {
        let mut child = Command::new(program)
            .arg(ARGUMENT)
            .arg(std::process::id().to_string())
            .arg(viewer.to_string())
            .arg(language.pick("es", "en"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("no input pipe"))?;
        Ok(Self {
            child,
            input,
            last: 0,
        })
    }

    /// `part` goes from 0 to 1.
    pub fn downloaded(&mut self, part: f64) -> Report {
        let permille = (part.clamp(0.0, 1.0) * 1000.0) as u32;
        if permille == self.last {
            return Report::Shown;
        }
        self.last = permille;
        if writeln!(self.input, "download {permille}").is_ok() {
            return Report::Shown;
        }
        match self.child.wait() {
            Ok(status) if status == std::process::ExitStatus::from_raw(CANCELLED as u32) => {
                Report::Cancelled
            }
            _ => Report::Lost,
        }
    }

    pub fn is_open(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// From here on the card follows the installer and closes by itself.
    pub fn installing(&mut self, installer: u32) {
        let _ = writeln!(self.input, "installer {installer}");
    }
}

/// Shows the card with an update that does not exist. Closing it ends the demo.
pub fn demo(language: Language, phase: Duration) -> std::io::Result<()> {
    let mut card = UpdateWindow::spawn(&std::env::current_exe()?, 0, language)?;
    for name in ["download", "installing"] {
        let start = Instant::now();
        loop {
            let part = (start.elapsed().as_secs_f64() / phase.as_secs_f64()).min(1.0);
            if writeln!(card.input, "{name} {}", (part * 1000.0) as u32).is_err() {
                return Ok(());
            }
            if part >= 1.0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    if writeln!(card.input, "starting 1000").is_ok() {
        card.child.wait()?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Phase {
    Download,
    Install,
    Start,
}

impl Phase {
    pub(super) fn label(self, language: Language) -> &'static str {
        match self {
            Self::Download => language.pick("Descargando", "Downloading"),
            Self::Install => language.pick("Instalando", "Installing"),
            Self::Start => language.pick("Iniciando", "Starting"),
        }
    }
}

/// The bar fills once per phase. It trails the real progress so that a phase
/// that ends at once is still seen, and it never moves backwards.
pub(super) struct Progress {
    real: (Phase, f32),
    pub(super) phase: Phase,
    pub(super) fill: f32,
}

impl Progress {
    pub(super) const fn new() -> Self {
        Self {
            real: (Phase::Download, 0.0),
            phase: Phase::Download,
            fill: 0.0,
        }
    }

    /// Nothing to download or install: only the program is missing.
    pub(super) const fn starting() -> Self {
        Self {
            real: (Phase::Start, 0.0),
            phase: Phase::Start,
            fill: 0.0,
        }
    }

    pub(super) fn report(&mut self, phase: Phase, fill: f32) {
        let fill = fill.clamp(0.0, 1.0);
        if phase > self.real.0 {
            self.real = (phase, fill);
        } else if phase == self.real.0 {
            self.real.1 = self.real.1.max(fill);
        }
    }

    pub(super) fn advance(&mut self, seconds: f32) {
        if self.fill >= 1.0 && self.real.0 > self.phase {
            self.phase = match self.phase {
                Phase::Download => Phase::Install,
                Phase::Install | Phase::Start => Phase::Start,
            };
            self.fill = 0.0;
            return;
        }
        let goal = if self.real.0 > self.phase {
            1.0
        } else {
            self.real.1
        };
        let left = goal - self.fill;
        if left > 0.0 {
            // The constant part reaches the goal instead of only nearing it.
            let step = left * (1.0 - (-7.0 * seconds).exp()) + 0.12 * seconds;
            self.fill = (self.fill + step).min(goal);
        }
    }

    pub(super) fn finished(&self) -> bool {
        self.phase == Phase::Start && self.fill >= 1.0
    }
}

pub(super) const LAYERS: [&[u8]; 7] = [
    include_bytes!("../../resources/update-window/card.svg"),
    include_bytes!("../../resources/update-window/grey-small.svg"),
    include_bytes!("../../resources/update-window/grey-big.svg"),
    include_bytes!("../../resources/update-window/sky.svg"),
    include_bytes!("../../resources/update-window/small.svg"),
    include_bytes!("../../resources/update-window/big.svg"),
    include_bytes!("../../resources/update-window/lines.svg"),
];
/// The finished logo, without the grey parts.
pub(super) const COLOURED_LAYERS: [&[u8]; 3] = [LAYERS[3], LAYERS[4], LAYERS[5]];
pub(super) const COLOURED: [f32; LAYERS.len()] = [1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 0.0];
const LOOP_SECONDS: f32 = 4.2;

/// Opacity of each layer: grey mountains, bare lines, grey again and then the
/// colours, one part after the other.
pub(super) fn logo(seconds: f32) -> [f32; LAYERS.len()] {
    let time = seconds.rem_euclid(LOOP_SECONDS);
    let ramp = |start: f32, length: f32| {
        let part = ((time - start) / length).clamp(0.0, 1.0);
        part * part * (3.0 - 2.0 * part)
    };
    // Everything returns to grey together at the end of the loop.
    let rest = 1.0 - ramp(LOOP_SECONDS - 0.3, 0.3);
    let grey = ramp(1.35, 0.14);
    [
        1.0,
        (1.0 - ramp(0.5, 0.14)).max(grey),
        (1.0 - ramp(0.8, 0.14)).max(grey),
        ramp(2.3, 0.35) * rest,
        ramp(2.0, 0.35) * rest,
        ramp(1.7, 0.35) * rest,
        1.0 - ramp(2.3, 0.35) * rest,
    ]
}

pub(super) struct Surface {
    pub(super) target: ID2D1HwndRenderTarget,
    pub(super) brush: ID2D1SolidColorBrush,
    layers: ID2D1Bitmap,
    cell: u32,
    scale: f32,
}

impl Surface {
    /// Covers the client area of the window.
    pub(super) fn new(hwnd: HWND, factory: &ID2D1Factory) -> Result<Self> {
        let mut area = RECT::default();
        unsafe { GetClientRect(hwnd, &mut area)? };
        let scale = scale(hwnd);
        let format = |alpha| D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: alpha,
        };
        let cell = (LOGO * scale).round() as u32;
        let pixels = render_icons(&LAYERS, cell)?;
        unsafe {
            let target = factory.CreateHwndRenderTarget(
                &D2D1_RENDER_TARGET_PROPERTIES {
                    pixelFormat: format(D2D1_ALPHA_MODE_IGNORE),
                    dpiX: 96.0 * scale,
                    dpiY: 96.0 * scale,
                    ..Default::default()
                },
                &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                    hwnd,
                    pixelSize: D2D_SIZE_U {
                        width: area.right as u32,
                        height: area.bottom as u32,
                    },
                    ..Default::default()
                },
            )?;
            let width = cell * LAYERS.len() as u32;
            Ok(Self {
                brush: target.CreateSolidColorBrush(&color(INK, 1.0), None)?,
                // One unit of the bitmap is one pixel.
                layers: target.CreateBitmap(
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
                cell,
                scale,
            })
        }
    }

    pub(super) fn resize(&self, width: u32, height: u32) -> Result<()> {
        unsafe { self.target.Resize(&D2D_SIZE_U { width, height }) }
    }

    /// `left` and `top` are rounded to whole pixels.
    pub(super) fn draw_logo(&self, opacities: [f32; LAYERS.len()], left: f32, top: f32, size: f32) {
        let snap = |value: f32| (value * self.scale).round() / self.scale;
        let (left, top) = (snap(left), snap(top));
        let cell = self.cell as f32;
        for (index, opacity) in opacities.into_iter().enumerate() {
            if opacity <= 0.0 {
                continue;
            }
            let source = index as f32 * cell;
            unsafe {
                self.target.DrawBitmap(
                    &self.layers,
                    Some(&D2D_RECT_F {
                        left,
                        top,
                        right: left + size,
                        bottom: top + size,
                    }),
                    opacity,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    Some(&D2D_RECT_F {
                        left: source,
                        top: 0.0,
                        right: source + cell,
                        bottom: cell,
                    }),
                );
            }
        }
    }

    /// The line of the progress, with the first `fill` of it in colour.
    pub(super) fn draw_bar(&self, bar: PxRect, fill: f32) {
        let radius = (bar.bottom - bar.top) / 2.0;
        unsafe {
            self.brush.SetColor(&color(TRACK, 1.0));
            self.target
                .FillRoundedRectangle(&bar.as_rounded(radius), &self.brush);
            if fill > 0.0 {
                let width = ((bar.right - bar.left) * fill).max(bar.bottom - bar.top);
                let filled = PxRect::new(bar.left, bar.top, bar.left + width, bar.bottom);
                self.brush.SetColor(&color(ACCENT, 1.0));
                self.target
                    .FillRoundedRectangle(&filled.as_rounded(radius), &self.brush);
            }
        }
    }
}

struct Card {
    hwnd: HWND,
    language: Language,
    factory: ID2D1Factory,
    /// Leading, centred and trailing text.
    fonts: [IDWriteTextFormat; 3],
    surface: Option<Surface>,
    progress: Progress,
    installer: Option<HANDLE>,
    animated: bool,
    opened: Instant,
    last_frame: Instant,
    starting: Option<Instant>,
    failed: Option<Instant>,
    exit_code: i32,
}

thread_local! {
    // Window messages can arrive while another one is handled, for instance
    // when the card is resized. Those find the card borrowed and are skipped.
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
}

fn with_card<T>(action: impl FnOnce(&mut Card) -> T) -> Option<T> {
    CARD.with(|card| card.try_borrow_mut().ok()?.as_mut().map(action))
}

impl Card {
    fn new(hwnd: HWND, language: Language) -> Result<Self> {
        let write: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let font = |alignment: DWRITE_TEXT_ALIGNMENT| unsafe {
            let format = write.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                14.0,
                w!("es"),
            )?;
            format.SetTextAlignment(alignment)?;
            Ok::<_, Error>(format)
        };
        let now = Instant::now();
        Ok(Self {
            hwnd,
            language,
            factory: unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? },
            fonts: [
                font(DWRITE_TEXT_ALIGNMENT_LEADING)?,
                font(DWRITE_TEXT_ALIGNMENT_CENTER)?,
                font(DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            ],
            surface: None,
            progress: Progress::new(),
            installer: None,
            animated: animations_enabled(),
            opened: now,
            last_frame: now,
            starting: None,
            failed: None,
            exit_code: 0,
        })
    }

    fn draw(&mut self) -> Result<()> {
        if self.surface.is_none() {
            self.surface = Some(Surface::new(self.hwnd, &self.factory)?);
        }
        let Some(surface) = &self.surface else {
            return Ok(());
        };
        let Surface { target, brush, .. } = surface;
        let opacities = if self.animated && !self.progress.finished() {
            logo(self.opened.elapsed().as_secs_f32())
        } else {
            COLOURED
        };
        let bar = PxRect::new(MARGIN, BAR_TOP, WIDTH - MARGIN, BAR_TOP + BAR_HEIGHT);
        let caption = PxRect::new(MARGIN, BAR_TOP + 14.0, WIDTH - MARGIN, BAR_TOP + 38.0);
        unsafe {
            target.BeginDraw();
            target.Clear(Some(&color(BACKGROUND, 1.0)));
        }
        surface.draw_logo(opacities, (WIDTH - LOGO) / 2.0, LOGO_TOP, LOGO);
        let fill = if self.failed.is_some() {
            0.0
        } else {
            self.progress.fill
        };
        surface.draw_bar(bar, fill);
        unsafe { brush.SetColor(&color(INK, 1.0)) };
        let [leading, centred, trailing] = &self.fonts;
        if self.failed.is_some() {
            text(target, brush, centred, failure(self.language), caption);
        } else {
            let label = self.progress.phase.label(self.language);
            text(target, brush, leading, label, caption);
            if self.progress.phase != Phase::Start {
                unsafe { brush.SetColor(&color(MUTED, 1.0)) };
                let percent = format!("{} %", (self.progress.fill * 100.0) as u32);
                text(target, brush, trailing, &percent, caption);
            }
        }
        if unsafe { target.EndDraw(None, None) }.is_err() {
            // The display changed. The next frame creates the surface again.
            self.surface = None;
        }
        Ok(())
    }

    /// Draws the next frame. Returns false when the card has nothing left to do.
    fn frame(&mut self) -> bool {
        let now = Instant::now();
        let seconds = (now - self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        self.watch_installer();
        if self
            .failed
            .is_some_and(|failed| failed.elapsed() > FAILURE_TIME)
        {
            return false;
        }
        if self.progress.real.0 == Phase::Start {
            let started = *self.starting.get_or_insert(now);
            let ready = viewer_is_visible() || started.elapsed() > START_TIMEOUT;
            self.progress
                .report(Phase::Start, if ready { 1.0 } else { 0.85 });
        }
        if self.progress.finished() {
            return false;
        }
        let previous = self.progress.phase;
        self.progress.advance(seconds);
        if self.progress.phase != previous {
            self.name_window();
        }
        self.draw().is_ok()
    }

    fn watch_installer(&mut self) {
        let Some(process) = self.installer else {
            return;
        };
        if unsafe { WaitForSingleObject(process, 0) } == WAIT_TIMEOUT {
            return;
        }
        let mut code = 1;
        let known = unsafe { GetExitCodeProcess(process, &mut code) }.is_ok();
        self.release_installer();
        if known && code == 0 {
            self.progress.report(Phase::Start, 0.0);
        } else {
            self.fail();
        }
    }

    fn release_installer(&mut self) {
        if let Some(process) = self.installer.take() {
            let _ = unsafe { CloseHandle(process) };
        }
    }

    fn follow_installer(&mut self, process: u32) {
        self.progress.report(Phase::Install, 0.0);
        let access = PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
        self.release_installer();
        match unsafe { OpenProcess(access, false, process) } {
            Ok(handle) => self.installer = Some(handle),
            Err(_) => self.fail(),
        }
    }

    fn fail(&mut self) {
        self.failed.get_or_insert_with(Instant::now);
        self.name_window();
    }

    /// The taskbar and screen readers use the title.
    fn name_window(&self) {
        let state = if self.failed.is_some() {
            failure(self.language)
        } else {
            self.progress.phase.label(self.language)
        };
        let title = wide(&format!("KGen View: {state}"));
        let _ = unsafe { SetWindowTextW(self.hwnd, PCWSTR(title.as_ptr())) };
    }

    /// Closing the card cancels the download. Once the installer has the
    /// update there is nothing to cancel.
    fn may_close(&mut self) -> bool {
        if self.failed.is_some() {
            return true;
        }
        let cancels = match self.progress.real {
            (Phase::Download, done) => done < 1.0,
            // Only the demo installs without an installer.
            (Phase::Install, _) => self.installer.is_none(),
            (Phase::Start, _) => false,
        };
        if cancels {
            self.exit_code = CANCELLED;
        }
        cancels
    }
}

impl Drop for Card {
    fn drop(&mut self) {
        self.release_installer();
    }
}

fn failure(language: Language) -> &'static str {
    language.pick(
        "No se pudo instalar la actualización",
        "The update could not be installed",
    )
}

pub(super) fn scale(hwnd: HWND) -> f32 {
    unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0
}

/// The viewers that the card put out of sight, and whether they were minimized.
struct HiddenViewers(Vec<(HWND, bool)>);

impl HiddenViewers {
    /// Leaves only the card. The windows stay alive: the installer closes them
    /// and opens them again with their files, and a cancelled update shows
    /// them as they were.
    fn hide(updating: HWND) -> Self {
        if let Ok(news) = unsafe { FindWindowW(whats_new::CLASS, None) } {
            let _ = unsafe { PostMessageW(Some(news), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        let mut found: Vec<HWND> = Vec::new();
        let _ = unsafe { EnumWindows(Some(collect_viewers), LPARAM(&raw mut found as isize)) };
        // A window with unsaved changes has to stay where the user sees it.
        // The one that updates has already asked about its own.
        found.retain(|viewer| *viewer == updating || can_close(*viewer));
        Self(
            found
                .into_iter()
                .map(|viewer| unsafe {
                    let minimized = IsIconic(viewer).as_bool();
                    // Minimizing also hides the panels and dialogs of the viewer.
                    let _ = ShowWindowAsync(viewer, SW_SHOWMINNOACTIVE);
                    let _ = ShowWindowAsync(viewer, SW_HIDE);
                    (viewer, minimized)
                })
                .collect(),
        )
    }
}

impl Drop for HiddenViewers {
    fn drop(&mut self) {
        for (viewer, minimized) in self.0.drain(..) {
            // Those that the installer closed are gone.
            if is_viewer(viewer) {
                let command = if minimized {
                    SW_SHOWMINNOACTIVE
                } else {
                    SW_RESTORE
                };
                let _ = unsafe { ShowWindowAsync(viewer, command) };
            }
        }
    }
}

fn is_viewer(hwnd: HWND) -> bool {
    let mut class = [0; 64];
    let length = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
    &class[..length] == unsafe { VIEWER_WINDOW_CLASS.as_wide() }
}

unsafe extern "system" fn collect_viewers(hwnd: HWND, found: LPARAM) -> BOOL {
    let found = unsafe { &mut *(found.0 as *mut Vec<HWND>) };
    if is_viewer(hwnd) && unsafe { IsWindowVisible(hwnd) }.as_bool() {
        found.push(hwnd);
    }
    true.into()
}

/// The question that the installer will ask. The viewer only answers it.
fn can_close(viewer: HWND) -> bool {
    let mut answer = 0;
    let answered = unsafe {
        SendMessageTimeoutW(
            viewer,
            WM_QUERYENDSESSION,
            WPARAM(0),
            LPARAM(ENDSESSION_CLOSEAPP as isize),
            SMTO_ABORTIFHUNG,
            500,
            Some(&mut answer),
        )
    };
    answered.0 != 0 && answer != 0
}

pub(super) fn viewer_is_visible() -> bool {
    unsafe {
        FindWindowW(VIEWER_WINDOW_CLASS, None).is_ok_and(|viewer| IsWindowVisible(viewer).as_bool())
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let close = match msg {
        WM_TIMER => with_card(|card| !card.frame()).unwrap_or(false),
        WM_STEP => {
            let phase = match wp.0 {
                0 => Phase::Download,
                1 => Phase::Install,
                _ => Phase::Start,
            };
            with_card(|card| card.progress.report(phase, lp.0 as f32 / 1000.0));
            false
        }
        WM_FOLLOW => {
            with_card(|card| card.follow_installer(lp.0 as u32));
            false
        }
        WM_INSTALLER => {
            with_card(|card| {
                // Ignored unless the viewer announced an installer.
                if card.progress.real.0 != Phase::Download {
                    let phase = if wp.0 == 1 {
                        Phase::Start
                    } else {
                        Phase::Install
                    };
                    let fill = if wp.0 == 1 { 0.0 } else { lp.0 as f32 / 1000.0 };
                    card.progress.report(phase, fill);
                }
            });
            false
        }
        // Without an installer the viewer gave up: an error, or changes that
        // the user preferred to keep editing.
        WM_VIEWER_GONE => with_card(|card| {
            card.installer.is_none()
                && card.failed.is_none()
                && card.progress.real.0 != Phase::Start
        })
        .unwrap_or(false),
        WM_CLOSE => with_card(Card::may_close).unwrap_or(false),
        // There is no title bar: the whole card drags the window.
        WM_NCHITTEST => return LRESULT(HTCAPTION as isize),
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            false
        }
        WM_DPICHANGED => {
            let area = unsafe { *(lp.0 as *const RECT) };
            place(hwnd, area);
            with_card(|card| card.surface = None);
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

pub(super) fn place(hwnd: HWND, area: RECT) {
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    let corners = DWMWCP_ROUND;
    // 0x00BBGGRR
    let border = 0x0033_2f31u32;
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            area.left,
            area.top,
            width,
            height,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let rounded = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&corners).cast(),
            size_of_val(&corners) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            std::ptr::from_ref(&border).cast(),
            size_of_val(&border) as u32,
        );
        if rounded.is_err() {
            // Windows 10 does not round windows. The system owns the region.
            let radius = (16.0 * scale(hwnd)).round() as i32;
            let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, radius, radius);
            let _ = SetWindowRgn(hwnd, Some(region), true);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Order {
    Step(Phase, u32),
    /// The process of the installer.
    Follow(u32),
}

fn parse(line: &str) -> Option<Order> {
    let (name, value) = line.trim().split_once(' ')?;
    let value = value.parse().ok()?;
    let phase = match name {
        "download" => Phase::Download,
        "installing" => Phase::Install,
        "starting" => Phase::Start,
        "installer" => return Some(Order::Follow(value)),
        _ => return None,
    };
    (value <= 1000).then_some(Order::Step(phase, value))
}

/// Runs the card. The arguments are the viewer's process, its window and the
/// language. Returns the exit code of the process.
pub fn run(arguments: &[String]) -> std::result::Result<i32, String> {
    let [process, viewer, language] = arguments else {
        return Err("Faltan los datos de la ventana de actualización.".into());
    };
    let (Ok(process), Ok(viewer)) = (process.parse::<u32>(), viewer.parse::<usize>()) else {
        return Err("Los datos de la ventana de actualización no son válidos.".into());
    };
    let language = if language == "en" {
        Language::English
    } else {
        Language::Spanish
    };
    show(process, HWND(viewer as *mut _), language).map_err(|error| error.to_string())
}

fn show(process: u32, viewer: HWND, language: Language) -> Result<i32> {
    // The installer looks for this name, see UpdateCard in KGenView.iss.
    let class_name = wide(&format!("KGenView.Update.{process}"));
    let mut monitor = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let hwnd = unsafe {
        let instance = HINSTANCE(GetModuleHandleW(None)?.0);
        let class = WNDCLASSW {
            hInstance: instance,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            lpfnWndProc: Some(procedure),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hIcon: LoadIconW(Some(instance), PCWSTR(std::ptr::without_provenance(1)))?,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(Error::from_thread());
        }
        GetMonitorInfoW(
            MonitorFromWindow(viewer, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        )
        .ok()?;
        // Created on the viewer's monitor so that it gets the right scale.
        CreateWindowExW(
            WS_EX_APPWINDOW,
            PCWSTR(class_name.as_ptr()),
            w!("KGen View"),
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
    let size = |value: f32| (value * scale(hwnd)).round() as i32;
    let (width, height) = (size(WIDTH), size(HEIGHT));
    let work = monitor.rcWork;
    let left = (work.left + work.right - width) / 2;
    let top = (work.top + work.bottom - height) / 2;
    place(
        hwnd,
        RECT {
            left,
            top,
            right: left + width,
            bottom: top + height,
        },
    );
    let mut card = Card::new(hwnd, language)?;
    card.name_window();
    card.draw()?;
    CARD.with(|slot| *slot.borrow_mut() = Some(card));

    let address = hwnd.0 as usize;
    std::thread::Builder::new()
        .name("update-orders".into())
        .spawn(move || {
            let post = |message, phase: usize, value: u32| unsafe {
                let _ = PostMessageW(
                    Some(HWND(address as *mut _)),
                    message,
                    WPARAM(phase),
                    LPARAM(value as isize),
                );
            };
            for line in std::io::stdin().lock().lines().map_while(|line| line.ok()) {
                match parse(&line) {
                    Some(Order::Step(phase, permille)) => post(WM_STEP, phase as usize, permille),
                    Some(Order::Follow(process)) => post(WM_FOLLOW, 0, process),
                    None => {}
                }
            }
            post(WM_VIEWER_GONE, 0, 0);
        })
        .map_err(|_| Error::from(windows::Win32::Foundation::E_FAIL))?;

    let mut message = MSG::default();
    unsafe {
        if SetTimer(Some(hwnd), 1, FRAME_MS, None) == 0 {
            return Err(Error::from_thread());
        }
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        // The demo has no viewer and leaves the windows alone.
        let _hidden = (!viewer.is_invalid()).then(|| HiddenViewers::hide(viewer));
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            DispatchMessageW(&message);
        }
    }
    let card = CARD.with(|slot| slot.borrow_mut().take());
    Ok(card.map_or(0, |card| card.exit_code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_reject_unknown_or_impossible_values() {
        assert_eq!(
            parse("download 340"),
            Some(Order::Step(Phase::Download, 340))
        );
        assert_eq!(parse("installer 1234\r"), Some(Order::Follow(1234)));
        for line in ["", "download", "download 1001", "installer -1", "run 1"] {
            assert_eq!(parse(line), None, "{line}");
        }
    }

    #[test]
    fn every_phase_fills_the_bar_before_the_next_one() {
        let mut progress = Progress::new();
        progress.report(Phase::Download, 1.0);
        progress.report(Phase::Install, 1.0);
        progress.report(Phase::Start, 1.0);
        // A late message of an earlier phase changes nothing.
        progress.report(Phase::Install, 0.2);
        let mut seen = vec![(progress.phase, progress.fill)];
        for _ in 0..1000 {
            progress.advance(0.016);
            let (phase, fill) = *seen.last().unwrap();
            if progress.phase == phase {
                assert!(progress.fill >= fill);
            } else {
                assert_eq!(fill, 1.0);
                assert_eq!(progress.fill, 0.0);
            }
            seen.push((progress.phase, progress.fill));
        }
        assert!(seen.iter().any(|(phase, _)| *phase == Phase::Install));
        assert!(progress.finished());
    }

    #[test]
    fn the_bar_waits_for_the_real_progress() {
        let mut progress = Progress::new();
        progress.report(Phase::Download, 0.4);
        for _ in 0..1000 {
            progress.advance(0.016);
        }
        assert_eq!((progress.phase, progress.fill), (Phase::Download, 0.4));
    }

    #[test]
    fn the_logo_goes_from_grey_to_colour_part_by_part() {
        let [_, small, big, sky, .., lines] = logo(0.0);
        assert_eq!([small, big, sky, lines], [1.0, 1.0, 0.0, 1.0]);
        let [_, small, big, ..] = logo(1.2);
        assert_eq!([small, big], [0.0, 0.0]);
        let [.., sky, small, big, _] = logo(2.05);
        assert!(big > small && small > sky);
        let [.., sky, small, big, lines] = logo(3.0);
        assert_eq!([sky, small, big, lines], [1.0, 1.0, 1.0, 0.0]);
    }

    #[test]
    fn the_layers_rebuild_the_logo() {
        let size = 512;
        let pixels = render_icons(&LAYERS, size).unwrap();
        let original = image::open("resources/kgen-view-logo.png")
            .unwrap()
            .into_rgba8();
        let mut error = 0u64;
        for (x, y, expected) in original.enumerate_pixels() {
            let mut colour = [0.0f32; 4];
            for (layer, opacity) in COLOURED.into_iter().enumerate() {
                let at = ((y * size * LAYERS.len() as u32 + layer as u32 * size + x) * 4) as usize;
                let source = &pixels[at..at + 4];
                let cover = f32::from(source[3]) / 255.0 * opacity;
                for (channel, value) in colour.iter_mut().zip(source) {
                    *channel = *channel * (1.0 - cover) + f32::from(*value) * opacity;
                }
            }
            if expected[3] == 255 {
                let [blue, green, red, _] = colour;
                for (drawn, wanted) in [red, green, blue].into_iter().zip(expected.0) {
                    error += (drawn - f32::from(wanted)).abs() as u64;
                }
            }
        }
        let mean = error as f64 / f64::from(size * size * 3);
        assert!(mean < 3.0, "{mean}");
    }
}

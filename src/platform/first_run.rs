//! The installation by hand: one card from the download to the first window.
//!
//! The installer extracts the program and opens this card, which runs the same
//! installer again without its own windows and shows the progress. Then it
//! welcomes the user, asks what to turn on and opens the installed program.
//! With an exit code other than zero the installer shows its classic pages.
use std::{
    cell::RefCell,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::{
            Direct2D::{D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory, ID2D1Factory},
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT,
                DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
                DWRITE_TEXT_ALIGNMENT_TRAILING, DWriteCreateFactory, IDWriteFactory,
                IDWriteTextFormat,
            },
            Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
                ScreenToClient, ValidateRect,
            },
        },
        System::{Com::CoTaskMemFree, LibraryLoader::GetModuleHandleW},
        UI::{
            Input::KeyboardAndMouse::{
                GetKeyState, VK_DOWN, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
            },
            Shell::{FOLDERID_Desktop, FOLDERID_Programs, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
                GetMessageW, GetWindowRect, HTCAPTION, HTCLIENT, IDC_ARROW, LoadCursorW, LoadIconW,
                MSG, PostQuitMessage, RegisterClassW, SW_SHOWNORMAL, SetForegroundWindow, SetTimer,
                SetWindowTextW, ShowWindow, WM_APP, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
                WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_NCHITTEST, WM_PAINT, WM_TIMER,
                WNDCLASSW, WS_EX_APPWINDOW, WS_POPUP, WindowFromPoint,
            },
        },
    },
    core::{Error, GUID, PCWSTR, Result, w},
};

use super::{
    text::wide,
    update_window::{
        ACCENT, BACKGROUND, BAR_HEIGHT, BAR_TOP, COLOURED, FRAME_MS, HEIGHT, INK, LAYERS, LOGO,
        LOGO_TOP, MARGIN, MUTED, Phase, Progress, Surface, TRACK, WIDTH, logo, place, scale,
        viewer_is_visible,
    },
    updater,
};
use crate::{
    i18n::Language,
    settings::{CaptureSettings, Settings},
    ui::{
        layout::PxRect,
        overlay::{color, ellipse, text, text_width},
        screenshot::animations_enabled,
    },
};

/// Opens the card: the installer and the language, or `demo` and the seconds.
pub const ARGUMENT: &str = "--install-window";
/// Saves the choices, in the installed program: the names of the active ones.
pub const SETTINGS_ARGUMENT: &str = "--first-run";
const DEMO: &str = "demo";

// The installer script posts this message, see UpdateCard in KGenView.iss.
const WM_INSTALLER: u32 = WM_APP + 1;

/// Twice as long as each phase of an update usually takes.
pub const PHASE_SECONDS: u64 = 10;
const WELCOME_SECONDS: f32 = 1.75;
/// The icon travels between the middle and the corner in this time.
const MOVE_SECONDS: f32 = 0.3;
const START_TIMEOUT: Duration = Duration::from_secs(12);
const FAILURE_TIME: Duration = Duration::from_secs(4);

const TALL: f32 = 440.0;
const HEADER_LOGO: f32 = 72.0;
const ROWS_TOP: f32 = 104.0;
const ROW: f32 = 50.0;
const SIDE: f32 = 32.0;
const SWITCH: (f32, f32) = (38.0, 20.0);
const ACCENT_HOT: u32 = 0xff7a48;
const ROW_HOT: u32 = 0x1a181c;
const BUTTON: usize = Choice::ALL.len();

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Choice {
    Screenshots,
    Recordings,
    Startup,
    Desktop,
    Music,
}

impl Choice {
    const ALL: [Self; 5] = [
        Self::Screenshots,
        Self::Recordings,
        Self::Startup,
        Self::Desktop,
        Self::Music,
    ];

    const fn name(self) -> &'static str {
        match self {
            Self::Screenshots => "screenshots",
            Self::Recordings => "recordings",
            Self::Startup => "startup",
            Self::Desktop => "desktop",
            Self::Music => "music",
        }
    }

    fn active_at_first(self) -> bool {
        self != Self::Music
    }

    /// What an installation that already exists has turned on.
    fn active_now(self) -> bool {
        let capture = CaptureSettings::load();
        match self {
            Self::Screenshots => capture.enabled && capture.screenshots,
            Self::Recordings => capture.enabled && capture.recordings,
            Self::Startup => Settings::viewer_starts_with_windows(),
            Self::Desktop => {
                known_folder(&FOLDERID_Desktop).is_ok_and(|folder| folder.join(SHORTCUT).exists())
            }
            Self::Music => Settings::music_overlay(),
        }
    }

    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Screenshots => {
                language.pick("Activar capturas de pantalla", "Turn on screenshots")
            }
            Self::Recordings => language.pick("Activar grabaciones", "Turn on screen recording"),
            Self::Startup => language.pick("Iniciar con Windows", "Start with Windows"),
            Self::Desktop => {
                language.pick("Acceso directo en el escritorio", "Shortcut on the desktop")
            }
            Self::Music => language.pick("Barra de música", "Music controls"),
        }
    }

    fn hint(self, language: Language) -> &'static str {
        match self {
            Self::Screenshots => language.pick(
                "Win + Mayús + S. Listas al encender el PC",
                "Win + Shift + S. Ready when the PC starts",
            ),
            Self::Recordings => language.pick(
                "Win + Mayús + R para empezar y terminar",
                "Win + Shift + R to start and stop",
            ),
            Self::Startup => language.pick(
                "Abre KGen View al iniciar sesión",
                "Opens KGen View when you sign in",
            ),
            Self::Desktop => language.pick(
                "Para abrir KGen View con un doble clic",
                "To open KGen View with a double click",
            ),
            Self::Music => language.pick(
                "Controles flotantes de lo que está sonando",
                "Floating controls for what is playing",
            ),
        }
    }
}

/// Saves the choices of the card. The viewer that opens next applies them.
pub fn save_choices(names: &[String]) -> std::result::Result<(), String> {
    let choices = parse_choices(names)?;
    let chosen = |choice| choices.contains(&choice);
    // The history of changes is for those who already knew the program.
    if !Settings::used_before() {
        Settings::set_last_build(env!("KGEN_BUILD_ID"));
    }
    Settings::set_music_overlay(chosen(Choice::Music));
    let mut problems = Vec::new();
    for result in [
        CaptureSettings::choose(chosen(Choice::Screenshots), chosen(Choice::Recordings)),
        Settings::set_viewer_startup(chosen(Choice::Startup)),
        if chosen(Choice::Desktop) {
            add_to_desktop()
        } else {
            Ok(())
        },
    ] {
        problems.extend(result.err());
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

fn parse_choices(names: &[String]) -> std::result::Result<Vec<Choice>, String> {
    names
        .iter()
        .map(|name| {
            Choice::ALL
                .into_iter()
                .find(|choice| choice.name() == name)
                .ok_or_else(|| format!("La opción inicial «{name}» no existe."))
        })
        .collect()
}

const SHORTCUT: &str = "KGen View.lnk";

fn known_folder(id: &GUID) -> std::result::Result<PathBuf, String> {
    unsafe {
        let raw = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None)
            .map_err(|error| error.to_string())?;
        let path = raw.to_string().map_err(|error| error.to_string());
        CoTaskMemFree(Some(raw.0.cast()));
        path.map(PathBuf::from)
    }
}

/// Copies the shortcut of the Start menu, which already has its identity. The
/// uninstaller removes both.
fn add_to_desktop() -> std::result::Result<(), String> {
    let original = known_folder(&FOLDERID_Programs)?
        .join("KGen View")
        .join(SHORTCUT);
    std::fs::copy(original, known_folder(&FOLDERID_Desktop)?.join(SHORTCUT))
        .map(|_| ())
        .map_err(|error| format!("No se pudo crear el acceso directo del escritorio: {error}"))
}

/// Shows the card without installing anything or saving the choices.
pub fn demo(language: Language, phase: u64) -> std::io::Result<()> {
    Command::new(std::env::current_exe()?)
        .args([
            ARGUMENT,
            DEMO,
            language.pick("spanish", "english"),
            &phase.to_string(),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Install,
    Welcome,
    Choose,
    Start,
    Failed,
}

struct Fonts {
    leading: IDWriteTextFormat,
    centred: IDWriteTextFormat,
    trailing: IDWriteTextFormat,
    welcome: IDWriteTextFormat,
    heading: IDWriteTextFormat,
    label: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    button: IDWriteTextFormat,
}

struct Card {
    hwnd: HWND,
    language: Language,
    factory: ID2D1Factory,
    fonts: Fonts,
    /// Each letter of the greeting, with its distance to the first one.
    greeting: Vec<(String, f32)>,
    surface: Option<Surface>,
    animated: bool,
    stage: Stage,
    since: Instant,
    opened: Instant,
    last_frame: Instant,
    phase_seconds: f32,
    progress: Progress,
    /// What the installer has done, from 0 to 1.
    real: f32,
    /// Absent in the demo.
    installer: Option<Child>,
    demo: bool,
    /// 0 shows the logo in colour as it is, 1 animates it.
    working: f32,
    /// 0 is the size of the update card, 1 that of the choices.
    open: f32,
    choices: [bool; BUTTON],
    knobs: [f32; BUTTON],
    hot: Option<usize>,
    pressed: Option<usize>,
    /// The element that the keyboard uses. The last one is the button.
    focus: usize,
    keyboard: bool,
    dirty: bool,
    launch: Option<JoinHandle<std::result::Result<(), String>>>,
    launched: Option<Instant>,
    exit_code: i32,
}

thread_local! {
    // A message that arrives while another one is handled finds it borrowed.
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
}

fn with_card<T>(action: impl FnOnce(&mut Card) -> T) -> Option<T> {
    CARD.with(|card| card.try_borrow_mut().ok()?.as_mut().map(action))
}

/// 0 before `start`, 1 after `length` more seconds, and a soft step between.
fn ramp(time: f32, start: f32, length: f32) -> f32 {
    let part = ((time - start) / length).clamp(0.0, 1.0);
    part * part * (3.0 - 2.0 * part)
}

/// Starts at full speed and brakes at the end.
fn brake(part: f32) -> f32 {
    1.0 - (1.0 - part.clamp(0.0, 1.0)).powi(3)
}

fn mix(from: f32, to: f32, part: f32) -> f32 {
    from + (to - from) * part
}

fn approach(value: f32, goal: f32, step: f32) -> f32 {
    if value < goal {
        (value + step).min(goal)
    } else {
        (value - step).max(goal)
    }
}

fn row(index: usize) -> PxRect {
    let top = ROWS_TOP + index as f32 * ROW;
    PxRect::new(SIDE - 12.0, top, WIDTH - SIDE + 12.0, top + ROW)
}

fn element(index: usize) -> PxRect {
    if index == BUTTON {
        PxRect::new(SIDE, TALL - 66.0, WIDTH - SIDE, TALL - 26.0)
    } else {
        row(index)
    }
}

fn element_at(x: f32, y: f32) -> Option<usize> {
    (0..=BUTTON).find(|index| {
        let area = element(*index);
        (area.left..area.right).contains(&x) && (area.top..area.bottom).contains(&y)
    })
}

impl Card {
    fn new(
        hwnd: HWND,
        language: Language,
        installer: Option<Child>,
        phase: f32,
        choices: [bool; BUTTON],
    ) -> Result<Self> {
        let write: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let font = |size: f32, weight: DWRITE_FONT_WEIGHT, alignment: DWRITE_TEXT_ALIGNMENT| unsafe {
            let format = write.CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("es"),
            )?;
            format.SetTextAlignment(alignment)?;
            Ok::<_, Error>(format)
        };
        let (normal, bold) = (DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD);
        let (left, middle) = (DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_CENTER);
        let fonts = Fonts {
            leading: font(14.0, normal, left)?,
            centred: font(14.0, normal, middle)?,
            trailing: font(14.0, normal, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
            welcome: font(24.0, bold, left)?,
            heading: font(20.0, bold, left)?,
            label: font(14.0, bold, left)?,
            hint: font(12.0, normal, left)?,
            button: font(14.0, bold, middle)?,
        };
        unsafe {
            fonts
                .button
                .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        }
        let words = language.pick("Bienvenido a Karmancos", "Welcome to Karmancos");
        let greeting = words
            .char_indices()
            .map(|(at, letter)| (letter.to_string(), text_width(&fonts.welcome, &words[..at])))
            .chain([(String::new(), text_width(&fonts.welcome, words))])
            .collect();
        let now = Instant::now();
        Ok(Self {
            hwnd,
            language,
            factory: unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? },
            fonts,
            greeting,
            surface: None,
            animated: animations_enabled(),
            stage: Stage::Install,
            since: now,
            opened: now,
            last_frame: now,
            phase_seconds: phase,
            progress: Progress::new(),
            real: 0.0,
            demo: installer.is_none(),
            installer,
            working: 1.0,
            open: 0.0,
            choices,
            knobs: choices.map(|on| f32::from(u8::from(on))),
            hot: None,
            pressed: None,
            focus: BUTTON,
            keyboard: false,
            dirty: true,
            launch: None,
            launched: None,
            exit_code: 0,
        })
    }

    fn enter(&mut self, stage: Stage) {
        self.stage = stage;
        self.since = Instant::now();
        self.dirty = true;
        self.name_window();
    }

    /// The taskbar and screen readers use the title.
    fn name_window(&self) {
        let state = match self.stage {
            Stage::Install | Stage::Start => self.progress.phase.label(self.language).to_owned(),
            Stage::Welcome => self
                .language
                .pick("Bienvenido a Karmancos", "Welcome to Karmancos")
                .to_owned(),
            Stage::Choose if self.keyboard && self.focus < BUTTON => {
                let state = if self.choices[self.focus] {
                    self.language.pick("activado", "on")
                } else {
                    self.language.pick("desactivado", "off")
                };
                format!("{}: {state}", Choice::ALL[self.focus].label(self.language))
            }
            Stage::Choose => self
                .language
                .pick("Configuración inicial", "First settings")
                .to_owned(),
            Stage::Failed => self.failure().to_owned(),
        };
        let title = wide(&format!("KGen View: {state}"));
        let _ = unsafe { SetWindowTextW(self.hwnd, PCWSTR(title.as_ptr())) };
    }

    fn failure(&self) -> &'static str {
        if self.exit_code == 0 {
            self.language.pick(
                "No se pudo abrir KGen View",
                "KGen View could not be opened",
            )
        } else {
            self.language.pick(
                "No se pudo instalar. Se abrirá el instalador clásico",
                "Not installed. The classic installer will open",
            )
        }
    }

    fn fail(&mut self, exit_code: i32) {
        self.exit_code = exit_code;
        self.enter(Stage::Failed);
    }

    /// Draws the next frame. Returns false when the card has nothing left to do.
    fn frame(&mut self) -> bool {
        let now = Instant::now();
        let seconds = (now - self.last_frame).as_secs_f32().min(0.1);
        self.last_frame = now;
        let time = self.since.elapsed().as_secs_f32();
        match self.stage {
            Stage::Install => self.follow_install(seconds),
            Stage::Welcome if time >= WELCOME_SECONDS => self.enter(Stage::Choose),
            Stage::Start => {
                if self.follow_start(seconds) {
                    return false;
                }
            }
            Stage::Failed if self.since.elapsed() > FAILURE_TIME => return false,
            Stage::Welcome | Stage::Choose | Stage::Failed => {}
        }
        self.animate(seconds);
        // A finished list of choices only changes with the pointer or the keys.
        if self.stage == Stage::Choose && time > 2.0 && !std::mem::take(&mut self.dirty) {
            return true;
        }
        self.draw().is_ok()
    }

    /// Both phases have a time of their own, so that a quick installation can
    /// be followed. A slow one makes the bar wait.
    fn follow_install(&mut self, seconds: f32) {
        let mut finished = self.demo;
        if let Some(installer) = &mut self.installer {
            match installer.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) if status.success() => finished = true,
                Ok(Some(_)) | Err(_) => {
                    self.fail(1);
                    return;
                }
            }
        }
        // The installer still has to register the program after the last file.
        let real = if finished { 1.0 } else { self.real.min(0.97) };
        let time = self.opened.elapsed().as_secs_f32() / self.phase_seconds;
        self.progress.report(Phase::Download, time);
        if time >= 1.0 {
            self.progress.report(Phase::Install, real.min(time - 1.0));
        }
        let previous = self.progress.phase;
        self.progress.advance(seconds);
        if self.progress.phase != previous {
            self.name_window();
        }
        if self.progress.phase == Phase::Install && self.progress.fill >= 1.0 {
            self.enter(Stage::Welcome);
        }
    }

    /// Returns true when the viewer is in sight.
    fn follow_start(&mut self, seconds: f32) -> bool {
        if self
            .launch
            .as_ref()
            .is_some_and(|launch| launch.is_finished())
            && let Some(launch) = self.launch.take()
        {
            if !matches!(launch.join(), Ok(Ok(()))) {
                self.fail(0);
                return false;
            }
            self.launched = Some(Instant::now());
        }
        let ready = self.launched.is_some_and(|launched| {
            let time = launched.elapsed();
            if self.demo {
                time > Duration::from_secs(1)
            } else {
                viewer_is_visible() || time > START_TIMEOUT
            }
        });
        self.progress
            .report(Phase::Start, if ready { 1.0 } else { 0.85 });
        self.progress.advance(seconds);
        self.progress.finished()
    }

    fn animate(&mut self, seconds: f32) {
        let animated = self.animated;
        let step = |length: f32| {
            if animated { seconds / length } else { 1.0 }
        };
        let working = f32::from(u8::from(matches!(
            self.stage,
            Stage::Install | Stage::Start
        )));
        self.working = approach(self.working, working, step(0.3));
        let goal = f32::from(u8::from(self.stage == Stage::Choose));
        let open = approach(self.open, goal, step(MOVE_SECONDS));
        if open != self.open {
            self.open = open;
            self.resize();
        }
        for (knob, on) in self.knobs.iter_mut().zip(self.choices) {
            let next = approach(*knob, f32::from(u8::from(on)), step(0.16));
            self.dirty |= next != *knob;
            *knob = next;
        }
        let hot = self.pointer();
        self.dirty |= hot != self.hot;
        self.hot = hot;
    }

    /// How open the card looks. It brakes at the end in both directions.
    fn opening(&self) -> f32 {
        if self.stage == Stage::Choose {
            brake(self.open)
        } else {
            1.0 - brake(1.0 - self.open)
        }
    }

    fn height(&self) -> f32 {
        mix(HEIGHT, TALL, self.opening())
    }

    /// Keeps the middle of the card where the user left it.
    fn resize(&mut self) {
        let mut area = RECT::default();
        if unsafe { GetWindowRect(self.hwnd, &mut area) }.is_err() {
            return;
        }
        let height = (self.height() * scale(self.hwnd)).round() as i32;
        area.top -= (height - (area.bottom - area.top)) / 2;
        area.bottom = area.top + height;
        place(self.hwnd, area);
        if let Some(surface) = &self.surface
            && surface
                .resize((area.right - area.left) as u32, height as u32)
                .is_err()
        {
            self.surface = None;
        }
    }

    /// The choices answer once they are in their place.
    fn accepts_input(&self) -> bool {
        self.stage == Stage::Choose && self.open >= 1.0
    }

    fn pointer(&self) -> Option<usize> {
        let mut point = POINT::default();
        unsafe {
            GetCursorPos(&mut point).ok()?;
            if WindowFromPoint(point) != self.hwnd {
                return None;
            }
        }
        self.element_on_screen(point)
    }

    fn element_on_screen(&self, mut point: POINT) -> Option<usize> {
        let _ = unsafe { ScreenToClient(self.hwnd, &mut point) };
        self.element_in_client(point)
    }

    fn element_in_client(&self, point: POINT) -> Option<usize> {
        if !self.accepts_input() {
            return None;
        }
        let scale = scale(self.hwnd);
        element_at(point.x as f32 / scale, point.y as f32 / scale)
    }

    fn press(&mut self, point: POINT) {
        self.pressed = self.element_in_client(point);
        self.keyboard = false;
        self.dirty = true;
    }

    fn release(&mut self, point: POINT) {
        let pressed = self.pressed.take();
        if pressed.is_some() && pressed == self.element_in_client(point) {
            self.use_element(pressed);
        }
    }

    fn use_element(&mut self, element: Option<usize>) {
        match element {
            Some(BUTTON) => self.start(),
            Some(index) => {
                self.focus = index;
                self.choices[index] = !self.choices[index];
                self.dirty = true;
                self.name_window();
            }
            None => {}
        }
    }

    fn key(&mut self, key: u16) {
        if !self.accepts_input() {
            return;
        }
        let count = BUTTON + 1;
        // The first key only shows where the keyboard is.
        let shown = std::mem::replace(&mut self.keyboard, true);
        let back = key == VK_UP.0
            || (key == VK_TAB.0 && unsafe { GetKeyState(i32::from(VK_SHIFT.0)) } < 0);
        if back {
            self.focus = (self.focus + count - 1) % count;
        } else if key == VK_DOWN.0 || key == VK_TAB.0 {
            self.focus = if shown { (self.focus + 1) % count } else { 0 };
        } else if key == VK_SPACE.0 {
            self.use_element(Some(self.focus));
        } else if key == VK_RETURN.0 {
            self.start();
            return;
        } else {
            self.keyboard = shown;
            return;
        }
        self.dirty = true;
        self.name_window();
    }

    fn start(&mut self) {
        let names: Vec<&str> = Choice::ALL
            .into_iter()
            .zip(self.choices)
            .filter_map(|(choice, on)| on.then_some(choice.name()))
            .collect();
        self.progress.report(Phase::Start, 0.0);
        self.progress.advance(0.0);
        self.enter(Stage::Start);
        if self.demo {
            self.launched = Some(Instant::now());
            return;
        }
        let names: Vec<String> = names.into_iter().map(str::to_owned).collect();
        let launch = std::thread::Builder::new()
            .name("first-run".into())
            .spawn(move || open_program(&names));
        match launch {
            Ok(launch) => self.launch = Some(launch),
            Err(_) => self.fail(0),
        }
    }

    /// The installer cannot be interrupted, but the rest can be left.
    fn may_close(&self) -> bool {
        self.demo || !matches!(self.stage, Stage::Install | Stage::Start)
    }

    fn draw(&mut self) -> Result<()> {
        if self.surface.is_none() {
            self.surface = Some(Surface::new(self.hwnd, &self.factory)?);
        }
        let Some(surface) = &self.surface else {
            return Ok(());
        };
        let open = self.opening();
        let moving = logo(self.opened.elapsed().as_secs_f32());
        let opacities: [f32; LAYERS.len()] = if self.animated {
            std::array::from_fn(|layer| mix(COLOURED[layer], moving[layer], self.working))
        } else {
            COLOURED
        };
        // A short beat of the logo greets the user.
        let beat = if self.stage == Stage::Welcome && self.animated {
            let time = self.since.elapsed().as_secs_f32();
            1.0 + 0.09 * ramp(time, 0.05, 0.14) * (1.0 - ramp(time, 0.19, 0.3))
        } else {
            1.0
        };
        let size = mix(LOGO, HEADER_LOGO, open) * beat;
        let grown = size * (1.0 - 1.0 / beat) / 2.0;
        // The picture has an empty margin around the logo.
        let aside = SIDE - HEADER_LOGO * 43.0 / 512.0;
        unsafe {
            surface.target.BeginDraw();
            surface.target.Clear(Some(&color(BACKGROUND, 1.0)));
        }
        surface.draw_logo(
            opacities,
            mix((WIDTH - LOGO) / 2.0, aside, open) - grown,
            mix(LOGO_TOP, 18.0, open) - grown,
            size,
        );
        match self.stage {
            Stage::Install | Stage::Start => self.draw_progress(surface),
            Stage::Welcome => self.draw_welcome(surface),
            Stage::Choose => self.draw_choices(surface),
            Stage::Failed => {
                self.ink(surface, INK, 1.0);
                self.write(surface, &self.fonts.centred, self.failure(), caption());
            }
        }
        if unsafe { surface.target.EndDraw(None, None) }.is_err() {
            // The display changed. The next frame creates the surface again.
            self.surface = None;
            self.dirty = true;
        }
        Ok(())
    }

    fn ink(&self, surface: &Surface, value: u32, alpha: f32) {
        unsafe { surface.brush.SetColor(&color(value, alpha)) };
    }

    fn write(&self, surface: &Surface, font: &IDWriteTextFormat, words: &str, area: PxRect) {
        text(&surface.target, &surface.brush, font, words, area);
    }

    fn draw_progress(&self, surface: &Surface) {
        // After the choices the line comes back once the card is small again.
        if self.open > 0.0 {
            return;
        }
        surface.draw_bar(bar(1.0), self.progress.fill);
        self.ink(surface, INK, 1.0);
        let phase = self.progress.phase;
        self.write(
            surface,
            &self.fonts.leading,
            phase.label(self.language),
            caption(),
        );
        if phase != Phase::Start {
            self.ink(surface, MUTED, 1.0);
            let percent = format!("{} %", (self.progress.fill * 100.0) as u32);
            self.write(surface, &self.fonts.trailing, &percent, caption());
        }
    }

    /// The full line folds into its middle, the greeting appears letter by
    /// letter and the line opens again below it.
    fn draw_welcome(&self, surface: &Surface) {
        let time = if self.animated {
            self.since.elapsed().as_secs_f32()
        } else {
            1.0
        };
        let leaving = 1.0 - ramp(time, WELCOME_SECONDS - 0.15, 0.15);
        let folded = 1.0 - brake(time / 0.22);
        if folded > 0.0 {
            surface.draw_bar(bar(folded), 1.0);
        }
        let width = self.greeting.last().map_or(0.0, |(_, width)| *width);
        let left = (WIDTH - width) / 2.0;
        for (index, (letter, offset)) in self.greeting.iter().enumerate() {
            let shown = brake((time - 0.14 - index as f32 * 0.014) / 0.28);
            if shown <= 0.0 || letter.trim().is_empty() {
                continue;
            }
            let x = left + offset;
            let y = 186.0 + (1.0 - shown) * 18.0 - (1.0 - leaving) * 10.0;
            self.ink(surface, INK, shown * leaving);
            let area = PxRect::new(x, y, x + 60.0, y + 40.0);
            self.write(surface, &self.fonts.welcome, letter, area);
        }
        let line = brake((time - 0.42) / 0.3) * leaving * width / 2.0;
        if line > 1.0 {
            self.ink(surface, ACCENT, leaving);
            let middle = WIDTH / 2.0;
            let area = PxRect::new(middle - line, 228.0, middle + line, 231.0);
            unsafe {
                surface
                    .target
                    .FillRoundedRectangle(&area.as_rounded(1.5), &surface.brush);
            }
        }
    }

    fn draw_choices(&self, surface: &Surface) {
        let time = if self.animated {
            self.since.elapsed().as_secs_f32()
        } else {
            f32::MAX
        };
        // Each part rises into its place shortly after the previous one.
        let part = |index: usize| brake((time - 0.1 - index as f32 * 0.03) / 0.22);
        let shown = part(0);
        let left = SIDE + HEADER_LOGO + 4.0;
        self.ink(surface, INK, shown);
        self.write(
            surface,
            &self.fonts.heading,
            self.language.pick("Prepara KGen View", "Set up KGen View"),
            PxRect::new(left, 28.0, WIDTH - SIDE, 58.0),
        );
        self.ink(surface, MUTED, shown);
        self.write(
            surface,
            &self.fonts.hint,
            self.language.pick(
                "Puedes cambiarlo después en Opciones",
                "You can change it later in Options",
            ),
            PxRect::new(left, 58.0, WIDTH - SIDE, 78.0),
        );
        for (index, choice) in Choice::ALL.into_iter().enumerate() {
            self.draw_choice(surface, index, choice, part(index + 1));
        }
        let shown = part(BUTTON + 1);
        let area = element(BUTTON).moved(0.0, (1.0 - shown) * 10.0);
        let hot = self.hot == Some(BUTTON);
        self.ink(surface, if hot { ACCENT_HOT } else { ACCENT }, shown);
        unsafe {
            surface
                .target
                .FillRoundedRectangle(&area.as_rounded(8.0), &surface.brush);
        }
        self.ink(surface, BACKGROUND, shown);
        self.write(
            surface,
            &self.fonts.button,
            self.language.pick("Empezar", "Start"),
            area,
        );
        self.draw_focus(surface);
    }

    fn draw_choice(&self, surface: &Surface, index: usize, choice: Choice, shown: f32) {
        let (target, brush) = (&surface.target, &surface.brush);
        let area = row(index).moved(0.0, (1.0 - shown) * 10.0);
        if self.hot == Some(index) {
            self.ink(surface, ROW_HOT, shown);
            unsafe { target.FillRoundedRectangle(&area.as_rounded(8.0), brush) };
        }
        let right = WIDTH - SIDE - SWITCH.0 - 12.0;
        self.ink(surface, INK, shown);
        let label = PxRect::new(SIDE, area.top + 6.0, right, area.top + 26.0);
        self.write(
            surface,
            &self.fonts.label,
            choice.label(self.language),
            label,
        );
        self.ink(surface, MUTED, shown);
        let hint = PxRect::new(SIDE, area.top + 26.0, right, area.top + 44.0);
        self.write(surface, &self.fonts.hint, choice.hint(self.language), hint);

        let knob = ramp(self.knobs[index], 0.0, 1.0);
        let top = area.top + (ROW - SWITCH.1) / 2.0;
        let slot = PxRect::new(WIDTH - SIDE - SWITCH.0, top, WIDTH - SIDE, top + SWITCH.1);
        let radius = SWITCH.1 / 2.0;
        let x = mix(slot.left + radius, slot.right - radius, knob);
        self.ink(surface, TRACK, shown);
        unsafe { target.FillRoundedRectangle(&slot.as_rounded(radius), brush) };
        self.ink(surface, ACCENT, shown * knob);
        unsafe { target.FillRoundedRectangle(&slot.as_rounded(radius), brush) };
        self.ink(surface, if knob > 0.5 { INK } else { MUTED }, shown);
        unsafe { target.FillEllipse(&ellipse(x, top + radius, radius - 4.0), brush) };
    }

    fn draw_focus(&self, surface: &Surface) {
        if !self.keyboard {
            return;
        }
        self.ink(surface, INK, 0.9);
        let area = element(self.focus).inset(if self.focus == BUTTON { -3.0 } else { 1.0 });
        unsafe {
            surface
                .target
                .DrawRoundedRectangle(&area.as_rounded(9.0), &surface.brush, 1.5, None);
        }
    }
}

/// `part` is how much of the line is unfolded from its middle.
fn bar(part: f32) -> PxRect {
    let half = (WIDTH / 2.0 - MARGIN) * part;
    PxRect::new(
        WIDTH / 2.0 - half,
        BAR_TOP,
        WIDTH / 2.0 + half,
        BAR_TOP + BAR_HEIGHT,
    )
}

fn caption() -> PxRect {
    PxRect::new(MARGIN, BAR_TOP + 14.0, WIDTH - MARGIN, BAR_TOP + 38.0)
}

/// Saves the choices with the installed program, whose path they keep, and
/// opens it. The card itself runs from a temporary folder.
fn open_program(names: &[String]) -> std::result::Result<(), String> {
    let program = updater::installed_executable().ok_or("KGen View no está instalado.")?;
    let folder = program.parent().unwrap_or(Path::new("."));
    // It shows its own errors, which do not prevent using the program.
    Command::new(&program)
        .arg(SETTINGS_ARGUMENT)
        .args(names)
        .current_dir(folder)
        .status()
        .map_err(|error| error.to_string())?;
    Command::new(&program)
        .current_dir(folder)
        .spawn()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn client_point(position: LPARAM) -> POINT {
    POINT {
        x: i32::from(position.0 as i16),
        y: i32::from((position.0 >> 16) as i16),
    }
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let close = match msg {
        WM_TIMER => with_card(|card| !card.frame()).unwrap_or(false),
        WM_INSTALLER => {
            if wp.0 == 0 {
                with_card(|card| card.real = card.real.max(lp.0 as f32 / 1000.0));
            }
            false
        }
        WM_LBUTTONDOWN => {
            with_card(|card| card.press(client_point(lp)));
            false
        }
        WM_LBUTTONUP => {
            with_card(|card| card.release(client_point(lp)));
            false
        }
        WM_KEYDOWN => {
            with_card(|card| card.key(wp.0 as u16));
            false
        }
        WM_CLOSE => with_card(|card| card.may_close()).unwrap_or(false),
        // There is no title bar: everything but the controls drags the window.
        WM_NCHITTEST => {
            let control = with_card(|card| card.element_on_screen(client_point(lp))).flatten();
            let area = if control.is_some() {
                HTCLIENT
            } else {
                HTCAPTION
            };
            return LRESULT(area as isize);
        }
        WM_PAINT => {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            with_card(|card| card.dirty = true);
            false
        }
        WM_DPICHANGED => {
            let area = unsafe { *(lp.0 as *const RECT) };
            place(hwnd, area);
            with_card(|card| {
                card.surface = None;
                card.dirty = true;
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

/// Runs the card. Returns the exit code of the process.
pub fn run(arguments: &[String]) -> std::result::Result<i32, String> {
    let (installer, language, seconds) = match arguments {
        [demo, language, seconds] if demo == DEMO => (
            None,
            language,
            seconds
                .parse::<u64>()
                .map_err(|_| "La duración de la demostración no es válida.")?,
        ),
        [installer, language] => (Some(installer), language, PHASE_SECONDS),
        _ => return Err("Faltan los datos de la ventana de instalación.".into()),
    };
    let english = language == "english";
    // Read before the installer registers the program.
    let choices = if installer.is_some() && updater::installed_executable().is_some() {
        Choice::ALL.map(Choice::active_now)
    } else {
        Choice::ALL.map(Choice::active_at_first)
    };
    let hwnd = create_window().map_err(|error| error.to_string())?;
    let installer = installer
        .map(|installer| {
            // Quoted by hand: the installer does not read Rust's escapes.
            Command::new(installer)
                .raw_arg("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCANCEL")
                // The card opens the viewer at the end, after the choices.
                .raw_arg("/NORESTARTAPPLICATIONS")
                .raw_arg(format!(
                    "/LANG={}",
                    if english { "english" } else { "spanish" }
                ))
                .raw_arg(format!("/KGENCARD={}", std::process::id()))
                .spawn()
                .map_err(|error| error.to_string())
        })
        .transpose()?;
    let language = if english {
        Language::English
    } else {
        Language::Spanish
    };
    show(hwnd, language, installer, seconds as f32, choices).map_err(|error| error.to_string())
}

fn create_window() -> Result<HWND> {
    // The same name as the card of the updates, so that the installer finds it.
    let class_name = wide(&format!("KGenView.Update.{}", std::process::id()));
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
        // The monitor where the installer was opened.
        let mut point = POINT::default();
        let _ = GetCursorPos(&mut point);
        GetMonitorInfoW(
            MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        )
        .ok()?;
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
    Ok(hwnd)
}

fn show(
    hwnd: HWND,
    language: Language,
    installer: Option<Child>,
    phase: f32,
    choices: [bool; BUTTON],
) -> Result<i32> {
    let mut card = Card::new(hwnd, language, installer, phase, choices)?;
    card.name_window();
    card.draw()?;
    CARD.with(|slot| *slot.borrow_mut() = Some(card));
    let mut message = MSG::default();
    unsafe {
        if SetTimer(Some(hwnd), 1, FRAME_MS, None) == 0 {
            return Err(Error::from_thread());
        }
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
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
    fn choices_travel_by_name_and_reject_unknown_ones() {
        let names = Choice::ALL.map(|choice| choice.name().to_owned());
        assert_eq!(parse_choices(&names).unwrap(), Choice::ALL);
        assert_eq!(parse_choices(&[]).unwrap(), []);
        assert!(parse_choices(&["otra".to_owned()]).is_err());
    }

    #[test]
    fn the_controls_fit_in_the_card_without_touching() {
        for index in 0..=BUTTON {
            let area = element(index);
            assert!(area.left >= 0.0 && area.right <= WIDTH && area.bottom <= TALL);
            let middle = (
                (area.left + area.right) / 2.0,
                (area.top + area.bottom) / 2.0,
            );
            assert_eq!(element_at(middle.0, middle.1), Some(index));
            if index > 0 {
                assert!(area.top >= element(index - 1).bottom);
            }
        }
        assert_eq!(element_at(WIDTH / 2.0, 20.0), None);
    }

    #[test]
    fn values_stop_at_their_goal() {
        assert_eq!(approach(0.9, 1.0, 0.5), 1.0);
        assert_eq!(approach(0.1, 0.0, 0.5), 0.0);
        assert_eq!([ramp(0.0, 1.0, 2.0), ramp(9.0, 1.0, 2.0)], [0.0, 1.0]);
    }
}

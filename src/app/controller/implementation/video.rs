use super::*;
use crate::{
    platform::playback::{
        Control, Framing, Look, MAX_VOLUME, MediaDetails, Phase, Playback, PlaybackStatus,
        Preferences, Start, link, report_failure,
    },
    platform::sounds::{self, DragFeedback, Sound},
    platform::video_preview::{Frame as PreviewFrame, Preview},
    ui::video::{
        Action, Activity, EdgeLayout, EdgeZone, Hit, Icon, Layer, LayerKind, MenuCommand, MenuHit,
        MenuPage, MenuRow, Model, Painter, PanelLayout, ProgressLine, RATES, VideoMenu, VolumeHit,
        VolumeLayout, VolumePainter, rate_label, time_label,
    },
};
use windows::Win32::UI::{
    HiDpi::GetDpiForWindow,
    Input::KeyboardAndMouse::GetCapture,
    WindowsAndMessaging::{
        GA_ROOTOWNER, GetAncestor, GetCursorPos, IsWindowVisible, KillTimer, SW_HIDE, SetCursor,
        WM_CAPTURECHANGED, WM_SETCURSOR, WS_CHILD, WS_DISABLED, WS_EX_NOPARENTNOTIFY,
        WindowFromPoint,
    },
};

mod assistant;
mod clock;
mod extras;
mod information;
mod menu;
mod mini;
use clock::Playhead;
pub(super) use extras::TIMER_VIDEO_LOOK;

const VIDEO_SURFACE_CLASS: PCWSTR = windows::core::w!("KGenView.VideoSurface");
pub(super) const TIMER_VIDEO_PANEL: usize = 12;
const ACTIVE_INTERVAL_MS: u32 = 15;
const PROGRESS_INTERVAL_MS: u32 = 33;
const IDLE_INTERVAL_MS: u32 = 70;
/// Another window has the focus and covers the pointer.
const BACKGROUND_INTERVAL_MS: u32 = 150;
/// The controls follow the pointer closely until it has been still this long.
const POINTER_REST: std::time::Duration = std::time::Duration::from_millis(300);
const BUFFER_NOTICE_DELAY: std::time::Duration = std::time::Duration::from_millis(200);
const HIDE_AFTER: std::time::Duration = std::time::Duration::from_millis(2400);

/// The floating controls answer to the pointer like any other window under the
/// cursor, so they must not wait for a click to give the viewer the focus.
fn controls_interactive(hwnd: HWND) -> bool {
    let owned =
        |window: HWND| !window.is_invalid() && unsafe { GetAncestor(window, GA_ROOTOWNER) } == hwnd;
    if owned(unsafe { GetForegroundWindow() }) || owned(unsafe { GetCapture() }) {
        return true;
    }
    let mut screen = POINT::default();
    unsafe { GetCursorPos(&mut screen) }.is_ok() && owned(unsafe { WindowFromPoint(screen) })
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    if value < target {
        (value + step).min(target)
    } else {
        (value - step).max(target)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CanvasClick {
    RevealControls,
    TogglePlayback,
}

fn canvas_click_action(point: POINT, edges: Option<EdgeLayout>) -> CanvasClick {
    if edges.is_some_and(|edges| edges.zone(point) == EdgeZone::Bottom) {
        CanvasClick::RevealControls
    } else {
        CanvasClick::TogglePlayback
    }
}

fn scrub_due(last: Option<(Instant, i64)>, now: Instant, position: i64) -> bool {
    last.is_none_or(|(at, ms)| {
        ms != position && now.duration_since(at) >= Duration::from_millis(50)
    })
}

fn panel_pointer_input(
    message: u32,
    hit: Option<Hit>,
    fraction: f32,
    seekable: bool,
    pressed: &mut Option<Hit>,
    drag: &mut Option<f32>,
) -> (Option<Action>, Option<f32>) {
    match message {
        WM_LBUTTONDOWN => {
            *pressed = hit;
            if hit == Some(Hit::Seek) && seekable {
                *drag = Some(fraction);
            }
        }
        WM_LBUTTONUP => {
            let seek = drag.take().map(|_| fraction);
            let click = if seek.is_none() && *pressed == hit {
                match hit {
                    Some(Hit::Button(action)) => Some(action),
                    _ => None,
                }
            } else {
                None
            };
            *pressed = None;
            return (click, seek);
        }
        WM_CAPTURECHANGED => {
            *pressed = None;
            *drag = None;
        }
        _ => {}
    }
    (None, None)
}

fn register_video_surface_class() -> Result<(), WinError> {
    use windows::Win32::{
        Foundation::ERROR_CLASS_ALREADY_EXISTS,
        Graphics::Gdi::{BLACK_BRUSH, GetStockObject, HBRUSH},
        UI::WindowsAndMessaging::{CS_HREDRAW, CS_VREDRAW, IDC_ARROW, LoadCursorW},
    };

    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(video_surface_window_proc),
        hInstance: unsafe { HINSTANCE(GetModuleHandleW(None)?.0) },
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW)? },
        hbrBackground: unsafe { HBRUSH(GetStockObject(BLACK_BRUSH).0) },
        lpszClassName: VIDEO_SURFACE_CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        let error = WinError::from_thread();
        if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
            return Err(error);
        }
    }
    Ok(())
}

unsafe extern "system" fn video_surface_window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_SETCURSOR && crate::ui::video::video_cursor_hidden() {
        unsafe { SetCursor(None) };
        return LRESULT(1);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

pub(in crate::app::controller) struct VideoView {
    surface: HWND,
    playback: Option<Playback>,
    active: bool,
    pub(super) closing: bool,
    status: PlaybackStatus,
    media: Option<Arc<MediaDetails>>,
    previous_position: Option<i64>,
    playhead: Playhead,
    buffering_since: Option<Instant>,
    started: Option<Instant>,
    resize_pending: bool,
    preferences: Preferences,
    panel: Option<VideoPanel>,
    notice: Option<String>,
    preview: Option<Preview>,
    /// The window is small and over the others.
    mini: Option<mini::MiniWindow>,
    press: Option<extras::CanvasPress>,
    hint: Option<(String, Instant)>,
    /// Start and end of the part that repeats.
    section: (Option<i64>, Option<i64>),
    subtitle_delay_ms: i64,
    look: Look,
    framing: Framing,
    place_saved: Instant,
    information: information::Information,
    media_keys: Option<crate::platform::media_keys::MediaKeys>,
    media_keys_tried: bool,
}

struct VideoPanel {
    layer: Layer,
    painter: Option<Painter>,
    layout: Option<PanelLayout>,
    edges: Option<EdgeLayout>,
    progress: Option<ProgressLine>,
    volume: Option<SidePanel>,
    cursor: Option<POINT>,
    zone: EdgeZone,
    reveal: Reveal,
    hover: Option<Hit>,
    seek_hover: Option<f32>,
    focus: Option<Action>,
    pressed: Option<Hit>,
    drag: Option<f32>,
    menu: Option<VideoMenu>,
    timer_interval: u32,
    interactive: bool,
    timeline_key: Option<(i32, i64)>,
    last_panel_paint: Option<Instant>,
    painted_activity: Option<Activity>,
    cursor_activity: Instant,
    seek_emphasis: f32,
    feedback: DragFeedback,
    last_volume_tick: Option<Instant>,
    scrub: Option<(Instant, i64)>,
    seek_animation_at: Instant,
    preview_frame: Option<PreviewFrame>,
}

impl VideoPanel {
    fn new(layer: Layer, progress: Option<Layer>, volume: Option<Layer>) -> Self {
        Self {
            layer,
            painter: None,
            layout: None,
            edges: None,
            progress: progress.map(ProgressLine::new),
            volume: volume.map(SidePanel::new),
            cursor: None,
            zone: EdgeZone::None,
            reveal: Reveal::default(),
            hover: None,
            seek_hover: None,
            focus: None,
            pressed: None,
            drag: None,
            menu: None,
            timer_interval: 0,
            interactive: false,
            timeline_key: None,
            last_panel_paint: None,
            painted_activity: None,
            cursor_activity: Instant::now(),
            seek_emphasis: 0.0,
            feedback: DragFeedback::default(),
            last_volume_tick: None,
            scrub: None,
            seek_animation_at: Instant::now(),
            preview_frame: None,
        }
    }

    fn set_timer(&mut self, hwnd: HWND, interval: u32) {
        if self.timer_interval != interval
            && unsafe { SetTimer(Some(hwnd), TIMER_VIDEO_PANEL, interval, None) } != 0
        {
            self.timer_interval = interval;
        }
    }

    /// How often the panel has to look at the pointer and the position.
    fn pace(
        &self,
        status: PlaybackStatus,
        activity: Option<Activity>,
        rate: f32,
        now: Instant,
    ) -> u32 {
        if !self.interactive {
            return BACKGROUND_INTERVAL_MS;
        }
        let volume = self.volume.as_ref().filter(|volume| volume.layer.visible);
        let playing = status.phase == Phase::Playing;
        if self.layer.visible || volume.is_some() {
            let following = now.duration_since(self.cursor_activity) < POINTER_REST
                || activity.is_some()
                || self.drag.is_some()
                || self.pressed.is_some()
                || self.seek_hover.is_some()
                || (self.seek_emphasis > 0.0 && self.seek_emphasis < 1.0)
                || self.menu.as_ref().is_some_and(VideoMenu::opened)
                || volume.is_some_and(|volume| volume.pressed.is_some());
            if following {
                ACTIVE_INTERVAL_MS
            } else if playing {
                PROGRESS_INTERVAL_MS
            } else {
                IDLE_INTERVAL_MS
            }
        } else {
            self.progress
                .as_ref()
                .filter(|_| playing)
                .and_then(|progress| progress.pixel_ms(status.duration_ms, rate))
                .map_or(IDLE_INTERVAL_MS, |ms| {
                    ms.clamp(PROGRESS_INTERVAL_MS, IDLE_INTERVAL_MS)
                })
        }
    }

    fn timeline_changed(&self, status: PlaybackStatus, now: Instant) -> bool {
        if self.layer.visible {
            self.last_panel_paint.is_none_or(|painted| {
                now.duration_since(painted).as_millis() >= u128::from(PROGRESS_INTERVAL_MS)
            }) && self.layout.as_ref().is_some_and(|layout| {
                self.timeline_key != Some(layout.timeline_key(status, self.drag))
            })
        } else {
            self.progress
                .as_ref()
                .is_some_and(|progress| progress.position_changed(status))
        }
    }

    fn clear_input(&mut self) {
        self.hover = None;
        self.seek_hover = None;
        self.focus = None;
        self.pressed = None;
        self.drag = None;
        self.zone = EdgeZone::None;
        self.cursor = None;
        self.cursor_activity = Instant::now();
        self.reveal = Reveal::default();
        self.seek_emphasis = 0.0;
        self.feedback.end(false);
        self.scrub = None;
        self.seek_animation_at = Instant::now();
        if let Some(menu) = &mut self.menu {
            menu.close();
        }
        if let Some(volume) = &mut self.volume {
            volume.clear_input();
        }
    }

    fn wants_visible(&self, pinned: bool, now: Instant) -> bool {
        pinned
            || self.reveal.visible(now)
            || self.focus.is_some()
            || self.hover.is_some()
            || self.pressed.is_some()
            || self.menu.as_ref().is_some_and(VideoMenu::opened)
    }
}

#[derive(Default)]
struct Reveal {
    pointer_until: Option<Instant>,
    explicit_until: Option<Instant>,
}

impl Reveal {
    fn pointer(&mut self, in_zone: bool, motion_or_entry: bool, now: Instant) {
        if !in_zone {
            self.pointer_until = None;
        } else if motion_or_entry {
            self.pointer_until = Some(now + HIDE_AFTER);
        }
    }

    fn show(&mut self) {
        self.explicit_until = Some(Instant::now() + HIDE_AFTER);
    }

    fn visible(&self, now: Instant) -> bool {
        self.pointer_until.is_some_and(|until| now < until)
            || self.explicit_until.is_some_and(|until| now < until)
    }
}

struct SidePanel {
    layer: Layer,
    painter: Option<VolumePainter>,
    layout: Option<VolumeLayout>,
    last_frame: Option<VolumeFrame>,
    reveal: Reveal,
    hover: Option<VolumeHit>,
    pressed: Option<VolumeHit>,
}

#[derive(PartialEq)]
struct VolumeFrame {
    origin: POINT,
    size: windows::Win32::Foundation::SIZE,
    value: i32,
    muted: bool,
    pressed: Option<VolumeHit>,
}

impl SidePanel {
    fn new(layer: Layer) -> Self {
        Self {
            layer,
            painter: None,
            layout: None,
            last_frame: None,
            reveal: Reveal::default(),
            hover: None,
            pressed: None,
        }
    }

    fn clear_input(&mut self) {
        self.reveal = Reveal::default();
        self.hover = None;
        self.pressed = None;
    }

    fn wants_visible(&self, now: Instant) -> bool {
        self.layout.is_some()
            && (self.reveal.visible(now) || self.hover.is_some() || self.pressed.is_some())
    }

    fn draw(&mut self, owner: HWND, preferences: Preferences) -> Result<(), WinError> {
        let Some(layout) = self.layout else {
            return Ok(());
        };
        let mut origin = layout.offset;
        unsafe {
            let _ = ClientToScreen(owner, &mut origin);
        }
        let frame = VolumeFrame {
            origin,
            size: layout.size,
            value: preferences.volume,
            muted: preferences.muted,
            pressed: self.pressed,
        };
        if self.layer.visible && self.last_frame.as_ref() == Some(&frame) {
            return Ok(());
        }
        self.layer.render(origin, layout.size, |target| {
            VolumePainter::draw(&mut self.painter, target, layout, preferences, self.pressed)
        })?;
        self.last_frame = Some(frame);
        Ok(())
    }
}

impl VideoView {
    fn new(hwnd: HWND, factory: &ID2D1Factory) -> Result<Self, WinError> {
        register_video_surface_class()?;
        let surface = unsafe {
            CreateWindowExW(
                WS_EX_NOPARENTNOTIFY,
                VIDEO_SURFACE_CLASS,
                w!(""),
                WS_CHILD | WS_CLIPCHILDREN | WS_DISABLED,
                0,
                0,
                0,
                0,
                Some(hwnd),
                None,
                Some(HINSTANCE(GetModuleHandleW(None)?.0)),
                None,
            )?
        };
        let playback = Playback::start(hwnd, surface)
            .inspect_err(|error| report_failure("start worker", error.raw_os_error().unwrap_or(0)))
            .ok();
        let layer = |kind| {
            Layer::new(hwnd, factory, kind)
                .inspect_err(|error| report_failure("create video overlay", error.code().0))
                .ok()
        };
        let panel = layer(LayerKind::Controls).map(|controls| {
            VideoPanel::new(
                controls,
                layer(LayerKind::Progress),
                layer(LayerKind::Volume),
            )
        });
        Ok(Self {
            surface,
            playback,
            panel,
            active: false,
            closing: false,
            status: PlaybackStatus::new(Phase::Opening),
            media: None,
            previous_position: None,
            playhead: Playhead::new(Instant::now()),
            buffering_since: None,
            started: None,
            resize_pending: false,
            preferences: Preferences::default(),
            notice: None,
            preview: None,
            mini: None,
            press: None,
            hint: None,
            section: (None, None),
            subtitle_delay_ms: 0,
            look: Look::default(),
            framing: Framing::default(),
            place_saved: Instant::now(),
            information: information::Information::default(),
            media_keys: None,
            media_keys_tried: false,
        })
    }

    fn display_status(&self, now: Instant) -> PlaybackStatus {
        PlaybackStatus {
            elapsed_ms: self.playhead.position(self.status, self.rate(), now),
            ..self.status
        }
    }

    fn failed(&self) -> bool {
        matches!(self.status.phase, Phase::Failed | Phase::MissingEngine)
    }

    fn can_step_frame(&self) -> bool {
        self.status.video_ready
            && !self.status.buffering
            && !self.playhead.seeking()
            && matches!(self.status.phase, Phase::Playing | Phase::Paused)
    }

    fn activity(&self, now: Instant) -> Option<Activity> {
        if self.playhead.show_seeking(now) {
            Some(Activity::Seeking)
        } else if self
            .buffering_since
            .is_some_and(|start| now.duration_since(start) >= BUFFER_NOTICE_DELAY)
        {
            Some(Activity::Buffering)
        } else {
            None
        }
    }

    fn controls_pinned(&self, activity: Option<Activity>) -> bool {
        self.failed()
            || self.notice.is_some()
            || self
                .press
                .as_ref()
                .is_some_and(extras::CanvasPress::boosting)
            || activity.is_some()
            || (self.status.phase == Phase::Opening && self.status.dimensions.is_none())
    }
}

impl AppState {
    pub(super) fn video(&self) -> Option<&VideoView> {
        self.video.as_deref().filter(|view| view.active)
    }

    pub(super) fn video_in_progress(&self) -> bool {
        self.video().is_some_and(|view| {
            matches!(
                view.status.phase,
                Phase::Opening | Phase::Playing | Phase::Paused
            ) || (view.status.phase == Phase::Ended && view.preferences.looping)
        })
    }

    pub(super) fn start_video(&mut self, path: PathBuf) {
        self.remember_video_place();
        self.end_canvas_press(false);
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_VIDEO_LOOK);
        }
        let place = self.video_place(&path);
        let subtitle_style = self.settings.video_subtitle_style;
        self.loading_path = None;
        self.fast_preview = None;
        self.fast_preview_bitmap = None;
        self.fast_preview_started = None;
        self.final_preview_started = None;
        self.final_preview_generation = None;
        if self.catalog.matches(&path, MediaKind::Video) {
            self.catalog.update_index(&path);
        } else {
            self.catalog = FolderCatalog::default();
            self.catalog_stamp = None;
        }
        self.open_fallback = None;
        self.skipped_file = None;
        self.retain_active_archive_session();
        self.active_path = Some(path.clone());
        self.document = None;
        self.bitmaps.clear();
        self.fast_preview_bitmap = None;
        self.target = None;
        self.chrome.reset_render_resources();
        self.chrome.toolbar = Default::default();
        self.chrome.menu.hovered = None;
        self.chrome.menu.pressed = None;
        self.first_visible = None;
        self.selection_start = None;
        self.selection_end = None;
        self.crop_selection = None;
        self.set_animation_timer();
        self.refresh_restart_registration();
        let watched_folder = path
            .parent()
            .filter(|_| link(&path).is_none())
            .map(Path::to_path_buf);
        if self.folder_watcher.watch(watched_folder.clone()) {
            self.folder_watch_supported = watched_folder.is_none();
            self.folder_watch_retry_delay_ms = FOLDER_REFRESH_INTERVAL_MS;
            self.folder_watch_retry_at = watched_folder
                .map(|_| Instant::now() + Duration::from_millis(FOLDER_REFRESH_INTERVAL_MS as u64));
        }
        self.folder_dirty = false;
        self.update_title();

        let started = self.load_started.take();
        let saved_preferences = Preferences {
            volume: self.settings.video_volume,
            muted: self.settings.video_muted,
            looping: self.settings.video_looping,
            rate: match self.settings.video_rate_percent {
                50 => 0.5,
                75 => 0.75,
                125 => 1.25,
                150 => 1.5,
                200 => 2.0,
                _ => 1.0,
            },
            subtitle_track: self.settings.video_subtitle_track,
        };
        if self.video.is_none() {
            self.video = VideoView::new(self.hwnd, &self.d2d_factory)
                .inspect_err(|error| report_failure("create surface", error.code().0))
                .ok()
                .map(Box::new);
        }
        let Some(view) = self.video.as_deref_mut() else {
            self.update_status(Some(if self.lang() == Language::Spanish {
                "No se pudo crear el reproductor."
            } else {
                "Could not create the player."
            }));
            self.present_startup_window();
            return;
        };
        view.active = true;
        view.preview = link(&path)
            .is_none()
            .then(|| Preview::new(path.clone()).ok())
            .flatten();
        view.preferences = saved_preferences;
        view.media = None;
        // The start is one step away when the video continues.
        view.previous_position = place.map(|_| 0);
        view.hint = None;
        view.section = (None, None);
        view.subtitle_delay_ms = 0;
        view.look = Look::default().with_subtitles(subtitle_style);
        view.framing = Framing {
            window: view.framing.window,
            ..Framing::default()
        };
        view.place_saved = Instant::now();
        view.information = information::Information::default();
        view.started = started;
        view.resize_pending = true;
        view.notice = None;
        view.buffering_since = None;
        view.status = PlaybackStatus::new(if view.playback.is_some() {
            Phase::Opening
        } else {
            Phase::Failed
        });
        view.playhead = Playhead::new(Instant::now());
        if let Some(panel) = &mut view.panel {
            panel.clear_input();
            panel.preview_frame = None;
            panel.painter = None;
            panel.set_timer(self.hwnd, IDLE_INTERVAL_MS);
        }
        self.layout_video();
        let view = self.video.as_deref().unwrap();
        if let Some(playback) = &view.playback {
            playback.open(
                self.generation,
                display_path(&path),
                view.preferences,
                Start {
                    position_ms: place.unwrap_or(0),
                    look: view.look,
                    framing: view.framing,
                },
            );
        } else {
            self.present_startup_window();
        }
        self.show_media_keys();
        if let Some(place) = place {
            self.resume_hint(place);
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub(super) fn stop_video(&mut self) {
        self.remember_video_place();
        self.end_canvas_press(false);
        self.leave_mini_video();
        if let Some(view) = self.video.as_deref_mut().filter(|view| view.active) {
            view.active = false;
            view.preview = None;
            view.media = None;
            self.active_path = None;
            if let Some(panel) = &mut view.panel {
                panel.layer.reset();
                panel.painter = None;
                panel.layout = None;
                panel.edges = None;
                panel.timeline_key = None;
                panel.last_panel_paint = None;
                panel.painted_activity = None;
                panel.timer_interval = 0;
                if let Some(progress) = &mut panel.progress {
                    progress.reset();
                }
                if let Some(volume) = &mut panel.volume {
                    volume.layer.reset();
                    volume.painter = None;
                    volume.layout = None;
                    volume.last_frame = None;
                }
                panel.clear_input();
                panel.menu = None;
            }
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_VIDEO_PANEL);
                let _ = ShowWindow(view.surface, SW_HIDE);
            }
            crate::ui::video::set_video_cursor_hidden(false);
            if let Some(playback) = &view.playback {
                playback.stop(self.generation);
            }
            if let Some(keys) = &mut view.media_keys {
                keys.show(None);
            }
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_VIDEO_LOOK);
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub(super) fn close_video(&mut self) -> bool {
        if self.video().is_some_and(|view| !view.closing) {
            self.remember_video_place();
        }
        let Some(view) = self.video.as_deref_mut() else {
            return false;
        };
        let Some(playback) = &view.playback else {
            return false;
        };
        if !view.closing {
            view.closing = true;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_VIDEO_PANEL);
            }
            if let Some(panel) = &mut view.panel {
                panel.layer.hide();
                if let Some(menu) = &mut panel.menu {
                    menu.close();
                }
                if let Some(progress) = &mut panel.progress {
                    progress.hide();
                }
                if let Some(volume) = &mut panel.volume {
                    volume.layer.hide();
                }
            }
            crate::ui::video::set_video_cursor_hidden(false);
            playback.close();
            view.media_keys = None;
        }
        true
    }

    pub(super) fn layout_video(&mut self) {
        if !self.keeps_window_size()
            && !unsafe { IsIconic(self.hwnd).as_bool() }
            && Settings::fits_window()
            && let Some(dimensions) = self.take_video_resize()
        {
            self.fit_open_media(dimensions, true);
        }
        let Some(view) = self.video() else { return };
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut client);
            if view.failed() || IsIconic(self.hwnd).as_bool() {
                let _ = ShowWindow(view.surface, SW_HIDE);
            } else {
                let _ = SetWindowPos(
                    view.surface,
                    None,
                    0,
                    0,
                    client.right,
                    client.bottom,
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
            }
        }
        if let Some(view) = self.video.as_deref_mut()
            && client.right > 0
            && client.bottom > 0
            && view.framing.window != (client.right, client.bottom)
        {
            view.framing.window = (client.right, client.bottom);
            let framing = view.framing;
            if !framing.is_default() {
                self.send_video_control(Control::Framing(framing));
            }
        }
        self.layout_video_panel();
    }

    pub(super) fn layout_video_panel(&mut self) {
        let Some(panel) = self
            .video
            .as_deref_mut()
            .filter(|view| view.active)
            .and_then(|view| view.panel.as_mut())
        else {
            return;
        };
        let mut client = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut client);
        }
        let scale = unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32 / 96.0;
        panel.layout = PanelLayout::new(client, scale);
        let edges = EdgeLayout::new(client, scale, panel.layout.as_ref());
        panel.edges = Some(edges);
        if let Some(volume) = &mut panel.volume {
            volume.layout = edges.volume();
        }
        self.render_video_panel();
    }

    pub(super) fn accept_video_status(&mut self) {
        let Some(view) = self
            .video
            .as_deref_mut()
            .filter(|view| view.active && !view.closing)
        else {
            return;
        };
        let Some((generation, status, media)) = view.playback.as_ref().and_then(Playback::take)
        else {
            return;
        };
        if generation != self.generation {
            return;
        }
        let media_changed = match (&view.media, &media) {
            (Some(previous), Some(current)) => !Arc::ptr_eq(previous, current),
            (None, None) => false,
            _ => true,
        };
        view.media = media;
        if status.video_ready
            && let Some(started) = view.started.take()
        {
            crate::diagnostics::elapsed("video_output_ready", started.elapsed());
        }
        let new_size = status.dimensions.is_some() && view.status.dimensions != status.dimensions;
        // Turning the picture exchanges its sides.
        view.resize_pending |= new_size && view.status.dimensions.is_some();
        let was_failed = view.failed();
        let now = Instant::now();
        if status.buffering {
            view.buffering_since.get_or_insert(now);
        } else {
            view.buffering_since = None;
        }
        let state_changed = view.status
            != PlaybackStatus {
                elapsed_ms: view.status.elapsed_ms,
                ..status
            };
        let rate = view.rate();
        view.playhead.sample(view.status, status, rate, now);
        let menu_state_changed = view.status.phase != status.phase
            || view.status.buffering != status.buffering
            || view.status.completed_seek != status.completed_seek
            || view.status.audio_track != status.audio_track
            || view.status.subtitle_track != status.subtitle_track;
        let previous_phase = view.status.phase;
        let alone = !view.preferences.looping && view.section.1.is_none();
        view.status = status;
        // A list always continues. The folder does it only when the user wants.
        let advance = alone
            && if self.in_playlist() {
                previous_phase != Phase::Ended
                    && status.phase == Phase::Ended
                    && self.playlist_neighbour(1, false).is_some()
            } else {
                self.settings.video_auto_next
                    && should_advance(
                        previous_phase,
                        status.phase,
                        self.catalog.index,
                        self.catalog.files.len(),
                    )
            };
        if previous_phase != status.phase {
            self.show_media_keys();
            if status.phase == Phase::Ended {
                self.remember_video_place();
            }
        }
        if advance {
            self.close_video_menu();
            self.navigate(1);
            return;
        }
        self.refresh_video_place();
        let Some(view) = self.video.as_deref_mut() else {
            return;
        };
        if new_size || was_failed != view.failed() {
            self.layout_video();
        } else if media_changed
            || state_changed
            || view
                .panel
                .as_ref()
                .is_some_and(|panel| panel.timeline_changed(view.display_status(now), now))
        {
            self.render_video_panel();
        }
        if menu_state_changed || media_changed {
            self.refresh_video_menu();
            if self.video_menu_opened() {
                self.render_video_panel();
            }
        }
        if new_size
            || matches!(
                status.phase,
                Phase::Ended | Phase::MissingEngine | Phase::Failed
            )
        {
            self.present_startup_window();
        }
    }

    fn take_video_resize(&mut self) -> Option<(u32, u32)> {
        let view = self
            .video
            .as_deref_mut()
            .filter(|view| view.active && view.resize_pending)?;
        let size = view.status.dimensions?;
        view.resize_pending = false;
        Some(size)
    }

    fn video_model<'a>(
        view: &'a VideoView,
        panel: &VideoPanel,
        language: Language,
        fullscreen: bool,
        update_available: bool,
        now: Instant,
    ) -> Model<'a> {
        Model {
            status: view.display_status(now),
            mini: view.mini.is_some(),
            hint: if view
                .press
                .as_ref()
                .is_some_and(extras::CanvasPress::boosting)
            {
                Some(if view.rate() > 2.5 { "3×" } else { "2×" })
            } else {
                view.hint_at(now)
            },
            section: view.section,
            preferences: view.preferences,
            language,
            fullscreen,
            volume_open: panel
                .volume
                .as_ref()
                .is_some_and(|volume| volume.wants_visible(now)),
            update_available,
            hover: panel.hover,
            pressed: panel.pressed,
            seek_hover: panel.seek_hover,
            seek_emphasis: panel.seek_emphasis,
            preview_frame: None,
            focus: panel.focus,
            drag: panel.drag,
            activity: view.activity(now),
            notice: view.notice.as_deref(),
            media: view.media.as_deref(),
        }
    }

    pub(super) fn render_video_panel(&mut self) {
        let language = self.lang();
        let Some(view) = self.video.as_deref_mut().filter(|view| view.active) else {
            return;
        };
        let Some(mut panel) = view.panel.take() else {
            return;
        };
        let allowed = !view.closing
            && unsafe { IsWindowVisible(self.hwnd).as_bool() && !IsIconic(self.hwnd).as_bool() };
        let interactive = allowed && controls_interactive(self.hwnd);
        panel.interactive = interactive;
        let now = Instant::now();
        let status = view.display_status(now);
        let activity = view.activity(now);
        let pinned = view.controls_pinned(activity) || view.hint_at(now).is_some();
        let show = interactive && panel.wants_visible(pinned, now);
        if show && let Some(layout) = &panel.layout {
            let mut model = Self::video_model(
                view,
                &panel,
                language,
                self.fullscreen,
                self.update_available.is_some(),
                now,
            );
            model.preview_frame = panel.preview_frame.as_ref();
            let mut origin = layout.offset;
            unsafe {
                let _ = ClientToScreen(self.hwnd, &mut origin);
            }
            let result = panel.layer.render(origin, layout.size, |target| {
                Painter::draw(&mut panel.painter, target, layout, &model)
            });
            if let Err(error) = result {
                report_failure("draw floating controls", error.code().0);
                panel.layer.hide();
            } else {
                panel.timeline_key = Some(layout.timeline_key(model.status, model.drag));
                panel.last_panel_paint = Some(now);
                panel.painted_activity = activity;
            }
        } else {
            panel.layer.hide();
        }
        let menu_open = panel.menu.as_ref().is_some_and(VideoMenu::opened);
        if let Some(volume) = &mut panel.volume {
            if interactive && !menu_open && volume.wants_visible(now) {
                if let Err(error) = volume.draw(self.hwnd, view.preferences) {
                    report_failure("draw volume controls", error.code().0);
                    volume.layer.hide();
                }
            } else {
                volume.layer.hide();
            }
        }
        if let Some(progress) = &mut panel.progress {
            let show = interactive && !panel.layer.visible && !view.failed();
            if show && let Some((mut origin, size)) = panel.edges.and_then(EdgeLayout::progress) {
                unsafe {
                    let _ = ClientToScreen(self.hwnd, &mut origin);
                }
                if let Err(error) = progress.draw(origin, size, status) {
                    report_failure("draw collapsed progress", error.code().0);
                    progress.hide();
                }
            } else {
                progress.hide();
            }
        }
        if let Some(menu) = &mut panel.menu {
            if interactive
                && menu_open
                && let Some(dock) = &panel.layout
            {
                if let Err(error) = menu.draw(self.hwnd, dock) {
                    report_failure("draw video settings", error.code().0);
                    menu.close();
                }
            } else {
                menu.close();
            }
        }
        let interval = if view.press.is_some() {
            ACTIVE_INTERVAL_MS
        } else {
            panel.pace(status, activity, view.rate(), now)
        };
        if !view.closing && !unsafe { IsIconic(self.hwnd).as_bool() } {
            panel.set_timer(self.hwnd, interval);
        } else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_VIDEO_PANEL);
            }
            panel.timer_interval = 0;
        }
        view.panel = Some(panel);
    }

    pub(super) fn video_tick(&mut self) {
        self.canvas_press_tick();
        self.refresh_video_information();
        // The answer to the last action goes away by itself.
        let now = Instant::now();
        if let Some(view) = self.video.as_deref_mut()
            && view.hint.is_some()
            && view.hint_at(now).is_none()
        {
            view.hint = None;
            self.render_video_panel();
        }
        let Some(view) = self
            .video
            .as_deref_mut()
            .filter(|view| view.active && !view.closing)
        else {
            return;
        };
        let activity = view.activity(now);
        let pinned = view.controls_pinned(activity) || view.hint.is_some();
        let status = view.display_status(now);
        let rate = view.rate();
        let chapters = view
            .media
            .as_ref()
            .map_or(&[][..], |media| media.chapters.as_slice());
        let Some(panel) = &mut view.panel else {
            return;
        };
        if !controls_interactive(self.hwnd) {
            crate::ui::video::set_video_cursor_hidden(false);
            let visible = panel.interactive
                || panel.layer.visible
                || panel.menu.as_ref().is_some_and(VideoMenu::opened)
                || panel
                    .volume
                    .as_ref()
                    .is_some_and(|volume| volume.layer.visible);
            panel.clear_input();
            if visible {
                self.render_video_panel();
            }
            return;
        }
        let mut screen = POINT::default();
        if unsafe { GetCursorPos(&mut screen) }.is_err() {
            return;
        }
        let mut cursor = screen;
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut cursor);
        }
        let side_layout = panel.volume.as_ref().and_then(|volume| volume.layout);
        let bottom_local = panel.layout.as_ref().map(|layout| POINT {
            x: cursor.x - layout.offset.x,
            y: cursor.y - layout.offset.y,
        });
        let edge = panel
            .edges
            .map_or(EdgeZone::None, |edges| edges.zone(cursor));
        let mut zone = edge;
        if panel.layer.visible
            && panel
                .layout
                .as_ref()
                .zip(bottom_local)
                .is_some_and(|(layout, local)| layout.contains(local))
        {
            zone = EdgeZone::Bottom;
        }
        if panel
            .volume
            .as_ref()
            .is_some_and(|volume| volume.layer.visible)
            && side_layout.is_some_and(|layout| layout.contains(layout.local(cursor)))
        {
            zone = EdgeZone::Side;
        }
        let moved_screen = panel.cursor != Some(screen);
        if moved_screen {
            panel.cursor_activity = now;
        }
        let inside_player =
            unsafe { GetAncestor(WindowFromPoint(screen), GA_ROOTOWNER) == self.hwnd };
        if !inside_player {
            zone = EdgeZone::None;
        }
        panel.cursor = Some(screen);
        let menu_open = panel.menu.as_ref().is_some_and(VideoMenu::opened);
        if menu_open
            && panel
                .menu
                .as_ref()
                .is_some_and(|menu| menu.local(cursor).is_some())
        {
            zone = EdgeZone::None;
        }
        let moved = moved_screen || panel.zone != zone;
        panel.zone = zone;
        panel.reveal.pointer(zone == EdgeZone::Bottom, moved, now);
        let before = (panel.hover, panel.seek_hover, panel.drag, panel.focus);
        if moved && zone == EdgeZone::Bottom {
            panel.focus = None;
        }
        if let Some((layout, local)) = panel.layout.as_ref().zip(bottom_local) {
            panel.hover = (zone == EdgeZone::Bottom && panel.layer.visible)
                .then(|| layout.hit(local))
                .flatten();
            panel.seek_hover = (status.seekable && panel.hover == Some(Hit::Seek))
                .then(|| layout.seek_fraction(local.x, status.duration_ms, chapters));
            if panel.drag.is_some() {
                panel.drag = Some(layout.seek_fraction(local.x, status.duration_ms, chapters));
                panel.feedback.motion(local.x, 14, now);
            }
        }
        let target_preview = panel
            .drag
            .or(panel.seek_hover)
            .map(|fraction| (status.duration_ms as f64 * f64::from(fraction)) as i64);
        // Only submit another decoder request once the previous frame has arrived.
        if panel.drag.is_some()
            && let Some(position) = target_preview
            && !view.playhead.seeking()
            && scrub_due(panel.scrub, now, position)
            && let Some(playback) = &view.playback
        {
            if panel.scrub.is_none() {
                view.previous_position = Some(status.elapsed_ms);
            }
            let id = view.playhead.seek(position, now);
            playback.seek(self.generation, id, position, now);
            panel.scrub = Some((now, position));
        }
        let mut preview_changed = false;
        if let Some(preview) = &mut view.preview {
            if let Some(position) = target_preview {
                if let Some(frame) = preview.take() {
                    panel.preview_frame = Some(frame);
                    preview_changed = true;
                }
                preview.request(position);
            } else {
                preview.leave();
                panel.preview_frame = None;
            }
        }
        let previous_emphasis = panel.seek_emphasis;
        let target = if status.seekable && (panel.hover == Some(Hit::Seek) || panel.drag.is_some())
        {
            1.0
        } else {
            0.0
        };
        let step = now.duration_since(panel.seek_animation_at).as_secs_f32() / 0.16;
        panel.seek_animation_at = now;
        panel.seek_emphasis = approach(panel.seek_emphasis, target, step);
        let mut redraw = (panel.wants_visible(pinned, now) && panel.layout.is_some())
            != panel.layer.visible
            || !panel.interactive
            || before != (panel.hover, panel.seek_hover, panel.drag, panel.focus)
            || previous_emphasis != panel.seek_emphasis
            || preview_changed
            || panel.timeline_changed(status, now)
            || (panel.layer.visible && activity != panel.painted_activity);
        if let Some(menu) = &mut panel.menu
            && menu.opened()
        {
            redraw |= menu.hover_at(cursor, moved_screen);
        }
        let mut set_volume = None;
        if !menu_open
            && let Some(volume) = &mut panel.volume
            && let Some(layout) = side_layout
        {
            volume.reveal.pointer(zone == EdgeZone::Side, moved, now);
            let local = layout.local(cursor);
            let hover = (zone == EdgeZone::Side && volume.layer.visible)
                .then(|| layout.hit(local))
                .flatten();
            redraw |= hover != volume.hover || volume.wants_visible(now) != volume.layer.visible;
            volume.hover = hover;
            if volume.pressed == Some(VolumeHit::Track) {
                let value = layout.value(local.y);
                if view.preferences.volume != value || view.preferences.muted {
                    set_volume = Some(value);
                    redraw = true;
                }
            }
        }
        let controls_visible = panel.wants_visible(pinned, now);
        let menu_open = panel.menu.as_ref().is_some_and(VideoMenu::opened);
        let volume_visible = panel
            .volume
            .as_ref()
            .is_some_and(|volume| volume.wants_visible(now));
        let hide_cursor = inside_player
            && unsafe { GetAncestor(GetForegroundWindow(), GA_ROOTOWNER) } == self.hwnd
            && matches!(status.phase, Phase::Playing | Phase::Paused | Phase::Ended)
            && !controls_visible
            && !menu_open
            && !volume_visible
            && now.duration_since(panel.cursor_activity) >= HIDE_AFTER;
        crate::ui::video::set_video_cursor_hidden(hide_cursor);
        if !redraw {
            let interval = if view.press.is_some() {
                ACTIVE_INTERVAL_MS
            } else {
                panel.pace(status, activity, rate, now)
            };
            panel.set_timer(self.hwnd, interval);
        }
        if let Some(value) = set_volume {
            self.set_video_volume(value, false);
        }
        if redraw {
            self.render_video_panel();
        }
    }

    pub(super) fn video_activation_changed(&mut self, active: bool) {
        crate::ui::video::set_video_cursor_hidden(false);
        if let Some(panel) = self
            .video
            .as_deref_mut()
            .filter(|view| view.active && !view.closing)
            .and_then(|view| view.panel.as_mut())
        {
            // Losing the focus must not count as moving a pointer that is at rest.
            if active {
                panel.cursor = None;
            }
            panel.cursor_activity = Instant::now();
        }
        if active {
            if let Some(panel) = self
                .video
                .as_deref_mut()
                .filter(|view| view.active && !view.closing)
                .and_then(|view| view.panel.as_mut())
            {
                panel.set_timer(self.hwnd, ACTIVE_INTERVAL_MS);
            }
            self.video_tick();
            self.render_video_panel();
        } else {
            self.end_canvas_press(false);
            self.hide_video_panel();
        }
    }

    pub(super) fn video_window_minimized(&mut self) {
        crate::ui::video::set_video_cursor_hidden(false);
        if let Some(panel) = self
            .video
            .as_deref_mut()
            .filter(|view| view.active && !view.closing)
            .and_then(|view| view.panel.as_mut())
        {
            panel.layer.hide();
            if let Some(menu) = &mut panel.menu {
                menu.close();
            }
            if let Some(progress) = &mut panel.progress {
                progress.hide();
            }
            if let Some(volume) = &mut panel.volume {
                volume.layer.hide();
            }
            panel.clear_input();
            panel.cursor = None;
            panel.zone = EdgeZone::None;
            panel.timer_interval = 0;
            panel.last_panel_paint = None;
            panel.painted_activity = None;
        }
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_VIDEO_PANEL);
        }
    }

    pub(super) fn video_notice(&mut self, notice: Option<&str>) -> bool {
        let Some(view) = self.video.as_deref_mut().filter(|view| view.active) else {
            return false;
        };
        view.notice = notice.map(str::to_owned);
        self.render_video_panel();
        true
    }

    pub(super) fn reveal_video_panel(&mut self) {
        if let Some(panel) = self
            .video
            .as_deref_mut()
            .filter(|view| view.active)
            .and_then(|view| view.panel.as_mut())
        {
            panel.reveal.show();
            self.render_video_panel();
        }
    }

    pub(super) fn video_canvas_click(&mut self, point: POINT) -> bool {
        if self.video_menu_opened() {
            self.close_video_menu();
            self.render_video_panel();
            return true;
        }
        let Some(view) = self.video() else {
            return false;
        };
        let action = canvas_click_action(point, view.panel.as_ref().and_then(|panel| panel.edges));
        match action {
            CanvasClick::RevealControls => self.reveal_video_panel(),
            CanvasClick::TogglePlayback => self.begin_canvas_press(point),
        }
        true
    }

    pub(super) fn video_input(&mut self, message: u32, point: POINT) {
        let Some(view) = self.video.as_deref_mut().filter(|view| view.active) else {
            return;
        };
        let Some(panel) = &mut view.panel else { return };
        let Some(layout) = &panel.layout else { return };
        let hit = layout.hit(point);
        let chapters = view
            .media
            .as_ref()
            .map_or(&[][..], |media| media.chapters.as_slice());
        if message == WM_LBUTTONDOWN {
            panel.focus = None;
        }
        let fraction = layout.seek_fraction(point.x, view.status.duration_ms, chapters);
        let (click, seek) = panel_pointer_input(
            message,
            hit,
            fraction,
            view.status.seekable,
            &mut panel.pressed,
            &mut panel.drag,
        );
        if message != WM_CAPTURECHANGED {
            panel.reveal.pointer(true, true, Instant::now());
        }
        if self.settings.video_sounds && message == WM_LBUTTONDOWN && panel.drag.is_some() {
            panel.feedback.begin(point.x);
        }
        if message == WM_CAPTURECHANGED {
            panel.feedback.end(false);
            panel.scrub = None;
        }
        if let Some(fraction) = seek {
            panel.feedback.end(true);
            let scrubbed = panel.scrub.take().is_some();
            let previous = view.previous_position;
            let position = (view.status.duration_ms as f64 * f64::from(fraction)).round() as i64;
            self.close_video_menu();
            self.video_seek_to(position);
            if scrubbed && let Some(view) = self.video.as_deref_mut() {
                view.previous_position = previous;
            }
            return;
        }
        if let Some(action) = click {
            self.video_action(action);
        }
        self.render_video_panel();
    }

    pub(super) fn video_focus(&mut self, reverse: bool) {
        let language = self.lang();
        if let Some(view) = self.video.as_deref_mut().filter(|view| view.active)
            && let Some(mut panel) = view.panel.take()
        {
            let model = Self::video_model(
                view,
                &panel,
                language,
                self.fullscreen,
                self.update_available.is_some(),
                Instant::now(),
            );
            if let Some(layout) = &panel.layout {
                panel.focus = layout.focus(panel.focus, reverse, &model);
            }
            panel.hover = None;
            panel.seek_hover = None;
            panel.reveal.show();
            view.panel = Some(panel);
            self.render_video_panel();
        }
    }

    pub(super) fn video_activate_focus(&mut self) {
        if let Some(action) = self
            .video()
            .and_then(|view| view.panel.as_ref())
            .and_then(|panel| panel.focus)
        {
            self.video_action(action);
        }
    }

    pub(super) fn hide_video_panel(&mut self) {
        if let Some(panel) = self
            .video
            .as_deref_mut()
            .and_then(|view| view.panel.as_mut())
        {
            let (cursor, zone) = (panel.cursor, panel.zone);
            panel.clear_input();
            panel.cursor = cursor;
            panel.zone = zone;
            self.render_video_panel();
        }
    }

    /// Only an update hides the viewer. Nobody could stop the sound then.
    pub(super) fn video_window_hidden(&mut self) {
        if self
            .video()
            .is_some_and(|view| view.status.phase == Phase::Playing)
        {
            self.send_video_control(Control::TogglePause);
        }
    }

    pub(super) fn video_pause(&mut self) {
        if let Some(view) = self.video() {
            if view.failed() {
                self.handle_command(cmd::RELOAD);
            } else {
                if self.settings.video_sounds {
                    sounds::play(if view.status.phase == Phase::Playing {
                        Sound::Disable
                    } else {
                        Sound::Enable
                    });
                }
                self.send_video_control(Control::TogglePause);
                self.reveal_video_panel();
            }
        }
    }

    fn video_seek_to(&mut self, position: i64) {
        if let Some(view) = self
            .video
            .as_deref_mut()
            .filter(|view| view.active && view.status.seekable)
            && let Some(playback) = &view.playback
        {
            let position = position.clamp(0, view.status.duration_ms);
            let now = Instant::now();
            let displayed = view.display_status(now).elapsed_ms;
            if position != displayed {
                if !view.playhead.seeking() {
                    view.previous_position = Some(displayed);
                }
                let id = view.playhead.seek(position, now);
                playback.seek(self.generation, id, position, now);
                self.refresh_video_menu();
            }
            self.reveal_video_panel();
        }
    }

    pub(super) fn video_seek_percent(&mut self, percent: u32) {
        if let Some(view) = self.video() {
            self.video_seek_to(view.status.duration_ms.saturating_mul(i64::from(percent)) / 100);
        }
    }

    pub(super) fn video_next_frame(&mut self) {
        if self.video().is_some_and(VideoView::can_step_frame) {
            self.send_video_control(Control::NextFrame);
            self.reveal_video_panel();
        }
    }

    pub(super) fn video_seek_relative(&mut self, delta_ms: i64) {
        if let Some(view) = self.video() {
            let position = view.display_status(Instant::now()).elapsed_ms;
            self.video_seek_to(position.saturating_add(delta_ms));
        }
    }

    pub(super) fn video_audio(&mut self, delta: i32, toggle_mute: bool) {
        if let Some(view) = self.video() {
            let volume = view.preferences.volume.saturating_add(delta);
            let muted = toggle_mute && !view.preferences.muted;
            if self.settings.video_sounds
                && !toggle_mute
                && !view.preferences.muted
                && volume.clamp(0, MAX_VOLUME) != view.preferences.volume
                && let Some(panel) = self.video.as_deref_mut().and_then(|v| v.panel.as_mut())
                && panel
                    .last_volume_tick
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(72))
            {
                panel.last_volume_tick = Some(Instant::now());
                sounds::play(if delta > 0 {
                    Sound::TickUp
                } else {
                    Sound::TickDown
                });
            }
            self.set_video_volume(volume, muted);
            self.reveal_video_volume();
        }
    }

    pub(super) fn video_wheel_at(&mut self, mut point: POINT, delta: i16) -> bool {
        if self.video_menu_wheel_at(point, delta) {
            return true;
        }
        let Some(panel) = self.video().and_then(|view| view.panel.as_ref()) else {
            return false;
        };
        let Some(volume) = &panel.volume else {
            return false;
        };
        let Some(layout) = volume.layout else {
            return false;
        };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut point);
        }
        let hot = panel
            .edges
            .is_some_and(|edges| edges.zone(point) == EdgeZone::Side);
        if hot || (volume.layer.visible && layout.contains(layout.local(point))) {
            if delta != 0 {
                self.video_audio(if delta > 0 { 5 } else { -5 }, false);
            }
            return true;
        }
        false
    }

    fn reveal_video_volume(&mut self) {
        if let Some(volume) = self
            .video
            .as_deref_mut()
            .filter(|view| view.active)
            .and_then(|view| view.panel.as_mut())
            .and_then(|panel| panel.volume.as_mut())
        {
            volume.reveal.show();
            self.render_video_panel();
        }
    }

    pub(super) fn video_volume_input(&mut self, message: u32, point: POINT) {
        let Some(view) = self.video.as_deref_mut().filter(|view| view.active) else {
            return;
        };
        let Some(panel) = view.panel.as_mut() else {
            return;
        };
        let Some(volume) = panel.volume.as_mut() else {
            return;
        };
        let Some(layout) = volume.layout else {
            return;
        };
        let hit = layout.hit(point);
        let mut value = None;
        let mut toggle = false;
        match message {
            WM_LBUTTONDOWN => {
                volume.pressed = hit;
                if hit == Some(VolumeHit::Track) {
                    if self.settings.video_sounds {
                        panel.feedback.begin(layout.value(point.y));
                    }
                    value = Some(layout.value(point.y));
                }
            }
            WM_LBUTTONUP => match volume.pressed.take() {
                Some(VolumeHit::Track) => value = Some(layout.value(point.y)),
                Some(VolumeHit::Mute) if hit == Some(VolumeHit::Mute) => toggle = true,
                _ => {}
            },
            WM_CAPTURECHANGED => volume.pressed = None,
            _ => {}
        }
        if message == WM_LBUTTONUP || message == WM_CAPTURECHANGED {
            panel.feedback.end(message == WM_LBUTTONUP);
        }
        if message != WM_CAPTURECHANGED {
            volume.reveal.pointer(true, true, Instant::now());
        }
        if let Some(value) = value {
            self.set_video_volume(value, false);
        } else if toggle {
            let preferences = view.preferences;
            self.set_video_volume(preferences.volume, !preferences.muted);
        }
        self.render_video_panel();
    }

    fn set_video_volume(&mut self, volume: i32, muted: bool) {
        let mut changed = false;
        if let Some(view) = self.video.as_deref_mut().filter(|view| view.active) {
            let volume = volume.clamp(0, MAX_VOLUME);
            if view.preferences.volume == volume && view.preferences.muted == muted {
                return;
            }
            if self.settings.video_sounds
                && let Some(panel) = &mut view.panel
            {
                if muted != view.preferences.muted {
                    sounds::play(if muted { Sound::Disable } else { Sound::Enable });
                } else if panel
                    .volume
                    .as_ref()
                    .is_some_and(|v| v.pressed == Some(VolumeHit::Track))
                {
                    panel.feedback.motion(volume, 5, Instant::now());
                }
            }
            view.preferences.volume = volume;
            view.preferences.muted = muted;
            self.send_video_control(Control::Audio { volume, muted });
            changed = true;
        }
        if changed {
            self.schedule_video_preferences_save();
        }
    }

    pub(super) fn video_loop(&mut self) {
        let mut changed = false;
        if let Some(view) = self.video.as_deref_mut().filter(|view| view.active) {
            view.preferences.looping = !view.preferences.looping;
            let looping = view.preferences.looping;
            if looping {
                self.settings.video_auto_next = false;
            }
            self.send_video_control(Control::Loop(looping));
            self.reveal_video_panel();
            changed = true;
        }
        if changed {
            self.schedule_video_preferences_save();
        }
    }

    fn video_rate(&mut self, rate: f32) {
        if let Some(view) = self.video.as_deref_mut().filter(|view| view.active) {
            let old_rate = view.rate();
            view.playhead
                .change_rate(view.status, old_rate, Instant::now());
            view.preferences.rate = rate;
            self.send_video_control(Control::Rate(rate));
            self.reveal_video_panel();
            self.schedule_video_preferences_save();
        }
    }

    pub(super) fn video_subtitle(&mut self, id: i32) {
        let mut changed = false;
        let mut track_to_apply = None;
        if let Some(view) = self.video.as_deref_mut().filter(|view| view.active) {
            track_to_apply = if id == -2 {
                let track = view
                    .media
                    .as_ref()
                    .and_then(|media| media.subtitles.iter().find(|track| track.id >= 0))
                    .map(|track| track.id);
                view.preferences.subtitle_track = -2;
                track
            } else {
                view.preferences.subtitle_track = id;
                Some(id)
            };
            changed = true;
        }
        if let Some(track) = track_to_apply {
            self.send_video_control(Control::SubtitleTrack(track));
        }
        if changed {
            self.schedule_video_preferences_save();
            self.refresh_video_menu();
            self.render_video_panel();
        }
    }

    fn schedule_video_preferences_save(&mut self) {
        let Some(preferences) = self.video().map(|view| view.preferences) else {
            return;
        };
        self.settings.video_volume = preferences.volume;
        self.settings.video_muted = preferences.muted;
        self.settings.video_looping = preferences.looping;
        self.settings.video_rate_percent = (preferences.rate * 100.0).round() as u32;
        self.settings.video_subtitle_track = preferences.subtitle_track;
        let timer = unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_VIDEO_PREFERENCES);
            SetTimer(Some(self.hwnd), TIMER_VIDEO_PREFERENCES, 450, None)
        };
        if timer == 0 {
            self.settings.save_video_preferences();
        }
    }

    fn send_video_control(&self, command: Control) {
        if let Some(player) = self.video().and_then(|view| view.playback.as_ref()) {
            player.control(self.generation, command);
        }
    }

    fn video_action(&mut self, action: Action) {
        if self.settings.video_sounds && action != Action::Play {
            sounds::play(Sound::Click);
        }
        if action != Action::More {
            self.close_video_menu();
        }
        match action {
            Action::Play => self.video_pause(),
            Action::Volume => self.reveal_video_volume(),
            Action::More => self.video_menu(),
            Action::Fullscreen if self.video_is_mini() => self.leave_mini_video(),
            Action::Fullscreen => self.toggle_fullscreen(),
        }
    }
}

// A terminal status can arrive more than once. Manual navigation may wrap,
// but automatic playback stops at the last video.
fn should_advance(previous: Phase, current: Phase, index: Option<usize>, count: usize) -> bool {
    previous != Phase::Ended
        && current == Phase::Ended
        && index.is_some_and(|i| i < count.saturating_sub(1))
}

#[test]
fn automatic_playback_advances_once_and_stops_at_folder_end() {
    assert!(should_advance(Phase::Playing, Phase::Ended, Some(0), 2));
    assert!(!should_advance(Phase::Ended, Phase::Ended, Some(0), 2));
    assert!(!should_advance(Phase::Playing, Phase::Failed, Some(0), 2));
    assert!(!should_advance(Phase::Playing, Phase::Ended, Some(1), 2));
    assert!(!should_advance(Phase::Playing, Phase::Ended, None, 2));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_limits_decoder_work_and_skips_duplicate_frames() {
        let now = Instant::now();
        let last = Some((now, 20));
        assert!(scrub_due(None, now, 20));
        assert!(!scrub_due(last, now, 90));
        let later = now + Duration::from_millis(55);
        assert!(!scrub_due(last, later, 20));
        assert!(scrub_due(last, later, 90));
    }
    #[test]
    fn clicking_the_hidden_panel_zone_reveals_controls_without_toggling_playback() {
        let client = RECT {
            left: 0,
            top: 0,
            right: 800,
            bottom: 600,
        };
        let panel = PanelLayout::new(client, 1.0);
        let edges = EdgeLayout::new(client, 1.0, panel.as_ref());
        assert_eq!(
            canvas_click_action(POINT { x: 400, y: 599 }, Some(edges)),
            CanvasClick::RevealControls
        );
        assert_eq!(
            canvas_click_action(POINT { x: 400, y: 300 }, Some(edges)),
            CanvasClick::TogglePlayback
        );
    }

    #[test]
    fn pointer_reveal_requires_a_zone_and_expires_while_stationary() {
        let now = Instant::now();
        let mut reveal = Reveal::default();
        reveal.pointer(false, true, now);
        assert!(!reveal.visible(now));

        reveal.pointer(true, true, now);
        assert!(reveal.visible(now));
        let idle = now + HIDE_AFTER;
        reveal.pointer(true, false, idle);
        assert!(!reveal.visible(idle));

        reveal.pointer(true, true, idle);
        assert!(reveal.visible(idle));
        reveal.pointer(false, true, idle);
        assert!(!reveal.visible(idle));
    }

    #[test]
    fn reveal_handles_exit_occlusion_and_stationary_reentry() {
        let now = Instant::now();
        let mut reveal = Reveal::default();
        let mut previous = EdgeZone::None;
        for (zone, expected) in [
            (EdgeZone::Bottom, true),
            (EdgeZone::None, false),
            (EdgeZone::Bottom, true),
            (EdgeZone::Side, false),
        ] {
            reveal.pointer(zone == EdgeZone::Bottom, zone != previous, now);
            assert_eq!(reveal.visible(now), expected);
            previous = zone;
        }
    }

    #[test]
    fn timeline_animation_converges_without_overshooting() {
        assert_eq!(approach(0.0, 1.0, 0.25), 0.25);
        assert_eq!(approach(0.9, 1.0, 0.25), 1.0);
        assert_eq!(approach(0.2, 0.0, 0.25), 0.0);
    }

    #[test]
    fn seek_drag_finishes_outside_and_capture_loss_cancels_it() {
        let (mut pressed, mut drag) = (None, None);
        let input = |message, hit, fraction, pressed: &mut _, drag: &mut _| {
            panel_pointer_input(message, hit, fraction, true, pressed, drag)
        };
        input(
            WM_LBUTTONDOWN,
            Some(Hit::Seek),
            0.3,
            &mut pressed,
            &mut drag,
        );
        assert_eq!(drag, Some(0.3));
        assert_eq!(
            input(WM_LBUTTONUP, None, 1.0, &mut pressed, &mut drag),
            (None, Some(1.0))
        );
        input(
            WM_LBUTTONDOWN,
            Some(Hit::Seek),
            0.3,
            &mut pressed,
            &mut drag,
        );
        input(WM_CAPTURECHANGED, None, 0.0, &mut pressed, &mut drag);
        assert_eq!((pressed, drag), (None, None));
        assert_eq!(
            input(WM_LBUTTONUP, None, 1.0, &mut pressed, &mut drag),
            (None, None)
        );
    }

    #[test]
    fn toolbar_click_requires_the_same_target_and_is_cancelled_with_capture_loss() {
        let target = Some(Hit::Button(Action::Volume));
        let (mut pressed, mut drag) = (None, None);
        assert_eq!(
            panel_pointer_input(WM_LBUTTONDOWN, target, 0.0, true, &mut pressed, &mut drag),
            (None, None)
        );
        assert_eq!(
            panel_pointer_input(WM_LBUTTONUP, target, 0.0, true, &mut pressed, &mut drag),
            (Some(Action::Volume), None)
        );

        panel_pointer_input(WM_LBUTTONDOWN, target, 0.0, true, &mut pressed, &mut drag);
        panel_pointer_input(WM_CAPTURECHANGED, None, 0.0, true, &mut pressed, &mut drag);
        assert_eq!(
            panel_pointer_input(WM_LBUTTONUP, target, 0.0, true, &mut pressed, &mut drag),
            (None, None)
        );
    }
}

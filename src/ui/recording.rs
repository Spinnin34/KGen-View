//! Floating bar of the screen recorder. It shares the look, the icons and the
//! entrance of the capture toolbar, and Windows leaves it out of the video.
use std::time::Instant;

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, SIZE},
        Graphics::{
            Direct2D::{D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, ID2D1Bitmap},
            DirectWrite::{
                DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER, IDWriteTextFormat,
            },
        },
        UI::WindowsAndMessaging::{
            CURSOR_SHOWING, CURSORINFO, GetCursorInfo, GetCursorPos, WM_CAPTURECHANGED,
            WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
        },
    },
    core::{Result, w},
};

use super::{
    layout::PxRect,
    screenshot::{
        HINT_HEIGHT, HINT_WIDTH, Icon, Motion, PAD, TOOLBAR_HEIGHT, ToolbarResources,
        animations_enabled, atlas, draw_icon, entrance, render_hint, vertical_blur,
    },
    theme::rgb,
    video::{Layer, LayerKind, WM_CAPTURE_TOOLBAR_LEAVE, text_format},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Toggle,
    Microphone,
    SystemAudio,
    Region,
    Settings,
    Exit,
}

const IDLE: [(Action, f32); 6] = [
    (Action::Toggle, 6.0),
    (Action::Microphone, 102.0),
    (Action::SystemAudio, 142.0),
    (Action::Region, 182.0),
    (Action::Settings, 222.0),
    (Action::Exit, 272.0),
];
const IDLE_WIDTH: f32 = 314.0;
const RECORDING_WIDTH: f32 = 184.0;
const RED: u32 = 0xff453a;
const FRAME_THICKNESS: i32 = 2;

/// What the bar shows besides the pointer state.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Status {
    pub recording_since: Option<Instant>,
    pub microphone: bool,
    pub microphone_available: bool,
    pub system_audio: bool,
}

/// A recording only keeps the controls that still work.
fn buttons(recording: bool) -> &'static [(Action, f32)] {
    if recording { &IDLE[..3] } else { &IDLE }
}

fn button_rect(x: f32) -> PxRect {
    PxRect::new(x, PAD + 6.0, x + 36.0, PAD + 42.0)
}

fn clock(seconds: u64) -> String {
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

pub(crate) struct RecorderBar {
    layer: Layer,
    hint: Layer,
    atlas: ID2D1Bitmap,
    font: IDWriteTextFormat,
    work: RECT,
    /// Center of the bar, so changing its width does not move it sideways.
    center: i32,
    top: i32,
    scale: f32,
    spanish: bool,
    animate: bool,
    status: Status,
    time: String,
    marker: Option<POINT>,
    hovered: Option<Action>,
    pressed: Option<Action>,
    /// Pointer and bar position when the user started moving the bar.
    drag: Option<(POINT, i32, i32)>,
    start: Instant,
    motion: Motion,
    leaving: bool,
}

impl RecorderBar {
    pub(crate) fn new(
        owner: HWND,
        work: RECT,
        dpi: u32,
        spanish: bool,
        status: Status,
        resources: &mut ToolbarResources,
    ) -> Result<Self> {
        let scale = (dpi.max(96) as f32 / 96.0)
            .min((work.right - work.left - 16).max(1) as f32 / IDLE_WIDTH);
        let cell = super::icons::cell_size(scale);
        let (factory, fonts) = resources.factories()?.clone();
        let layer = Layer::new(owner, &factory, LayerKind::Capture)?;
        let hint = Layer::new(owner, &factory, LayerKind::ColorHint)?;
        let animate = animations_enabled();
        let mut bar = Self {
            atlas: atlas(cell, resources.icons(cell)?, layer.target())?,
            layer,
            hint,
            font: text_format(
                &fonts,
                w!("Segoe UI Semibold"),
                13.0 * scale,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?,
            work,
            center: (work.left + work.right) / 2,
            top: work.top + ((16.0 - PAD) * scale).round() as i32,
            scale,
            spanish,
            animate,
            status,
            time: clock(0),
            marker: None,
            hovered: None,
            pressed: None,
            drag: None,
            start: Instant::now(),
            motion: if animate {
                entrance(0.0, scale)
            } else {
                Motion::default()
            },
            leaving: false,
        };
        bar.draw()?;
        Ok(bar)
    }

    fn width(&self) -> f32 {
        if self.status.recording_since.is_some() {
            RECORDING_WIDTH
        } else {
            IDLE_WIDTH
        }
    }

    fn size(&self) -> SIZE {
        SIZE {
            cx: (self.width() * self.scale).round().max(1.0) as i32,
            cy: ((TOOLBAR_HEIGHT + PAD * 2.0) * self.scale).round().max(1.0) as i32,
        }
    }

    fn origin(&self) -> POINT {
        POINT {
            x: self.center - self.size().cx / 2,
            y: self.top,
        }
    }

    pub(crate) fn set_status(&mut self, status: Status) -> Result<()> {
        if self.status == status {
            return Ok(());
        }
        if self.status.recording_since.is_some() != status.recording_since.is_some() {
            self.hint.hide();
            self.marker = None;
            (self.hovered, self.pressed, self.drag) = (None, None, None);
        }
        self.status = status;
        self.update_time();
        self.draw()
    }

    fn update_time(&mut self) -> bool {
        let seconds = self
            .status
            .recording_since
            .map_or(0, |start| start.elapsed().as_secs());
        let time = clock(seconds);
        let changed = self.time != time;
        self.time = time;
        changed
    }

    /// Slides the bar out. Dropping it earlier just hides it.
    pub(crate) fn leave(&mut self) {
        self.hint.hide();
        self.leaving = true;
        self.start = Instant::now();
    }

    pub(crate) fn is_leaving(&self) -> bool {
        self.leaving
    }

    pub(crate) fn animating(&self) -> bool {
        self.leaving || self.motion.active
    }

    /// Advances the animation and the clock. Returns false once the bar has left.
    pub(crate) fn tick(&mut self) -> Result<bool> {
        let elapsed = self.start.elapsed().as_secs_f32();
        if self.leaving {
            let remaining = 0.265 - elapsed;
            if !self.animate || remaining <= 0.0 {
                return Ok(false);
            }
            self.motion = entrance(remaining, self.scale);
            self.draw()?;
            return Ok(true);
        }
        let motion = if self.motion.active {
            entrance(elapsed, self.scale)
        } else {
            self.motion
        };
        // Most ticks change nothing and cost no drawing.
        if self.update_time() || motion != self.motion {
            self.motion = motion;
            self.draw()?;
        }
        Ok(true)
    }

    pub(crate) fn input(&mut self, message: u32, position: LPARAM) -> Result<Option<Action>> {
        if self.leaving || !self.layer.visible {
            return Ok(None);
        }
        let point = POINT {
            x: i32::from(position.0 as i16),
            y: i32::from((position.0 >> 16) as i16),
        };
        let recording = self.status.recording_since.is_some();
        let hit = buttons(recording)
            .iter()
            .find(|(_, x)| button_rect(*x).scaled(self.scale).contains(point))
            .copied();
        let before = (self.hovered, self.pressed, self.marker);
        // Some games hide the system pointer even over non-activating windows.
        // Mark its position locally without changing the game's visibility count.
        self.marker = match message {
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP if self.drag.is_none() => {
                let mut info = CURSORINFO {
                    cbSize: size_of::<CURSORINFO>() as u32,
                    ..Default::default()
                };
                (unsafe { GetCursorInfo(&mut info) }.is_ok() && info.flags != CURSOR_SHOWING)
                    .then_some(point)
            }
            _ => None,
        };
        let mut clicked = None;
        match message {
            WM_MOUSEMOVE if self.drag.is_some() => return self.drag_to_pointer().map(|()| None),
            WM_MOUSEMOVE => self.hovered = hit.map(|(action, _)| action),
            WM_LBUTTONDOWN => {
                self.hovered = hit.map(|(action, _)| action);
                self.pressed = self.hovered;
                if hit.is_none() {
                    self.motion = Motion::default();
                    self.drag = pointer().map(|point| (point, self.center, self.top));
                }
            }
            WM_LBUTTONUP => {
                self.drag = None;
                self.hovered = hit.map(|(action, _)| action);
                clicked = self.pressed.take().filter(|&p| Some(p) == self.hovered);
            }
            WM_CAPTURECHANGED => (self.pressed, self.drag) = (None, None),
            WM_CAPTURE_TOOLBAR_LEAVE => self.hovered = None,
            _ => {}
        }
        if before != (self.hovered, self.pressed, self.marker) {
            self.draw()?;
        }
        if message == WM_MOUSEMOVE && self.pressed.is_none() {
            match hit {
                Some((action, x)) if before.0 != self.hovered || !self.hint.visible => {
                    self.show_hint(action, x)?;
                }
                Some(_) => {}
                None => self.hint.hide(),
            }
        } else if matches!(message, WM_CAPTURE_TOOLBAR_LEAVE | WM_LBUTTONDOWN) {
            self.hint.hide();
        }
        Ok(clicked)
    }

    fn drag_to_pointer(&mut self) -> Result<()> {
        let (Some((from, center, top)), Some(point)) = (self.drag, pointer()) else {
            return Ok(());
        };
        let size = self.size();
        let half = size.cx / 2;
        let low = self.work.left + half;
        self.center = (center + point.x - from.x).clamp(low, (self.work.right - half).max(low));
        self.top = (top + point.y - from.y).clamp(
            self.work.top,
            (self.work.bottom - size.cy).max(self.work.top),
        );
        self.draw()
    }

    fn label(&self, action: Action) -> &'static str {
        let recording = self.status.recording_since.is_some();
        let (spanish, english) = match action {
            Action::Toggle if recording => ("Detener", "Stop"),
            Action::Toggle => ("Grabar", "Record"),
            Action::Microphone if !self.status.microphone => ("Micro silenciado", "Mic muted"),
            Action::Microphone if !self.status.microphone_available => ("Sin micrófono", "No mic"),
            Action::Microphone => ("Micro activo", "Mic on"),
            Action::SystemAudio if self.status.system_audio => ("Sonido del PC", "PC sound on"),
            Action::SystemAudio => ("Sin sonido", "PC sound off"),
            Action::Region => ("Elegir zona", "Pick region"),
            Action::Settings => ("Configurar", "Settings"),
            Action::Exit => ("Salir", "Exit"),
        };
        if self.spanish { spanish } else { english }
    }

    fn show_hint(&mut self, action: Action, x: f32) -> Result<()> {
        let origin = self.origin();
        let width = (HINT_WIDTH * self.scale).round() as i32;
        let height = (HINT_HEIGHT * self.scale).round() as i32;
        let below = origin.y + self.size().cy;
        let left = origin.x + ((x + 18.0) * self.scale).round() as i32 - width / 2;
        let position = POINT {
            x: left.clamp(
                self.work.left,
                (self.work.right - width).max(self.work.left),
            ),
            y: if below + height <= self.work.bottom {
                below
            } else {
                origin.y - height
            },
        };
        let label = self.label(action);
        render_hint(
            &mut self.hint,
            &self.font,
            self.scale,
            position,
            label,
            None,
        )
    }

    fn draw(&mut self) -> Result<()> {
        let (scale, size, width) = (self.scale, self.size(), self.width());
        let mut origin = self.origin();
        origin.y += self.motion.offset;
        let radius = self.motion.radius;
        let mut blur = |pixels: &mut [u8]| vertical_blur(pixels, size.cx as usize, radius);
        let status = self.status;
        let recording = status.recording_since.is_some();
        self.layer.render_filtered(
            origin,
            size,
            |target| {
                let brush = unsafe { target.CreateSolidColorBrush(&rgb(0x101010), None)? };
                let fill = |rect: PxRect, r: f32, color| unsafe {
                    brush.SetColor(&rgb(color));
                    target.FillRoundedRectangle(&rect.scaled(scale).as_rounded(r * scale), &brush);
                };
                let bar = PxRect::new(0.0, PAD, width, PAD + TOOLBAR_HEIGHT);
                fill(bar, 15.0, 0x444444);
                fill(bar.inset(1.0), 14.0, 0x0c0c0c);
                if !recording {
                    let line = PxRect::new(264.0, PAD + 14.0, 265.0, PAD + 34.0);
                    fill(line, 0.0, 0x383838);
                }
                for &(action, x) in buttons(recording) {
                    let rect = button_rect(x);
                    let (icon, active) = match action {
                        Action::Toggle => (None, false),
                        Action::Microphone if !status.microphone => {
                            (Some(Icon::MicrophoneOff), true)
                        }
                        Action::Microphone if !status.microphone_available => {
                            (Some(Icon::MicrophoneOff), false)
                        }
                        Action::Microphone => (Some(Icon::Microphone), false),
                        Action::SystemAudio if status.system_audio => (Some(Icon::Speaker), false),
                        Action::SystemAudio => (Some(Icon::SpeakerOff), true),
                        Action::Region => (Some(Icon::Region), false),
                        Action::Settings => (Some(Icon::Settings), false),
                        Action::Exit => (Some(Icon::Exit), false),
                    };
                    let pressed = self.pressed == Some(action);
                    if active || pressed || self.hovered == Some(action) {
                        let color = match (pressed, active) {
                            (true, _) => 0xbcbcbc,
                            (_, true) => 0xf6f6f6,
                            _ => 0x303030,
                        };
                        fill(rect, 10.0, color);
                    }
                    let shrink = if pressed { 1.0 } else { 0.0 };
                    let Some(icon) = icon else {
                        if recording {
                            fill(rect.inset(11.5 + shrink), 3.5, RED);
                        } else {
                            let area = rect.inset(10.0 + shrink).scaled(scale);
                            let radius = (area.right - area.left) / 2.0;
                            let mut dot = D2D1_ELLIPSE {
                                radiusX: radius,
                                radiusY: radius,
                                ..Default::default()
                            };
                            dot.point.X = (area.left + area.right) / 2.0;
                            dot.point.Y = (area.top + area.bottom) / 2.0;
                            unsafe {
                                brush.SetColor(&rgb(RED));
                                target.FillEllipse(&dot, &brush);
                            }
                        }
                        continue;
                    };
                    let pad = if matches!(icon, Icon::Exit) {
                        10.0
                    } else {
                        9.0
                    };
                    draw_icon(
                        target,
                        &self.atlas,
                        icon,
                        active || pressed,
                        rect.inset(pad + shrink).scaled(scale),
                    );
                }
                unsafe {
                    brush.SetColor(&rgb(if recording { 0xffffff } else { 0x8a8a8a }));
                    target.DrawText(
                        &self.time.encode_utf16().collect::<Vec<_>>(),
                        &self.font,
                        &PxRect::new(42.0, PAD, 100.0, PAD + TOOLBAR_HEIGHT)
                            .scaled(scale)
                            .as_d2d(),
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    if let Some(point) = self.marker {
                        let mut dot = D2D1_ELLIPSE::default();
                        dot.point.X = point.x as f32;
                        dot.point.Y = point.y as f32;
                        for (radius, color) in [(5.0, 0x000000), (3.5, 0xffffff)] {
                            dot.radiusX = radius * scale;
                            dot.radiusY = radius * scale;
                            brush.SetColor(&rgb(color));
                            target.FillEllipse(&dot, &brush);
                        }
                    }
                }
                Ok(())
            },
            if radius > 0 { Some(&mut blur) } else { None },
        )
    }
}

fn pointer() -> Option<POINT> {
    let mut point = POINT::default();
    unsafe { GetCursorPos(&mut point) }.ok().map(|()| point)
}

/// Thin outline around a recorded region. Four strips avoid a transparent window
/// over the whole region.
pub(crate) struct RegionFrame {
    _edges: Vec<Layer>,
}

impl RegionFrame {
    pub(crate) fn new(owner: HWND, area: RECT, resources: &mut ToolbarResources) -> Result<Self> {
        let (factory, _) = resources.factories()?.clone();
        let edges = frame_edges(area).into_iter().map(|edge| {
            let mut layer = Layer::new(owner, &factory, LayerKind::ColorHint)?;
            let size = SIZE {
                cx: edge.right - edge.left,
                cy: edge.bottom - edge.top,
            };
            let origin = POINT {
                x: edge.left,
                y: edge.top,
            };
            layer.render(origin, size, |target| {
                unsafe { target.Clear(Some(&rgb(RED))) };
                Ok(())
            })?;
            Ok(layer)
        });
        Ok(Self {
            _edges: edges.collect::<Result<_>>()?,
        })
    }
}

fn frame_edges(area: RECT) -> [RECT; 4] {
    let (left, top) = (area.left - FRAME_THICKNESS, area.top - FRAME_THICKNESS);
    let (right, bottom) = (area.right + FRAME_THICKNESS, area.bottom + FRAME_THICKNESS);
    let edge = |left, top, right, bottom| RECT {
        left,
        top,
        right,
        bottom,
    };
    [
        edge(left, top, right, area.top),
        edge(left, area.bottom, right, bottom),
        edge(left, area.top, area.left, area.bottom),
        edge(area.right, area.top, right, area.bottom),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn recorder_keeps_cursor_and_accepts_start_when_player_hides_it() -> Result<()> {
        use crate::ui::video::set_video_cursor_hidden;
        use windows::Win32::{
            Foundation::WPARAM,
            UI::WindowsAndMessaging::{
                GetCursor, IDC_ARROW, LoadCursorW, SendMessageW, WM_SETCURSOR,
            },
        };
        let mut bar = RecorderBar::new(
            HWND::default(),
            RECT {
                left: 0,
                top: 0,
                right: 1280,
                bottom: 720,
            },
            96,
            true,
            Status {
                recording_since: None,
                microphone: false,
                microphone_available: true,
                system_audio: false,
            },
            &mut ToolbarResources::default(),
        )?;
        let arrow = unsafe { LoadCursorW(None, IDC_ARROW)? };
        set_video_cursor_hidden(true);
        let cursor = unsafe {
            SendMessageW(
                bar.layer.window(),
                WM_SETCURSOR,
                Some(WPARAM(0)),
                Some(LPARAM(1)),
            );
            GetCursor()
        };
        set_video_cursor_hidden(false);
        assert_eq!(cursor, arrow);
        let point = LPARAM(((PAD as isize + 24) << 16) | 24);
        assert_eq!(bar.input(WM_LBUTTONDOWN, point)?, None);
        assert_eq!(bar.input(WM_LBUTTONUP, point)?, Some(Action::Toggle));
        Ok(())
    }

    #[test]
    fn buttons_never_overlap_and_fit_both_widths() {
        for (recording, width) in [(false, IDLE_WIDTH), (true, RECORDING_WIDTH)] {
            let buttons = buttons(recording);
            assert!(buttons.windows(2).all(|pair| pair[0].1 + 36.0 <= pair[1].1));
            assert!(buttons.last().unwrap().1 + 36.0 <= width);
            assert_eq!(buttons[0].0, Action::Toggle);
        }
    }

    #[test]
    fn clock_adds_hours_only_when_needed() {
        assert_eq!(clock(0), "00:00");
        assert_eq!(clock(754), "12:34");
        assert_eq!(clock(3_723), "1:02:03");
    }

    #[test]
    fn region_outline_stays_outside_the_recorded_area() {
        let area = RECT {
            left: 100,
            top: 50,
            right: 300,
            bottom: 250,
        };
        for edge in frame_edges(area) {
            let overlaps = edge.left < area.right
                && edge.right > area.left
                && edge.top < area.bottom
                && edge.bottom > area.top;
            assert!(!overlaps && edge.right > edge.left && edge.bottom > edge.top);
        }
    }
}

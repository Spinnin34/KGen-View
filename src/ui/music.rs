//! Compact, non-activating media controls. Only corner mode samples the pointer.
use crate::settings::Settings;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, SIZE},
        Graphics::{
            Direct2D::{
                Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
                D2D1_DRAW_TEXT_OPTIONS_CLIP, ID2D1Bitmap,
            },
            DirectWrite::{
                DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
                DWRITE_TRIMMING_GRANULARITY_CHARACTER, IDWriteTextFormat,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
        UI::{
            HiDpi::GetDpiForSystem,
            WindowsAndMessaging::{
                GetCursorPos, KillTimer, SPI_GETWORKAREA, SetTimer, SystemParametersInfoW,
                WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
            },
        },
    },
    core::{Result, w},
};

use super::{
    layout::PxRect,
    screenshot::{
        PAD, TOOLBAR_HEIGHT, ToolbarResources, animations_enabled, atlas, draw_cell, variants,
        vertical_blur,
    },
    theme::rgb,
    video::{Layer, LayerKind, WM_CAPTURE_TOOLBAR_LEAVE, text_format},
};
use crate::platform::music::{Action, CORNER_TIMER, COVER, TIMER, Track, View};

const ICONS: [&[u8]; 5] = [
    include_bytes!("../../resources/capture-icons/previous.svg"),
    include_bytes!("../../resources/capture-icons/play-button.svg"),
    include_bytes!("../../resources/capture-icons/pause.svg"),
    include_bytes!("../../resources/capture-icons/next.svg"),
    include_bytes!("../../resources/capture-icons/music.svg"),
];

#[derive(Clone, Copy)]
enum Icon {
    Previous,
    Play,
    Pause,
    Next,
    Note,
}

const WIDTH: f32 = 310.0;
const BUTTONS: [Action; 3] = [Action::Previous, Action::Toggle, Action::Next];

const EXTRA_WIDTH: f32 = 80.0;
const EXTRA_HEIGHT: f32 = 118.0;
const TOUCH: i32 = 5;
const HIDE_DELAY: Duration = Duration::from_secs(3);
const CORNER_MS: u32 = 100;
/// While the bar is hidden and nobody moves the pointer.
const RESTING_CORNER_MS: u32 = 250;
const POINTER_REST: Duration = Duration::from_secs(2);

// Players can send new metadata while still reporting Paused or Changing.
// Keep the previous song until playback starts, ignoring artwork refreshes.
#[derive(Default)]
struct SongChanges {
    previous: Option<Arc<Track>>,
}

impl SongChanges {
    fn playing_new_song(&mut self, view: &View) -> bool {
        if self.previous.is_some() && !view.playing {
            return false;
        }
        let changed = self
            .previous
            .as_ref()
            .is_some_and(|old| old.title != view.track.title || old.artist != view.track.artist);
        self.previous = Some(view.track.clone());
        changed
    }
}

fn corner(point: POINT) -> bool {
    (0..TOUCH).contains(&point.x) && (0..TOUCH).contains(&point.y)
}

// Damped spring with a short overshoot. Both directions start at the
// current size, even if the previous transition was interrupted.
fn spring(t: f32) -> f32 {
    if t >= 1.0 {
        return 1.0;
    }
    let x = t * 7.0;
    1.0 - (-x).exp() * ((1.2 * x).cos() + (1.2 * x).sin() / 1.2)
}

fn button(i: usize, zoom: f32) -> PxRect {
    let edge = 36.0 + 10.0 * zoom;
    let x = 196.0 - 11.0 * zoom + i as f32 * (36.0 + 28.0 * zoom);
    let top = PAD + 6.0 + 87.0 * zoom;
    PxRect::new(x, top, x + edge, top + edge)
}

fn artwork(zoom: f32) -> PxRect {
    let inset = 6.0 + 6.0 * zoom;
    let end = inset + 36.0 + 106.0 * zoom;
    PxRect::new(inset, PAD + inset, end, PAD + end)
}

struct Gesture {
    start: POINT,
    origin: POINT,
    cover: bool,
    moved: bool,
}

fn work_area() -> Result<RECT> {
    let mut work = RECT::default();
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&raw mut work).cast()),
            Default::default(),
        )?;
    }
    Ok(work)
}

fn geometry(work: RECT, dpi: u32) -> (f32, SIZE, POINT) {
    let scale = (dpi.max(96) as f32 / 96.0)
        .min((work.right - work.left - 16).max(1) as f32 / (WIDTH + EXTRA_WIDTH * 1.08))
        .min(
            (work.bottom - work.top - 16).max(1) as f32
                / (TOOLBAR_HEIGHT + EXTRA_HEIGHT * 1.08 + PAD * 2.0),
        );
    let size = SIZE {
        cx: (WIDTH * scale).round() as i32,
        cy: ((TOOLBAR_HEIGHT + 2.0 * PAD) * scale).round() as i32,
    };
    let origin = POINT {
        x: (work.left + (16.0 * scale).round() as i32).min(work.right - size.cx),
        y: work.top + ((16.0 - PAD) * scale).round() as i32,
    };
    (scale, size, origin)
}

#[derive(Clone, Copy)]
enum Transition {
    Show,
    Hide,
    Track,
    Playback,
    Resize(f32),
    Tuck,
}

impl Transition {
    fn seconds(self) -> f32 {
        match self {
            Self::Show => 0.34,
            Self::Tuck | Self::Hide => 0.205,
            Self::Resize(_) => 0.38,
            Self::Track | Self::Playback => 0.265,
        }
    }

    fn progress(self, start: Instant) -> f32 {
        (start.elapsed().as_secs_f32() / self.seconds()).min(1.0)
    }
}

// Both directions follow the same path so a returning pointer can reverse
// the slide without a jump in position, sharpness or opacity.
fn slide(visible: f32, scale: f32) -> (i32, i32, usize, f32) {
    let u = 1.0 - visible;
    let x = 56.0 * u * u * (1.15 - 2.15 * u);
    let y = -7.0 * u * u * u;
    let blur = 4.0 * (1.0 - visible * 2.5).max(0.0);
    let fade = (visible * 2.0).min(1.0);
    (
        (x * scale).round() as i32,
        (y * scale).round() as i32,
        (blur * scale).round() as usize,
        fade * fade * (3.0 - 2.0 * fade),
    )
}

pub(crate) struct Bar {
    host: HWND,
    layer: Layer,
    work: RECT,
    scale: f32,
    size: SIZE,
    origin: POINT,
    title: IDWriteTextFormat,
    artist: IDWriteTextFormat,
    icons: ID2D1Bitmap,
    cover: Option<ID2D1Bitmap>,
    view: Option<View>,
    animation: Option<(Transition, Instant)>,
    hover: Option<usize>,
    pressed: Option<usize>,
    drag: Option<Gesture>,
    corner_mode: bool,
    corner_ms: u32,
    pointer: (POINT, Instant),
    tucked: bool,
    hide_at: Option<Instant>,
    songs: SongChanges,
    expanded: bool,
    zoom: f32,
    large_title: IDWriteTextFormat,
    large_artist: IDWriteTextFormat,
}

impl Bar {
    pub(crate) fn new(host: HWND) -> Result<Self> {
        let work = work_area()?;
        let (scale, size, origin) = geometry(work, unsafe { GetDpiForSystem() });
        let mut resources = ToolbarResources::default();
        let (factory, fonts) = resources.factories()?;
        let layer = Layer::new(host, factory, LayerKind::Capture)?;
        let cell = super::icons::cell_size(scale);
        let icons = atlas(cell, &variants(&ICONS, cell)?, layer.target())?;
        let label = |name, size, align| -> Result<_> {
            let font = text_format(fonts, name, size * scale, align)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                ..Default::default()
            };
            unsafe {
                let sign = fonts.CreateEllipsisTrimmingSign(&font)?;
                font.SetTrimming(&trimming, &sign)?;
            }
            Ok(font)
        };
        Ok(Self {
            host,
            layer,
            work,
            scale,
            size,
            origin,
            title: label(w!("Segoe UI Semibold"), 13.0, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            artist: label(w!("Segoe UI"), 11.5, DWRITE_TEXT_ALIGNMENT_LEADING)?,
            icons,
            cover: None,
            view: None,
            animation: None,
            hover: None,
            pressed: None,
            drag: None,
            corner_mode: Settings::music_corner(),
            corner_ms: CORNER_MS,
            pointer: (POINT::default(), Instant::now()),
            tucked: false,
            hide_at: None,
            songs: SongChanges::default(),
            expanded: false,
            zoom: 0.0,
            large_title: label(w!("Segoe UI Semibold"), 18.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            large_artist: label(w!("Segoe UI"), 14.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
        })
    }

    pub(crate) fn relayout(&mut self) -> Result<()> {
        let work = work_area()?;
        if self.corner_mode == Settings::music_corner()
            && work == self.work
            && geometry(work, unsafe { GetDpiForSystem() }).0 == self.scale
        {
            return Ok(());
        }
        let view = self.view.clone();
        let hiding = matches!(self.animation, Some((Transition::Hide, _)));
        self.stop_corner();
        *self = Self::new(self.host)?;
        if !hiding {
            self.update(view)?;
        }
        Ok(())
    }

    fn stop_corner(&mut self) {
        let _ = unsafe { KillTimer(Some(self.host), CORNER_TIMER) };
        self.hide_at = None;
        self.songs = SongChanges::default();
        self.tucked = false;
    }

    pub(crate) fn check_corner(&mut self) -> Result<()> {
        if !self.corner_mode
            || self.view.is_none()
            || matches!(self.animation, Some((Transition::Hide, _)))
        {
            return Ok(());
        }
        let mut point = POINT::default();
        if unsafe { GetCursorPos(&mut point) }.is_err() {
            return Ok(());
        }
        if point != self.pointer.0 {
            self.pointer = (point, Instant::now());
        }
        self.pointer_at(point)?;
        let resting = self.tucked && self.pointer.1.elapsed() >= POINTER_REST;
        let interval = if resting {
            RESTING_CORNER_MS
        } else {
            CORNER_MS
        };
        if interval != self.corner_ms
            && unsafe { SetTimer(Some(self.host), CORNER_TIMER, interval, None) } != 0
        {
            self.corner_ms = interval;
        }
        Ok(())
    }

    fn pointer_at(&mut self, point: POINT) -> Result<()> {
        if self.tucked && !corner(point) {
            return Ok(());
        }
        let (width, height) = self.extent();
        let inside = point.x >= self.origin.x
            && point.x < self.origin.x + width
            && point.y >= self.origin.y
            && point.y < self.origin.y + height;
        if corner(point) || inside || self.drag.is_some() || self.pressed.is_some() {
            self.hold_open()?;
        } else if !matches!(self.animation, Some((Transition::Tuck, _))) {
            let now = Instant::now();
            if now >= *self.hide_at.get_or_insert(now + HIDE_DELAY) {
                self.animate(Transition::Tuck)?;
            }
        }
        Ok(())
    }

    fn hold_open(&mut self) -> Result<()> {
        self.hide_at = None;
        if self.tucked || matches!(self.animation, Some((Transition::Tuck, _))) {
            self.tucked = false;
            self.animate(Transition::Show)?;
        }
        Ok(())
    }

    fn extent(&self) -> (i32, i32) {
        (
            self.size.cx + (self.zoom * EXTRA_WIDTH * self.scale).round() as i32,
            self.size.cy + (self.zoom * EXTRA_HEIGHT * self.scale).round() as i32,
        )
    }

    fn clamp_origin(&mut self) {
        let (width, height) = self.extent();
        self.origin.x = self.origin.x.clamp(
            self.work.left,
            (self.work.right - width).max(self.work.left),
        );
        self.origin.y = self.origin.y.clamp(
            self.work.top,
            (self.work.bottom - height).max(self.work.top),
        );
    }

    pub(crate) fn update(&mut self, view: Option<View>) -> Result<()> {
        let Some(view) = view else {
            if self.view.is_some() && !matches!(self.animation, Some((Transition::Hide, _))) {
                let hidden = self.tucked;
                self.stop_corner();
                if hidden {
                    self.finish(Transition::Hide)?;
                } else {
                    self.animate(Transition::Hide)?;
                }
            }
            return Ok(());
        };
        let old = self.view.as_ref();
        let changed = old.is_none_or(|v| !Arc::ptr_eq(&v.track, &view.track));
        let showing = old.is_none() || matches!(self.animation, Some((Transition::Hide, _)));
        let switched = old.is_some_and(|v| v.playing != view.playing);
        if !showing && !changed && !switched && old.is_some_and(|v| v.enabled == view.enabled) {
            return Ok(());
        }
        if changed {
            self.pressed = None;
            self.drag = None;
            self.cover = view
                .track
                .cover
                .as_deref()
                .and_then(|bytes| self.bitmap(bytes).ok());
        }
        let preview = self.corner_mode && self.songs.playing_new_song(&view);
        self.view = Some(view);
        if preview {
            // Reuse the corner timer. Rapid skips extend the preview without
            // replaying the entrance while the bar is already visible.
            self.hide_at = Some(Instant::now() + HIDE_DELAY);
            if self.tucked || matches!(self.animation, Some((Transition::Tuck, _))) {
                self.tucked = false;
                return self.animate(Transition::Show);
            }
        }
        if showing
            && self.corner_mode
            && unsafe { SetTimer(Some(self.host), CORNER_TIMER, CORNER_MS, None) } != 0
        {
            self.corner_ms = CORNER_MS;
            self.finish(Transition::Tuck)
        } else if self.tucked || matches!(self.animation, Some((Transition::Tuck, _))) {
            Ok(())
        } else if showing {
            self.animate(Transition::Show)
        } else if matches!(
            self.animation,
            Some((Transition::Show | Transition::Resize(_), _))
        ) {
            self.draw()
        } else if changed {
            self.animate(Transition::Track)
        } else if switched {
            self.animate(Transition::Playback)
        } else {
            self.draw()
        }
    }

    fn bitmap(&self, bytes: &[u8]) -> Result<ID2D1Bitmap> {
        if bytes.len() != (COVER * COVER * 4) as usize {
            return Err(windows::Win32::Foundation::E_INVALIDARG.into());
        }
        unsafe {
            self.layer.target().CreateBitmap(
                D2D_SIZE_U {
                    width: COVER,
                    height: COVER,
                },
                Some(bytes.as_ptr().cast()),
                COVER * 4,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                },
            )
        }
    }

    fn animate(&mut self, kind: Transition) -> Result<()> {
        if animations_enabled() && unsafe { SetTimer(Some(self.host), TIMER, 15, None) } != 0 {
            let mut start = Instant::now();
            if let Some((previous, since)) = self.animation
                && matches!(
                    (previous, kind),
                    (Transition::Tuck | Transition::Hide, Transition::Show)
                        | (Transition::Show, Transition::Hide | Transition::Tuck)
                )
            {
                let elapsed = (1.0 - previous.progress(since)) * kind.seconds();
                start -= Duration::from_secs_f32(elapsed);
            }
            self.animation = Some((kind, start));
            self.draw()
        } else {
            self.finish(kind)
        }
    }

    fn finish(&mut self, kind: Transition) -> Result<()> {
        let _ = unsafe { KillTimer(Some(self.host), TIMER) };
        self.animation = None;
        match kind {
            Transition::Hide | Transition::Tuck => {
                self.layer.hide();
                if matches!(kind, Transition::Hide) {
                    self.view = None;
                    self.cover = None;
                } else {
                    self.tucked = true;
                    self.origin = geometry(self.work, unsafe { GetDpiForSystem() }).2;
                }
                (self.hover, self.pressed, self.drag) = (None, None, None);
                self.expanded = false;
                self.zoom = 0.0;
                self.hide_at = None;
                Ok(())
            }
            Transition::Resize(_) => {
                self.zoom = if self.expanded { 1.0 } else { 0.0 };
                self.clamp_origin();
                self.draw()
            }
            _ => self.draw(),
        }
    }

    pub(crate) fn tick(&mut self) -> Result<()> {
        if let Some((kind, start)) = self.animation {
            if kind.progress(start) >= 1.0 {
                self.finish(kind)?;
            } else {
                self.draw()?;
            }
        } else {
            let _ = unsafe { KillTimer(Some(self.host), TIMER) };
        }
        Ok(())
    }

    pub(crate) fn input(&mut self, msg: u32, lp: LPARAM) -> Result<Option<(Action, Arc<Track>)>> {
        if self.tucked || matches!(self.animation, Some((Transition::Hide, _))) {
            return Ok(None);
        }
        if self.corner_mode && matches!(msg, WM_MOUSEMOVE | WM_LBUTTONDOWN) {
            self.hold_open()?;
        }
        let Some(view) = &self.view else {
            return Ok(None);
        };
        let point = POINT {
            x: i32::from(lp.0 as i16),
            y: i32::from((lp.0 >> 16) as i16),
        };
        let hit = (0..3).find(|&i| button(i, self.zoom).scaled(self.scale).contains(point));
        let before = (self.hover, self.pressed, self.origin);
        let mut action = None;
        let mut pointer = POINT::default();
        match msg {
            WM_MOUSEMOVE => {
                if let Some(gesture) = &mut self.drag {
                    if unsafe { GetCursorPos(&mut pointer) }.is_ok() {
                        let (dx, dy) = (pointer.x - gesture.start.x, pointer.y - gesture.start.y);
                        gesture.moved |= dx.abs().max(dy.abs()) as f32 >= 4.0 * self.scale;
                        if gesture.moved {
                            self.origin = POINT {
                                x: gesture.origin.x + dx,
                                y: gesture.origin.y + dy,
                            };
                            self.clamp_origin();
                        }
                    }
                } else {
                    self.hover = hit;
                }
            }
            WM_LBUTTONDOWN => {
                self.hover = hit;
                self.pressed = hit.filter(|&i| view.enabled[i]);
                if hit.is_none() && unsafe { GetCursorPos(&mut pointer) }.is_ok() {
                    self.drag = Some(Gesture {
                        start: pointer,
                        origin: self.origin,
                        cover: artwork(self.zoom).scaled(self.scale).contains(point),
                        moved: false,
                    });
                }
            }
            WM_LBUTTONUP => {
                if let Some(gesture) = self.drag.take()
                    && !gesture.moved
                    && hit.is_none()
                {
                    let inside = PxRect::new(
                        0.0,
                        PAD,
                        WIDTH + EXTRA_WIDTH * self.zoom,
                        PAD + TOOLBAR_HEIGHT + EXTRA_HEIGHT * self.zoom,
                    )
                    .scaled(self.scale)
                    .contains(point);
                    if inside
                        && gesture.cover == artwork(self.zoom).scaled(self.scale).contains(point)
                    {
                        if gesture.cover {
                            return Ok(Some((Action::Open, view.track.clone())));
                        }
                        self.expanded = !self.expanded;
                        self.animate(Transition::Resize(self.zoom))?;
                        return Ok(None);
                    }
                }
                self.hover = hit;
                if let Some(i) = self
                    .pressed
                    .take()
                    .filter(|&i| Some(i) == hit && view.enabled[i])
                {
                    action = Some((BUTTONS[i], view.track.clone()));
                }
            }
            WM_CAPTURECHANGED => (self.drag, self.pressed) = (None, None),
            WM_CAPTURE_TOOLBAR_LEAVE => self.hover = None,
            _ => {}
        }
        if before != (self.hover, self.pressed, self.origin) {
            self.draw()?;
        }
        Ok(action)
    }

    fn draw(&mut self) -> Result<()> {
        if let Some((Transition::Resize(from), start)) = self.animation {
            let target = if self.expanded { 1.0 } else { 0.0 };
            self.zoom = (from + (target - from) * spring(Transition::Resize(from).progress(start)))
                .clamp(0.0, 1.08);
            self.clamp_origin();
        }
        let zoom = self.zoom;
        let Some(view) = &self.view else {
            return Ok(());
        };
        let scale = self.scale;
        let mut origin = self.origin;
        let (mut radius, mut opacity, mut pop, mut pulse) = (0, 1.0, 0.0, 0.0);
        if let Some((kind, start)) = self.animation {
            let progress = kind.progress(start);
            let remaining = 1.0 - progress;
            match kind {
                Transition::Resize(_) => {}
                Transition::Show | Transition::Hide | Transition::Tuck => {
                    let visible = if matches!(kind, Transition::Show) {
                        progress
                    } else {
                        remaining
                    };
                    let (dx, dy, blur, alpha) = slide(visible, scale);
                    origin.x +=
                        if origin.x + self.size.cx / 2 < (self.work.left + self.work.right) / 2 {
                            dx
                        } else {
                            -dx
                        };
                    origin.y += dy;
                    radius = blur;
                    opacity = alpha;
                }
                Transition::Track => pop = remaining * remaining,
                Transition::Playback => pulse = (std::f32::consts::PI * remaining).sin(),
            }
        }
        // Keep the backing bitmap stable throughout the spring animation.
        let canvas = if zoom == 0.0 && !self.expanded {
            self.size
        } else {
            SIZE {
                cx: self.size.cx + (EXTRA_WIDTH * 1.1 * scale).ceil() as i32,
                cy: self.size.cy + (EXTRA_HEIGHT * 1.1 * scale).ceil() as i32,
            }
        };
        let mut filter = |bytes: &mut [u8]| {
            if radius > 0 {
                vertical_blur(bytes, canvas.cx as usize, radius);
            }
            if opacity < 1.0 {
                for b in bytes {
                    *b = (f32::from(*b) * opacity) as u8;
                }
            }
        };
        self.layer.render_filtered(
            origin,
            canvas,
            |target| unsafe {
                let brush = target.CreateSolidColorBrush(&rgb(0), None)?;
                let fill = |area: PxRect, round: f32, color| {
                    brush.SetColor(&rgb(color));
                    target.FillRoundedRectangle(
                        &area.scaled(scale).as_rounded(round * scale),
                        &brush,
                    );
                };
                let text = |value: &[u16], font: &IDWriteTextFormat, area: PxRect, color| {
                    brush.SetColor(&rgb(color));
                    target.DrawText(
                        value,
                        font,
                        &area.scaled(scale).as_d2d(),
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                };
                let body = PxRect::new(
                    0.0,
                    PAD,
                    WIDTH + EXTRA_WIDTH * zoom,
                    PAD + TOOLBAR_HEIGHT + EXTRA_HEIGHT * zoom,
                );
                fill(body, 15.0 + 5.0 * zoom, 0x444444);
                fill(body.inset(1.0), 14.0 + 5.0 * zoom, 0x0c0c0c);
                let cover = artwork(zoom).inset(pop * 4.0);
                if let Some(bitmap) = &self.cover {
                    target.DrawBitmap(
                        bitmap,
                        Some(&cover.scaled(scale).as_d2d()),
                        1.0 - 0.7 * pop,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                } else {
                    fill(cover, 8.0 + 7.0 * zoom, 0x292929);
                    draw_cell(
                        target,
                        &self.icons,
                        Icon::Note as u32,
                        false,
                        cover.inset(9.0 + 39.0 * zoom).scaled(scale),
                        0.9,
                    );
                }
                // Crossfade between the compact row and the centered labels
                // as the controls move below the title.
                let large = zoom > 0.54;
                let visible = if large {
                    ((zoom - 0.73) / 0.25).clamp(0.0, 1.0)
                } else {
                    (1.0 - zoom / 0.54).max(0.0)
                };
                if visible > 0.0 {
                    let left = cover.right + 9.0 + zoom * 7.0 + pop * 7.0;
                    let right = if large {
                        body.right - 16.0
                    } else {
                        button(0, zoom).left - 4.0
                    };
                    let subtitle = if large && !view.track.album.is_empty() {
                        std::borrow::Cow::Owned(format!(
                            "{} · {}",
                            view.track.artist, view.track.album
                        ))
                    } else {
                        std::borrow::Cow::Borrowed(view.track.artist.as_str())
                    };
                    let middle = if large {
                        PAD + 16.0 + 26.0 * zoom
                    } else {
                        PAD + 16.0
                    } + if subtitle.is_empty() { 9.0 } else { 0.0 };
                    let gray = |v: f32| ((12.0 + (v - 12.0) * visible) as u32) * 0x010101;
                    text(
                        &view.track.title.encode_utf16().collect::<Vec<_>>(),
                        if large {
                            &self.large_title
                        } else {
                            &self.title
                        },
                        PxRect::new(left, middle - 13.0, right, middle + 13.0),
                        gray(250.0),
                    );
                    if !subtitle.is_empty() {
                        let line = middle + if large { 23.0 } else { 16.0 };
                        text(
                            &subtitle.encode_utf16().collect::<Vec<_>>(),
                            if large {
                                &self.large_artist
                            } else {
                                &self.artist
                            },
                            PxRect::new(left, line - 10.0, right, line + 10.0),
                            gray(176.0),
                        );
                    }
                }
                for (i, icon) in [
                    Icon::Previous,
                    if view.playing {
                        Icon::Pause
                    } else {
                        Icon::Play
                    },
                    Icon::Next,
                ]
                .into_iter()
                .enumerate()
                {
                    let area = button(i, zoom);
                    let enabled = view.enabled[i];
                    let hot = enabled && self.hover == Some(i);
                    let push = if self.pressed == Some(i) { 2.0 } else { 0.0 };
                    if hot {
                        fill(
                            area.inset(push),
                            10.0,
                            if push > 0.0 { 0xbcbcbc } else { 0xf6f6f6 },
                        );
                    }
                    let pad = if i == 1 {
                        10.0 - pulse
                    } else {
                        9.0 + 3.0 * zoom
                    };
                    draw_cell(
                        target,
                        &self.icons,
                        icon as u32,
                        hot,
                        area.inset(pad + push * 0.5).scaled(scale),
                        if enabled { 1.0 } else { 0.35 },
                    );
                }
                Ok(())
            },
            if radius > 0 || opacity < 1.0 {
                Some(&mut filter)
            } else {
                None
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn song(title: &str, playing: bool) -> View {
        View {
            track: Arc::new(Track {
                title: title.into(),
                artist: "Nora Vega".into(),
                album: "Horizonte".into(),
                cover: None,
            }),
            playing,
            enabled: [true; 3],
        }
    }

    #[test]
    fn preview_waits_for_playback_and_ignores_metadata_refreshes() {
        let mut songs = SongChanges::default();
        assert!(!songs.playing_new_song(&song("Primera", true)));
        assert!(!songs.playing_new_song(&song("Primera", false)));
        let mut refresh = song("Primera", true);
        Arc::get_mut(&mut refresh.track).unwrap().cover = Some(vec![255; 4]);
        assert!(!songs.playing_new_song(&refresh));
        assert!(!songs.playing_new_song(&song("Segunda", false)));
        assert!(songs.playing_new_song(&song("Segunda", true)));
        assert!(!songs.playing_new_song(&song("Segunda", true)));
    }

    #[test]
    fn slide_fades_in_and_settles_after_a_small_overshoot() {
        assert_eq!(slide(0.0, 1.0).3, 0.0);
        assert!(slide(0.6, 1.0).0 > 0);
        assert_eq!(slide(1.0, 1.0), (0, 0, 0, 1.0));
        for n in 1..=100 {
            assert!(slide(n as f32 / 100.0, 1.0).3 >= slide((n - 1) as f32 / 100.0, 1.0).3);
        }
    }

    #[test]
    fn corner_stays_tiny_and_expansion_settles() {
        assert!(corner(POINT { x: 0, y: 0 }));
        assert!(corner(POINT { x: 4, y: 4 }));
        for (x, y) in [(0, 5), (5, 0), (-1, 0), (0, -1)] {
            assert!(!corner(POINT { x, y }));
        }
        assert_eq!(spring(0.0), 0.0);
        assert!(spring(0.38) > 1.0);
        assert_eq!(spring(1.0), 1.0);
        let full = artwork(1.0);
        assert_eq!(
            (full.right - full.left, full.bottom - full.top),
            (142.0, 142.0)
        );
        for zoom in [0.0, 0.5, 1.0, 1.08] {
            assert!(
                artwork(zoom).right < button(0, zoom).left
                    || artwork(zoom).bottom < button(0, zoom).top
            );
            assert!(button(2, zoom).right < WIDTH + EXTRA_WIDTH * zoom);
        }
    }

    #[test]
    fn fits_screen_and_matches_capture_height() {
        for dpi in [96, 120, 144, 192] {
            let work = RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1040,
            };
            let (scale, size, origin) = geometry(work, dpi);
            assert_eq!(origin.x, (16.0 * scale).round() as i32);
            assert_eq!(origin.y, ((16.0 - PAD) * scale).round() as i32);
            assert!(origin.x + size.cx < work.right && origin.y + size.cy < work.bottom);
            assert_eq!(
                size.cy,
                ((TOOLBAR_HEIGHT + 2.0 * PAD) * scale).round() as i32
            );
            for i in 0..3 {
                let rect = button(i, 0.0);
                assert!(
                    rect.right < WIDTH && rect.top >= PAD && rect.bottom <= PAD + TOOLBAR_HEIGHT
                );
                if i > 0 {
                    assert!(button(i - 1, 0.0).right <= rect.left);
                }
            }
        }
    }
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn music_bar_handles_clicks_and_releases_idle_timer() -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_POPUP};
        let host = unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )?
        };
        let mut bar = Bar::new(host)?;
        bar.corner_mode = false;
        let view = View {
            track: Arc::new(Track {
                title: "Luz de medianoche".into(),
                artist: "Nora Vega".into(),
                album: "Horizonte".into(),
                cover: Some(vec![255; (COVER * COVER * 4) as usize]),
            }),
            playing: true,
            enabled: [true, true, true],
        };
        bar.update(Some(view.clone()))?;
        bar.finish(Transition::Show)?;
        assert!(bar.animation.is_none());
        for (i, expected) in BUTTONS.iter().enumerate() {
            let rect = button(i, 0.0).scaled(bar.scale);
            let point = LPARAM(
                (((rect.top + rect.bottom) * 0.5) as isize) << 16
                    | ((rect.left + rect.right) * 0.5) as isize,
            );
            bar.input(WM_MOUSEMOVE, point)?;
            assert_eq!(bar.hover, Some(i));
            bar.input(WM_CAPTURE_TOOLBAR_LEAVE, LPARAM(0))?;
            assert_eq!(bar.hover, None);
            assert!(bar.input(WM_LBUTTONDOWN, point)?.is_none());
            assert_eq!(
                bar.input(WM_LBUTTONUP, point)?.map(|v| v.0),
                Some(*expected)
            );
            bar.input(WM_LBUTTONDOWN, point)?;
            assert!(bar.input(WM_LBUTTONUP, LPARAM(0))?.is_none());
        }
        let click = |bar: &mut Bar, x: f32| -> Result<Option<Action>> {
            let at = LPARAM(((33.0 * bar.scale) as isize) << 16 | (x * bar.scale) as isize);
            bar.input(WM_LBUTTONDOWN, at)?;
            Ok(bar.input(WM_LBUTTONUP, at)?.map(|v| v.0))
        };
        assert_eq!(click(&mut bar, 24.0)?, Some(Action::Open));
        assert_eq!(click(&mut bar, 110.0)?, None);
        bar.finish(Transition::Resize(0.0))?;
        assert!(bar.expanded && bar.zoom == 1.0);
        assert_eq!(click(&mut bar, 110.0)?, Some(Action::Open));
        let caption = LPARAM(((52.0 * bar.scale) as isize) << 16 | (250.0 * bar.scale) as isize);
        bar.input(WM_LBUTTONDOWN, caption)?;
        assert!(bar.input(WM_LBUTTONUP, caption)?.is_none());
        assert!(!bar.expanded);
        bar.finish(Transition::Resize(1.0))?;
        assert!(!bar.expanded && bar.zoom == 0.0);
        bar.update(None)?;
        bar.finish(Transition::Hide)?;
        bar.corner_mode = true;
        bar.update(Some(view.clone()))?;
        assert!(bar.tucked && !bar.layer.visible);
        bar.pointer_at(POINT { x: 10, y: 2 })?;
        assert!(bar.tucked);
        bar.pointer_at(POINT::default())?;
        bar.finish(Transition::Show)?;
        assert!(!bar.tucked && bar.layer.visible);
        bar.hide_at = Some(Instant::now());
        bar.pointer_at(POINT { x: 1000, y: 1000 })?;
        bar.finish(Transition::Tuck)?;
        assert!(bar.tucked && !bar.layer.visible && bar.view.is_some());
        let outside = POINT { x: 1000, y: 1000 };
        let start = Instant::now();
        bar.update(Some(song("Otra canción", true)))?;
        assert!(!bar.tucked && bar.layer.visible);
        assert!(
            bar.hide_at
                .is_some_and(|deadline| deadline >= start + HIDE_DELAY)
        );
        bar.pointer_at(outside)?;
        bar.finish(Transition::Show)?;
        bar.hide_at = Some(Instant::now());
        bar.update(Some(song("Siguiente", true)))?;
        assert!(
            bar.hide_at
                .is_some_and(|deadline| deadline > Instant::now())
        );
        bar.hide_at = Some(Instant::now());
        bar.pointer_at(outside)?;
        assert!(bar.tucked || matches!(bar.animation, Some((Transition::Tuck, _))));
        bar.finish(Transition::Tuck)?;
        bar.update(Some(view.clone()))?;
        bar.pointer_at(POINT {
            x: bar.origin.x + 20,
            y: bar.origin.y + 20,
        })?;
        assert!(bar.hide_at.is_none());
        let inside = POINT {
            x: bar.origin.x + 20,
            y: bar.origin.y + 20,
        };
        for _ in 0..2 {
            let left = Instant::now();
            bar.pointer_at(outside)?;
            assert!(bar.hide_at.is_some_and(|at| at >= left + HIDE_DELAY));
            bar.hide_at = Some(Instant::now());
            bar.pointer_at(inside)?;
            assert!(bar.hide_at.is_none());
        }
        bar.animation = Some((Transition::Tuck, Instant::now() - Duration::from_millis(80)));
        bar.pointer_at(inside)?;
        assert!(!bar.tucked && bar.hide_at.is_none());
        assert!(!matches!(bar.animation, Some((Transition::Tuck, _))));
        bar.pointer_at(POINT::default())?;
        bar.finish(Transition::Show)?;
        bar.update(Some(View {
            playing: false,
            enabled: [false, true, false],
            ..view
        }))?;
        bar.finish(Transition::Playback)?;
        let disabled = LPARAM(((33.0 * bar.scale) as isize) << 16 | (214.0 * bar.scale) as isize);
        bar.input(WM_LBUTTONDOWN, disabled)?;
        assert!(bar.input(WM_LBUTTONUP, disabled)?.is_none());
        bar.update(None)?;
        bar.finish(Transition::Hide)?;
        assert!(bar.animation.is_none() && !bar.layer.visible && bar.cover.is_none());
        drop(bar);
        unsafe {
            DestroyWindow(host)?;
        }
        Ok(())
    }
}

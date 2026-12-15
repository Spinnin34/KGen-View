//! Compact, non-activating media controls. No timer runs between transitions.
use std::{sync::Arc, time::Instant};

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
                DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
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
        PAD, TOOLBAR_HEIGHT, ToolbarResources, animations_enabled, atlas, draw_cell, entrance,
        variants, vertical_blur,
    },
    theme::rgb,
    video::{Layer, LayerKind, WM_CAPTURE_TOOLBAR_LEAVE, text_format},
};
use crate::platform::music::{Action, COVER, TIMER, Track, View};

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

fn button(i: usize) -> PxRect {
    let x = 196.0 + i as f32 * 36.0;
    PxRect::new(x, PAD + 6.0, x + 36.0, PAD + 42.0)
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
    let scale =
        (dpi.max(96) as f32 / 96.0).min((work.right - work.left - 16).max(1) as f32 / WIDTH);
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
    drag: Option<(POINT, POINT)>,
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
        let label = |name, size| -> Result<_> {
            let font = text_format(fonts, name, size * scale, DWRITE_TEXT_ALIGNMENT_LEADING)?;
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
            title: label(w!("Segoe UI Semibold"), 13.0)?,
            artist: label(w!("Segoe UI"), 11.5)?,
            icons,
            cover: None,
            view: None,
            animation: None,
            hover: None,
            pressed: None,
            drag: None,
        })
    }

    pub(crate) fn relayout(&mut self) -> Result<()> {
        let work = work_area()?;
        if work == self.work && geometry(work, unsafe { GetDpiForSystem() }).0 == self.scale {
            return Ok(());
        }
        let view = self.view.clone();
        let hiding = matches!(self.animation, Some((Transition::Hide, _)));
        *self = Self::new(self.host)?;
        if !hiding {
            self.update(view)?;
        }
        Ok(())
    }

    pub(crate) fn update(&mut self, view: Option<View>) -> Result<()> {
        let Some(view) = view else {
            if self.view.is_some() && !matches!(self.animation, Some((Transition::Hide, _))) {
                self.animate(Transition::Hide)?;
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
            self.cover = view
                .track
                .cover
                .as_deref()
                .and_then(|bytes| self.bitmap(bytes).ok());
        }
        self.view = Some(view);
        if showing {
            self.animate(Transition::Show)
        } else if matches!(self.animation, Some((Transition::Show, _))) {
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
            self.animation = Some((kind, Instant::now()));
            self.draw()
        } else {
            self.finish(kind)
        }
    }

    fn finish(&mut self, kind: Transition) -> Result<()> {
        let _ = unsafe { KillTimer(Some(self.host), TIMER) };
        self.animation = None;
        if matches!(kind, Transition::Hide) {
            self.layer.hide();
            self.view = None;
            self.cover = None;
            (self.hover, self.pressed, self.drag) = (None, None, None);
            Ok(())
        } else {
            self.draw()
        }
    }

    pub(crate) fn tick(&mut self) -> Result<()> {
        if let Some((kind, start)) = self.animation {
            if start.elapsed().as_secs_f32() >= 0.265 {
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
        let Some(view) = &self.view else {
            return Ok(None);
        };
        if matches!(self.animation, Some((Transition::Hide, _))) {
            return Ok(None);
        }
        let point = POINT {
            x: i32::from(lp.0 as i16),
            y: i32::from((lp.0 >> 16) as i16),
        };
        let hit = (0..3).find(|&i| button(i).scaled(self.scale).contains(point));
        let before = (self.hover, self.pressed, self.origin);
        let mut action = None;
        let mut pointer = POINT::default();
        match msg {
            WM_MOUSEMOVE => {
                if let Some((from, origin)) = self.drag {
                    if unsafe { GetCursorPos(&mut pointer) }.is_ok() {
                        self.origin.x = (origin.x + pointer.x - from.x).clamp(
                            self.work.left,
                            (self.work.right - self.size.cx).max(self.work.left),
                        );
                        self.origin.y = (origin.y + pointer.y - from.y).clamp(
                            self.work.top,
                            (self.work.bottom - self.size.cy).max(self.work.top),
                        );
                    }
                } else {
                    self.hover = hit;
                }
            }
            WM_LBUTTONDOWN => {
                self.hover = hit;
                self.pressed = hit.filter(|&i| view.enabled[i]);
                if hit.is_none() && unsafe { GetCursorPos(&mut pointer) }.is_ok() {
                    self.drag = Some((pointer, self.origin));
                }
            }
            WM_LBUTTONUP => {
                self.drag = None;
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
        let Some(view) = &self.view else {
            return Ok(());
        };
        let scale = self.scale;
        let mut origin = self.origin;
        let (mut radius, mut opacity, mut pop, mut pulse) = (0, 1.0, 0.0, 0.0);
        if let Some((kind, start)) = self.animation {
            let elapsed = start.elapsed().as_secs_f32().min(0.265);
            let remaining = 1.0 - elapsed / 0.265;
            match kind {
                Transition::Show | Transition::Hide => {
                    let seconds = if matches!(kind, Transition::Show) {
                        elapsed
                    } else {
                        0.265 - elapsed
                    };
                    let motion = entrance(seconds, scale);
                    origin.x +=
                        if origin.x + self.size.cx / 2 < (self.work.left + self.work.right) / 2 {
                            motion.offset
                        } else {
                            -motion.offset
                        };
                    radius = motion.radius;
                    opacity = (seconds / 0.13).min(1.0);
                }
                Transition::Track => pop = remaining * remaining,
                Transition::Playback => pulse = (std::f32::consts::PI * remaining).sin(),
            }
        }
        let mut filter = |bytes: &mut [u8]| {
            if radius > 0 {
                vertical_blur(bytes, self.size.cx as usize, radius);
            }
            if opacity < 1.0 {
                for b in bytes {
                    *b = (f32::from(*b) * opacity) as u8;
                }
            }
        };
        self.layer.render_filtered(
            origin,
            self.size,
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
                let body = PxRect::new(0.0, PAD, WIDTH, PAD + TOOLBAR_HEIGHT);
                fill(body, 15.0, 0x444444);
                fill(body.inset(1.0), 14.0, 0x0c0c0c);
                let cover = PxRect::new(6.0, PAD + 6.0, 42.0, PAD + 42.0).inset(pop * 4.0);
                if let Some(bitmap) = &self.cover {
                    target.DrawBitmap(
                        bitmap,
                        Some(&cover.scaled(scale).as_d2d()),
                        1.0 - 0.7 * pop,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                } else {
                    fill(cover, 8.0, 0x2a292e);
                    draw_cell(
                        target,
                        &self.icons,
                        Icon::Note as u32,
                        false,
                        cover.inset(9.0).scaled(scale),
                        0.9,
                    );
                }
                let left = 51.0 + pop * 7.0;
                let middle = PAD
                    + if view.track.artist.is_empty() {
                        24.0
                    } else {
                        16.0
                    };
                text(
                    &view.track.title.encode_utf16().collect::<Vec<_>>(),
                    &self.title,
                    PxRect::new(left, middle - 10.0, 192.0, middle + 10.0),
                    0xfafafa,
                );
                if !view.track.artist.is_empty() {
                    text(
                        &view.track.artist.encode_utf16().collect::<Vec<_>>(),
                        &self.artist,
                        PxRect::new(left, PAD + 23.0, 192.0, PAD + 41.0),
                        0xb2b2b6,
                    );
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
                    let area = button(i);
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
                    let pad = if i == 1 { 10.0 - pulse } else { 9.0 };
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
                let rect = button(i);
                assert!(
                    rect.right < WIDTH && rect.top >= PAD && rect.bottom <= PAD + TOOLBAR_HEIGHT
                );
                if i > 0 {
                    assert!(button(i - 1).right <= rect.left);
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
        let view = View {
            track: Arc::new(Track {
                title: "Luz de medianoche".into(),
                artist: "Nora Vega".into(),
                cover: Some(vec![255; (COVER * COVER * 4) as usize]),
            }),
            playing: true,
            enabled: [true, true, true],
        };
        bar.update(Some(view.clone()))?;
        bar.finish(Transition::Show)?;
        assert!(bar.animation.is_none());
        for (i, expected) in BUTTONS.iter().enumerate() {
            let rect = button(i).scaled(bar.scale);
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

use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, SIZE},
        Graphics::{
            Direct2D::{
                D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory,
                ID2D1DCRenderTarget, ID2D1Factory,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWriteCreateFactory,
                IDWriteFactory, IDWriteTextFormat,
            },
        },
        UI::WindowsAndMessaging::{WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE},
    },
    core::{Result, w},
};

use super::{
    layout::PxRect,
    theme::{MenuPalette, rgb},
    video::{Layer, LayerKind, WM_CAPTURE_TOOLBAR_LEAVE, text_format},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    FullScreen,
    Freeze,
    Eyedropper,
    Cancel,
}

const TOOLBAR_WIDTH: f32 = 510.0;
const TOOLBAR_HEIGHT: f32 = 72.0;

fn toolbar_geometry(work: RECT, dpi: u32) -> (f32, POINT, SIZE) {
    let available = (work.right - work.left - 16).max(1) as f32;
    let scale = (dpi.max(96) as f32 / 96.0).min(available / TOOLBAR_WIDTH);
    let size = SIZE {
        cx: (TOOLBAR_WIDTH * scale).round().max(1.0) as i32,
        cy: (TOOLBAR_HEIGHT * scale).round().max(1.0) as i32,
    };
    let origin = POINT {
        x: work.left + (work.right - work.left - size.cx) / 2,
        y: work.top + (18.0 * scale).round() as i32,
    };
    (scale, origin, size)
}

pub(crate) struct CaptureToolbar {
    layer: Layer,
    origin: POINT,
    opened: std::time::Instant,
    offset: i32,
    size: SIZE,
    scale: f32,
    title: IDWriteTextFormat,
    detail: IDWriteTextFormat,
    button: IDWriteTextFormat,
    icons: IDWriteTextFormat,
    spanish: bool,
    frozen: bool,
    selection: Option<(i32, i32)>,
    eyedropper: bool,
    sampled_color: Option<String>,
    hovered: Option<Action>,
    pressed: Option<Action>,
}

impl CaptureToolbar {
    pub(crate) fn new(
        owner: HWND,
        work: RECT,
        dpi: u32,
        spanish: bool,
        frozen: bool,
    ) -> Result<Self> {
        let (scale, origin, size) = toolbar_geometry(work, dpi);
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let fonts: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let leading = DWRITE_TEXT_ALIGNMENT_LEADING;
        let centered = DWRITE_TEXT_ALIGNMENT_CENTER;
        let mut toolbar = Self {
            layer: Layer::new(owner, &factory, LayerKind::Capture)?,
            origin,
            opened: std::time::Instant::now(),
            offset: (-16.0 * scale).round() as i32,
            size,
            scale,
            title: text_format(&fonts, w!("Segoe UI Semibold"), 15.0 * scale, leading)?,
            detail: text_format(&fonts, w!("Segoe UI"), 12.0 * scale, leading)?,
            button: text_format(&fonts, w!("Segoe UI Semibold"), 12.0 * scale, centered)?,
            icons: text_format(&fonts, w!("Segoe MDL2 Assets"), 18.0 * scale, centered)?,
            spanish,
            frozen,
            eyedropper: false,
            selection: None,
            sampled_color: None,
            hovered: None,
            pressed: None,
        };
        toolbar.draw()?;
        Ok(toolbar)
    }

    pub(crate) fn input(&mut self, message: u32, position: LPARAM) -> Result<Option<Action>> {
        if !self.layer.visible {
            return Ok(None);
        }
        let point = POINT {
            x: position.0 as i16 as i32,
            y: (position.0 >> 16) as i16 as i32,
        };
        let hit = [
            Action::FullScreen,
            Action::Freeze,
            Action::Eyedropper,
            Action::Cancel,
        ]
        .into_iter()
        .find(|&action| button_rect(action).scaled(self.scale).contains(point));
        let before = (self.hovered, self.pressed);
        let mut clicked = None;
        match message {
            WM_MOUSEMOVE => self.hovered = hit,
            WM_LBUTTONDOWN => {
                self.hovered = hit;
                self.pressed = hit;
            }
            WM_LBUTTONUP => {
                clicked = self.pressed.take().filter(|&pressed| Some(pressed) == hit);
                self.hovered = hit;
            }
            WM_CAPTURECHANGED => self.pressed = None,
            WM_CAPTURE_TOOLBAR_LEAVE => self.hovered = None,
            _ => {}
        }
        if before != (self.hovered, self.pressed) && clicked.is_none() {
            self.draw()?;
        }
        Ok(clicked)
    }

    pub(crate) fn entering(&self) -> bool {
        self.offset != 0
    }

    pub(crate) fn set_selecting(
        &mut self,
        selecting: bool,
        selection: Option<(i32, i32)>,
    ) -> Result<()> {
        let changed = self.selection != selection;
        self.selection = selection;
        let progress = (self.opened.elapsed().as_secs_f32() / 0.18).min(1.0);
        let offset = if selecting || self.offset == 0 {
            0
        } else if self.pressed.is_some() {
            self.offset
        } else {
            (-16.0 * self.scale * (1.0 - progress).powi(3)).round() as i32
        };
        let moved = self.offset != offset;
        self.offset = offset;
        if selecting && self.layer.visible {
            self.hovered = None;
            self.pressed = None;
            self.layer.hide();
        } else if !selecting && (!self.layer.visible || changed || moved) {
            self.draw()?;
        }
        Ok(())
    }

    pub(crate) fn set_frozen(&mut self, frozen: bool) -> Result<()> {
        if self.frozen != frozen {
            self.frozen = frozen;
            self.draw()?;
        }
        Ok(())
    }

    pub(crate) fn set_eyedropper(&mut self, active: bool) -> Result<()> {
        if self.eyedropper != active {
            self.eyedropper = active;
            self.sampled_color = None;
            self.draw()?;
        }
        Ok(())
    }

    pub(crate) fn set_sampled_color(&mut self, color: String) -> Result<()> {
        self.sampled_color = Some(color);
        self.draw()
    }

    pub(crate) fn hide(&mut self) {
        self.layer.hide();
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.layer.visible
    }

    pub(crate) fn show(&mut self) -> Result<()> {
        self.draw()
    }

    fn draw(&mut self) -> Result<()> {
        let painter = ToolbarPainter {
            scale: self.scale,
            title: &self.title,
            detail: &self.detail,
            button: &self.button,
            icons: &self.icons,
            spanish: self.spanish,
            frozen: self.frozen,
            eyedropper: self.eyedropper,
            selection: self.selection,
            sampled_color: self.sampled_color.as_deref(),
            hovered: self.hovered,
            pressed: self.pressed,
        };
        self.layer.render(
            POINT {
                y: self.origin.y + self.offset,
                ..self.origin
            },
            self.size,
            |target| painter.draw(target),
        )
    }
}

fn button_rect(action: Action) -> PxRect {
    match action {
        Action::Freeze => PxRect::new(222.0, 8.0, 292.0, 64.0),
        Action::Eyedropper => PxRect::new(296.0, 8.0, 366.0, 64.0),
        Action::FullScreen => PxRect::new(370.0, 8.0, 450.0, 64.0),
        Action::Cancel => PxRect::new(462.0, 16.0, 502.0, 56.0),
    }
}

struct ToolbarPainter<'a> {
    scale: f32,
    title: &'a IDWriteTextFormat,
    detail: &'a IDWriteTextFormat,
    button: &'a IDWriteTextFormat,
    icons: &'a IDWriteTextFormat,
    spanish: bool,
    frozen: bool,
    selection: Option<(i32, i32)>,
    eyedropper: bool,
    sampled_color: Option<&'a str>,
    hovered: Option<Action>,
    pressed: Option<Action>,
}

impl ToolbarPainter<'_> {
    fn draw(&self, target: &ID2D1DCRenderTarget) -> Result<()> {
        const PALETTE: MenuPalette = MenuPalette::for_dark(true);
        let scale = self.scale;
        let brush = unsafe { target.CreateSolidColorBrush(&rgb(PALETTE.text), None)? };
        let rect = |left, top, right, bottom| PxRect::new(left, top, right, bottom);
        let fill = |area: PxRect, radius, color| unsafe {
            brush.SetColor(&rgb(color));
            target.FillRoundedRectangle(&area.scaled(scale).as_rounded(radius * scale), &brush);
        };
        let draw_text = |text: &[u16], area: PxRect, font: &IDWriteTextFormat, color| unsafe {
            brush.SetColor(&rgb(color));
            target.DrawText(
                text,
                font,
                &area.scaled(scale).as_d2d(),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        };
        let text = |value: &str, area, font, color| {
            draw_text(&value.encode_utf16().collect::<Vec<_>>(), area, font, color);
        };

        let tr = |es, en| if self.spanish { es } else { en };
        let panel = rect(0.0, 0.0, TOOLBAR_WIDTH, TOOLBAR_HEIGHT);
        fill(panel, 14.0, 0x45464b);
        fill(panel.inset(1.0), 13.0, 0x191a1d);
        let accent = 0xff9348;
        let mut swatch = accent;
        if self.eyedropper
            && let Some(color) = self
                .sampled_color
                .and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok())
        {
            swatch = color;
            fill(rect(20.0, 28.0, 36.0, 44.0), 3.0, color);
        } else {
            fill(rect(22.0, 35.0, 34.0, 37.0), 1.0, accent);
            fill(rect(27.0, 30.0, 29.0, 42.0), 1.0, accent);
        }
        // Four viewfinder corners match the live selection.
        for (x, dx) in [(15.0, 1.0), (41.0, -1.0)] {
            for (y, dy) in [(23.0, 1.0), (49.0, -1.0)] {
                let h = x + dx * 9.0_f32;
                let v = y + dy * 9.0_f32;
                fill(rect(h.min(x), y - 1.0, h.max(x), y + 1.0), 1.0, swatch);
                fill(rect(x - 1.0, v.min(y), x + 1.0, v.max(y)), 1.0, swatch);
            }
        }
        let dimensions = self.selection.map(|(w, h)| format!("{w} × {h} px"));
        let (heading, detail) = if let Some(size) = dimensions.as_deref() {
            (size, tr("Enter para guardar", "Enter to save"))
        } else if self.eyedropper {
            (
                self.sampled_color
                    .unwrap_or(tr("Elegir color", "Pick a color")),
                tr("Clic para copiar", "Click to copy"),
            )
        } else {
            (
                if self.frozen {
                    tr("Imagen fija", "Frozen screen")
                } else {
                    tr("Recorte", "Screen snip")
                },
                tr("Arrastra para seleccionar", "Drag to select"),
            )
        };
        text(
            heading,
            rect(56.0, 11.0, 212.0, 38.0),
            self.title,
            PALETTE.text,
        );
        text(detail, rect(56.0, 36.0, 212.0, 58.0), self.detail, 0xbabcc2);
        for x in [213.0, 456.0] {
            fill(rect(x, 18.0, x + 1.0, 54.0), 0.0, 0x3c3e43);
        }
        for action in [
            Action::Freeze,
            Action::Eyedropper,
            Action::FullScreen,
            Action::Cancel,
        ] {
            let area = button_rect(action);
            let selected = match action {
                Action::Freeze => self.frozen,
                Action::Eyedropper => self.eyedropper,
                _ => false,
            };
            let save = action == Action::FullScreen && self.selection.is_some();
            let hot = self.hovered == Some(action);
            let pressed = hot && self.pressed == Some(action);
            if save || hot || selected {
                let background = if save {
                    if pressed {
                        0xe47c31
                    } else if hot {
                        0xffae72
                    } else {
                        accent
                    }
                } else if pressed {
                    0x46484e
                } else if hot {
                    0x33353a
                } else {
                    0x402c20
                };
                fill(area, 9.0, background);
            }
            if action == Action::Cancel {
                draw_text(
                    &[0xe711],
                    area,
                    self.icons,
                    if hot { 0xffffff } else { 0xbabcc2 },
                );
                continue;
            }
            let (glyph, label) = match action {
                Action::Freeze if self.frozen => (0xe768, tr("En vivo", "Live")),
                Action::Freeze => (0xe769, tr("Fijar", "Freeze")),
                Action::Eyedropper => (0, tr("Pipeta", "Pipette")),
                _ if save => (0xe73e, tr("Guardar", "Save")),
                _ => (0, tr("Pantalla", "Full screen")),
            };
            let ink = if save {
                0x1e130a
            } else if selected {
                accent
            } else {
                0xf2f2f4
            };
            let icon_area = rect(area.left, 12.0, area.right, 40.0);
            if glyph == 0 {
                use super::icons::LineIcon;
                let icon = if action == Action::Eyedropper {
                    LineIcon::Pipette
                } else {
                    LineIcon::Monitor
                };
                unsafe {
                    brush.SetColor(&rgb(ink));
                }
                icon.draw(target, &brush, icon_area.scaled(scale), scale);
            } else {
                draw_text(&[glyph], icon_area, self.icons, ink);
            }
            text(
                label,
                rect(area.left, 38.0, area.right, 60.0),
                self.button,
                ink,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_geometry_centers_and_fits_at_common_dpi_scales() {
        for (width, dpi) in [(1920, 96), (1280, 144), (800, 192), (480, 96)] {
            let work = RECT {
                left: -width / 2,
                top: 20,
                right: width / 2,
                bottom: 900,
            };
            let (scale, origin, size) = toolbar_geometry(work, dpi);
            assert!(scale > 0.0);
            assert!(size.cx <= width - 16);
            assert_eq!(origin.x, work.left + (width - size.cx) / 2);
            assert_eq!(size.cy, (TOOLBAR_HEIGHT * scale).round().max(1.0) as i32);
            for action in [
                Action::FullScreen,
                Action::Freeze,
                Action::Eyedropper,
                Action::Cancel,
            ] {
                let area = button_rect(action).scaled(scale);
                assert!(area.left >= 0.0 && area.right <= size.cx as f32);
                assert!(area.top >= 0.0 && area.bottom <= size.cy as f32);
            }
        }
    }
}

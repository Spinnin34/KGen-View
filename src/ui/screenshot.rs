use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, SIZE},
        Graphics::{
            Direct2D::{
                D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
                D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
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

const TOOLBAR_WIDTH: f32 = 608.0;
const TOOLBAR_HEIGHT: f32 = 60.0;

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
            title: text_format(&fonts, w!("Segoe UI Semibold"), 14.0 * scale, leading)?,
            detail: text_format(&fonts, w!("Segoe UI"), 12.0 * scale, leading)?,
            button: text_format(&fonts, w!("Segoe UI"), 12.5 * scale, centered)?,
            icons: text_format(&fonts, w!("Segoe MDL2 Assets"), 13.0 * scale, centered)?,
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
        Action::FullScreen => PxRect::new(214.0, 12.0, 340.0, 48.0),
        Action::Freeze => PxRect::new(344.0, 12.0, 428.0, 48.0),
        Action::Eyedropper => PxRect::new(432.0, 12.0, 520.0, 48.0),
        Action::Cancel => PxRect::new(524.0, 12.0, 596.0, 48.0),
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

        fill(
            rect(0.0, 0.0, TOOLBAR_WIDTH, TOOLBAR_HEIGHT),
            16.0,
            PALETTE.border,
        );
        fill(
            rect(1.0, 1.0, TOOLBAR_WIDTH - 1.0, TOOLBAR_HEIGHT - 1.0),
            15.0,
            PALETTE.surface,
        );
        fill(rect(12.0, 15.0, 42.0, 45.0), 6.0, PALETTE.selected);
        unsafe {
            brush.SetColor(&rgb(PALETTE.accent));
            target.DrawRoundedRectangle(
                &rect(18.0, 23.0, 36.0, 36.0)
                    .scaled(scale)
                    .as_rounded(2.0 * scale),
                &brush,
                1.5 * scale,
                None,
            );
            target.FillRoundedRectangle(
                &rect(22.0, 21.0, 28.0, 24.0).scaled(scale).as_rounded(scale),
                &brush,
            );
            let mut lens = D2D1_ELLIPSE {
                radiusX: 3.0 * scale,
                radiusY: 3.0 * scale,
                ..Default::default()
            };
            lens.point.X = 27.0 * scale;
            lens.point.Y = 29.5 * scale;
            target.DrawEllipse(&lens, &brush, 1.5 * scale, None);
        }
        let heading = match (self.spanish, self.frozen) {
            (true, true) => "Captura congelada",
            (false, true) => "Frozen screenshot",
            (true, false) => "Captura de pantalla",
            (false, false) => "Screenshot",
        };
        text(
            if self.selection.is_some() {
                if self.spanish {
                    "Selección"
                } else {
                    "Selection"
                }
            } else {
                heading
            },
            rect(52.0, 8.0, 202.0, 31.0),
            self.title,
            PALETTE.text,
        );
        let detail = self.sampled_color.map_or_else(
            || {
                if self.eyedropper {
                    if self.spanish {
                        "Haz clic en un punto"
                    } else {
                        "Click a point to sample"
                    }
                } else if self.spanish {
                    "Arrastra para seleccionar"
                } else {
                    "Drag to select"
                }
            },
            |color| color,
        );
        let dimensions = self.selection.map(|(w, h)| format!("{w} × {h} px"));
        text(
            dimensions.as_deref().unwrap_or(detail),
            rect(52.0, 30.0, 202.0, 50.0),
            self.detail,
            PALETTE.muted,
        );
        fill(rect(204.0, 14.0, 205.0, 46.0), 0.0, PALETTE.border);
        for action in [
            Action::FullScreen,
            Action::Freeze,
            Action::Eyedropper,
            Action::Cancel,
        ] {
            let area = button_rect(action);
            let active = self.hovered == Some(action);
            let primary = action == Action::FullScreen;
            let selected = (action == Action::Freeze && self.frozen)
                || (action == Action::Eyedropper && self.eyedropper);
            let color = if primary {
                if self.pressed == Some(action) {
                    0xe8742c
                } else if active {
                    0xffac69
                } else {
                    PALETTE.accent
                }
            } else if active && self.pressed == Some(action) {
                PALETTE.border
            } else if active {
                PALETTE.hover
            } else if selected {
                PALETTE.selected
            } else {
                PALETTE.surface
            };
            fill(area, 10.0, color);
            let (glyph, label) = match (action, self.spanish, self.frozen) {
                (Action::FullScreen, true, _) => (0xe740, "Pantalla"),
                (Action::FullScreen, false, _) => (0xe740, "Full screen"),
                (Action::Freeze, true, false) => (0xe769, "Fijar"),
                (Action::Freeze, false, false) => (0xe769, "Freeze"),
                (Action::Freeze, true, true) => (0xe768, "En vivo"),
                (Action::Freeze, false, true) => (0xe768, "Live"),
                (Action::Eyedropper, true, _) => (0xe2b1, "Pipeta"),
                (Action::Eyedropper, false, _) => (0xe2b1, "Pipette"),
                (Action::Cancel, true, _) => (0xe711, "Cerrar"),
                (Action::Cancel, false, _) => (0xe711, "Cancel"),
            };
            let (glyph, label) = if primary && self.selection.is_some() {
                (0xe73e, if self.spanish { "Guardar" } else { "Save" })
            } else {
                (glyph, label)
            };
            let icon_right = area.left + 28.0;
            draw_text(
                &[glyph],
                rect(area.left + 4.0, area.top, icon_right, area.bottom),
                self.icons,
                if primary {
                    0x211810
                } else if selected {
                    PALETTE.accent
                } else {
                    PALETTE.muted
                },
            );
            let (shortcut, shortcut_width) = if primary { ("Enter", 30.0) } else { ("", 0.0) };
            let key = rect(
                area.right - shortcut_width - 5.0,
                20.0,
                area.right - 5.0,
                40.0,
            );
            text(
                label,
                rect(icon_right - 1.0, area.top, key.left - 3.0, area.bottom),
                self.button,
                if primary {
                    0x211810
                } else if selected {
                    PALETTE.selected_text
                } else {
                    PALETTE.text
                },
            );
            if !shortcut.is_empty() {
                fill(key, 4.0, PALETTE.border);
                text(shortcut, key, self.button, PALETTE.muted);
            }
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

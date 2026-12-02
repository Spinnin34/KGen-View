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
    Cancel,
}

pub(crate) struct CaptureToolbar {
    layer: Layer,
    origin: POINT,
    size: SIZE,
    scale: f32,
    title: IDWriteTextFormat,
    detail: IDWriteTextFormat,
    button: IDWriteTextFormat,
    icons: IDWriteTextFormat,
    spanish: bool,
    frozen: bool,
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
        let available = (work.right - work.left - 16).max(1) as f32;
        let scale = (dpi.max(96) as f32 / 96.0).min(available / 536.0);
        let size = SIZE {
            cx: (536.0 * scale).round().max(1.0) as i32,
            cy: (60.0 * scale).round().max(1.0) as i32,
        };
        let origin = POINT {
            x: work.left + (work.right - work.left - size.cx) / 2,
            y: work.top + (18.0 * scale).round() as i32,
        };
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let fonts: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let leading = DWRITE_TEXT_ALIGNMENT_LEADING;
        let centered = DWRITE_TEXT_ALIGNMENT_CENTER;
        let mut toolbar = Self {
            layer: Layer::new(owner, &factory, LayerKind::Capture)?,
            origin,
            size,
            scale,
            title: text_format(&fonts, w!("Segoe UI Semibold"), 14.0 * scale, leading)?,
            detail: text_format(&fonts, w!("Segoe UI"), 12.0 * scale, leading)?,
            button: text_format(&fonts, w!("Segoe UI"), 12.5 * scale, centered)?,
            icons: text_format(&fonts, w!("Segoe MDL2 Assets"), 13.0 * scale, centered)?,
            spanish,
            frozen,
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
        let hit = [Action::FullScreen, Action::Cancel]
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

    pub(crate) fn set_selecting(&mut self, selecting: bool) -> Result<()> {
        if selecting && self.layer.visible {
            self.hovered = None;
            self.pressed = None;
            self.layer.hide();
        } else if !selecting && !self.layer.visible {
            self.draw()?;
        }
        Ok(())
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
            hovered: self.hovered,
            pressed: self.pressed,
        };
        self.layer
            .render(self.origin, self.size, |target| painter.draw(target))
    }
}

fn button_rect(action: Action) -> PxRect {
    match action {
        Action::FullScreen => PxRect::new(214.0, 12.0, 398.0, 48.0),
        Action::Cancel => PxRect::new(404.0, 12.0, 524.0, 48.0),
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

        fill(rect(0.0, 0.0, 536.0, 60.0), 9.0, PALETTE.border);
        fill(rect(1.0, 1.0, 535.0, 59.0), 8.0, PALETTE.surface);
        fill(rect(12.0, 15.0, 42.0, 45.0), 6.0, PALETTE.selected);
        draw_text(
            &[0xe7a8],
            rect(12.0, 15.0, 42.0, 45.0),
            self.icons,
            PALETTE.accent,
        );
        let heading = match (self.spanish, self.frozen) {
            (true, true) => "Captura congelada",
            (false, true) => "Frozen screenshot",
            (true, false) => "Captura de pantalla",
            (false, false) => "Screenshot",
        };
        text(
            heading,
            rect(52.0, 8.0, 202.0, 31.0),
            self.title,
            PALETTE.text,
        );
        text(
            if self.spanish {
                "Arrastra para seleccionar"
            } else {
                "Drag to select"
            },
            rect(52.0, 30.0, 202.0, 50.0),
            self.detail,
            PALETTE.muted,
        );
        fill(rect(204.0, 14.0, 205.0, 46.0), 0.0, PALETTE.border);
        for action in [Action::FullScreen, Action::Cancel] {
            let area = button_rect(action);
            let active = self.hovered == Some(action);
            let primary = action == Action::FullScreen;
            let color = if active && self.pressed == Some(action) {
                PALETTE.border
            } else if active {
                PALETTE.hover
            } else if primary {
                PALETTE.selected
            } else {
                PALETTE.surface
            };
            fill(area, 5.0, color);
            let (glyph, label) = match (action, self.spanish) {
                (Action::FullScreen, true) => (0xe740, "Pantalla completa"),
                (Action::FullScreen, false) => (0xe740, "Full screen"),
                (Action::Cancel, true) => (0xe711, "Cancelar"),
                (Action::Cancel, false) => (0xe711, "Cancel"),
            };
            draw_text(
                &[glyph],
                rect(area.left + 6.0, area.top, area.left + 30.0, area.bottom),
                self.icons,
                if primary {
                    PALETTE.accent
                } else {
                    PALETTE.muted
                },
            );
            let (shortcut, shortcut_width) = if primary {
                ("Enter", 36.0)
            } else {
                ("Esc", 24.0)
            };
            let key = rect(
                area.right - shortcut_width - 5.0,
                20.0,
                area.right - 5.0,
                40.0,
            );
            text(
                label,
                rect(area.left + 26.0, area.top, key.left - 3.0, area.bottom),
                self.button,
                if primary {
                    PALETTE.selected_text
                } else {
                    PALETTE.text
                },
            );
            fill(key, 4.0, PALETTE.border);
            text(shortcut, key, self.button, PALETTE.muted);
        }
        Ok(())
    }
}

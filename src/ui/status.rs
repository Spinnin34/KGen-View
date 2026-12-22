use super::{
    layout::{ChromeLayout, PxRect},
    theme::{MenuPalette, rgb},
    video::text_format,
};
use windows::{
    Win32::Graphics::{
        Direct2D::{D2D1_DRAW_TEXT_OPTIONS_CLIP, ID2D1HwndRenderTarget},
        DirectWrite::{
            DWRITE_FACTORY_TYPE_SHARED, DWRITE_MEASURING_MODE_NATURAL,
            DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWriteCreateFactory,
            IDWriteFactory, IDWriteTextFormat,
        },
    },
    core::{Result, w},
};

#[derive(Clone, Debug, Default)]
pub struct StatusModel {
    pub primary: String,
    pub position: Option<String>,
    pub zoom: Option<String>,
    pub size: Option<String>,
    pub date: Option<String>,
    pub message: Option<String>,
}

impl StatusModel {
    pub fn message(value: impl Into<String>) -> Self {
        Self {
            primary: value.into(),
            ..Self::default()
        }
    }
}

#[derive(Clone)]
pub struct Fonts {
    pub scale: f32,
    pub label: IDWriteTextFormat,
    pub icon: IDWriteTextFormat,
    pub outline: IDWriteTextFormat,
    pub value: IDWriteTextFormat,
    /// Headings over the thumbnails.
    pub title: IDWriteTextFormat,
}

impl Fonts {
    pub fn new(scale: f32) -> Result<Self> {
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let center = DWRITE_TEXT_ALIGNMENT_CENTER;
        Ok(Self {
            scale,
            label: text_format(&factory, w!("Segoe UI Semibold"), 13.0 * scale, center)?,
            icon: text_format(&factory, w!("Segoe MDL2 Assets"), 16.0 * scale, center)?,
            outline: text_format(
                &factory,
                w!("Segoe UI"),
                12.0 * scale,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?,
            value: text_format(&factory, w!("Segoe UI"), 12.0 * scale, center)?,
            title: text_format(
                &factory,
                w!("Segoe UI Semibold"),
                15.0 * scale,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?,
        })
    }
}

pub fn draw(
    target: &ID2D1HwndRenderTarget,
    layout: &ChromeLayout,
    model: &StatusModel,
    dark: bool,
    fonts: &Fonts,
) {
    let area = layout.status;
    if area.bottom <= area.top {
        return;
    }
    let colors = MenuPalette::for_dark(dark);
    let scale = layout.scale;
    let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&rgb(colors.text), None) }) else {
        return;
    };
    if [&model.position, &model.zoom, &model.size, &model.date]
        .iter()
        .all(|segment| segment.is_none())
    {
        // Notices have the whole bar.
        let rect = PxRect::new(
            area.left + 10.0 * scale,
            area.top,
            area.right - 10.0 * scale,
            area.bottom,
        );
        unsafe {
            brush.SetColor(&rgb(colors.muted));
            target.DrawText(
                &model.primary.encode_utf16().collect::<Vec<_>>(),
                &fonts.outline,
                &rect.as_d2d(),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        return;
    }
    let mut x = area.left;
    let segments = [
        (!model.primary.is_empty()).then_some((model.primary.as_str(), 165.0)),
        model.position.as_deref().map(|v| (v, 92.0)),
        model.zoom.as_deref().map(|v| (v, 70.0)),
        model.size.as_deref().map(|v| (v, 140.0)),
        model.date.as_deref().map(|v| (v, 155.0)),
        model.message.as_deref().map(|v| (v, 360.0)),
    ];
    for (value, width) in segments.into_iter().flatten() {
        let right = (x + width * scale).min(area.right);
        if right - x < 36.0 * scale {
            break;
        }
        let rect = PxRect::new(x + 4.0 * scale, area.top, right - 4.0 * scale, area.bottom);
        unsafe {
            brush.SetColor(&rgb(colors.muted));
            target.DrawText(
                &value.encode_utf16().collect::<Vec<_>>(),
                &fonts.value,
                &rect.as_d2d(),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            brush.SetColor(&rgb(colors.border));
            target.FillRectangle(
                &PxRect::new(
                    right - scale,
                    area.top + 4.0 * scale,
                    right,
                    area.bottom - 4.0 * scale,
                )
                .as_d2d(),
                &brush,
            );
        }
        x = right;
    }
}

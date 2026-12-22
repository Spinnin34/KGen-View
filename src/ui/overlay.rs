//! Labels and controls drawn over pictures. They look the same in both
//! themes, dark glass with white text, so they stay readable on any photo.
use std::borrow::Cow;
use windows::Win32::Graphics::{
    Direct2D::{
        Common::D2D1_COLOR_F, D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_SOLID, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE,
        D2D1_EXTEND_MODE_CLAMP, D2D1_LINE_JOIN_ROUND, D2D1_STROKE_STYLE_PROPERTIES, ID2D1Bitmap,
        ID2D1RenderTarget, ID2D1SolidColorBrush,
    },
    DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_MEASURING_MODE_NATURAL, DWRITE_TEXT_METRICS,
        DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
    },
};

use super::layout::PxRect;

pub const GLASS: D2D1_COLOR_F = color(0x161618, 0.74);
pub const WHITE: D2D1_COLOR_F = color(0xffffff, 1.0);
/// Height of a label, in device-independent pixels.
pub const PILL_HEIGHT: f32 = 24.0;

pub const fn color(value: u32, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((value >> 16) & 0xff) as f32 / 255.0,
        g: ((value >> 8) & 0xff) as f32 / 255.0,
        b: (value & 0xff) as f32 / 255.0,
        a: alpha,
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Anchor {
    Left,
    Center,
    Right,
}

/// Width of one line of text in this format.
pub fn text_width(format: &IDWriteTextFormat, text: &str) -> f32 {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let measured = (|| unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let layout = factory.CreateTextLayout(&wide, format, 10_000.0, 1_000.0)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut metrics)?;
        windows::core::Result::Ok(metrics.widthIncludingTrailingWhitespace)
    })();
    // A rough guess still keeps the label around its text.
    measured.unwrap_or(wide.len() as f32 * 7.0)
}

/// Measure in pixels rather than assuming a character width. Binary search
/// keeps a long filename from requiring one text layout per character.
pub fn fit_name<'a>(
    name: &'a str,
    font: &IDWriteTextFormat,
    room: f32,
) -> Option<(Cow<'a, str>, f32)> {
    if name.is_empty() || room <= 0.0 {
        return None;
    }
    let width = text_width(font, name);
    if width <= room {
        return Some((Cow::Borrowed(name), width));
    }
    let (mut low, mut high) = (5, name.chars().count());
    let mut best = None;
    while low < high {
        let middle = (low + high) / 2;
        let shortened = shorten(name, middle);
        let width = text_width(font, &shortened);
        if width <= room {
            best = Some((Cow::Owned(shortened), width));
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    best
}

/// Keeps both ends of a file name, where the number and extension usually are.
fn shorten(name: &str, limit: usize) -> String {
    let count = name.chars().count();
    if count <= limit.max(5) {
        return name.to_owned();
    }
    let tail = limit.max(5) / 2;
    let head = limit.max(5) - tail - 1;
    let start: String = name.chars().take(head).collect();
    let end: String = name.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

pub fn text(
    target: &ID2D1RenderTarget,
    brush: &ID2D1SolidColorBrush,
    format: &IDWriteTextFormat,
    value: &str,
    rect: PxRect,
) {
    unsafe {
        target.DrawText(
            &value.encode_utf16().collect::<Vec<_>>(),
            format,
            &rect.as_d2d(),
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

/// The size of a label for this text, wider than tall.
pub fn pill_size(format: &IDWriteTextFormat, value: &str, scale: f32) -> (f32, f32) {
    let height = PILL_HEIGHT * scale;
    (
        (text_width(format, value) + 20.0 * scale).max(height),
        height,
    )
}

/// A rectangle of this size placed at `x` by its left edge, centre or right edge.
pub fn place((width, height): (f32, f32), x: f32, top: f32, anchor: Anchor) -> PxRect {
    let left = match anchor {
        Anchor::Left => x,
        Anchor::Center => x - width / 2.0,
        Anchor::Right => x - width,
    };
    PxRect::new(left, top, left + width, top + height)
}

/// Rounded glass with centred white text.
pub fn pill(
    target: &ID2D1RenderTarget,
    format: &IDWriteTextFormat,
    value: &str,
    rect: PxRect,
) -> Option<()> {
    let brush = unsafe { target.CreateSolidColorBrush(&GLASS, None) }.ok()?;
    let radius = (rect.bottom - rect.top) / 2.0;
    unsafe {
        target.FillRoundedRectangle(&rect.as_rounded(radius), &brush);
        brush.SetColor(&WHITE);
    }
    text(target, &brush, format, value, rect);
    Some(())
}

pub fn ellipse(x: f32, y: f32, radius: f32) -> D2D1_ELLIPSE {
    let mut shape = D2D1_ELLIPSE {
        radiusX: radius,
        radiusY: radius,
        ..Default::default()
    };
    (shape.point.X, shape.point.Y) = (x, y);
    shape
}

/// Opaque backing for the magnifier and curtain grip. The light edge keeps
/// their outline visible on dark photos without a thick white border.
pub fn panel(
    target: &ID2D1RenderTarget,
    brush: &ID2D1SolidColorBrush,
    rect: PxRect,
    radius: f32,
    scale: f32,
) {
    for (spread, opacity) in [(7.0, 0.035), (4.0, 0.06), (2.0, 0.12), (1.0, 0.16)] {
        let spread = spread * scale;
        let mut shadow = rect.inset(-spread);
        shadow.top += spread * 0.55;
        shadow.bottom += spread * 0.55;
        unsafe {
            brush.SetColor(&color(0, opacity));
            target.FillRoundedRectangle(&shadow.as_rounded(radius + spread), brush);
        }
    }
    unsafe {
        brush.SetColor(&color(0x191a1e, 1.0));
        target.FillRoundedRectangle(&rect.as_rounded(radius), brush);
        brush.SetColor(&color(0xffffff, 0.36));
        target.DrawRoundedRectangle(&rect.as_rounded(radius), brush, scale, None);
    }
}

/// Two arrows pointing away from the middle, drawn with round ends.
pub fn chevrons(
    target: &ID2D1RenderTarget,
    brush: &ID2D1SolidColorBrush,
    x: f32,
    y: f32,
    scale: f32,
) {
    let style = unsafe {
        target.GetFactory().and_then(|factory| {
            factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    dashCap: D2D1_CAP_STYLE_ROUND,
                    lineJoin: D2D1_LINE_JOIN_ROUND,
                    miterLimit: 1.0,
                    dashStyle: D2D1_DASH_STYLE_SOLID,
                    dashOffset: 0.0,
                },
                None,
            )
        })
    }
    .ok();
    let point = |dx: f32, dy: f32| ellipse(x + dx * scale, y + dy * scale, 0.0).point;
    for side in [-1.0, 1.0] {
        let (tip, back) = (point(side * 13.0, 0.0), (side * 9.0, 4.0));
        for vertical in [-1.0, 1.0] {
            unsafe {
                target.DrawLine(
                    point(back.0, back.1 * vertical),
                    tip,
                    brush,
                    1.6 * scale,
                    style.as_ref(),
                );
            }
        }
    }
}

/// Draws a bitmap into `rect` with rounded corners. `crop` is the part of the
/// bitmap to show, in its own pixels; without it the whole bitmap stretches.
pub fn picture(
    target: &ID2D1RenderTarget,
    bitmap: &ID2D1Bitmap,
    (width, height): (f32, f32),
    rect: PxRect,
    crop: Option<PxRect>,
    radius: f32,
    opacity: f32,
) {
    let source = crop.unwrap_or(PxRect::new(0.0, 0.0, width, height));
    let (sw, sh) = (source.right - source.left, source.bottom - source.top);
    if sw <= 0.0 || sh <= 0.0 {
        return;
    }
    let properties = D2D1_BITMAP_BRUSH_PROPERTIES {
        extendModeX: D2D1_EXTEND_MODE_CLAMP,
        extendModeY: D2D1_EXTEND_MODE_CLAMP,
        interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    };
    let Ok(brush) = (unsafe { target.CreateBitmapBrush(bitmap, Some(&properties), None) }) else {
        return;
    };
    let (x, y) = ((rect.right - rect.left) / sw, (rect.bottom - rect.top) / sh);
    let mut transform = Default::default();
    unsafe {
        brush.GetTransform(&mut transform);
        (transform.M11, transform.M12) = (x, 0.0);
        (transform.M21, transform.M22) = (0.0, y);
        (transform.M31, transform.M32) = (rect.left - source.left * x, rect.top - source.top * y);
        brush.SetTransform(&transform);
        brush.SetOpacity(opacity);
        target.FillRoundedRectangle(&rect.as_rounded(radius), &brush);
    }
}

/// The largest rectangle with the picture's proportions that fits in `area`.
pub fn fit((width, height): (f32, f32), area: PxRect) -> PxRect {
    let (w, h) = (area.right - area.left, area.bottom - area.top);
    let zoom = (w / width).min(h / height);
    // Multiplication can overshoot the limiting axis by a fraction of a pixel.
    let (fw, fh) = ((width * zoom).min(w), (height * zoom).min(h));
    let (x, y) = (area.left + (w - fw) / 2.0, area.top + (h - fh) / 2.0);
    PxRect::new(x, y, x + fw, y + fh)
}

/// The centred part of a picture with the proportions of `area`.
pub fn cover((width, height): (f32, f32), area: PxRect) -> PxRect {
    let ratio = (area.right - area.left) / (area.bottom - area.top).max(1.0);
    let (w, h) = if width / height > ratio {
        (height * ratio, height)
    } else {
        (width, width / ratio)
    };
    let (x, y) = ((width - w) / 2.0, (height - h) / 2.0);
    PxRect::new(x, y, x + w, y + h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_names_keep_the_number_and_extension() {
        assert_eq!(shorten("foto.jpg", 12), "foto.jpg");
        let short = shorten("vacaciones_en_la_playa_0123.jpg", 15);
        assert_eq!(short.chars().count(), 15);
        assert!(short.ends_with("123.jpg"));
    }

    #[test]
    fn measured_names_fit_the_available_pixels() {
        let fonts = crate::ui::status::Fonts::new(1.25).unwrap();
        let file = "Fotografía de montaña y lago al anochecer 0359.png";
        let (label, width) = fit_name(file, &fonts.outline, 152.0).unwrap();
        assert!(width <= 152.0 && label.contains('…') && label.ends_with(".png"));
        assert!(fit_name(file, &fonts.outline, 1.0).is_none());
    }

    #[test]
    fn pictures_fit_inside_or_fill_their_area() {
        let area = PxRect::new(10.0, 20.0, 210.0, 120.0);
        let tall = fit((100.0, 200.0), area);
        assert_eq!((tall.top, tall.bottom), (20.0, 120.0));
        assert_eq!((tall.left, tall.right), (85.0, 135.0));
        let wide = cover((400.0, 100.0), area);
        assert_eq!(
            (wide.left, wide.right, wide.top, wide.bottom),
            (100.0, 300.0, 0.0, 100.0)
        );
        let square = place((40.0, 24.0), 100.0, 5.0, Anchor::Right);
        assert_eq!((square.left, square.right), (60.0, 100.0));
    }
}

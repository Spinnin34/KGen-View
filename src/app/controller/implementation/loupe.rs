//! Magnifier that follows the pointer while its key is held, or until it is
//! turned off from the menu.
use super::*;
use crate::ui::{layout::PxRect, overlay, status::Fonts, theme::rgb};
use aux_render::{AuxKind, AuxRequest, AuxResult, AuxSource};
use windows::Win32::{
    Graphics::Direct2D::{
        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        D2D1_LAYER_PARAMETERS, ID2D1SolidColorBrush,
    },
    UI::WindowsAndMessaging::GetCursorPos,
};

const WIDTH: f32 = 252.0;
const HEIGHT: f32 = 216.0;
const FOOTER: f32 = 30.0;
const RADIUS: f32 = 11.0;

/// The magnified view floats beside the pointer. The source and its projection
/// need not be at the centre, e.g. when inspecting the last pixel of a photo.
#[derive(Debug)]
struct Lens {
    panel: PxRect,
    photo: PxRect,
    source: (f32, f32),
    focus: (f32, f32),
    zoom: f32,
}

impl Lens {
    fn new(
        area: RECT,
        point: POINT,
        destination: D2D_RECT_F,
        view_zoom: f32,
        factor: f32,
        scale: f32,
    ) -> Option<Self> {
        let (x, y) = (point.x as f32, point.y as f32);
        if !(area.left..area.right).contains(&point.x)
            || !(area.top..area.bottom).contains(&point.y)
            || !(destination.left..destination.right).contains(&x)
            || !(destination.top..destination.bottom).contains(&y)
        {
            return None;
        }
        let panel = lens_panel(area, point, scale)?;
        let mut photo = panel.inset(2.0 * scale);
        photo.bottom = panel.bottom - FOOTER * scale;
        let zoom = lens_zoom(view_zoom, factor);
        let source = (
            (x - destination.left) / view_zoom,
            (y - destination.top) / view_zoom,
        );
        // Keep the detail window filled at the edges. Slide the reticle
        // towards the edge being inspected instead of enlarging the canvas.
        let project = |start: f32, end: f32, before: f32, after: f32| {
            let middle = (start + end) / 2.0;
            let (before, after) = (before / view_zoom * zoom, after / view_zoom * zoom);
            let projected = if before + after <= end - start {
                middle + (before - after) / 2.0
            } else {
                middle.clamp(end - after, (start + before).max(end - after))
            };
            projected.clamp(start + 12.0 * scale, end - 12.0 * scale)
        };
        let focus = (
            project(
                photo.left,
                photo.right,
                x - destination.left,
                destination.right - x,
            ),
            project(
                photo.top,
                photo.bottom,
                y - destination.top,
                destination.bottom - y,
            ),
        );
        Some(Self {
            panel,
            photo,
            source,
            focus,
            zoom,
        })
    }

    fn place(&self, l: f32, t: f32, r: f32, b: f32) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.focus.0 + (l - self.source.0) * self.zoom,
            top: self.focus.1 + (t - self.source.1) * self.zoom,
            right: self.focus.0 + (r - self.source.0) * self.zoom,
            bottom: self.focus.1 + (b - self.source.1) * self.zoom,
        }
    }

    /// The decoder and painter use the same offset, including near corners.
    fn sample(&self) -> ((f32, f32), f32) {
        let (w, h) = (
            self.photo.right - self.photo.left,
            self.photo.bottom - self.photo.top,
        );
        let center = (
            self.source.0 + (self.photo.left + w / 2.0 - self.focus.0) / self.zoom,
            self.source.1 + (self.photo.top + h / 2.0 - self.focus.1) / self.zoom,
        );
        (center, w.max(h) / (2.0 * self.zoom))
    }
}

/// Prefer the right of the pointer, then the left. On portrait windows move
/// above or below it. Only shrink the panel when neither axis has room.
fn lens_panel(area: RECT, point: POINT, scale: f32) -> Option<PxRect> {
    let margin = (8.0 * scale).round();
    let gap = (22.0 * scale).round();
    let (x, y) = (point.x as f32, point.y as f32);
    let (l, r) = (area.left as f32 + margin, area.right as f32 - margin);
    let (t, b) = (area.top as f32 + margin, area.bottom as f32 - margin);
    let (mut w, mut h) = (
        (WIDTH * scale).round().min(r - l),
        (HEIGHT * scale).round().min(b - t),
    );
    let (right, left) = (r - x - gap, x - l - gap);
    let (below, above) = (b - y - gap, y - t - gap);
    let horizontal = right.max(left);
    let vertical = below.max(above);
    let sideways = horizontal >= w || (vertical < h && horizontal * h >= vertical * w);
    if sideways {
        w = w.min(horizontal);
    } else {
        h = h.min(vertical);
    }
    if w < 84.0 * scale || h < 76.0 * scale {
        return None;
    }
    let (px, py) = if sideways {
        let px = if right >= w { x + gap } else { x - gap - w };
        (px, (y - h / 2.0).round().clamp(t, b - h))
    } else {
        let py = if below >= h { y + gap } else { y - gap - h };
        ((x - w / 2.0).round().clamp(l, r - w), py)
    };
    Some(PxRect::new(px, py, px + w, py + h))
}

/// The wheel moves between these magnifications.
const STEPS: [f32; 8] = [1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0];
/// From here on the pixel under the pointer gets an outline.
const MARKED_ZOOM: f32 = 10.0;
/// From here on each pixel is large enough to see its edges.
const SHARP_ZOOM: f32 = 4.0;

pub(in crate::app::controller) struct Loupe {
    /// Closes when the key goes up.
    held: bool,
    point: POINT,
    /// The part under the lens at full resolution.
    detail: Option<ImageDocument>,
    bitmap: Option<(ID2D1Bitmap, crate::resources::Reservation)>,
    epoch: u64,
    request: u64,
    waiting: bool,
}

/// Apply each step to native pixels or the current view if already zoomed in.
/// Clamping after multiplication would make several steps identical on large photos.
fn lens_zoom(zoom: f32, factor: f32) -> f32 {
    zoom.max(1.0) * factor
}

/// Image pixels around a point that cover the lens, with a margin to move it.
fn lens_region(
    (x, y): (f32, f32),
    reach: f32,
    (width, height): (u32, u32),
) -> Option<(u32, u32, u32, u32)> {
    let axis = |center: f32, length: u32| {
        let from = (center - reach).floor().clamp(0.0, length as f32) as u32;
        let to = (center + reach).ceil().clamp(0.0, length as f32) as u32;
        (from < to).then_some((from, to))
    };
    let ((left, right), (top, bottom)) = (axis(x, width)?, axis(y, height)?);
    Some((left, top, right, bottom))
}

/// The next magnification up or down, or the last one at either end.
fn next_step(factor: f32, up: bool) -> f32 {
    let found = if up {
        STEPS.iter().copied().find(|step| *step > factor + 0.01)
    } else {
        STEPS
            .iter()
            .rev()
            .copied()
            .find(|step| *step < factor - 0.01)
    };
    found.unwrap_or(if up { STEPS[STEPS.len() - 1] } else { STEPS[0] })
}

/// "4×", or "1,5×" in Spanish.
fn factor_text(factor: f32, language: Language) -> String {
    let text = if factor.fract() == 0.0 {
        format!("{factor:.0}×")
    } else {
        format!("{factor:.1}×")
    };
    match language {
        Language::Spanish => text.replace('.', ","),
        Language::English => text,
    }
}

fn covers(outer: (u32, u32, u32, u32), inner: (u32, u32, u32, u32)) -> bool {
    outer.0 <= inner.0 && outer.1 <= inner.1 && outer.2 >= inner.2 && outer.3 >= inner.3
}

impl AppState {
    pub(super) fn open_loupe(&mut self, held: bool) {
        if self.loupe.is_some()
            || !self.shows_images()
            || self.document.is_none()
            || self.load_started.is_some()
            || self.gallery.open
            || self.compare.is_some()
        {
            return;
        }
        let mut point = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut point);
            let _ = ScreenToClient(self.hwnd, &mut point);
        }
        self.loupe_request += 1;
        self.loupe = Some(Loupe {
            held,
            point,
            detail: None,
            bitmap: None,
            epoch: 0,
            request: self.loupe_request,
            waiting: false,
        });
        self.request_loupe();
        self.invalidate();
    }

    pub(super) fn close_loupe(&mut self) -> bool {
        let closed = self.loupe.take().is_some();
        if closed {
            self.invalidate();
        }
        closed
    }

    pub(super) fn release_loupe(&mut self) {
        if self.loupe.as_ref().is_some_and(|loupe| loupe.held) {
            self.close_loupe();
        }
    }

    pub(super) fn move_loupe(&mut self, point: POINT) {
        if let Some(loupe) = &mut self.loupe {
            loupe.point = point;
            if point.x >= 0 && point.y >= 0 {
                self.request_loupe();
            }
        }
    }

    /// The wheel changes the magnification.
    pub(super) fn loupe_wheel(&mut self, delta: i16) -> bool {
        if self.loupe.is_none() {
            return false;
        }
        self.loupe_factor = next_step(self.loupe_factor, delta > 0);
        self.request_loupe();
        self.invalidate();
        true
    }

    /// Asks for the pixels under the lens unless they are already here. Only one
    /// request waits at a time, so a fast pointer never starves the decoder.
    fn request_loupe(&mut self) {
        // The colors of an open adjustment only exist on screen.
        if !self.adjust_window.0.is_null() {
            return;
        }
        let Some(destination) = self.calculate_view() else {
            return;
        };
        let layout = self.chrome_layout();
        let area = self.image_area();
        let language = self.lang();
        let (Some(document), Some(loupe)) = (&self.document, &mut self.loupe) else {
            return;
        };
        let Some(lens) = Lens::new(
            area,
            loupe.point,
            destination,
            self.zoom,
            self.loupe_factor,
            layout.scale,
        ) else {
            return;
        };
        let size = document.view_dimensions();
        let (center, reach) = lens.sample();
        let Some(needed) = lens_region(center, reach, size) else {
            return;
        };
        let ready = loupe.detail.as_ref().is_some_and(|detail| {
            detail.id == document.id
                && detail.revision == document.revision
                && covers(detail.rendered_region, needed)
        });
        if ready || loupe.waiting {
            return;
        }
        let Some(region) = lens_region(center, reach * 2.0, size) else {
            return;
        };
        let mut request = DecodeRequest::preview((region.2 - region.0, region.3 - region.1));
        request.region = Some(region);
        request.page = self.requested_page;
        loupe.waiting = true;
        let work = AuxRequest {
            kind: AuxKind::Loupe,
            id: loupe.request,
            source: AuxSource::Document(Box::new(document.clone())),
            request,
        };
        self.aux.submit(work, self.hwnd, language);
    }

    pub(super) fn accept_loupe(&mut self, payload: AuxResult) {
        let Some(loupe) = self
            .loupe
            .as_mut()
            .filter(|loupe| loupe.request == payload.id)
        else {
            return;
        };
        loupe.waiting = false;
        match payload.result {
            Ok(document) => {
                loupe.detail = Some(document);
                loupe.bitmap = None;
                // The pointer may already be somewhere else.
                self.request_loupe();
            }
            // The enlarged preview stays in the lens.
            Err(error) => eprintln!("KGen View could not decode the magnified area: {error}"),
        }
        self.invalidate();
    }

    pub(super) fn draw_loupe(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        destination: D2D_RECT_F,
        scale: f32,
    ) {
        let Some(point) = self.loupe.as_ref().map(|loupe| loupe.point) else {
            return;
        };
        let Some(lens) = Lens::new(
            self.image_area(),
            point,
            destination,
            self.zoom,
            self.loupe_factor,
            scale,
        ) else {
            return;
        };
        let palette = Palette::for_dark(self.settings.is_dark());
        let label = factor_text(self.loupe_factor, self.lang());
        let fonts = self.chrome.fonts(scale);
        let (Some(document), Some(loupe)) = (&self.document, &mut self.loupe) else {
            return;
        };
        if loupe.epoch != self.target_epoch {
            loupe.epoch = self.target_epoch;
            loupe.bitmap = None;
        }
        let detail = loupe
            .detail
            .as_ref()
            .filter(|detail| detail.id == document.id && detail.revision == document.revision);
        if loupe.bitmap.is_none()
            && let Some(detail) = detail
        {
            loupe.bitmap = gallery::upload(target, detail.current_frame());
        }
        let (center, reach) = lens.sample();
        let sharp = loupe.bitmap.as_ref().zip(detail).filter(|(_, detail)| {
            lens_region(center, reach, document.view_dimensions())
                .is_some_and(|region| covers(detail.rendered_region, region))
        });
        let interpolation = if lens.zoom >= SHARP_ZOOM {
            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        } else {
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR
        };
        let drawn = (|| unsafe {
            let frame = lens.photo.as_rounded((RADIUS - 2.0) * scale);
            let mask = target
                .GetFactory()?
                .CreateRoundedRectangleGeometry(&frame)?;
            let brush = target.CreateSolidColorBrush(&palette.canvas, None)?;
            let layer = target.CreateLayer(None)?;
            overlay::panel(target, &brush, lens.panel, RADIUS * scale, scale);
            brush.SetColor(&palette.canvas);
            target.FillRoundedRectangle(&frame, &brush);
            let mut parameters = D2D1_LAYER_PARAMETERS {
                contentBounds: lens.photo.as_d2d(),
                geometricMask: std::mem::ManuallyDrop::new(Some(mask.into())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                opacity: 1.0,
                ..Default::default()
            };
            (parameters.maskTransform.M11, parameters.maskTransform.M22) = (1.0, 1.0);
            target.PushLayer(&parameters, &layer);
            // Replace the preview as a whole. Drawing both would apply alpha
            // twice to translucent pixels and leave a seam during movement.
            if let Some(((bitmap, _), detail)) = sharp {
                let (l, t, r, b) = detail.rendered_region;
                let region = lens.place(l as f32, t as f32, r as f32, b as f32);
                target.DrawBitmap(bitmap, Some(&region), 1.0, interpolation, None);
            } else {
                let (l, t, r, b) = document.rendered_region;
                let frame = document.current_frame();
                let sx = (r - l) as f32 / frame.width as f32;
                let sy = (b - t) as f32 / frame.height as f32;
                for tile in &self.bitmaps {
                    let x = l as f32 + tile.left as f32 * sx;
                    let y = t as f32 + tile.top as f32 * sy;
                    let region = lens.place(
                        x,
                        y,
                        x + tile.width as f32 * sx,
                        y + tile.height as f32 * sy,
                    );
                    target.DrawBitmap(&tile.bitmap, Some(&region), 1.0, interpolation, None);
                }
            }
            // Clip the pixel outline too. At large zoom a pixel can exceed the lens.
            lens.draw_focus(target, &brush, scale);
            target.PopLayer();
            std::mem::ManuallyDrop::drop(&mut parameters.geometricMask);
            if let Some(fonts) = &fonts {
                lens.draw_footer(target, &brush, fonts, &label);
            }
            windows::core::Result::Ok(())
        })();
        if let Err(error) = drawn {
            eprintln!("KGen View could not draw the magnifier: {error}");
        }
    }
}

impl Lens {
    fn draw_focus(&self, target: &ID2D1HwndRenderTarget, brush: &ID2D1SolidColorBrush, scale: f32) {
        // Centre hairlines on physical pixels, including at fractional DPI.
        let (x, y) = (self.focus.0.floor() + 0.5, self.focus.1.floor() + 0.5);
        let (px, py) = (self.source.0.floor(), self.source.1.floor());
        let pixel = self.place(px, py, px + 1.0, py + 1.0);
        let point = |dx: f32, dy: f32| overlay::ellipse(x + dx * scale, y + dy * scale, 0.0).point;
        for (color, weight) in [(overlay::color(0, 0.65), 3.0), (overlay::WHITE, 1.0)] {
            unsafe {
                brush.SetColor(&color);
                if self.zoom >= MARKED_ZOOM {
                    target.DrawRectangle(&pixel, brush, weight * scale, None);
                } else {
                    for side in [-1.0, 1.0] {
                        let (a, b) = (side * 4.0, side * 10.0);
                        target.DrawLine(point(a, 0.0), point(b, 0.0), brush, weight * scale, None);
                        target.DrawLine(point(0.0, a), point(0.0, b), brush, weight * scale, None);
                    }
                }
            }
        }
    }

    fn draw_footer(
        &self,
        target: &ID2D1HwndRenderTarget,
        brush: &ID2D1SolidColorBrush,
        fonts: &Fonts,
        label: &str,
    ) {
        let scale = fonts.scale;
        let bar = PxRect::new(
            self.panel.left,
            self.photo.bottom,
            self.panel.right,
            self.panel.bottom,
        );
        let x = bar.left + 17.0 * scale;
        let y = (bar.top + bar.bottom) / 2.0 - scale;
        let glass = overlay::ellipse(x, y, 4.5 * scale);
        let tip = overlay::ellipse(x + 7.0 * scale, y + 7.0 * scale, 0.0).point;
        let base = overlay::ellipse(x + 3.0 * scale, y + 3.0 * scale, 0.0).point;
        unsafe {
            brush.SetColor(&Palette::for_dark(true).accent);
            target.DrawEllipse(&glass, brush, 1.6 * scale, None);
            target.DrawLine(base, tip, brush, 2.0 * scale, None);
            brush.SetColor(&overlay::WHITE);
        }
        let factor = PxRect {
            left: x + 10.0 * scale,
            right: x + 42.0 * scale,
            ..bar
        };
        overlay::text(target, brush, &fonts.label, label, factor);
        let coordinates = format!(
            "X  {}     Y  {}",
            self.source.0 as u32, self.source.1 as u32
        );
        let width = overlay::text_width(&fonts.outline, &coordinates);
        let left = bar.right - width - 13.0 * scale;
        if left > factor.right + 8.0 * scale {
            unsafe { brush.SetColor(&rgb(0xc8c9ce)) };
            overlay::text(
                target,
                brush,
                &fonts.outline,
                &coordinates,
                PxRect { left, ..bar },
            );
        }
    }
}

#[test]
fn loupe_fits_beside_the_pointer_on_landscape_and_portrait_windows() {
    for (width, height, scale) in [
        (1000, 600, 1.0),
        (340, 620, 1.5),
        (680, 460, 2.0),
        (360, 290, 1.0),
    ] {
        let area = RECT {
            left: 0,
            top: 56,
            right: width,
            bottom: 56 + height,
        };
        for x in [0, width / 2, width - 1] {
            for y in [area.top, area.top + height / 2, area.bottom - 1] {
                let point = POINT { x, y };
                let panel = lens_panel(area, point, scale).unwrap();
                assert!(!panel.contains(point));
                assert!(panel.left >= 0.0 && panel.right <= width as f32);
                assert!(panel.top >= area.top as f32 && panel.bottom <= area.bottom as f32);
            }
        }
    }
    assert!(lens_panel(RECT::default(), POINT::default(), 1.0).is_none());
}

#[test]
fn loupe_samples_the_shifted_detail_and_maps_the_reticle_to_the_original_pixel() {
    let area = RECT {
        left: 0,
        top: 50,
        right: 900,
        bottom: 650,
    };
    let image = D2D_RECT_F {
        left: 50.0,
        top: 50.0,
        right: 850.0,
        bottom: 650.0,
    };
    let layout = |x, y| Lens::new(area, POINT { x, y }, image, 0.5, 3.0, 1.0);
    assert!(layout(49, 50).is_none());
    assert!(layout(850, 50).is_none());
    for (x, y) in [(50, 50), (849, 649), (451, 310)] {
        let lens = layout(x, y).unwrap();
        let (u, v) = ((x - 50) as f32 * 2.0, (y - 50) as f32 * 2.0);
        let pixel = lens.place(u, v, u + 1.0, v + 1.0);
        assert_eq!((pixel.left, pixel.top), lens.focus);
        assert!(pixel.left >= lens.photo.left && pixel.right <= lens.photo.right);
        assert!(pixel.top >= lens.photo.top && pixel.bottom <= lens.photo.bottom);
        let (center, reach) = lens.sample();
        let (l, t, r, b) = lens_region(center, reach, (1600, 1200)).unwrap();
        let decoded = lens.place(l as f32, t as f32, r as f32, b as f32);
        assert!(l == 0 || decoded.left <= lens.photo.left);
        assert!(t == 0 || decoded.top <= lens.photo.top);
        assert!(r == 1600 || decoded.right >= lens.photo.right);
        assert!(b == 1200 || decoded.bottom >= lens.photo.bottom);
    }
}

#[test]
fn lens_shows_real_pixels_and_stays_inside_the_image() {
    assert_eq!(lens_zoom(0.1, 3.0), 3.0);
    assert_eq!(lens_zoom(1.0, 3.0), 3.0);
    assert_eq!(lens_zoom(2.0, 3.0), 6.0);
    for pair in STEPS.windows(2) {
        assert!(lens_zoom(0.01, pair[0]) < lens_zoom(0.01, pair[1]));
    }
    assert_eq!((next_step(3.0, true), next_step(3.0, false)), (4.0, 2.0));
    assert_eq!((next_step(16.0, true), next_step(1.5, false)), (16.0, 1.5));
    // Older values between two steps go to the nearest one in that direction.
    assert_eq!(next_step(4.6875, false), 4.0);
    assert_eq!(factor_text(1.5, Language::Spanish), "1,5×");
    assert_eq!(factor_text(4.0, Language::English), "4×");
    let region = lens_region((10.0, 50.0), 40.0, (100, 60));
    assert_eq!(region, Some((0, 10, 50, 60)));
    assert_eq!(lens_region((-60.0, 10.0), 40.0, (100, 60)), None);
    assert!(covers((0, 0, 50, 50), (10, 0, 50, 20)));
    assert!(!covers((0, 0, 50, 50), (10, 0, 51, 20)));
}

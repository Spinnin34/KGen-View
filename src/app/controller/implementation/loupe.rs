//! Magnifier that follows the pointer while its key is held, or until it is
//! turned off from the menu.
use super::*;
use crate::ui::overlay;
use aux_render::{AuxKind, AuxRequest, AuxResult, AuxSource};
use windows::Win32::{
    Graphics::Direct2D::{
        D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
        D2D1_ELLIPSE, D2D1_LAYER_PARAMETERS,
    },
    UI::WindowsAndMessaging::GetCursorPos,
};

const RADIUS: f32 = 130.0;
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

/// Magnification on screen. Large photos show at least their real pixels.
fn lens_zoom(zoom: f32, factor: f32) -> f32 {
    (zoom * factor).max(1.0).max(zoom)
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
            self.request_loupe();
            self.invalidate();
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
        let zoom = lens_zoom(self.zoom, self.loupe_factor);
        let scale = self.chrome_layout().scale;
        let language = self.lang();
        let (Some(document), Some(loupe)) = (&self.document, &mut self.loupe) else {
            return;
        };
        let size = document.view_dimensions();
        let center = (
            (loupe.point.x as f32 - destination.left) / self.zoom,
            (loupe.point.y as f32 - destination.top) / self.zoom,
        );
        let reach = RADIUS * scale / zoom;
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
        let zoom = lens_zoom(self.zoom, self.loupe_factor);
        let area = self.image_area();
        let palette = Palette::for_dark(self.settings.is_dark());
        let label = factor_text(self.loupe_factor, self.lang());
        let fonts = self.chrome.fonts(scale);
        let (Some(document), Some(loupe)) = (&self.document, &mut self.loupe) else {
            return;
        };
        let point = loupe.point;
        if !(area.left..area.right).contains(&point.x)
            || !(area.top..area.bottom).contains(&point.y)
        {
            return;
        }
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
        let (px, py) = (point.x as f32, point.y as f32);
        let center = (
            (px - destination.left) / self.zoom,
            (py - destination.top) / self.zoom,
        );
        // From image pixels to the magnified place on screen.
        let place = |l: f32, t: f32, r: f32, b: f32| D2D_RECT_F {
            left: px + (l - center.0) * zoom,
            top: py + (t - center.1) * zoom,
            right: px + (r - center.0) * zoom,
            bottom: py + (b - center.1) * zoom,
        };
        let mut lens = D2D1_ELLIPSE {
            radiusX: RADIUS * scale,
            radiusY: RADIUS * scale,
            ..Default::default()
        };
        (lens.point.X, lens.point.Y) = (px, py);
        let interpolation = if zoom >= SHARP_ZOOM {
            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        } else {
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR
        };
        let frame = document.current_frame();
        let (l, t, r, b) = document.rendered_region;
        let sx = (r - l) as f32 / frame.width as f32;
        let sy = (b - t) as f32 / frame.height as f32;
        let radius = lens.radiusX;
        overlay::round_shadow(target, px, py, radius, 1.5 * scale);
        let drawn = (|| unsafe {
            let mask = target.GetFactory()?.CreateEllipseGeometry(&lens)?;
            let brush = target.CreateSolidColorBrush(&palette.canvas, None)?;
            target.FillEllipse(&lens, &brush);
            let layer = target.CreateLayer(None)?;
            let mut parameters = D2D1_LAYER_PARAMETERS {
                contentBounds: place_bounds(&lens),
                geometricMask: std::mem::ManuallyDrop::new(Some(mask.into())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                opacity: 1.0,
                ..Default::default()
            };
            // The identity matrix.
            (parameters.maskTransform.M11, parameters.maskTransform.M22) = (1.0, 1.0);
            target.PushLayer(&parameters, &layer);
            for tile in &self.bitmaps {
                let (x, y) = (
                    l as f32 + tile.left as f32 * sx,
                    t as f32 + tile.top as f32 * sy,
                );
                let region = place(
                    x,
                    y,
                    x + tile.width as f32 * sx,
                    y + tile.height as f32 * sy,
                );
                target.DrawBitmap(&tile.bitmap, Some(&region), 1.0, interpolation, None);
            }
            if let (Some((bitmap, _)), Some(detail)) = (&loupe.bitmap, detail) {
                let (l, t, r, b) = detail.rendered_region;
                let region = place(l as f32, t as f32, r as f32, b as f32);
                target.DrawBitmap(bitmap, Some(&region), 1.0, interpolation, None);
            }
            target.PopLayer();
            std::mem::ManuallyDrop::drop(&mut parameters.geometricMask);
            if zoom >= MARKED_ZOOM {
                let (x, y) = (center.0.floor(), center.1.floor());
                let pixel = place(x, y, x + 1.0, y + 1.0);
                brush.SetColor(&overlay::color(0, 0.55));
                target.DrawRectangle(&pixel, &brush, 3.0 * scale, None);
                brush.SetColor(&overlay::WHITE);
                target.DrawRectangle(&pixel, &brush, scale, None);
            }
            // A white rim with a dark edge reads over dark and light pictures.
            brush.SetColor(&overlay::color(0, 0.35));
            let outer = overlay::ellipse(px, py, radius + 1.5 * scale);
            target.DrawEllipse(&outer, &brush, scale, None);
            brush.SetColor(&overlay::color(0xffffff, 0.95));
            target.DrawEllipse(&lens, &brush, 2.0 * scale, None);
            windows::core::Result::Ok(())
        })();
        if let Err(error) = drawn {
            eprintln!("KGen View could not draw the magnifier: {error}");
        }
        // The magnification under the lens, or above it near the bottom.
        if let Some(fonts) = fonts {
            let size = overlay::pill_size(&fonts.value, &label, scale);
            let gap = 10.0 * scale;
            let below = py + radius + gap;
            let top = if below + size.1 > area.bottom as f32 {
                py - radius - gap - size.1
            } else {
                below
            };
            let rect = overlay::place(size, px, top, overlay::Anchor::Center);
            overlay::pill(target, &fonts.value, &label, rect);
        }
    }
}

fn place_bounds(lens: &D2D1_ELLIPSE) -> D2D_RECT_F {
    D2D_RECT_F {
        left: lens.point.X - lens.radiusX,
        top: lens.point.Y - lens.radiusY,
        right: lens.point.X + lens.radiusX,
        bottom: lens.point.Y + lens.radiusY,
    }
}

#[test]
fn lens_shows_real_pixels_and_stays_inside_the_image() {
    assert_eq!(lens_zoom(0.1, 3.0), 1.0);
    assert_eq!(lens_zoom(1.0, 3.0), 3.0);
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

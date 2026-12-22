//! Two images at once, side by side or behind a sliding curtain. The open
//! image leads: the other one follows its zoom and position.
use super::view::visible_region;
use super::*;
use crate::ui::{
    layout::PxRect,
    overlay::{self, Anchor},
};
use aux_render::{AuxKind, AuxRequest, AuxResult, AuxSource};
use windows::Win32::{
    Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED, UI::Input::KeyboardAndMouse::GetCapture,
};

const GAP: i32 = 4;
type Region = (u32, u32, u32, u32);

pub(in crate::app::controller) struct Compare {
    /// Position in the list that navigation uses, unless it is a loose file.
    index: Option<usize>,
    name: String,
    document: Option<ImageDocument>,
    failed: bool,
    bitmap: Option<(ID2D1Bitmap, crate::resources::Reservation)>,
    epoch: u64,
    /// Part of the width that the open image takes in front of the curtain.
    split: f32,
    drag: Option<POINT>,
    request: u64,
    view: Option<(Region, (u32, u32))>,
}

/// The two halves of the image area.
fn halves(area: RECT) -> (RECT, RECT) {
    let middle = (area.left + area.right) / 2;
    (
        RECT {
            right: (middle - GAP / 2).max(area.left + 1),
            ..area
        },
        RECT {
            left: (middle + GAP / 2).min(area.right - 1),
            ..area
        },
    )
}

/// Fits the second image in the place of the first one. Images with the same
/// proportions overlap exactly, whatever their resolution.
fn companion(first: D2D_RECT_F, (width, height): (u32, u32), shift: f32) -> (D2D_RECT_F, f32) {
    let (w, h) = (first.right - first.left, first.bottom - first.top);
    let zoom = (w / width as f32).min(h / height as f32).max(1e-6);
    let (cx, cy) = (
        (first.left + first.right) / 2.0 + shift,
        (first.top + first.bottom) / 2.0,
    );
    let (w, h) = (width as f32 * zoom / 2.0, height as f32 * zoom / 2.0);
    (
        D2D_RECT_F {
            left: cx - w,
            top: cy - h,
            right: cx + w,
            bottom: cy + h,
        },
        zoom,
    )
}

/// The next position in a circular list without stopping at the open image.
fn step(from: usize, offset: isize, count: usize, skip: Option<usize>) -> Option<usize> {
    (1..=count as isize)
        .map(|distance| (from as isize + offset * distance).rem_euclid(count as isize) as usize)
        .find(|index| Some(*index) != skip)
}

fn contains(area: RECT, point: POINT) -> bool {
    (area.left..area.right).contains(&point.x) && (area.top..area.bottom).contains(&point.y)
}

impl AppState {
    /// The areas of both images, or nothing without a comparison side by side.
    fn compare_halves(&self) -> Option<(RECT, RECT)> {
        (self.compare.is_some() && !self.compare_curtain).then(|| halves(self.whole_image_area()))
    }

    pub(super) fn image_area(&self) -> RECT {
        self.compare_halves()
            .map_or_else(|| self.whole_image_area(), |(first, _)| first)
    }

    pub(super) fn toggle_compare(&mut self) {
        if self.close_compare() || self.document.is_none() || self.load_started.is_some() {
            return;
        }
        let current = self.nav_index();
        if let Some(index) = step(current.unwrap_or(0), 1, self.nav_len(), current) {
            self.compare_with_index(index);
        } else {
            self.update_status(Some(self.lang().pick(
                "No hay otra imagen en la carpeta. Usa Ver → Comparar → Elegir otra imagen.",
                "There is no other image in the folder. Use View → Compare → Choose another image.",
            )));
        }
    }

    pub(super) fn compare_with_file(&mut self) {
        if self.document.is_none() || !self.shows_images() {
            return;
        }
        if let Some(path) = self.choose_file(true) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            self.start_compare(None, name.into_owned(), path.clone());
        }
    }

    fn compare_with_index(&mut self, index: usize) {
        if let Some(path) = self.nav_path(index) {
            self.start_compare(Some(index), self.nav_name(index), path);
        }
    }

    fn start_compare(&mut self, index: Option<usize>, name: String, path: PathBuf) {
        if self.document.is_none() || !self.shows_images() {
            return;
        }
        self.close_gallery();
        self.leave_picker();
        self.close_loupe();
        let split = self.compare.as_ref().map_or(0.5, |compare| compare.split);
        self.compare_request += 1;
        self.compare = Some(Compare {
            index,
            name,
            document: None,
            failed: false,
            bitmap: None,
            epoch: 0,
            split,
            drag: None,
            request: self.compare_request,
            view: None,
        });
        let archive_member = self
            .active_archive
            .and_then(|index| self.archive_sessions.get(index))
            .and_then(|archive| archive.member_ref(&path));
        let area = self.image_area();
        let language = self.lang();
        self.aux.submit(
            AuxRequest {
                kind: AuxKind::Compare,
                id: self.compare_request,
                source: AuxSource::File {
                    path,
                    archive_member,
                },
                request: DecodeRequest::preview((
                    (area.right - area.left).max(1) as u32,
                    (area.bottom - area.top).max(1) as u32,
                )),
            },
            self.hwnd,
            language,
        );
        self.schedule_view();
        self.update_status(Some(language.pick(
            "Flechas: otra imagen · V: cortina o en paralelo · Rueda: zoom · Esc: terminar",
            "Arrows: another image · V: curtain or side by side · Wheel: zoom · Esc: finish",
        )));
    }

    pub(super) fn close_compare(&mut self) -> bool {
        let closed = self.compare.take().is_some();
        if closed {
            self.schedule_view();
            self.update_status(None);
        }
        closed
    }

    pub(super) fn toggle_curtain(&mut self) {
        self.compare_curtain = !self.compare_curtain;
        if self.compare.is_some() {
            self.schedule_view();
        } else {
            self.toggle_compare();
        }
        self.invalidate();
    }

    pub(super) fn compare_key(&mut self, key: u32, ctrl: bool) -> bool {
        let Some(compare) = &self.compare else {
            return false;
        };
        let offset = match key {
            _ if ctrl => return false,
            k if k == VK_LEFT.0 as u32 => -1,
            k if k == VK_RIGHT.0 as u32 => 1,
            k if k == VK_ESCAPE.0 as u32 => return self.close_compare(),
            _ => return false,
        };
        let current = self.nav_index();
        let from = compare.index.or(current).unwrap_or(0);
        if let Some(index) = step(from, offset, self.nav_len(), current) {
            self.compare_with_index(index);
        }
        true
    }

    /// The wheel zooms at the same place of both images.
    pub(super) fn compare_wheel(&mut self, delta: i16, mut point: POINT) -> bool {
        if self.compare.is_none() {
            return false;
        }
        if let Some((first, second)) = self.compare_halves()
            && point.x >= second.left
        {
            point.x -= second.left - first.left;
        }
        self.change_zoom_at(if delta > 0 { 1.15 } else { 1.0 / 1.15 }, Some(point));
        true
    }

    pub(super) fn compare_press(&mut self, point: POINT, double: bool) -> bool {
        let area = self.whole_image_area();
        let Some(compare) = self.compare.as_mut().filter(|_| contains(area, point)) else {
            return false;
        };
        if double {
            self.set_zoom(ZoomMode::Fit);
            return true;
        }
        compare.drag = Some(point);
        unsafe { SetCapture(self.hwnd) };
        self.compare_drag(point)
    }

    /// Moves the curtain, or both images when they are side by side.
    pub(super) fn compare_drag(&mut self, point: POINT) -> bool {
        let area = self.whole_image_area();
        let Some(compare) = &mut self.compare else {
            return false;
        };
        let Some(previous) = compare.drag else {
            return false;
        };
        compare.drag = Some(point);
        if self.compare_curtain {
            let width = (area.right - area.left).max(1) as f32;
            compare.split = ((point.x - area.left) as f32 / width).clamp(0.0, 1.0);
        } else if previous != point {
            self.zoom_mode = ZoomMode::Custom;
            self.center.0 -= (point.x - previous.x) as f32 / self.zoom;
            self.center.1 -= (point.y - previous.y) as f32 / self.zoom;
            self.schedule_view();
        }
        self.invalidate();
        true
    }

    pub(super) fn compare_release(&mut self) -> bool {
        let dragging = self
            .compare
            .as_mut()
            .is_some_and(|compare| compare.drag.take().is_some());
        if dragging && unsafe { GetCapture() } == self.hwnd {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
        dragging
    }

    /// Asks for the visible part of the second image at the current zoom.
    pub(super) fn request_compare_view(&mut self) {
        let Some(destination) = self.calculate_view() else {
            return;
        };
        let (area, shift) = self.compare_place();
        let language = self.lang();
        let Some(compare) = &mut self.compare else {
            return;
        };
        let Some(document) = &compare.document else {
            return;
        };
        let size = document.view_dimensions();
        let (rect, zoom) = companion(destination, size, shift);
        let view = visible_region(area, rect, zoom, size);
        if compare.view == Some(view) {
            return;
        }
        compare.view = Some(view);
        let mut request = DecodeRequest::preview(view.1);
        request.region = Some(view.0);
        self.compare_request += 1;
        compare.request = self.compare_request;
        let work = AuxRequest {
            kind: AuxKind::Compare,
            id: self.compare_request,
            source: AuxSource::Document(Box::new(document.clone())),
            request,
        };
        self.aux.submit(work, self.hwnd, language);
    }

    /// Area of the second image and its distance to the first one.
    fn compare_place(&self) -> (RECT, f32) {
        match self.compare_halves() {
            Some((first, second)) => (second, (second.left - first.left) as f32),
            None => (self.whole_image_area(), 0.0),
        }
    }

    pub(super) fn accept_compare(&mut self, payload: AuxResult) {
        let Some(compare) = self
            .compare
            .as_mut()
            .filter(|compare| compare.request == payload.id)
        else {
            return;
        };
        match payload.result {
            Ok(document) => {
                compare.document = Some(document);
                compare.bitmap = None;
                self.request_compare_view();
            }
            Err(error) => {
                eprintln!("KGen View could not decode the compared image: {error}");
                compare.failed = true;
            }
        }
        self.invalidate();
    }

    /// Part of the window for the open image while comparing.
    pub(super) fn compare_clip(&self) -> Option<D2D_RECT_F> {
        let compare = self.compare.as_ref()?;
        let mut area = self.image_area();
        if self.compare_curtain {
            area.right = area.left + ((area.right - area.left) as f32 * compare.split) as i32;
        }
        Some(rect_f(area))
    }

    pub(super) fn draw_compare(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        destination: D2D_RECT_F,
        scale: f32,
    ) {
        let (mut area, shift) = self.compare_place();
        let whole = self.whole_image_area();
        let (epoch, curtain) = (self.target_epoch, self.compare_curtain);
        let Some(compare) = &mut self.compare else {
            return;
        };
        if curtain {
            area.left += ((area.right - area.left) as f32 * compare.split) as i32;
        }
        if compare.epoch != epoch {
            compare.epoch = epoch;
            compare.bitmap = None;
        }
        if let Some(document) = &compare.document {
            if compare.bitmap.is_none() {
                compare.bitmap = gallery::upload(target, document.current_frame());
            }
            if let Some((bitmap, _)) = &compare.bitmap {
                let (rect, zoom) = companion(destination, document.view_dimensions(), shift);
                let (l, t, r, b) = document.rendered_region;
                let region = D2D_RECT_F {
                    left: rect.left + l as f32 * zoom,
                    top: rect.top + t as f32 * zoom,
                    right: rect.left + r as f32 * zoom,
                    bottom: rect.top + b as f32 * zoom,
                };
                unsafe {
                    target.PushAxisAlignedClip(&rect_f(area), D2D1_ANTIALIAS_MODE_ALIASED);
                    target.DrawBitmap(
                        bitmap,
                        Some(&region),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                    target.PopAxisAlignedClip();
                }
            }
        }
        let failed = compare.failed;
        let mut second = compare.name.clone();
        let (top, bottom) = (whole.top as f32, whole.bottom as f32);
        let half = GAP as f32 / 2.0;
        let edge = if curtain {
            area.left as f32
        } else {
            (whole.left + whole.right) as f32 / 2.0
        };
        if curtain {
            self.draw_curtain(target, scale, edge, (top, bottom));
        } else {
            let chrome = Palette::for_dark(self.settings.is_dark()).chrome;
            self.fill(
                target,
                PxRect::new(edge - half, top, edge + half, bottom),
                chrome,
            );
        }
        if failed {
            second.push_str(
                self.lang()
                    .pick(": no se puede abrir", ": cannot be opened"),
            );
        }
        let first = self
            .nav_index()
            .map(|index| self.nav_name(index))
            .unwrap_or_default();
        // Each name sits in the top corner of its own picture.
        let margin = 12.0 * scale;
        let (left, right) = (whole.left as f32 + margin, whole.right as f32 - margin);
        let label = top + margin;
        if curtain {
            let (inner_left, inner_right) = (edge - margin, edge + margin);
            self.draw_name(
                target,
                scale,
                &first,
                label,
                Anchor::Left,
                (left, inner_left),
            );
            self.draw_name(
                target,
                scale,
                &second,
                label,
                Anchor::Right,
                (inner_right, right),
            );
        } else {
            let (inner_left, inner_right) = (edge - half - margin, edge + half + margin);
            self.draw_name(
                target,
                scale,
                &first,
                label,
                Anchor::Left,
                (left, inner_left),
            );
            self.draw_name(
                target,
                scale,
                &second,
                label,
                Anchor::Left,
                (inner_right, right),
            );
        }
    }

    /// A thin white line with a round grip in the middle, like the
    /// before-and-after sliders of photo editors.
    fn draw_curtain(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        scale: f32,
        x: f32,
        (top, bottom): (f32, f32),
    ) {
        let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&overlay::color(0, 0.3), None) })
        else {
            return;
        };
        let line = (2.0 * scale).round().max(2.0) / 2.0;
        let shade = line + scale.max(1.0);
        unsafe {
            // The faint edge keeps the line visible over white pictures.
            target.FillRectangle(
                &PxRect::new(x - shade, top, x + shade, bottom).as_d2d(),
                &brush,
            );
            brush.SetColor(&overlay::WHITE);
            target.FillRectangle(
                &PxRect::new(x - line, top, x + line, bottom).as_d2d(),
                &brush,
            );
        }
        let (y, radius) = ((top + bottom) / 2.0, 19.0 * scale);
        overlay::round_shadow(target, x, y, radius, scale);
        unsafe {
            target.FillEllipse(&overlay::ellipse(x, y, radius), &brush);
            brush.SetColor(&overlay::color(0x2b2b2e, 1.0));
        }
        overlay::chevrons(target, &brush, x, y, scale);
    }

    /// A file name on glass, anchored at one end of `bounds` and shortened to fit.
    fn draw_name(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        scale: f32,
        text: &str,
        top: f32,
        anchor: Anchor,
        (start, end): (f32, f32),
    ) {
        let room = end - start;
        let Some(fonts) = self.chrome.fonts(scale) else {
            return;
        };
        if text.is_empty() || room < 56.0 * scale {
            return;
        }
        let mut value = text.to_owned();
        let mut size = overlay::pill_size(&fonts.value, &value, scale);
        let mut limit = value.chars().count();
        while size.0 > room && limit > 7 {
            limit -= 2;
            value = gallery::shorten(text, limit);
            size = overlay::pill_size(&fonts.value, &value, scale);
        }
        if size.0 > room {
            return;
        }
        let x = if anchor == Anchor::Right { end } else { start };
        overlay::pill(
            target,
            &fonts.value,
            &value,
            overlay::place(size, x, top, anchor),
        );
    }
}

pub(super) fn rect_f(rect: RECT) -> D2D_RECT_F {
    D2D_RECT_F {
        left: rect.left as f32,
        top: rect.top as f32,
        right: rect.right as f32,
        bottom: rect.bottom as f32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_of_an_image_overlap_at_any_resolution() {
        let first = D2D_RECT_F {
            left: -100.0,
            top: 20.0,
            right: 700.0,
            bottom: 620.0,
        };
        let (rect, zoom) = companion(first, (1600, 1200), 50.0);
        assert_eq!((rect.left, rect.right), (-50.0, 750.0));
        assert_eq!((rect.top, rect.bottom, zoom), (20.0, 620.0, 0.5));
        let (tall, _) = companion(first, (300, 600), 0.0);
        assert_eq!((tall.left, tall.right), (150.0, 450.0));
    }

    #[test]
    fn halves_do_not_touch_and_navigation_skips_the_open_image() {
        let (left, right) = halves(RECT {
            left: 0,
            top: 50,
            right: 801,
            bottom: 650,
        });
        assert_eq!(left.right + GAP, right.left);
        assert_eq!(step(2, 1, 4, Some(3)), Some(0));
        assert_eq!(step(0, -1, 4, Some(3)), Some(2));
        assert_eq!(step(0, 1, 1, Some(0)), None);
        assert_eq!(step(0, 1, 0, None), None);
    }
}

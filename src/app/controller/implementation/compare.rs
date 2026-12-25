//! Two images at once, side by side or behind a sliding curtain. The open
//! image leads: the other one follows its zoom and position.
use super::view::visible_region;
use super::*;
use crate::ui::{
    layout::PxRect,
    overlay,
    status::Fonts,
    theme::{MenuPalette, rgb},
};
use aux_render::{AuxKind, AuxRequest, AuxResult, AuxSource};
use windows::Win32::{
    Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED, UI::Input::KeyboardAndMouse::GetCapture,
};

const GAP: i32 = 4;
type Region = (u32, u32, u32, u32);

/// Keep both names outside the photos, even at the ends of the slider.
pub(super) fn legend_height(area: PxRect, scale: f32) -> f32 {
    if area.bottom - area.top >= 136.0 * scale {
        (38.0 * scale).round()
    } else {
        0.0
    }
}

fn split_x(area: RECT, fraction: f32) -> i32 {
    area.left + ((area.right - area.left) as f32 * fraction).round() as i32
}

fn grip(area: RECT, edge: f32, scale: f32) -> Option<PxRect> {
    let (width, height) = (
        (area.right - area.left) as f32,
        (area.bottom - area.top) as f32,
    );
    if width < 60.0 * scale || height < 42.0 * scale {
        return None;
    }
    let margin = 30.0 * scale;
    let x = edge.clamp(area.left as f32 + margin, area.right as f32 - margin);
    let top = area.bottom as f32 - 40.0 * scale;
    Some(overlay::place(
        (48.0 * scale, 26.0 * scale),
        x,
        top,
        overlay::Anchor::Center,
    ))
}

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
    drag: Option<Drag>,
    request: u64,
    view: Option<(Region, (u32, u32))>,
}

impl Compare {
    pub(super) fn release_bitmap(&mut self) {
        self.bitmap = None;
    }
}

struct Drag {
    last: POINT,
    /// Keep the line under the same part of the grip when it is picked up.
    offset: i32,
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

    pub(super) fn compare_busy(&self) -> Option<&'static str> {
        let compare = self.compare.as_ref()?;
        (compare.document.is_none() && !compare.failed).then_some("opening the other picture")
    }

    pub(super) fn assist_compare(&mut self, args: &crate::tools::args::Args) -> Result<(), String> {
        if args.flag("stop") {
            self.close_compare();
            return Ok(());
        }
        if self.document.is_none() || !self.shows_images() {
            return Err("There is no picture open.".into());
        }
        if let Some(path) = args.path("path")? {
            let path = crate::tools::args::existing(path)?;
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            self.start_compare(None, name.into_owned(), path.clone());
        } else if let Some(index) = args.integer("index") {
            let index = index as usize - 1;
            if index >= self.nav_len() {
                return Err(format!("The list has {} files.", self.nav_len()));
            }
            self.compare_with_index(index);
        } else if self.compare.is_none() {
            self.toggle_compare();
        }
        if let Some(mode) = args.text("mode")
            && (mode == "curtain") != self.compare_curtain
        {
            self.toggle_curtain();
        }
        if let Some(split) = args.number("split")
            && let Some(compare) = &mut self.compare
        {
            compare.split = split as f32;
        }
        self.schedule_view();
        self.invalidate();
        Ok(())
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
        self.compare_release();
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
            "Flechas  Cambiar B     ·     V  Alternar vista     ·     Rueda  Zoom     ·     Esc  Salir",
            "Arrows  Change B     ·     V  Switch view     ·     Wheel  Zoom     ·     Esc  Exit",
        )));
    }

    pub(super) fn close_compare(&mut self) -> bool {
        self.compare_release();
        let closed = self.compare.take().is_some();
        if closed {
            self.schedule_view();
            self.update_status(None);
        }
        closed
    }

    pub(super) fn toggle_curtain(&mut self) {
        self.compare_release();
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
        let Some(compare) = &self.compare else {
            return false;
        };
        let area = self.whole_image_area();
        if !contains(area, point) {
            return self.chrome_layout().image.contains(point);
        }
        if double {
            self.set_zoom(ZoomMode::Fit);
            return true;
        }
        let edge = split_x(area, compare.split);
        let offset = if self.compare_curtain
            && grip(area, edge as f32, self.chrome_layout().scale)
                .is_some_and(|handle| handle.contains(point))
        {
            point.x - edge
        } else {
            0
        };
        if let Some(compare) = &mut self.compare {
            compare.drag = Some(Drag {
                last: point,
                offset,
            });
        }
        unsafe { SetCapture(self.hwnd) };
        self.compare_drag(point)
    }

    /// Moves the curtain, or both images when they are side by side.
    pub(super) fn compare_drag(&mut self, point: POINT) -> bool {
        if self
            .compare
            .as_ref()
            .is_none_or(|compare| compare.drag.is_none())
        {
            return false;
        }
        let area = self.whole_image_area();
        let Some(Compare {
            drag: Some(drag),
            split,
            ..
        }) = &mut self.compare
        else {
            return false;
        };
        let previous = std::mem::replace(&mut drag.last, point);
        if self.compare_curtain {
            let width = (area.right - area.left).max(1) as f32;
            *split = ((point.x - drag.offset - area.left) as f32 / width).clamp(0.0, 1.0);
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
        if dragging && self.compare_curtain {
            self.invalidate();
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
            area.right = split_x(area, compare.split);
        }
        Some(rect_f(area))
    }

    pub(super) fn draw_compare(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        destination: D2D_RECT_F,
        layout: &ChromeLayout,
    ) {
        let (mut area, shift) = self.compare_place();
        let whole = self.whole_image_area();
        let (epoch, curtain) = (self.target_epoch, self.compare_curtain);
        let scale = layout.scale;
        let legend_bottom = layout.image.bottom;
        let fonts = self.chrome.fonts(scale);
        let Some(compare) = &mut self.compare else {
            return;
        };
        if curtain {
            area.left = split_x(area, compare.split);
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
        let (split, dragging) = (compare.split, compare.drag.is_some());
        let edge = if curtain {
            area.left as f32
        } else {
            (whole.left + whole.right) as f32 / 2.0
        };
        let bottom = whole.bottom as f32;
        if bottom < legend_bottom
            && let Some(fonts) = &fonts
        {
            let bar = PxRect::new(whole.left as f32, bottom, whole.right as f32, legend_bottom);
            self.draw_compare_legend(target, bar, edge, fonts);
        }
        if curtain {
            draw_curtain(
                target,
                whole,
                edge,
                scale,
                dragging.then_some(split),
                fonts.as_ref(),
            );
        } else {
            let half = GAP as f32 / 2.0;
            self.fill(
                target,
                PxRect::new(edge - half, whole.top as f32, edge + half, bottom),
                Palette::for_dark(self.settings.is_dark()).chrome,
            );
        }
    }

    fn draw_compare_legend(
        &self,
        target: &ID2D1HwndRenderTarget,
        bar: PxRect,
        edge: f32,
        fonts: &Fonts,
    ) {
        let Some(compare) = &self.compare else {
            return;
        };
        let dark = self.settings.is_dark();
        let palette = Palette::for_dark(dark);
        let colors = MenuPalette::for_dark(dark);
        let scale = fonts.scale;
        self.fill(target, bar, palette.chrome);
        let rule = PxRect::new(
            bar.left,
            bar.top,
            bar.right,
            bar.top + (2.0 * scale).round(),
        );
        self.fill(target, rule, palette.divider);
        if self.compare_curtain {
            self.fill(
                target,
                PxRect {
                    right: edge,
                    ..rule
                },
                palette.accent,
            );
        }
        let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&palette.hover, None) }) else {
            return;
        };
        let first = self
            .nav_index()
            .map(|index| self.nav_name(index))
            .unwrap_or_default();
        let second = if compare.failed {
            self.lang().pick("No se puede abrir", "Cannot open image")
        } else {
            &compare.name
        };
        let y = ((rule.bottom + bar.bottom) / 2.0).round();
        let width = bar.right - bar.left;
        let size = (20.0 * scale).min(width * 0.25);
        let pad = (14.0 * scale).min(width * 0.12);
        let gap = 9.0 * scale;
        let room = width / 2.0 - pad - size - 2.0 * gap;
        for (left, key, name) in [(true, "A", first.as_str()), (false, "B", second)] {
            let x = if left {
                bar.left + pad
            } else {
                bar.right - pad - size
            };
            let badge = PxRect::new(x, y - size / 2.0, x + size, y + size / 2.0);
            unsafe {
                brush.SetColor(&rgb(if left { colors.selected } else { colors.hover }));
                target.FillRoundedRectangle(&badge.as_rounded(4.0 * scale), &brush);
                brush.SetColor(&rgb(if left {
                    colors.selected_text
                } else {
                    colors.text
                }));
            }
            overlay::text(target, &brush, &fonts.label, key, badge);
            if let Some((text, w)) = overlay::fit_name(name, &fonts.outline, room) {
                let x = if left {
                    badge.right + gap
                } else {
                    badge.left - gap - w
                };
                let label = PxRect::new(x, rule.bottom, x + w + scale, bar.bottom);
                unsafe { brush.SetColor(&rgb(colors.text)) };
                overlay::text(target, &brush, &fonts.outline, &text, label);
            }
        }
    }
}

/// A fine two-tone edge stays legible on both light and dark photos. Put the
/// handle near the foot of the image, away from the point being compared.
fn draw_curtain(
    target: &ID2D1HwndRenderTarget,
    area: RECT,
    edge: f32,
    scale: f32,
    dragged: Option<f32>,
    fonts: Option<&Fonts>,
) {
    let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&overlay::color(0, 0.36), None) })
    else {
        return;
    };
    let width = scale.round().max(1.0);
    let x = (edge - width * 0.5)
        .round()
        .min(area.right as f32 - width)
        .max(area.left as f32);
    let line = PxRect::new(x, area.top as f32, x + width, area.bottom as f32);
    let shadow = PxRect {
        left: x - width,
        right: x + 2.0 * width,
        ..line
    };
    unsafe {
        target.FillRectangle(&shadow.as_d2d(), &brush);
        brush.SetColor(&overlay::WHITE);
        target.FillRectangle(&line.as_d2d(), &brush);
    }
    let Some(rect) = grip(area, edge, scale) else {
        return;
    };
    overlay::panel(target, &brush, rect, 8.0 * scale, scale);
    let (x, y) = (
        (rect.left + rect.right) / 2.0,
        (rect.top + rect.bottom) / 2.0,
    );
    unsafe { brush.SetColor(&overlay::WHITE) };
    if let (Some(fraction), Some(fonts)) = (dragged, fonts) {
        let percent = format!("{:.0}%", fraction * 100.0);
        overlay::text(target, &brush, &fonts.label, &percent, rect);
    } else {
        overlay::chevrons(target, &brush, x, y, scale);
        let tick = PxRect::new(x - scale, y - 6.0 * scale, x + scale, y + 6.0 * scale);
        unsafe {
            brush.SetColor(&Palette::for_dark(true).accent);
            target.FillRoundedRectangle(&tick.as_rounded(scale), &brush);
        }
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
    fn divider_reaches_both_edges_but_the_grip_stays_visible() {
        let area = RECT {
            left: 31,
            top: 56,
            right: 832,
            bottom: 648,
        };
        assert_eq!(split_x(area, 0.0), area.left);
        assert_eq!(split_x(area, 0.5), 432);
        assert_eq!(split_x(area, 1.0), area.right);
        for scale in [1.0, 1.25, 1.5, 2.0] {
            for position in [0.0, 0.01, 0.5, 0.99, 1.0] {
                let edge = split_x(area, position) as f32;
                let rect = grip(area, edge, scale).unwrap();
                assert!(rect.left >= area.left as f32 && rect.right <= area.right as f32);
                assert!(rect.top > (area.top + area.bottom) as f32 / 2.0);
                assert!(rect.bottom < area.bottom as f32);
            }
        }
        assert!(grip(RECT::default(), 0.0, 1.0).is_none());
    }

    #[test]
    fn comparison_only_reserves_the_legend_when_the_photos_fit() {
        let area = PxRect::new(0.0, 56.0, 400.0, 300.0);
        assert_eq!(legend_height(area, 1.5), 57.0);
        assert_eq!(legend_height(area, 2.0), 0.0);
    }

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

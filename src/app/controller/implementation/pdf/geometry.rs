//! Places of the pages on screen: rows, zoom, scrolling and conversions to page coordinates.

use std::time::Instant;

use super::motion::{MOVE_TIME, ease};
use crate::{
    pdf::{PageRect, PageSize, rotate_point, unrotate_point},
    ui::layout::PxRect,
};

/// Space around and between pages, in DIP.
const MARGIN: f32 = 12.0;
const GAP: f32 = 14.0;
const SPREAD_GAP: f32 = 6.0;
const MIN_ZOOM: f32 = 0.1;
const MAX_ZOOM: f32 = 16.0;
/// Steps of the zoom buttons.
const ZOOM_STEPS: [f32; 19] = [
    0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0, 2.5, 3.0, 4.0, 6.0, 8.0,
    16.0,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) enum PdfZoomMode {
    FitPage,
    #[default]
    FitWidth,
    Actual,
    Custom,
}

/// Content coordinates start in the corner of the whole document. They need more precision than
/// the screen because a document can be millions of pixels high.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Area {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug)]
struct Row {
    first: usize,
    count: usize,
    top: f64,
    height: f64,
}

/// A point of the document that must stay in its place on screen.
#[derive(Clone, Copy, Debug)]
struct Anchor {
    page: usize,
    /// Place inside the page, from 0 to 1.
    fraction: (f64, f64),
    /// Pixels outside the page.
    rest: (f64, f64),
    screen: (f32, f32),
}

/// Pages on their way from the place they had before the last change.
#[derive(Clone)]
struct Morph {
    first: usize,
    from: Vec<PxRect>,
    start: Instant,
}

#[derive(Clone)]
pub(super) struct Geometry {
    sizes: Vec<(f32, f32)>,
    quarters: u16,
    facing: bool,
    cover: bool,
    mode: PdfZoomMode,
    zoom: f32,
    viewport: PxRect,
    dpi: f32,
    rows: Vec<Row>,
    pages: Vec<Area>,
    extent: (f64, f64),
    scroll: (f64, f64),
    current: usize,
    morph: Option<Morph>,
}

impl Geometry {
    pub fn new(mode: PdfZoomMode, facing: bool, cover: bool) -> Self {
        Self {
            sizes: Vec::new(),
            quarters: 0,
            facing,
            cover,
            mode,
            zoom: 1.0,
            viewport: PxRect::new(0.0, 0.0, 1.0, 1.0),
            dpi: 1.0,
            rows: Vec::new(),
            pages: Vec::new(),
            extent: (0.0, 0.0),
            scroll: (0.0, 0.0),
            current: 0,
            morph: None,
        }
    }

    pub fn set_pages(&mut self, pages: &[PageSize]) {
        self.sizes = pages
            .iter()
            .map(|size| (size.width.max(1.0), size.height.max(1.0)))
            .collect();
        self.scroll = (0.0, 0.0);
        self.current = 0;
        self.morph = None;
        self.arrange();
    }

    pub fn len(&self) -> usize {
        self.sizes.len()
    }

    pub fn current(&self) -> usize {
        self.current
    }

    pub fn quarters(&self) -> u16 {
        self.quarters
    }

    pub fn facing(&self) -> bool {
        self.facing
    }

    pub fn cover(&self) -> bool {
        self.cover
    }

    pub fn mode(&self) -> PdfZoomMode {
        self.mode
    }

    pub fn viewport(&self) -> PxRect {
        self.viewport
    }

    pub fn scroll(&self) -> (f64, f64) {
        self.scroll
    }

    /// Size of the content and of the window over it.
    pub fn extent(&self) -> ((f64, f64), (f64, f64)) {
        (self.extent, self.view())
    }

    fn view(&self) -> (f64, f64) {
        (
            f64::from((self.viewport.right - self.viewport.left).max(1.0)),
            f64::from((self.viewport.bottom - self.viewport.top).max(1.0)),
        )
    }

    fn px(&self, dip: f32) -> f64 {
        f64::from((dip * self.dpi).round())
    }

    /// Points to pixels at 100 %.
    fn base(&self) -> f32 {
        self.dpi * 96.0 / 72.0
    }

    /// Size of the page as the reader sees it, in points.
    pub fn page_size(&self, page: usize) -> Option<(f32, f32)> {
        let (width, height) = *self.sizes.get(page)?;
        Some(if self.quarters % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        })
    }

    /// Pixels for each point of the page.
    pub fn scale(&self, page: usize) -> f32 {
        match (self.pages.get(page), self.page_size(page)) {
            (Some(area), Some((width, _))) => area.width as f32 / width,
            _ => self.base(),
        }
    }

    /// Zoom of the current page, where 1 is its real size.
    pub fn zoom(&self) -> f32 {
        self.scale(self.current) / self.base()
    }

    fn arrange(&mut self) {
        self.rows.clear();
        self.pages.clear();
        let (view_width, view_height) = self.view();
        let (margin, gap) = (self.px(MARGIN), self.px(GAP));
        let spread = self.px(SPREAD_GAP);
        let mut widest = view_width;
        let mut top = margin;
        let mut first = 0;
        while first < self.sizes.len() {
            let count = if self.facing && !(self.cover && first == 0) {
                2.min(self.sizes.len() - first)
            } else {
                1
            };
            let sizes: Vec<_> = (first..first + count)
                .filter_map(|page| self.page_size(page))
                .collect();
            let points = sizes.iter().map(|size| size.0).sum::<f32>();
            let tallest = sizes.iter().map(|size| size.1).fold(1.0, f32::max);
            let between = spread * (count - 1) as f64;
            let base = self.base();
            // A last page alone keeps the scale of the others.
            let columns = if self.facing && count == 1 { 2.0 } else { 1.0 };
            let fit_width = ((view_width - margin * 2.0 - between) as f32 / (points * columns))
                .max(base * 0.02);
            let fit_height = ((view_height - margin * 2.0) as f32 / tallest).max(base * 0.02);
            let scale = match self.mode {
                PdfZoomMode::FitWidth => fit_width.min(base * MAX_ZOOM),
                PdfZoomMode::FitPage => fit_width.min(fit_height).min(base * MAX_ZOOM),
                PdfZoomMode::Actual => base,
                PdfZoomMode::Custom => base * self.zoom,
            };
            // Whole pixels keep the text as sharp as PDFium draws it.
            let pixels = |points: f32| f64::from((points * scale).round().max(1.0));
            let width = sizes.iter().map(|size| pixels(size.0)).sum::<f64>() + between;
            let height = pixels(tallest);
            widest = widest.max(width + margin * 2.0);
            // Relative to the middle until the widest row is known.
            let mut left = -(width / 2.0).round();
            for size in &sizes {
                let area = Area {
                    left,
                    top: top + ((height - pixels(size.1)) / 2.0).round(),
                    width: pixels(size.0),
                    height: pixels(size.1),
                };
                left += area.width + spread;
                self.pages.push(area);
            }
            self.rows.push(Row {
                first,
                count,
                top,
                height,
            });
            top += height + gap;
            first += count;
        }
        let mut height = top - gap + margin;
        let mut lower = 0.0;
        if height < view_height {
            lower = ((view_height - height) / 2.0).round();
            height = view_height;
        }
        let middle = (widest / 2.0).round();
        for page in &mut self.pages {
            page.left += middle;
            page.top += lower;
        }
        for row in &mut self.rows {
            row.top += lower;
        }
        self.extent = (widest, height.max(view_height));
        self.clamp();
    }

    fn clamp(&mut self) {
        let (width, height) = self.view();
        self.scroll.0 = self.scroll.0.min(self.extent.0 - width).max(0.0).round();
        self.scroll.1 = self.scroll.1.min(self.extent.1 - height).max(0.0).round();
    }

    fn anchor(&self, screen: (f32, f32)) -> Option<Anchor> {
        let x = self.scroll.0 + f64::from(screen.0 - self.viewport.left);
        let y = self.scroll.1 + f64::from(screen.1 - self.viewport.top);
        let row = self.row_at(y)?;
        let distance = |page: &usize| {
            let area = self.pages[*page];
            (area.left - x).max(x - area.left - area.width).max(0.0)
        };
        let page = (row.first..row.first + row.count)
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
        let area = self.pages[page];
        let split = |value: f64, start: f64, length: f64| {
            let inside = value.clamp(start, start + length);
            ((inside - start) / length, value - inside)
        };
        let (fx, rx) = split(x, area.left, area.width);
        let (fy, ry) = split(y, area.top, area.height);
        Some(Anchor {
            page,
            fraction: (fx, fy),
            rest: (rx, ry),
            screen,
        })
    }

    /// Changes the arrangement and keeps in place what is at a point of the screen.
    fn change_at(&mut self, screen: (f32, f32), change: impl FnOnce(&mut Self)) {
        let anchor = self.anchor(screen);
        change(self);
        self.arrange();
        if let Some(anchor) = anchor
            && let Some(area) = self.pages.get(anchor.page)
        {
            let x = area.left + anchor.fraction.0 * area.width + anchor.rest.0;
            let y = area.top + anchor.fraction.1 * area.height + anchor.rest.1;
            self.scroll = (
                x - f64::from(anchor.screen.0 - self.viewport.left),
                y - f64::from(anchor.screen.1 - self.viewport.top),
            );
            self.clamp();
            self.update_current();
        }
    }

    fn center(&self) -> (f32, f32) {
        let view = self.viewport;
        (
            (view.left + view.right) / 2.0,
            (view.top + view.bottom) / 2.0,
        )
    }

    /// The reading position stays when the window or the side panel changes.
    pub fn set_viewport(&mut self, viewport: PxRect, dpi: f32) {
        if self.viewport == viewport && self.dpi == dpi {
            return;
        }
        let current = self.current;
        // The top line moves with the window, so keep its content and not its place on screen.
        let anchor = self.anchor((self.center().0, self.viewport.top));
        self.viewport = viewport;
        self.dpi = dpi;
        self.arrange();
        if let Some(anchor) = anchor {
            let area = self.pages[anchor.page];
            let (width, _) = self.view();
            self.scroll = (
                area.left + anchor.fraction.0 * area.width + anchor.rest.0 - width / 2.0,
                area.top + anchor.fraction.1 * area.height + anchor.rest.1,
            );
            self.clamp();
            self.current = current;
        }
    }

    pub fn set_mode(&mut self, mode: PdfZoomMode) {
        if mode == PdfZoomMode::FitPage {
            self.rearrange(|view| view.mode = mode);
        } else {
            self.change_at((self.center().0, self.viewport.top), |view| {
                view.mode = mode;
            });
        }
    }

    pub fn set_zoom(&mut self, zoom: f32, screen: Option<(f32, f32)>) {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.change_at(screen.unwrap_or(self.center()), |view| {
            view.mode = PdfZoomMode::Custom;
            view.zoom = zoom;
        });
    }

    /// The next step of the zoom buttons.
    pub fn zoom_step(&self, closer: bool) -> f32 {
        let zoom = self.zoom();
        if closer {
            ZOOM_STEPS
                .into_iter()
                .find(|step| *step > zoom * 1.01)
                .unwrap_or(MAX_ZOOM)
        } else {
            ZOOM_STEPS
                .into_iter()
                .rev()
                .find(|step| *step < zoom * 0.99)
                .unwrap_or(MIN_ZOOM)
        }
    }

    /// Changes the arrangement and shows the start of the current page.
    fn rearrange(&mut self, change: impl FnOnce(&mut Self)) {
        let page = self.current;
        change(self);
        self.arrange();
        self.jump(page, None);
    }

    pub fn rotate(&mut self, quarters: i32) {
        self.rearrange(|view| {
            view.quarters = (i32::from(view.quarters) + quarters).rem_euclid(4) as u16;
        });
    }

    pub fn set_facing(&mut self, facing: bool, cover: bool) {
        self.rearrange(|view| (view.facing, view.cover) = (facing, cover));
    }

    fn row_at(&self, y: f64) -> Option<Row> {
        let next = self.rows.partition_point(|row| row.top <= y);
        let before = next.checked_sub(1).map(|index| self.rows[index]);
        match (before, self.rows.get(next)) {
            // In a gap, take the nearest row.
            (Some(row), Some(after)) if y - row.top - row.height > after.top - y => Some(*after),
            (Some(row), _) => Some(row),
            (None, first) => first.copied(),
        }
    }

    /// Row with more space on screen.
    fn main_row(&self) -> Option<Row> {
        let (_, height) = self.view();
        let (start, end) = (self.scroll.1, self.scroll.1 + height);
        let shown = |row: &Row| (row.top + row.height).min(end) - row.top.max(start);
        let first = self
            .rows
            .partition_point(|row| row.top + row.height <= start);
        self.rows[first..]
            .iter()
            .take_while(|row| row.top < end)
            .copied()
            // The first one wins when two rows show the same.
            .reduce(|best, row| {
                if shown(&row) > shown(&best) + 0.5 {
                    row
                } else {
                    best
                }
            })
            .or_else(|| self.row_at(start))
    }

    fn update_current(&mut self) {
        if let Some(row) = self.main_row()
            && !(row.first..row.first + row.count).contains(&self.current)
        {
            self.current = row.first;
        }
    }

    pub fn scroll_to(&mut self, x: f64, y: f64) {
        self.scroll = (x, y);
        self.clamp();
        self.update_current();
    }

    /// Scroll position that shows a page, or a height inside it in display points.
    pub fn position(&self, page: usize, y: Option<f32>) -> (f64, f64) {
        let Some(area) = self.pages.get(page) else {
            return self.scroll;
        };
        let top = match (y, self.sizes.get(page)) {
            (Some(y), Some(&size)) => {
                let (_, y) = rotate_point((0.0, y.clamp(0.0, size.1)), size, self.quarters);
                area.top + f64::from(y * self.scale(page)) - self.px(GAP)
            }
            _ => {
                // Both pages of a row start together.
                let row = self.rows.partition_point(|row| row.first <= page);
                self.rows[row.saturating_sub(1)].top - self.px(MARGIN)
            }
        };
        let (width, height) = self.view();
        let left = if area.width + self.px(MARGIN) * 2.0 > width {
            self.scroll.0.clamp(
                area.left - self.px(MARGIN),
                area.left + area.width - width / 2.0,
            )
        } else {
            area.left + area.width / 2.0 - width / 2.0
        };
        (
            left.min(self.extent.0 - width).max(0.0).round(),
            top.min(self.extent.1 - height).max(0.0).round(),
        )
    }

    pub fn jump(&mut self, page: usize, y: Option<f32>) {
        if self.pages.is_empty() {
            return;
        }
        let page = page.min(self.pages.len() - 1);
        self.scroll = self.position(page, y);
        self.current = page;
    }

    /// Marks a page while the scrolling towards it is still moving.
    pub fn set_current(&mut self, page: usize) {
        self.current = page.min(self.pages.len().saturating_sub(1));
    }

    /// First page of the previous or next row.
    pub fn neighbor(&self, forward: bool) -> usize {
        let row = self
            .rows
            .partition_point(|row| row.first <= self.current)
            .saturating_sub(1);
        let target = if forward {
            (row + 1).min(self.rows.len().saturating_sub(1))
        } else {
            row.saturating_sub(1)
        };
        self.rows.get(target).map_or(0, |row| row.first)
    }

    /// Moves the pages from where they were in `before`.
    pub fn morph(&mut self, before: &Self) {
        const MAX_PAGES: usize = 64;
        let new = self.visible(true);
        let old = before.drawn();
        let mut range = new.clone();
        if let (Some(&first), Some(&last)) = (old.first(), old.last()) {
            let both = range.start.min(first)..range.end.max(last + 1);
            if both.len() <= MAX_PAGES {
                range = both;
            }
        }
        let from: Vec<_> = range
            .clone()
            .filter_map(|page| before.shown(page).or_else(|| self.screen(page)))
            .collect();
        let same = range
            .clone()
            .zip(&from)
            .all(|(page, from)| self.screen(page).as_ref() == Some(from));
        self.morph = (!same).then(|| Morph {
            first: range.start,
            from,
            start: Instant::now(),
        });
    }

    /// Returns whether the pages are still changing their place.
    pub fn morphing(&mut self) -> bool {
        if self
            .morph
            .as_ref()
            .is_some_and(|morph| morph.start.elapsed() >= MOVE_TIME)
        {
            self.morph = None;
        }
        self.morph.is_some()
    }

    /// Where a page is drawn now. It ends in `screen`.
    pub fn shown(&self, page: usize) -> Option<PxRect> {
        let to = self.screen(page)?;
        let Some(morph) = &self.morph else {
            return Some(to);
        };
        let Some(from) = page
            .checked_sub(morph.first)
            .and_then(|index| morph.from.get(index))
        else {
            return Some(to);
        };
        let part = ease(morph.start, MOVE_TIME);
        let between = |from: f32, to: f32| from + (to - from) * part;
        Some(PxRect::new(
            between(from.left, to.left),
            between(from.top, to.top),
            between(from.right, to.right),
            between(from.bottom, to.bottom),
        ))
    }

    /// Pages to draw in this frame.
    pub fn drawn(&self) -> Vec<usize> {
        let Some(morph) = &self.morph else {
            return self.visible(false).collect();
        };
        (morph.first..morph.first + morph.from.len())
            .filter(|page| {
                self.shown(*page).is_some_and(|rect| {
                    rect.bottom > self.viewport.top && rect.top < self.viewport.bottom
                })
            })
            .collect()
    }

    /// Where a page is on screen.
    pub fn screen(&self, page: usize) -> Option<PxRect> {
        let area = self.pages.get(page)?;
        let left = f64::from(self.viewport.left.round()) + area.left - self.scroll.0;
        let top = f64::from(self.viewport.top.round()) + area.top - self.scroll.1;
        Some(PxRect::new(
            left as f32,
            top as f32,
            (left + area.width) as f32,
            (top + area.height) as f32,
        ))
    }

    /// Pages on screen, and optionally one more row on each side.
    pub fn visible(&self, around: bool) -> std::ops::Range<usize> {
        let (_, height) = self.view();
        let (start, end) = (self.scroll.1, self.scroll.1 + height);
        let mut first = self
            .rows
            .partition_point(|row| row.top + row.height <= start);
        let mut last = self.rows.partition_point(|row| row.top < end);
        if around {
            first = first.saturating_sub(1);
            last = (last + 1).min(self.rows.len());
        }
        let page = |row: usize| self.rows.get(row).map_or(self.pages.len(), |row| row.first);
        page(first)..page(last).max(page(first))
    }

    /// The page at a point of the screen, or the nearest one, with the place in display space.
    pub fn page_at(&self, x: f32, y: f32, nearest: bool) -> Option<(usize, (f32, f32))> {
        let anchor = self.anchor((x, y))?;
        if !nearest && anchor.rest != (0.0, 0.0) {
            return None;
        }
        let rect = self.screen(anchor.page)?;
        let scale = self.scale(anchor.page);
        let point = ((x - rect.left) / scale, (y - rect.top) / scale);
        let size = *self.sizes.get(anchor.page)?;
        Some((anchor.page, unrotate_point(point, size, self.quarters)))
    }

    /// Place on screen of a rectangle of the page.
    pub fn place(&self, page: usize, rect: &PageRect) -> Option<PxRect> {
        self.inside(self.screen(page)?, page, rect)
    }

    /// Where a rectangle of the page is drawn now.
    pub fn mark(&self, page: usize, rect: &PageRect) -> Option<PxRect> {
        self.inside(self.shown(page)?, page, rect)
    }

    fn inside(&self, area: PxRect, page: usize, rect: &PageRect) -> Option<PxRect> {
        let turned = rect.rotated(*self.sizes.get(page)?, self.quarters);
        let scale = (area.right - area.left) / self.page_size(page)?.0;
        Some(PxRect::new(
            area.left + turned.left * scale,
            area.top + turned.top * scale,
            area.left + turned.right * scale,
            area.top + turned.bottom * scale,
        ))
    }

    /// The page and height at the top of the window, to come back to them.
    pub fn reading_place(&self) -> (usize, f32) {
        let page = self.current;
        let (Some(area), Some(&(_, height))) = (self.pages.get(page), self.sizes.get(page)) else {
            return (page, 0.0);
        };
        if self.quarters != 0 {
            return (page, 0.0);
        }
        let top = (self.scroll.1 + self.px(GAP) - area.top) / area.height;
        (page, top.clamp(0.0, 1.0) as f32 * height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(mode: PdfZoomMode, facing: bool, cover: bool) -> Geometry {
        let mut view = Geometry::new(mode, facing, cover);
        let page = |width, height| PageSize { width, height };
        view.set_viewport(PxRect::new(0.0, 60.0, 1000.0, 860.0), 1.0);
        view.set_pages(&[
            page(600.0, 800.0),
            page(595.0, 842.0),
            page(800.0, 600.0),
            page(600.0, 800.0),
            page(600.0, 800.0),
        ]);
        view
    }

    #[test]
    fn pages_fit_their_window_on_whole_pixels() {
        let view = sample(PdfZoomMode::FitPage, false, false);
        for page in 0..view.len() {
            let area = view.pages[page];
            assert!(area.width <= 976.0 && area.height <= 776.0);
            assert!((area.width - 976.0).abs() < 1.5 || (area.height - 776.0).abs() < 1.5);
            assert_eq!(
                area.left.fract() + area.top.fract() + area.width.fract(),
                0.0
            );
        }
        let view = sample(PdfZoomMode::FitWidth, false, false);
        assert!(
            view.pages
                .iter()
                .all(|area| (area.width - 976.0).abs() < 1.5)
        );
        // 100 % is the size on paper at the scale of the screen.
        let mut view = sample(PdfZoomMode::Actual, false, false);
        assert_eq!(view.pages[0].width, 800.0);
        view.set_viewport(view.viewport, 1.5);
        assert_eq!(view.pages[0].width, 1200.0);
        assert!((view.zoom() - 1.0).abs() < 0.01);
    }

    #[test]
    fn spreads_keep_every_page_and_can_start_with_a_cover() {
        let view = sample(PdfZoomMode::FitWidth, true, false);
        let rows: Vec<_> = view.rows.iter().map(|row| (row.first, row.count)).collect();
        assert_eq!(rows, [(0, 2), (2, 2), (4, 1)]);
        assert!(view.pages[0].left + view.pages[0].width <= view.pages[1].left);
        // The page without a partner is not twice as big.
        assert!(view.pages[4].width < 500.0);
        let view = sample(PdfZoomMode::FitWidth, true, true);
        let rows: Vec<_> = view.rows.iter().map(|row| (row.first, row.count)).collect();
        assert_eq!(rows, [(0, 1), (1, 2), (3, 2)]);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_mouse() {
        let mut view = sample(PdfZoomMode::FitWidth, false, false);
        view.jump(3, None);
        let at = (720.0, 500.0);
        let (page, before) = view.page_at(at.0, at.1, false).unwrap();
        for zoom in [2.0, 7.0, 0.9] {
            view.set_zoom(zoom, Some(at));
            let (now, point) = view.page_at(at.0, at.1, false).unwrap();
            assert_eq!(now, page);
            assert!((point.1 - before.1).abs() < 1.5, "{point:?} {before:?}");
            assert!((view.zoom() - zoom).abs() < 0.01);
        }
        assert!(view.zoom_step(true) > 0.9 && view.zoom_step(false) < 0.9);
        view.set_zoom(1000.0, None);
        assert_eq!(view.zoom_step(true), MAX_ZOOM);
    }

    #[test]
    fn pages_travel_from_their_old_place_to_the_new_one() {
        let mut view = sample(PdfZoomMode::FitPage, false, false);
        view.jump(1, None);
        let before = view.clone();
        view.morph(&before);
        assert!(view.morph.is_none());
        view.set_zoom(3.0, None);
        view.morph(&before);
        let (old, new) = (before.screen(1).unwrap(), view.screen(1).unwrap());
        let now = view.shown(1).unwrap();
        assert!(now.left <= old.left && now.left >= new.left);
        assert!(view.drawn().contains(&1) && view.morphing());
        if let Some(morph) = &mut view.morph {
            morph.start -= MOVE_TIME;
        }
        assert_eq!(view.shown(1), Some(new));
        assert!(!view.morphing());
    }

    #[test]
    fn a_wide_page_scrolls_in_both_directions_and_never_leaves_the_content() {
        let mut view = sample(PdfZoomMode::Actual, false, false);
        view.set_zoom(3.0, None);
        view.scroll_to(1e9, 1e9);
        let (extent, size) = view.extent();
        assert_eq!(view.scroll(), (extent.0 - size.0, extent.1 - size.1));
        assert!(view.scroll().0 > 500.0);
        assert_eq!(view.current(), 4);
        view.scroll_to(-50.0, -50.0);
        assert_eq!((view.scroll(), view.current()), ((0.0, 0.0), 0));
    }

    #[test]
    fn resizing_keeps_the_reading_position() {
        let mut view = sample(PdfZoomMode::FitWidth, false, false);
        let (_, y) = view.position(1, Some(300.0));
        view.scroll_to(0.0, y);
        let (page, height) = view.reading_place();
        assert_eq!(page, 1);
        assert!((height - 300.0).abs() < 1.5);
        view.set_viewport(PxRect::new(240.0, 60.0, 1000.0, 700.0), 1.0);
        let (page, after) = view.reading_place();
        assert_eq!(page, 1);
        assert!((after - height).abs() < 5.0, "{after} {height}");
        // A page that starts at the top stays there.
        view.jump(3, None);
        let top = view.screen(3).unwrap().top;
        view.set_viewport(PxRect::new(0.0, 60.0, 900.0, 640.0), 1.0);
        assert_eq!(view.screen(3).unwrap().top, top);
        assert_eq!(view.current(), 3);
    }

    #[test]
    fn turning_pages_moves_clicks_and_marks_with_them() {
        let mut view = sample(PdfZoomMode::FitPage, false, false);
        let mark = PageRect::new(100.0, 200.0, 140.0, 215.0);
        for _ in 0..4 {
            view.rotate(1);
            view.jump(1, None);
            let place = view.place(1, &mark).unwrap();
            let middle = (
                (place.left + place.right) / 2.0,
                (place.top + place.bottom) / 2.0,
            );
            let (page, (x, y)) = view.page_at(middle.0, middle.1, false).unwrap();
            assert_eq!(page, 1);
            assert!((x - 120.0).abs() < 1.0 && (y - 207.5).abs() < 1.0);
        }
        assert_eq!(view.quarters(), 0);
        view.rotate(-1);
        assert_eq!(
            (view.quarters(), view.page_size(0)),
            (3, Some((800.0, 600.0)))
        );
    }

    #[test]
    fn navigation_moves_by_rows_and_loads_neighbors() {
        let mut view = sample(PdfZoomMode::FitPage, true, true);
        assert_eq!((view.neighbor(false), view.neighbor(true)), (0, 1));
        view.jump(2, None);
        assert_eq!((view.neighbor(false), view.neighbor(true)), (0, 3));
        assert_eq!(view.current(), 2);
        // The spread does not fill the height, so the next one is also in sight.
        assert_eq!(view.visible(false), 1..5);
        assert_eq!(view.visible(true), 0..5);
        view.jump(99, None);
        assert_eq!((view.current(), view.neighbor(true)), (4, 3));
        assert!(
            Geometry::new(PdfZoomMode::FitWidth, false, false)
                .visible(true)
                .is_empty()
        );
    }
}

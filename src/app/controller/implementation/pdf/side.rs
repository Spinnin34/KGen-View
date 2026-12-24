//! Content of the side panel: which rows it has and where they are.

use std::{collections::HashSet, ops::Range};

use super::{geometry::Geometry, motion::Spring};
use crate::{
    pdf::PdfBookmark,
    ui::{layout::PxRect, pdf::Button},
};

pub(super) const MIN_WIDTH: f32 = 190.0;
pub(super) const MAX_WIDTH: f32 = 460.0;
const OUTLINE_ROW: f32 = 30.0;
const RESULT_ROW: f32 = 54.0;
const THUMB_LABEL: f32 = 24.0;
const THUMB_WIDTH: f32 = 168.0;
const INDENT: f32 = 14.0;
/// Long outlines start with only their chapters.
const MAX_OPEN_OUTLINE: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Thumb {
    top: f64,
    left: f32,
    size: (f32, f32),
}

pub(super) struct Side {
    pub tab: Option<Button>,
    pub last: Button,
    /// In DIP.
    pub width: f32,
    /// Tab that is leaving the window with the panel.
    pub leaving: Option<Button>,
    scroll: [f64; 4],
    glide: Option<Spring>,
    /// Frame of the current item, which moves with it.
    mark: Option<(Button, PxRect)>,
    closed: HashSet<usize>,
    /// Bookmarks whose parents are open.
    rows: Vec<usize>,
    thumbs: Vec<Thumb>,
    thumbs_key: (f32, f32, u16, usize),
    thumbs_height: f64,
    pub info_height: f64,
}

fn index(tab: Button) -> usize {
    match tab {
        Button::Outline => 1,
        Button::Results => 2,
        Button::Info => 3,
        _ => 0,
    }
}

impl Side {
    pub fn new(tab: Option<Button>, width: f32) -> Self {
        Self {
            tab,
            last: tab.unwrap_or(Button::Pages),
            width: width.clamp(MIN_WIDTH, MAX_WIDTH),
            leaving: None,
            scroll: [0.0; 4],
            glide: None,
            mark: None,
            closed: HashSet::new(),
            rows: Vec::new(),
            thumbs: Vec::new(),
            thumbs_key: Default::default(),
            thumbs_height: 0.0,
            info_height: 0.0,
        }
    }

    pub fn set_bookmarks(&mut self, bookmarks: &[PdfBookmark]) {
        self.closed.clear();
        if bookmarks.len() > MAX_OPEN_OUTLINE {
            self.closed = (0..bookmarks.len())
                .filter(|&at| has_children(bookmarks, at))
                .collect();
        }
        self.update_rows(bookmarks);
    }

    fn update_rows(&mut self, bookmarks: &[PdfBookmark]) {
        self.rows.clear();
        let mut hidden_from = usize::MAX;
        for (at, bookmark) in bookmarks.iter().enumerate() {
            if bookmark.depth >= hidden_from {
                continue;
            }
            hidden_from = if self.closed.contains(&at) {
                bookmark.depth + 1
            } else {
                usize::MAX
            };
            self.rows.push(at);
        }
    }

    pub fn toggle(&mut self, bookmark: usize, bookmarks: &[PdfBookmark]) {
        if !self.closed.remove(&bookmark) {
            self.closed.insert(bookmark);
        }
        self.update_rows(bookmarks);
    }

    pub fn is_closed(&self, bookmark: usize) -> bool {
        self.closed.contains(&bookmark)
    }

    pub fn bookmark(&self, row: usize) -> Option<usize> {
        self.rows.get(row).copied()
    }

    /// Row of the section that contains the page.
    pub fn current_row(&self, page: usize, bookmarks: &[PdfBookmark]) -> Option<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter_map(|(row, &at)| Some((row, bookmarks[at].target?.page)))
            .filter(|(_, target)| *target <= page)
            .max_by_key(|(row, target)| (*target, *row))
            .map(|(row, _)| row)
    }

    /// Places the thumbnails for this width.
    pub fn arrange(&mut self, body: PxRect, scale: f32, geometry: &Geometry) {
        let width = body.right - body.left;
        let key = (width, scale, geometry.quarters(), geometry.len());
        if key == self.thumbs_key {
            return;
        }
        // Keep the same page on top.
        let first = self
            .thumbs
            .partition_point(|thumb| thumb.top <= self.scroll[0]);
        self.thumbs_key = key;
        let room = (width - 44.0 * scale).clamp(24.0, THUMB_WIDTH * scale);
        let mut top = f64::from(10.0 * scale);
        self.thumbs = (0..geometry.len())
            .filter_map(|page| geometry.page_size(page))
            .map(|(page_width, page_height)| {
                let fit = (room / page_width).min(room * 1.45 / page_height);
                let size = (
                    (page_width * fit).round().max(1.0),
                    (page_height * fit).round().max(1.0),
                );
                let thumb = Thumb {
                    top: top.round(),
                    left: ((width - size.0) / 2.0).round(),
                    size,
                };
                top += f64::from(size.1 + (THUMB_LABEL + 8.0) * scale);
                thumb
            })
            .collect();
        self.thumbs_height = top;
        if let Some(thumb) = self.thumbs.get(first) {
            self.scroll[0] = (thumb.top - f64::from(10.0 * scale)).max(0.0);
        }
    }

    pub fn scroll(&self) -> f64 {
        self.tab.map_or(0.0, |tab| self.scroll[index(tab)])
    }

    pub fn set_tab(&mut self, tab: Option<Button>) {
        self.leaving = self.tab.filter(|_| tab.is_none());
        self.tab = tab;
        self.glide = None;
        self.mark = None;
    }

    pub fn scroll_to(&mut self, value: f64, view: f64, results: usize, scale: f32) {
        if let Some(tab) = self.tab {
            let limit = (self.extent(results, scale) - view).max(0.0);
            self.scroll[index(tab)] = value.clamp(0.0, limit).round();
            self.glide = None;
        }
    }

    /// Keeps the content inside when the panel or the list change.
    pub fn limit(&mut self, view: f64, results: usize, scale: f32) {
        if let Some(tab) = self.tab {
            let limit = (self.extent(results, scale) - view).max(0.0);
            let scroll = &mut self.scroll[index(tab)];
            *scroll = scroll.min(limit).round();
            if let Some(glide) = &mut self.glide {
                glide.to = glide.to.min(limit);
            }
        }
    }

    /// Place where the content will be when it stops.
    pub fn goal(&self) -> f64 {
        self.glide.map_or(self.scroll(), |glide| glide.to)
    }

    /// Goes to a place smoothly. From far away only the last part can be seen.
    pub fn glide_to(&mut self, value: f64, view: f64, results: usize, scale: f32) {
        let to = value
            .min(self.extent(results, scale) - view)
            .max(0.0)
            .round();
        let mut at = self.scroll();
        if (to - at).abs() > view * 4.0 {
            at = to - (to - at).signum() * view;
            self.glide = None;
        }
        match &mut self.glide {
            Some(glide) => glide.to = to,
            None => self.glide = Some(Spring::new(at, to)),
        }
    }

    /// Returns whether the content is still moving.
    pub fn step(&mut self, seconds: f64) -> bool {
        let (Some(tab), Some(glide)) = (self.tab, &mut self.glide) else {
            return false;
        };
        let moving = glide.step(seconds);
        self.scroll[index(tab)] = glide.at.round();
        if !moving {
            self.glide = None;
        }
        moving
    }

    /// Frame of the current item on its way to it, and whether it is still moving.
    pub fn mark(
        &mut self,
        item: Option<usize>,
        body: PxRect,
        scale: f32,
        seconds: f64,
    ) -> Option<(PxRect, bool)> {
        let Some((tab, rect)) = self
            .tab
            .zip(item.and_then(|item| self.rect(item, body, scale)))
        else {
            self.mark = None;
            return None;
        };
        // It belongs to the content, so scrolling does not leave it behind.
        let down = self.scroll() as f32 - body.top;
        let to = rect.moved(-body.left, down);
        let from = match self.mark {
            Some((known, from))
                if known == tab && (from.top - to.top).abs() < body.bottom - body.top =>
            {
                from
            }
            _ => to,
        };
        let part = 1.0 - (-seconds * 18.0).exp() as f32;
        let step = |from: f32, to: f32| {
            if (to - from).abs() < 0.5 {
                to
            } else {
                from + (to - from) * part
            }
        };
        let now = PxRect::new(
            step(from.left, to.left),
            step(from.top, to.top),
            step(from.right, to.right),
            step(from.bottom, to.bottom),
        );
        self.mark = Some((tab, now));
        Some((now.moved(body.left, -down), now != to))
    }

    /// Size of the small picture of a page.
    pub fn picture(&self, page: usize) -> Option<(u32, u32)> {
        let (width, height) = self.thumbs.get(page)?.size;
        Some((width as u32, height as u32))
    }

    /// Height of everything in the open tab.
    pub fn extent(&self, results: usize, scale: f32) -> f64 {
        let rows = |count: usize, height: f32| {
            count as f64 * f64::from((height * scale).round()) + f64::from(12.0 * scale)
        };
        match self.tab {
            Some(Button::Outline) => rows(self.rows.len(), OUTLINE_ROW),
            Some(Button::Results) => rows(results, RESULT_ROW),
            Some(Button::Info) => self.info_height,
            Some(_) => self.thumbs_height,
            None => 0.0,
        }
    }

    fn row_height(&self, scale: f32) -> f32 {
        if self.tab == Some(Button::Results) {
            (RESULT_ROW * scale).round()
        } else {
            (OUTLINE_ROW * scale).round()
        }
    }

    /// Rows or pages on screen.
    pub fn visible(&self, body: PxRect, results: usize, scale: f32) -> Range<usize> {
        let view = f64::from(body.bottom - body.top);
        let scroll = self.scroll();
        if self.tab == Some(Button::Pages) {
            let bottom = |thumb: &Thumb| {
                thumb.top + f64::from(thumb.size.1) + f64::from(THUMB_LABEL * scale)
            };
            let first = self.thumbs.partition_point(|thumb| bottom(thumb) <= scroll);
            let last = self
                .thumbs
                .partition_point(|thumb| thumb.top < scroll + view);
            return first..last.max(first);
        }
        let count = match self.tab {
            Some(Button::Outline) => self.rows.len(),
            Some(Button::Results) => results,
            _ => 0,
        };
        let height = f64::from(self.row_height(scale));
        let start = scroll - f64::from(6.0 * scale);
        let first = (start / height).floor().max(0.0) as usize;
        let last = ((start + view) / height).ceil().max(0.0) as usize;
        first.min(count)..last.min(count)
    }

    /// Place of a row or of the picture of a page.
    pub fn rect(&self, item: usize, body: PxRect, scale: f32) -> Option<PxRect> {
        let y = |top: f64| body.top + (top - self.scroll()) as f32;
        if self.tab == Some(Button::Pages) {
            let thumb = self.thumbs.get(item)?;
            let (left, top) = (body.left + thumb.left, y(thumb.top));
            return Some(PxRect::new(
                left,
                top,
                left + thumb.size.0,
                top + thumb.size.1,
            ));
        }
        let height = self.row_height(scale);
        let top = y(f64::from(6.0 * scale) + item as f64 * f64::from(height));
        Some(PxRect::new(
            body.left + 6.0 * scale,
            top,
            body.right - 10.0 * scale,
            top + height,
        ))
    }

    /// Label below the picture of a page.
    pub fn thumb_label(rect: PxRect, body: PxRect, scale: f32) -> PxRect {
        PxRect::new(
            body.left,
            rect.bottom + 2.0 * scale,
            body.right,
            rect.bottom + THUMB_LABEL * scale,
        )
    }

    /// The row or page at a height of the screen.
    pub fn item_at(
        &self,
        x: f32,
        y: f32,
        body: PxRect,
        results: usize,
        scale: f32,
    ) -> Option<usize> {
        self.visible(body, results, scale).find(|&item| {
            self.rect(item, body, scale).is_some_and(|rect| {
                let (space, label) = if self.tab == Some(Button::Pages) {
                    (6.0 * scale, THUMB_LABEL * scale)
                } else {
                    (0.0, 0.0)
                };
                x >= rect.left - space
                    && x < rect.right + space
                    && y >= rect.top - space
                    && y < rect.bottom + label
            })
        })
    }

    /// Start of the text of a bookmark. The arrow goes before it.
    pub fn indent(depth: usize, scale: f32) -> f32 {
        (24.0 + depth.min(8) as f32 * INDENT) * scale
    }

    /// Scrolls just enough to show a row or a page.
    pub fn reveal(&mut self, item: usize, body: PxRect, results: usize, scale: f32) {
        let Some(rect) = self.rect(item, body, scale) else {
            return;
        };
        let space = 12.0 * scale;
        let label = if self.tab == Some(Button::Pages) {
            THUMB_LABEL * scale
        } else {
            0.0
        };
        let move_by = if rect.top - space < body.top {
            rect.top - space - body.top
        } else if rect.bottom + label + space > body.bottom {
            // The top matters more when it is higher than the panel.
            (rect.bottom + label + space - body.bottom).min(rect.top - space - body.top)
        } else {
            return;
        };
        self.glide_to(
            self.scroll() + f64::from(move_by),
            f64::from(body.bottom - body.top),
            results,
            scale,
        );
    }
}

pub(super) fn has_children(bookmarks: &[PdfBookmark], at: usize) -> bool {
    bookmarks
        .get(at + 1)
        .is_some_and(|next| next.depth > bookmarks[at].depth)
}

#[cfg(test)]
mod tests {
    use super::{super::geometry::PdfZoomMode, *};
    use crate::pdf::{PageSize, PdfTarget};

    fn bookmark(depth: usize, page: usize) -> PdfBookmark {
        PdfBookmark {
            title: String::new(),
            depth,
            target: Some(PdfTarget { page, y: None }),
        }
    }

    #[test]
    fn the_outline_folds_and_follows_the_page() {
        let outline = [
            bookmark(0, 0),
            bookmark(1, 2),
            bookmark(2, 3),
            bookmark(1, 5),
            bookmark(0, 8),
        ];
        let mut side = Side::new(Some(Button::Outline), 240.0);
        side.set_bookmarks(&outline);
        assert_eq!(side.rows, [0, 1, 2, 3, 4]);
        assert_eq!(side.current_row(4, &outline), Some(2));
        side.toggle(1, &outline);
        assert_eq!(side.rows, [0, 1, 3, 4]);
        // The section on screen is hidden, so its parent takes the mark.
        assert_eq!(side.current_row(4, &outline), Some(1));
        side.toggle(0, &outline);
        assert_eq!(side.rows, [0, 4]);
        side.toggle(0, &outline);
        assert_eq!(side.rows, [0, 1, 3, 4]);
        assert!(has_children(&outline, 0) && !has_children(&outline, 4));
        let long: Vec<_> = (0..90).map(|at| bookmark(at % 3, at)).collect();
        side.set_bookmarks(&long);
        assert_eq!(side.rows.len(), 30);
    }

    #[test]
    fn thumbnails_fit_the_panel_and_scroll_to_the_page() {
        let mut geometry = Geometry::new(PdfZoomMode::FitWidth, false, false);
        let page = |width, height| PageSize { width, height };
        geometry.set_pages(&[page(600.0, 800.0), page(1200.0, 300.0)].repeat(50));
        let mut side = Side::new(Some(Button::Pages), 240.0);
        let body = PxRect::new(0.0, 80.0, 240.0, 680.0);
        side.arrange(body, 1.0, &geometry);
        for item in side.visible(body, 0, 1.0) {
            let rect = side.rect(item, body, 1.0).unwrap();
            assert!(rect.left >= body.left && rect.right <= body.right);
        }
        side.reveal(70, body, 0, 1.0);
        while side.step(1.0 / 60.0) {}
        let rect = side.rect(70, body, 1.0).unwrap();
        assert!(rect.top >= body.top && rect.bottom < body.bottom);
        assert_eq!(
            side.item_at(rect.left + 2.0, rect.top + 2.0, body, 0, 1.0),
            Some(70)
        );
        side.scroll_to(f64::MAX, 600.0, 0, 1.0);
        assert_eq!(side.visible(body, 0, 1.0).end, 100);
        // The frame moves to the next page and then stays there.
        let (first, _) = side.mark(Some(98), body, 1.0, 0.016).unwrap();
        assert_eq!(side.rect(98, body, 1.0), Some(first));
        let (next, moving) = side.mark(Some(99), body, 1.0, 0.016).unwrap();
        assert!(moving && next.top > first.top);
        assert!(next.top < side.rect(99, body, 1.0).unwrap().top);
        assert_eq!(side.mark(None, body, 1.0, 0.016), None);
        // Results have rows of the same height.
        side.tab = Some(Button::Results);
        side.reveal(500, body, 1000, 1.0);
        while side.step(1.0 / 60.0) {}
        assert!(side.visible(body, 1000, 1.0).contains(&500));
        side.scroll_to(f64::MAX, 600.0, 1000, 1.0);
        assert_eq!(side.visible(body, 1000, 1.0).end, 1000);
    }
}

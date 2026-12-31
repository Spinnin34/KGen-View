//! Selected text and the elements of a page that react to the mouse.

use std::ops::RangeInclusive;

use super::PdfView;
use crate::pdf::{MarkStyle, PageDetails, PageRect, PdfMark, PdfTextChar, TextPosition};
use windows::Win32::Foundation::POINT;

/// Both ends are included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    pub anchor: TextPosition,
    pub head: TextPosition,
}

impl Selection {
    pub fn ordered(&self) -> (TextPosition, TextPosition) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    /// Selected characters of a page.
    pub fn on_page(&self, page: usize) -> Option<RangeInclusive<usize>> {
        let (start, end) = self.ordered();
        (start.0..=end.0).contains(&page).then(|| {
            let first = if page == start.0 { start.1 } else { 0 };
            let last = if page == end.0 { end.1 } else { usize::MAX };
            first..=last
        })
    }

    pub fn boxes(&self, page: usize, chars: &[PdfTextChar]) -> Vec<PageRect> {
        let Some(range) = self.on_page(page) else {
            return Vec::new();
        };
        crate::pdf::line_rects(
            chars
                .iter()
                .take(range.end().saturating_add(1))
                .skip(*range.start())
                .filter_map(|char| char.rect),
        )
    }
}

/// The nearest character. Lines count more than columns, so moving past the end of a line stays
/// in it.
pub(super) fn char_at(chars: &[PdfTextChar], (x, y): (f32, f32), near: bool) -> Option<usize> {
    let (index, dx, dy) = chars
        .iter()
        .enumerate()
        .filter_map(|(index, char)| {
            let rect = char.rect?;
            let dx = (rect.left - x).max(x - rect.right).max(0.0);
            let dy = (rect.top - y).max(y - rect.bottom).max(0.0);
            Some((index, dx, dy))
        })
        .min_by(|a, b| (a.1 + a.2 * 4.0).total_cmp(&(b.1 + b.2 * 4.0)))?;
    (!near || (dx <= 8.0 && dy <= 3.0)).then_some(index)
}

/// First and last character of the word.
pub(super) fn word_at(chars: &[PdfTextChar], index: usize) -> (usize, usize) {
    let part = |at: usize| {
        chars.get(at).is_some_and(|char| {
            char.value.is_alphanumeric() || matches!(char.value, '_' | '\u{ad}')
        })
    };
    if !part(index) {
        return (index, index);
    }
    let first = (0..index).rev().take_while(|&at| part(at)).last();
    let last = (index + 1..chars.len()).take_while(|&at| part(at)).last();
    (first.unwrap_or(index), last.unwrap_or(index))
}

/// Text of a selection inside one page.
pub(super) fn page_text(chars: &[PdfTextChar], range: RangeInclusive<usize>) -> String {
    chars
        .iter()
        .take(range.end().saturating_add(1))
        .skip(*range.start())
        .map(|char| char.value)
        .collect()
}

pub(super) fn field_at(details: &PageDetails, (x, y): (f32, f32)) -> Option<usize> {
    details
        .fields
        .iter()
        .rposition(|field| field.rect.contains(x, y))
}

/// First and last character of a mark.
fn mark_range(chars: &[PdfTextChar], mark: &PdfMark) -> Option<(usize, usize)> {
    let inside = |index: &usize| {
        chars[*index].rect.is_some_and(|rect| {
            let (x, y) = (
                (rect.left + rect.right) / 2.0,
                (rect.top + rect.bottom) / 2.0,
            );
            mark.rects.iter().any(|mark| {
                // The mark of some letters only covers their ink, lower than the whole line.
                let middle = (
                    (mark.left + mark.right) / 2.0,
                    (mark.top + mark.bottom) / 2.0,
                );
                mark.contains(x, y)
                    || mark.contains(x, middle.1) && rect.contains(x, middle.1)
                    || mark.contains(middle.0, y) && rect.contains(middle.0, y)
            })
        })
    };
    Some((
        (0..chars.len()).find(inside)?,
        (0..chars.len()).rfind(inside)?,
    ))
}

impl PdfView {
    /// Marks that the selection touches, on the pages that are already read.
    pub(super) fn selected_marks(&self) -> impl Iterator<Item = (usize, &PdfMark)> {
        self.selection.into_iter().flat_map(move |selection| {
            let (start, end) = selection.ordered();
            self.details
                .iter()
                .filter(move |(page, _)| (start.0..=end.0).contains(*page))
                .flat_map(move |(page, (_, details))| {
                    let boxes = if details.marks.is_empty() {
                        Vec::new()
                    } else {
                        selection.boxes(*page, &details.chars)
                    };
                    details
                        .marks
                        .iter()
                        .filter(move |mark| {
                            mark.rects
                                .iter()
                                .any(|rect| boxes.iter().any(|area| area.overlaps(rect)))
                        })
                        .map(move |mark| (*page, mark))
                })
        })
    }

    /// The last mark that is exactly the selection, of any kind or of one.
    pub(super) fn selected_mark(&self, style: Option<MarkStyle>) -> Option<&PdfMark> {
        let (start, end) = self.selection?.ordered();
        self.selected_marks()
            .filter(|(page, mark)| {
                style.is_none_or(|style| style == mark.style)
                    && self
                        .details(*page)
                        .and_then(|details| mark_range(&details.chars, mark))
                        .is_some_and(|(first, last)| {
                            start == (*page, first) && end == (*page, last)
                        })
            })
            .last()
            .map(|(_, mark)| mark)
    }

    /// All the text of the mark at a point of the window.
    pub(super) fn mark_under(&self, point: POINT) -> Option<Selection> {
        let (page, (x, y)) = self
            .geometry
            .page_at(point.x as f32, point.y as f32, false)?;
        let details = self.details(page)?;
        let mark = details
            .marks
            .iter()
            .rfind(|mark| mark.rects.iter().any(|rect| rect.contains(x, y)))?;
        let (first, last) = mark_range(&details.chars, mark)?;
        Some(Selection {
            anchor: (page, first),
            head: (page, last),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, y: f32) -> impl Iterator<Item = PdfTextChar> {
        text.chars()
            .enumerate()
            .map(move |(at, value)| PdfTextChar {
                value,
                rect: Some(PageRect::new(
                    at as f32 * 10.0,
                    y,
                    at as f32 * 10.0 + 10.0,
                    y + 12.0,
                )),
            })
    }

    #[test]
    fn the_mouse_finds_letters_words_and_lines() {
        let chars: Vec<_> = line("el año ", 0.0)
            .chain(line("2026, fin", 20.0))
            .collect();
        assert_eq!(char_at(&chars, (41.0, 6.0), true), Some(4));
        assert_eq!(word_at(&chars, 4), (3, 5));
        assert_eq!(page_text(&chars, 3..=5), "año");
        assert_eq!(word_at(&chars, 11), (11, 11));
        // Far to the right of the first line, but still in it.
        assert_eq!(char_at(&chars, (300.0, 5.0), false), Some(6));
        assert_eq!(char_at(&chars, (300.0, 5.0), true), None);
        assert_eq!(char_at(&[], (0.0, 0.0), false), None);
    }

    #[test]
    fn selections_work_in_both_directions_and_across_pages() {
        let chars: Vec<_> = line("hola", 0.0).chain(line("mundo", 20.0)).collect();
        let forward = Selection {
            anchor: (1, 2),
            head: (3, 5),
        };
        let backward = Selection {
            anchor: (3, 5),
            head: (1, 2),
        };
        assert_eq!(forward.ordered(), backward.ordered());
        assert_eq!(forward.on_page(0), None);
        assert_eq!(forward.on_page(1), Some(2..=usize::MAX));
        assert_eq!(backward.on_page(2), Some(0..=usize::MAX));
        assert_eq!(backward.on_page(3), Some(0..=5));
        let boxes = forward.boxes(3, &chars);
        assert_eq!(boxes.len(), 2);
        assert_eq!((boxes[1].left, boxes[1].right), (0.0, 20.0));
        assert_eq!(page_text(&chars, 5..=usize::MAX), "undo");
        let mark = PdfMark {
            style: MarkStyle::Highlight,
            rects: boxes,
            color: Some(1),
        };
        assert_eq!(mark_range(&chars, &mark), Some((0, 5)));
    }
}

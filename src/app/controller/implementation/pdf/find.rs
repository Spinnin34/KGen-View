//! State of the text search. Results arrive in parts, starting at the page on screen.

use std::ops::Range;

use crate::{
    pdf::{PdfMatch, SearchOptions},
    ui::line_edit::EditBox,
};

#[derive(Default)]
pub(super) struct Find {
    pub open: bool,
    pub edit: EditBox,
    pub options: SearchOptions,
    pub id: u32,
    /// In reading order.
    pub matches: Vec<PdfMatch>,
    pub current: Option<usize>,
    pub done: bool,
    /// Pages read so far.
    pub scanned: usize,
}

impl Find {
    /// Forgets the results and returns the number of the new search.
    pub fn restart(&mut self) -> u32 {
        self.id = self.id.wrapping_add(1);
        self.matches.clear();
        self.current = None;
        self.done = false;
        self.scanned = 0;
        self.id
    }

    /// Adds results of consecutive pages. Returns whether the first one of all is among them.
    pub fn add(&mut self, mut found: Vec<PdfMatch>) -> bool {
        let Some(page) = found.first().map(|found| found.page) else {
            return false;
        };
        // A part can wrap from the last page to the first one.
        let wrapped = found.partition_point(|found| found.page >= page);
        let start = found.drain(wrapped..).collect::<Vec<_>>();
        let first = self.current.is_none();
        for part in [found, start] {
            let Some(page) = part.first().map(|found| found.page) else {
                continue;
            };
            let at = self.matches.partition_point(|known| known.page < page);
            match &mut self.current {
                Some(current) if *current >= at => *current += part.len(),
                Some(_) => {}
                current => *current = Some(at),
            }
            self.matches.splice(at..at, part);
        }
        first
    }

    pub fn step(&mut self, forward: bool) -> Option<&PdfMatch> {
        let count = self.matches.len();
        if count == 0 {
            return None;
        }
        let next = match self.current {
            Some(current) if forward => (current + 1) % count,
            Some(current) => (current + count - 1) % count,
            None => 0,
        };
        self.current = Some(next);
        self.matches.get(next)
    }

    pub fn on_page(&self, page: usize) -> Range<usize> {
        self.matches.partition_point(|found| found.page < page)
            ..self.matches.partition_point(|found| found.page <= page)
    }

    /// Position and number of results.
    pub fn count_label(&self) -> String {
        if self.edit.line.text().trim().is_empty() || (self.matches.is_empty() && !self.done) {
            return String::new();
        }
        let more = if self.done { "" } else { "+" };
        let current = self.current.map_or(0, |current| current + 1);
        format!("{current} / {}{more}", self.matches.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::Snippet;

    fn found(pages: &[usize]) -> Vec<PdfMatch> {
        let snippet = Snippet {
            text: String::new(),
            start: 0,
            length: 0,
        };
        pages
            .iter()
            .map(|&page| PdfMatch {
                page,
                rects: Vec::new(),
                snippet: snippet.clone(),
            })
            .collect()
    }

    #[test]
    fn results_stay_in_order_and_the_chosen_one_does_not_move() {
        let mut find = Find::default();
        find.restart();
        find.edit.line.insert("a");
        assert!(!find.add(Vec::new()));
        assert_eq!(find.count_label(), "");
        // The search started on page 7 of 9.
        assert!(find.add(found(&[7, 7])));
        assert_eq!(find.step(true).map(|found| found.page), Some(7));
        assert!(!find.add(found(&[8, 0, 2])));
        assert!(!find.add(found(&[3, 5])));
        let pages: Vec<_> = find.matches.iter().map(|found| found.page).collect();
        assert_eq!(pages, [0, 2, 3, 5, 7, 7, 8]);
        assert_eq!((find.current, find.on_page(7)), (Some(5), 4..6));
        assert_eq!(find.count_label(), "6 / 7+");
        find.done = true;
        find.step(true);
        assert_eq!(find.step(true).map(|found| found.page), Some(0));
        assert_eq!(find.step(false).map(|found| found.page), Some(8));
        find.restart();
        assert!(find.step(true).is_none() && find.on_page(7).is_empty());
    }
}

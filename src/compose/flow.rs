//! Shares the content between columns and pages: keeps headings with their text, repeats the
//! headers of tables, places footnotes at the bottom and balances the last columns.
use std::rc::Rc;

use super::draw::{Item, Look};

/// Box behind a group of chunks. It is cut where the page ends.
#[derive(Clone, Copy)]
pub(super) struct Deco {
    pub x: f32,
    pub width: f32,
    pub pad_top: f32,
    pub pad_bottom: f32,
    pub radius: f32,
    pub look: Option<Look>,
    /// Lines at the top and at the bottom: color and thickness.
    pub rules: [Option<(super::theme::Color, f32)>; 2],
}

/// How a picture meets the edges of the paper.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Edge {
    #[default]
    None,
    /// Reaches the top when it starts a page.
    Top,
    /// Covers the page.
    Page,
}

#[derive(Clone)]
pub(super) struct Outline {
    pub level: u8,
    pub text: String,
    pub anchor: Rc<str>,
}

/// Slice of content that is never divided.
#[derive(Clone, Default)]
pub(super) struct Chunk {
    /// Space above, that disappears at the top of a page.
    pub gap: f32,
    pub height: f32,
    pub items: Vec<Item>,
    /// Stays in the same page as the next one.
    pub keep: bool,
    pub decos: Vec<Rc<Deco>>,
    /// Rows to draw again when the chunk starts a page.
    pub repeat: Option<Rc<Chunk>>,
    pub notes: Vec<usize>,
    pub breaks: bool,
    pub edge: Edge,
    pub outline: Option<Outline>,
}

/// Moves the chunks with their boxes and repeated headers.
pub(super) fn shift(chunks: &mut [Chunk], dx: f32) {
    if dx == 0.0 {
        return;
    }
    // Chunks of the same box must keep sharing it.
    let mut decos: Vec<(Rc<Deco>, Rc<Deco>)> = Vec::new();
    let mut repeats: Vec<(Rc<Chunk>, Rc<Chunk>)> = Vec::new();
    for chunk in chunks {
        for item in &mut chunk.items {
            item.x += dx;
        }
        for deco in &mut chunk.decos {
            let known = decos.iter().find(|(old, _)| Rc::ptr_eq(old, deco));
            let moved = known.map(|(_, moved)| moved.clone()).unwrap_or_else(|| {
                let moved = Rc::new(Deco {
                    x: deco.x + dx,
                    ..**deco
                });
                decos.push((deco.clone(), moved.clone()));
                moved
            });
            *deco = moved;
        }
        if let Some(repeat) = &mut chunk.repeat {
            let known = repeats.iter().find(|(old, _)| Rc::ptr_eq(old, repeat));
            let moved = known.map(|(_, moved)| moved.clone()).unwrap_or_else(|| {
                let mut moved = Chunk::clone(repeat);
                for item in &mut moved.items {
                    item.x += dx;
                }
                let moved = Rc::new(moved);
                repeats.push((repeat.clone(), moved.clone()));
                moved
            });
            *repeat = moved;
        }
    }
}

/// A footnote already laid out.
pub(super) struct Note {
    pub height: f32,
    pub items: Vec<Item>,
}

/// Content of a column, from its top left corner.
#[derive(Default)]
pub(super) struct Column {
    pub items: Vec<Item>,
    pub height: f32,
    pub outlines: Vec<(f32, Outline)>,
    pub notes: Vec<usize>,
}

/// Space between the text and its notes, with the thin line.
pub(super) const NOTE_GAP: f32 = 14.0;

#[derive(Clone, Default)]
struct Cursor {
    y: f32,
    open: Vec<(Rc<Deco>, f32)>,
    empty: bool,
    notes: f32,
    seen: Vec<usize>,
}

impl Cursor {
    fn new() -> Self {
        Self {
            empty: true,
            ..Self::default()
        }
    }

    /// Advances over a chunk. Returns its position, that of its repeated header and the boxes that
    /// end before it.
    fn place(&mut self, chunk: &Chunk, notes: &[Note]) -> Placement {
        let same = self
            .open
            .iter()
            .zip(&chunk.decos)
            .take_while(|((open, _), deco)| Rc::ptr_eq(open, deco))
            .count();
        let mut placement = Placement {
            closed: self.close(same),
            ..Placement::default()
        };
        if !self.empty {
            self.y += chunk.gap;
        }
        for deco in &chunk.decos[same..] {
            self.open.push((deco.clone(), self.y));
            self.y += deco.pad_top;
        }
        if self.empty
            && let Some(header) = &chunk.repeat
        {
            placement.header = Some(self.y);
            self.y += header.height;
        }
        self.empty = false;
        placement.y = self.y;
        self.y += chunk.height;
        for note in &chunk.notes {
            if !self.seen.contains(note)
                && let Some(size) = notes.get(*note)
            {
                self.notes += size.height + if self.seen.is_empty() { NOTE_GAP } else { 0.0 };
                self.seen.push(*note);
            }
        }
        placement
    }

    fn close(&mut self, from: usize) -> Vec<(Rc<Deco>, f32, f32)> {
        let mut closed = Vec::new();
        while self.open.len() > from {
            if let Some((deco, start)) = self.open.pop() {
                self.y += deco.pad_bottom;
                closed.push((deco, start, self.y));
            }
        }
        closed
    }

    fn bottom(&self) -> f32 {
        self.y
            + self
                .open
                .iter()
                .map(|(deco, _)| deco.pad_bottom)
                .sum::<f32>()
            + self.notes
    }
}

#[derive(Default)]
struct Placement {
    y: f32,
    header: Option<f32>,
    closed: Vec<(Rc<Deco>, f32, f32)>,
}

fn background(deco: &Deco, top: f32, bottom: f32) -> Vec<Item> {
    let height = bottom - top;
    let mut items = Vec::new();
    if let Some(look) = deco.look {
        items.push(Item::rect(
            deco.x,
            top,
            deco.width,
            height,
            deco.radius,
            look,
        ));
    }
    for (rule, y) in deco.rules.into_iter().zip([top, bottom]) {
        if let Some((color, thickness)) = rule {
            items.push(Item::rule(deco.x, y, deco.width, thickness, color));
        }
    }
    items
}

/// Fills one column from the chunk `start`. Returns it with the first chunk that did not fit.
/// At least one chunk is placed when `force` is set.
pub(super) fn fill(
    chunks: &[Chunk],
    start: usize,
    height: f32,
    notes: &[Note],
    force: bool,
) -> (Column, usize) {
    let mut cursor = Cursor::new();
    let mut end = start;
    while end < chunks.len() {
        if chunks[end].breaks && end > start {
            break;
        }
        // A group that must stay together, unless it is longer than a page.
        let mut last = end;
        while chunks[last].keep && last + 1 < chunks.len() && !chunks[last + 1].breaks {
            last += 1;
        }
        let mut trial = cursor.clone();
        for chunk in &chunks[end..=last] {
            trial.place(chunk, notes);
        }
        if trial.bottom() <= height + 0.01 {
            cursor = trial;
            end = last + 1;
            continue;
        }
        if end > start || !force {
            break;
        }
        while end <= last {
            let mut trial = cursor.clone();
            trial.place(&chunks[end], notes);
            if trial.bottom() > height + 0.01 && end > start {
                break;
            }
            cursor = trial;
            end += 1;
        }
        break;
    }
    (build(&chunks[start..end], notes), end)
}

/// Lays out the chunks without any limit.
pub(super) fn build(chunks: &[Chunk], notes: &[Note]) -> Column {
    let mut cursor = Cursor::new();
    let mut column = Column::default();
    let mut boxes: Vec<(usize, f32, Vec<Item>)> = Vec::new();
    let draw = |closed: Vec<(Rc<Deco>, f32, f32)>, boxes: &mut Vec<(usize, f32, Vec<Item>)>| {
        for (deco, top, bottom) in closed {
            boxes.push((boxes.len(), top, background(&deco, top, bottom)));
        }
    };
    for chunk in chunks {
        let placement = cursor.place(chunk, notes);
        draw(placement.closed, &mut boxes);
        if let (Some(y), Some(header)) = (placement.header, &chunk.repeat) {
            column
                .items
                .extend(header.items.iter().map(|item| item.clone().moved(0.0, y)));
        }
        column.items.extend(
            chunk
                .items
                .iter()
                .map(|item| item.clone().moved(0.0, placement.y)),
        );
        if let Some(outline) = &chunk.outline {
            column.outlines.push((placement.y, outline.clone()));
        }
    }
    let closed = cursor.close(0);
    draw(closed, &mut boxes);
    // The inner boxes close first, so the reverse order paints them over the outer ones.
    let mut items: Vec<Item> = boxes
        .into_iter()
        .rev()
        .flat_map(|(_, _, box_)| box_)
        .collect();
    items.append(&mut column.items);
    column.items = items;
    column.height = cursor.y;
    column.notes = cursor.seen;
    column
}

/// The lowest height that lets the chunks fit in the columns, to end them level.
pub(super) fn balance(
    chunks: &[Chunk],
    start: usize,
    columns: usize,
    height: f32,
    notes: &[Note],
) -> f32 {
    let fits = |height: f32| {
        let mut at = start;
        for _ in 0..columns {
            let (_, end) = fill(chunks, at, height, notes, false);
            if end == at && at < chunks.len() {
                return false;
            }
            at = end;
        }
        at == chunks.len()
    };
    let (mut low, mut high) = (0.0, height);
    for _ in 0..14 {
        let middle = (low + high) / 2.0;
        if fits(middle) {
            high = middle;
        } else {
            low = middle;
        }
    }
    high
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(height: f32) -> Chunk {
        Chunk {
            height,
            gap: 10.0,
            ..Chunk::default()
        }
    }

    #[test]
    fn the_first_gap_of_a_page_disappears() {
        let chunks = vec![chunk(40.0); 5];
        let (column, end) = fill(&chunks, 0, 90.0, &[], true);
        assert_eq!((end, column.height), (2, 90.0));
        assert_eq!(fill(&chunks, 2, 90.0, &[], true).1, 4);
    }

    #[test]
    fn a_heading_moves_with_its_text() {
        let mut chunks = vec![chunk(40.0); 3];
        chunks[1].keep = true;
        assert_eq!(fill(&chunks, 0, 100.0, &[], true).1, 1);
        // Something longer than a page is divided anyway.
        assert_eq!(fill(&chunks, 1, 50.0, &[], true).1, 2);
    }

    #[test]
    fn boxes_reserve_their_padding_in_every_page() {
        let deco = Rc::new(Deco {
            x: 0.0,
            width: 100.0,
            pad_top: 10.0,
            pad_bottom: 10.0,
            radius: 0.0,
            look: Some(Look::fill(super::super::theme::Color::WHITE)),
            rules: [None; 2],
        });
        let chunks: Vec<_> = (0..4)
            .map(|_| Chunk {
                decos: vec![deco.clone()],
                gap: 0.0,
                ..chunk(40.0)
            })
            .collect();
        let (column, end) = fill(&chunks, 0, 100.0, &[], true);
        assert_eq!((end, column.height), (2, 100.0));
        assert_eq!(column.items.len(), 1);
    }

    #[test]
    fn notes_take_space_once() {
        let notes = [Note {
            height: 20.0,
            items: Vec::new(),
        }];
        let mut chunks = vec![chunk(40.0); 2];
        chunks[0].notes = vec![0];
        chunks[1].notes = vec![0];
        assert_eq!(fill(&chunks, 0, 90.0 + NOTE_GAP + 20.0, &notes, true).1, 2);
        assert_eq!(fill(&chunks, 0, 90.0 + NOTE_GAP, &notes, true).1, 1);
    }

    #[test]
    fn columns_end_level() {
        let chunks = vec![chunk(40.0); 6];
        let height = balance(&chunks, 0, 2, 1000.0, &[]);
        assert!((height - 140.0).abs() < 1.0, "{height}");
    }
}

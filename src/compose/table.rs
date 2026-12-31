//! Tables: widths from the content, repeated headers and rows that are never divided.
use std::rc::Rc;

use serde_json::Value;

use super::{
    Chunk, Color, Composer, Item, Look, Role, Scope, Span, Style,
    json::Fields,
    media::Treatment,
    plain,
    text::{ALIGNS, Align},
    theme::{TABLES, TableStyle},
};

struct Cell {
    spans: Vec<Span>,
    align: Option<Align>,
    color: Option<Color>,
    fill: Option<Color>,
    span: usize,
    image: Option<CellImage>,
}

struct CellImage {
    source: String,
    treatment: Treatment,
    alt: String,
    height: f32,
}

struct Row {
    cells: Vec<Cell>,
    fill: Option<Color>,
    bold: bool,
    color: Option<Color>,
}

#[derive(Default)]
struct ColumnSpec {
    align: Option<Align>,
    width: Option<f32>,
    color: Option<Color>,
}

/// Numbers, amounts and percentages go to the right.
pub(super) fn is_number(text: &str) -> bool {
    let text = text.trim();
    let digits = text.chars().filter(char::is_ascii_digit).count();
    digits > 0
        && text.chars().all(|value| {
            value.is_ascii_digit() || value.is_whitespace() || " .,+-−–%€$£¥()×/'’kKM".contains(value)
        })
        // Dates and ranges are words.
        && text.matches(['/', '–']).count() == 0
        // Measures such as 180 × 90 have no units to line up.
        && !text
            .split_once('×')
            .is_some_and(|(before, after)| !before.is_empty() && !after.is_empty())
        && !text.trim_start_matches(['-', '−', '+', '(']).contains('-')
}

/// Shares the width: each column gets its longest word first and the rest by its content.
fn share(minimum: &[f32], natural: &[f32], fixed: &[Option<f32>], room: f32) -> Vec<f32> {
    let least: f32 = minimum.iter().sum();
    let ideal: f32 = natural.iter().sum();
    let mut widths: Vec<f32> = if least >= room {
        minimum.iter().map(|width| width * room / least).collect()
    } else if ideal <= room {
        // The free space goes mainly to the columns with more text.
        let free = room - ideal;
        natural
            .iter()
            .map(|width| width + free * width / ideal.max(1.0))
            .collect()
    } else if let Some(widths) = keep_short(minimum, natural, room) {
        widths
    } else {
        let extra = (room - least) / (ideal - least).max(0.001);
        minimum
            .iter()
            .zip(natural)
            .map(|(least, ideal)| least + (ideal - least) * extra)
            .collect()
    };
    let asked: f32 = fixed.iter().flatten().sum();
    if asked > 0.0 && asked <= 1.001 {
        let free: f32 = widths
            .iter()
            .zip(fixed)
            .filter(|(_, fixed)| fixed.is_none())
            .map(|(width, _)| width)
            .sum();
        let rest = room * (1.0 - asked).max(0.0);
        for (width, fixed) in widths.iter_mut().zip(fixed) {
            *width = match fixed {
                Some(part) if free > 0.0 => part * room,
                Some(part) => part * room / asked,
                None => *width * rest / free.max(0.001),
            };
        }
    }
    widths
}

/// Short columns get all they ask for and the long ones share the rest.
fn keep_short(minimum: &[f32], natural: &[f32], room: f32) -> Option<Vec<f32>> {
    let mut widths = vec![None; natural.len()];
    let mut free = room;
    loop {
        let open = widths.iter().filter(|width| width.is_none()).count();
        let fair = free / open.max(1) as f32;
        let short =
            (0..natural.len()).find(|column| widths[*column].is_none() && natural[*column] <= fair);
        let Some(column) = short else { break };
        widths[column] = Some(natural[column]);
        free -= natural[column];
    }
    let open = || (0..natural.len()).filter(|column| widths[*column].is_none());
    let least: f32 = open().map(|column| minimum[column]).sum();
    let ideal: f32 = open().map(|column| natural[column]).sum();
    if ideal <= 0.0 || least > free {
        return None;
    }
    let extra = (free - least) / (ideal - least).max(0.001);
    Some(
        widths
            .iter()
            .enumerate()
            .map(|(column, width)| {
                width.unwrap_or(minimum[column] + (natural[column] - minimum[column]) * extra)
            })
            .collect(),
    )
}

impl Composer {
    fn cell(&self, value: &Value, path: String) -> Result<Cell, String> {
        let is_cell = value.as_object().is_some_and(|map| {
            ["align", "fill", "colspan", "image"]
                .iter()
                .any(|name| map.contains_key(*name))
                || map.get("text").is_some_and(Value::is_array)
        });
        if !is_cell {
            return Ok(Cell {
                spans: self.spans(value, &path)?,
                align: None,
                color: None,
                fill: None,
                span: 1,
                image: None,
            });
        }
        let mut fields = Fields::new(value, path, &self.warnings)?;
        let text = fields.take("text").cloned().unwrap_or_default();
        let mut spans = self.spans(&text, &fields.at("text"))?;
        if fields.flag("bold")?.unwrap_or(false) {
            spans.iter_mut().for_each(|span| span.bold = true);
        }
        let image = self.picture_field(&mut fields, "image")?;
        let cell = Cell {
            image: image.map(|(source, treatment, alt)| CellImage {
                source,
                treatment,
                alt,
                height: 0.0,
            }),
            spans,
            align: fields.choice("align", &ALIGNS)?,
            color: fields.color("color")?,
            fill: fields.color("fill")?,
            span: fields.number("colspan", 1.0..=50.0)?.unwrap_or(1.0) as usize,
        };
        let height = fields.number("image_height", 4.0..=600.0)?;
        let cell = Cell {
            image: cell.image.map(|image| CellImage {
                height: height.unwrap_or(self.theme.size * 4.2),
                ..image
            }),
            ..cell
        };
        fields.finish();
        Ok(cell)
    }

    fn row(&self, value: &Value, path: String) -> Result<Row, String> {
        let (cells, fill, bold, color) = match value {
            Value::Array(cells) => (cells, None, false, None),
            _ => {
                let mut fields = Fields::new(value, path.clone(), &self.warnings)?;
                let cells = fields.required_list("cells")?;
                let row = (
                    cells,
                    fields.color("fill")?,
                    fields.flag("bold")?.unwrap_or(false),
                    fields.color("color")?,
                );
                fields.finish();
                row
            }
        };
        Ok(Row {
            cells: cells
                .iter()
                .enumerate()
                .map(|(index, value)| self.cell(value, format!("{path}[{index}]")))
                .collect::<Result<_, _>>()?,
            fill,
            bold,
            color,
        })
    }

    pub(super) fn table(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let theme = self.theme.clone();
        let look = fields.choice("style", &TABLES)?.unwrap_or(theme.tables);
        let compact = fields.flag("compact")?.unwrap_or(false);
        let mut specs = Vec::new();
        let mut header = Vec::new();
        if let Some(columns) = fields.list("columns")? {
            for (index, value) in columns.iter().enumerate() {
                let place = format!("{}[{index}]", fields.at("columns"));
                if !value.is_object() {
                    header.push(self.cell(value, place)?);
                    specs.push(ColumnSpec::default());
                    continue;
                }
                let warnings = self.warnings.clone();
                let mut column = Fields::new(value, place, &warnings)?;
                let spec = ColumnSpec {
                    align: column.choice("align", &ALIGNS)?,
                    width: column.number("width", 0.02..=1.0)?,
                    color: column.color("color")?,
                };
                let title = column
                    .take("header")
                    .or(column.take("text"))
                    .cloned()
                    .unwrap_or_default();
                header.push(self.cell(&title, column.at("header"))?);
                specs.push(spec);
                column.finish();
            }
        }
        if header.iter().all(|cell| cell.spans.is_empty()) {
            header.clear();
        }
        let rows = fields.list("rows")?.map_or(&[][..], Vec::as_slice);
        let place = fields.at("rows");
        let mut body = rows
            .iter()
            .enumerate()
            .map(|(index, value)| self.row(value, format!("{place}[{index}]")))
            .collect::<Result<Vec<_>, _>>()?;
        let foot = match fields.list("footer")? {
            None => Vec::new(),
            Some(list)
                if list
                    .first()
                    .is_some_and(|row| row.is_array() || row.get("cells").is_some()) =>
            {
                list.iter()
                    .enumerate()
                    .map(|(index, value)| {
                        self.row(value, format!("{}[{index}]", fields.at("footer")))
                    })
                    .collect::<Result<_, _>>()?
            }
            Some(list) => vec![self.row(&Value::Array(list.clone()), fields.at("footer"))?],
        };
        let first_foot = body.len();
        body.extend(foot);
        let width_of = |row: &Row| row.cells.iter().map(|cell| cell.span).sum::<usize>();
        let count = body
            .iter()
            .map(width_of)
            .max()
            .unwrap_or(0)
            .max(specs.len());
        if count == 0 {
            return Err("the table is empty: give 'columns' and 'rows'.".into());
        }
        if count > 40 {
            return Err("the table has more than 40 columns.".into());
        }
        if !specs.is_empty() && body.iter().any(|row| width_of(row) != specs.len()) {
            fields.warn("some rows do not have the same cells as the columns.".into());
        }
        specs.resize_with(count, ColumnSpec::default);
        let size = scope.size
            * fields
                .number("font_scale", 0.4..=2.0)?
                .unwrap_or(if count > 7 { 0.82 } else { 0.93 });
        let header_fill = fields.color("header_fill")?;
        let header_color = fields.color("header_color")?;
        let first_header = fields.flag("row_headers")?.unwrap_or(false);
        let base = self
            .style(scope)
            .size(size)
            .leading(1.38)
            .align(Align::Left);
        let aligns: Vec<Align> = specs
            .iter()
            .enumerate()
            .map(|(column, spec)| {
                spec.align.unwrap_or_else(|| {
                    let mut texts = body[..first_foot]
                        .iter()
                        .filter(|row| row.cells.iter().all(|cell| cell.span == 1))
                        .filter_map(|row| row.cells.get(column))
                        .map(|cell| plain(&cell.spans))
                        .filter(|text| !matches!(text.trim(), "" | "-" | "–" | "—"))
                        .peekable();
                    if texts.peek().is_some() && texts.all(|text| is_number(&text)) {
                        Align::Right
                    } else {
                        Align::Left
                    }
                })
            })
            .collect();
        let pad_x = size
            * if look == TableStyle::Lines {
                0.65
            } else {
                0.85
            };
        let pad_y = size * if compact { 0.24 } else { 0.5 };
        let flush = look == TableStyle::Lines && header_fill.is_none();
        let edge = |column: usize| {
            // Without vertical lines the text meets the margins of the page.
            if flush && column == 0 { 0.0 } else { pad_x }
        };

        let mut minimum = vec![size; count];
        let mut natural = vec![size; count];
        let header_row = Row {
            cells: header,
            fill: None,
            bold: true,
            color: None,
        };
        for row in std::iter::once(&header_row).chain(&body) {
            let mut column = 0;
            for cell in &row.cells {
                if cell.span == 1 && column < count {
                    let style = base.weight(if row.bold { 600 } else { 400 });
                    let pads = edge(column) + pad_x;
                    if let Some(image) = &cell.image {
                        let picture = self.picture(&image.source)?;
                        let size = picture.size(&image.treatment);
                        let width = (image.height * size.0 / size.1).min(scope.width * 0.4) + pads;
                        minimum[column] = minimum[column].max(width);
                        natural[column] = natural[column].max(width);
                    }
                    minimum[column] =
                        minimum[column].max(self.word_width(&cell.spans, &style)? + pads);
                    natural[column] =
                        natural[column].max(self.text_width(&cell.spans, &style)? + pads + 0.5);
                }
                column += cell.span;
            }
        }
        for (least, ideal) in minimum.iter_mut().zip(&natural) {
            // A very long word may be cut.
            *least = least.min(scope.width * 0.5).min(*ideal);
        }
        let room = if fields.flag("full_width")?.unwrap_or(true) {
            scope.width
        } else {
            scope.width.min(natural.iter().sum())
        };
        if minimum.iter().sum::<f32>() > room + 1.0 {
            fields.warn(
                "the table is too wide: some words are cut. Use fewer columns, a landscape section or a smaller font_scale."
                    .into(),
            );
        }
        // The free space is for the text: a column of photos does not need it.
        let only_photos = |column: usize| {
            let mut cells = body
                .iter()
                .filter_map(|row| row.cells.get(column))
                .peekable();
            cells.peek().is_some()
                && cells.all(|cell| cell.image.is_some() && plain(&cell.spans).trim().is_empty())
        };
        let fixed: Vec<_> = specs
            .iter()
            .enumerate()
            .map(|(column, spec)| {
                spec.width
                    .or_else(|| (count > 1 && only_photos(column)).then(|| natural[column] / room))
            })
            .collect();
        let widths = share(&minimum, &natural, &fixed, room);

        let mut chunks = Vec::new();
        if let Some((mut caption, _)) = self.caption(fields, scope, "table", Align::Left)? {
            for chunk in &mut caption {
                chunk.keep = true;
            }
            caption[0].gap = scope.size * 1.3;
            chunks.append(&mut caption);
        }
        let captioned = !chunks.is_empty();
        let table = self.tree.add(scope.node, Role::Table);
        let total = body.len();
        let mut repeat = None;
        let mut lines = LineSpec {
            widths: &widths,
            aligns: &aligns,
            pad_x,
            pad_y,
            flush,
            colors: &[],
        };
        let radius = theme.radius.min(5.0);
        if !header_row.cells.is_empty() {
            let filled = look != TableStyle::Lines || header_fill.is_some();
            let paper = header_fill.unwrap_or(if filled { theme.surface } else { scope.paper });
            let ink = header_color.unwrap_or(if header_fill.is_some() {
                paper.ink()
            } else if filled {
                theme.text
            } else {
                scope.ink
            });
            let group = self.tree.add(table, Role::TableHead);
            let style = base.weight(600).color(ink).on(paper);
            let mut chunk = self.table_row(&header_row, &style, &lines, group, Kind::Header)?;
            if filled {
                let mut plate = Item::rect(0.0, 0.0, room, chunk.height, 0.0, Look::fill(paper));
                if let super::Kind::Rect { radius: corner, .. } = &mut plate.kind {
                    *corner = [radius, radius, 0.0, 0.0];
                }
                chunk.items.insert(0, plate);
                chunk
                    .items
                    .push(Item::rule(0.0, chunk.height, room, 0.9, theme.primary));
            } else {
                chunk.items.push(Item::rule(0.0, 0.0, room, 0.9, scope.ink));
                chunk
                    .items
                    .push(Item::rule(0.0, chunk.height, room, 0.7, scope.ink));
            }
            chunk.keep = total > 0;
            let mut again = chunk.clone();
            for item in &mut again.items {
                item.node = None;
            }
            again.items.retain(|item| {
                !matches!(item.kind, super::Kind::Link { .. } | super::Kind::Anchor(_))
            });
            repeat = Some(Rc::new(again));
            chunks.push(chunk);
        }
        lines.pad_y = pad_y;
        let group = self.tree.add(table, Role::TableBody);
        let columns: Vec<_> = specs.iter().map(|spec| spec.color).collect();
        for (index, row) in body.iter().enumerate() {
            // The totals and the rows with their own color do not follow the columns.
            lines.colors = if row.color.is_some() || index >= first_foot {
                &[]
            } else {
                &columns
            };
            let foot = index >= first_foot;
            let band = look == TableStyle::Striped && index % 2 == 1 && !foot && total > 6;
            let paper = row.fill.unwrap_or(if foot && look != TableStyle::Lines {
                theme.surface.mix(theme.primary, 0.09)
            } else if band {
                theme.surface
            } else {
                scope.paper
            });
            let ink = row.color.unwrap_or(if paper.contrast(scope.ink) >= 4.5 {
                scope.ink
            } else {
                paper.ink()
            });
            let style = base
                .weight(if foot || row.bold { 600 } else { 400 })
                .color(ink)
                .on(paper);
            let kind = if first_header {
                Kind::RowHeader
            } else {
                Kind::Body
            };
            let mut chunk = self.table_row(row, &style, &lines, group, kind)?;
            if paper != scope.paper {
                chunk.items.insert(
                    0,
                    Item::rect(0.0, 0.0, room, chunk.height, 0.0, Look::fill(paper)),
                );
            }
            let last = index + 1 == total;
            match look {
                TableStyle::Striped => {
                    if last || index + 1 == first_foot {
                        chunk.items.push(Item::rule(
                            0.0,
                            chunk.height,
                            room,
                            if last { 0.9 } else { 0.7 },
                            if last { theme.primary } else { theme.line },
                        ));
                    }
                }
                TableStyle::Lines => {
                    let strong = last || index + 1 == first_foot;
                    chunk.items.push(Item::rule(
                        0.0,
                        chunk.height,
                        room,
                        if last { 1.1 } else { 0.5 },
                        if strong { scope.ink } else { theme.line },
                    ));
                }
                TableStyle::Grid => {
                    chunk
                        .items
                        .push(Item::rule(0.0, chunk.height, room, 0.5, theme.line));
                    let mut x = 0.0;
                    let mut column = 0;
                    let mut edges = vec![0.0];
                    for cell in &row.cells {
                        for width in widths.iter().skip(column).take(cell.span) {
                            x += width;
                        }
                        column += cell.span;
                        edges.push(x);
                    }
                    for x in edges {
                        chunk.items.push(Item::rect(
                            x - 0.25,
                            0.0,
                            0.5,
                            chunk.height,
                            0.0,
                            Look::fill(theme.line),
                        ));
                    }
                }
            }
            if chunk.height > self.page_height {
                fields.warn(format!(
                    "the row {index} is taller than a page and gets cut."
                ));
            }
            chunk.repeat.clone_from(&repeat);
            // The last rows stay together, so a total is never alone.
            chunk.keep = !last && (index + 2 == total || index + 1 == first_foot);
            chunks.push(chunk);
        }
        if !captioned && let Some(first) = chunks.first_mut() {
            first.gap = scope.size * 1.2;
        } else if let Some(row) = chunks
            .iter_mut()
            .find(|chunk| chunk.gap == 0.0 && !chunk.items.is_empty())
        {
            row.gap = scope.size * 0.45;
        }
        Ok(chunks)
    }

    fn table_row(
        &mut self,
        row: &Row,
        style: &Style,
        spec: &LineSpec<'_>,
        group: usize,
        kind: Kind,
    ) -> Result<Chunk, String> {
        let node = self.tree.add(group, Role::Row);
        let mut parts = Vec::new();
        let mut x = 0.0;
        let mut column = 0;
        let mut height: f32 = 0.0;
        for cell in &row.cells {
            let width: f32 = spec.widths.iter().skip(column).take(cell.span).sum();
            let span = cell.span as u32;
            let role = match kind {
                Kind::Header => Role::HeaderCell(span),
                Kind::RowHeader if column == 0 => Role::RowHeader(span),
                _ => Role::Cell(span),
            };
            let cell_node = self.tree.add(node, role);
            let left = if spec.flush && column == 0 {
                0.0
            } else {
                spec.pad_x
            };
            let mut style = style.align(
                cell.align
                    .or(spec.aligns.get(column).copied())
                    .unwrap_or_default(),
            );
            if matches!(kind, Kind::RowHeader) && column == 0 {
                style = style.weight(600);
            }
            if let Some(color) = spec.colors.get(column).copied().flatten() {
                style = style.color(color);
            }
            if let Some(fill) = cell.fill {
                style = style.on(fill);
                if fill.contrast(style.color) < 4.5 {
                    style = style.color(fill.ink());
                }
            }
            if let Some(color) = cell.color {
                style = style.color(color);
            }
            let lines = self.lines(
                &cell.spans,
                &style,
                (width - left - spec.pad_x).max(4.0),
                Some(cell_node),
            )?;
            let mut tall: f32 = lines.iter().map(|line| line.height).sum();
            let mut picture = None;
            if let Some(image) = &cell.image {
                let size = self.picture(&image.source)?.size(&image.treatment);
                let room = (width - left - spec.pad_x).max(4.0);
                let across = (image.height * size.0 / size.1).min(room);
                let down = across * size.1 / size.0;
                let at = match style.align {
                    Align::Right => room - across,
                    Align::Center => (room - across) / 2.0,
                    _ => 0.0,
                };
                let node = self.tree.add(cell_node, Role::Figure(image.alt.clone()));
                picture = Some((
                    self.placed(
                        &image.source,
                        &image.treatment,
                        [at, 0.0, across, down],
                        [0.0; 4],
                        Some(node),
                    )?,
                    down + if lines.is_empty() {
                        0.0
                    } else {
                        style.size * 0.4
                    },
                ));
                tall += picture.as_ref().map_or(0.0, |(_, height)| *height);
            }
            height = height.max(tall);
            parts.push((x, left, width, tall, lines, cell.fill, picture));
            x += width;
            column += cell.span;
        }
        let height = height.max(style.size * style.leading) + spec.pad_y * 2.0;
        let mut chunk = Chunk {
            height,
            ..Chunk::default()
        };
        for (x, _, width, _, _, fill, _) in &parts {
            if let Some(fill) = fill {
                chunk
                    .items
                    .push(Item::rect(*x, 0.0, *width, height, 0.0, Look::fill(*fill)));
            }
        }
        for (x, left, _, tall, lines, _, picture) in parts {
            let mut y = if matches!(kind, Kind::Header) {
                height - spec.pad_y - tall
            } else {
                spec.pad_y
            };
            if let Some((item, height)) = picture {
                chunk.items.push(item.moved(x + left, y));
                y += height;
            }
            for line in lines {
                chunk.notes.extend(line.notes);
                chunk
                    .items
                    .extend(line.items.into_iter().map(|item| item.moved(x + left, y)));
                y += line.height;
            }
        }
        Ok(chunk)
    }
}

struct LineSpec<'a> {
    widths: &'a [f32],
    aligns: &'a [Align],
    pad_x: f32,
    pad_y: f32,
    /// The first column starts at the margin.
    flush: bool,
    /// Letters of each column.
    colors: &'a [Option<Color>],
}

#[derive(Clone, Copy)]
enum Kind {
    Header,
    RowHeader,
    Body,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_numbers_and_dates_are_not() {
        for text in ["1.234,50 €", "-12 %", "(300)", "+4.5k", "$1,200"] {
            assert!(is_number(text), "{text}");
        }
        for text in [
            "2024-05-01",
            "12/05/2024",
            "A4",
            "",
            "10–20",
            "Q1",
            "180 × 90",
        ] {
            assert!(!is_number(text), "{text}");
        }
    }

    #[test]
    fn widths_always_fill_the_room() {
        let free = [None, None, None];
        for (natural, room) in [([50.0, 60.0, 70.0], 400.0), ([500.0, 60.0, 70.0], 400.0)] {
            let widths = share(&[30.0, 30.0, 30.0], &natural, &free, room);
            assert!((widths.iter().sum::<f32>() - room).abs() < 0.1);
            assert!(widths.iter().all(|width| *width >= 30.0));
        }
        let widths = share(&[30.0; 3], &[50.0; 3], &[Some(0.5), None, None], 400.0);
        assert_eq!(widths, [200.0, 100.0, 100.0]);
    }
}

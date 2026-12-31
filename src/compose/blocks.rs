//! The blocks of a document. Each one becomes chunks that the pages share.
use std::rc::Rc;

use krilla::tagging::ListNumbering;
use serde_json::Value;

use super::{
    Chunk, Color, Composer, Heading, Item, Kind, Look, Role, Scope, Span, Style, code,
    draw::{Dash, Line, Segment},
    flow::{self, Deco},
    json::Fields,
    markdown, outline, plain,
    text::{ALIGNS, Align, Family},
    theme::HeadingStyle,
    words,
};

pub(super) const KINDS: [&str; 34] = [
    "heading",
    "paragraph",
    "lead",
    "list",
    "table",
    "image",
    "gallery",
    "feature",
    "hero",
    "svg",
    "chart",
    "code",
    "math",
    "quote",
    "callout",
    "card",
    "columns",
    "stats",
    "key_value",
    "totals",
    "timeline",
    "steps",
    "progress",
    "signature",
    "qr",
    "banner",
    "button",
    "divider",
    "spacer",
    "page_break",
    "markdown",
    "toc",
    "section",
    "group",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum CardStyle {
    /// A line over the content.
    Line,
    Fill,
    Outline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Marker {
    Bullet,
    Number,
    Letter,
    Roman,
    Check,
    Dash,
    None,
}

fn roman(mut value: usize) -> String {
    const PARTS: [(usize, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let mut text = String::new();
    for (size, digits) in PARTS {
        while value >= size {
            text.push_str(digits);
            value -= size;
        }
    }
    text
}

fn letters(mut value: usize) -> String {
    let mut text = Vec::new();
    while value > 0 {
        value -= 1;
        text.push(char::from(b'a' + (value % 26) as u8));
        value /= 26;
    }
    text.iter().rev().collect()
}

pub(super) fn slug(text: &str) -> String {
    let mut slug = String::new();
    for value in text.to_lowercase().chars() {
        if value.is_alphanumeric() {
            slug.push(value);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.trim_end_matches('-').to_owned()
}

/// The color of a kind of message, over light and dark backgrounds.
fn message(kind: &str) -> (Color, &'static str) {
    match kind {
        "tip" => (Color::hex(0x0b7a5c), "tip"),
        "important" => (Color::hex(0x6a4ce2), "important"),
        "warning" => (Color::hex(0xb46a00), "warning"),
        "danger" => (Color::hex(0xc22f2f), "danger"),
        "success" => (Color::hex(0x1f7a35), "success"),
        _ => (Color::hex(0x1f6fd6), "note"),
    }
}

fn is_emoji(value: char) -> bool {
    matches!(value, '\u{1f300}'..='\u{1faff}' | '\u{2600}'..='\u{27bf}')
}

/// Large letters need less space between them.
pub(super) fn tight(size: f32) -> f32 {
    -size * ((size - 12.0) / 24.0).clamp(0.0, 1.0) * 0.016
}

/// Quotation marks of a language.
fn quotes(lang: &str) -> (&'static str, &'static str) {
    match lang.get(..2).unwrap_or_default() {
        "es" | "it" | "pt" | "ca" | "gl" => ("«", "»"),
        "fr" => ("«\u{a0}", "\u{a0}»"),
        "de" => ("„", "“"),
        _ => ("“", "”"),
    }
}

fn check(x: f32, y: f32, size: f32, color: Color, width: f32) -> Item {
    Item::path(
        x,
        y,
        vec![
            Segment::Move(size * 0.22, size * 0.52),
            Segment::Line(size * 0.43, size * 0.72),
            Segment::Line(size * 0.79, size * 0.3),
        ],
        Look::line(color, width),
    )
}

impl Composer {
    pub(super) fn paragraph(
        &mut self,
        spans: &[Span],
        style: &Style,
        width: f32,
        node: usize,
        gap: f32,
    ) -> Result<Vec<Chunk>, String> {
        let lines = self.lines(spans, style, width, Some(node))?;
        let count = lines.len();
        Ok(lines
            .into_iter()
            .enumerate()
            .map(|(index, line)| Chunk {
                gap: if index == 0 { gap } else { 0.0 },
                height: line.height,
                items: line.items,
                notes: line.notes,
                // Never one line alone at the end or at the start of a page.
                keep: index + 1 < count && (index == 0 || index + 2 == count),
                ..Chunk::default()
            })
            .collect())
    }

    pub(super) fn blocks(
        &mut self,
        values: &[Value],
        path: &str,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        self.numbered_blocks(values, path, 0, scope)
    }

    pub(super) fn numbered_blocks(
        &mut self,
        values: &[Value],
        path: &str,
        first: usize,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        if scope.depth > 12 {
            return Err(format!("{path} is nested too deep."));
        }
        let owner = self.float.is_none();
        let mut chunks = Vec::new();
        for (index, value) in values.iter().enumerate() {
            let place = format!("{path}[{}]", first + index);
            chunks.extend(self.block(value, &place, scope).map_err(|error| {
                if error.starts_with(path) {
                    error
                } else {
                    format!("{place}: {error}")
                }
            })?);
        }
        if owner {
            chunks.extend(self.land());
        }
        Ok(chunks)
    }

    fn markdown_blocks(
        &mut self,
        text: &str,
        path: &str,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let warnings = self.warnings.clone();
        let parsed = markdown::parse(text, path, &warnings)?;
        self.blocks(&parsed.blocks, path, scope)
    }

    pub(super) fn block(
        &mut self,
        value: &Value,
        path: &str,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        if let Some(text) = value.as_str() {
            return self.markdown_blocks(text, path, scope);
        }
        if self.float.is_none() {
            return self.plain_block(value, path, scope);
        }
        // There is a picture with text beside.
        match value["type"].as_str().unwrap_or_default() {
            "markdown" | "paragraph" | "lead" => self.plain_block(value, path, scope),
            "list" | "quote" => self.narrow(value, path, scope),
            "heading" if value["level"].as_u64().unwrap_or(1) > 2 => {
                self.narrow(value, path, scope)
            }
            _ => {
                let mut chunks = self.land();
                chunks.extend(self.plain_block(value, path, scope)?);
                Ok(chunks)
            }
        }
    }

    pub(super) fn plain_block(
        &mut self,
        value: &Value,
        path: &str,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let warnings = self.warnings.clone();
        let mut fields = Fields::new(value, path.to_owned(), &warnings)?;
        let kind = fields
            .text("type")?
            .ok_or_else(|| format!("{path}.type is required: {}.", KINDS.join(", ")))?;
        // Space above, for any block.
        let gap = fields.number("gap", 0.0..=300.0)?;
        let mut chunks = match kind {
            "heading" => self.heading(&mut fields, scope)?,
            "paragraph" | "lead" => self.text_block(&mut fields, scope, kind == "lead")?,
            "list" => self.list(&mut fields, scope)?,
            "table" => self.table(&mut fields, scope)?,
            "image" => self.image(&mut fields, scope)?,
            "gallery" => self.gallery(&mut fields, scope)?,
            "feature" => self.feature(&mut fields, scope)?,
            "hero" => self.hero(&mut fields, scope)?,
            "svg" => self.svg(&mut fields, scope)?,
            "chart" => self.chart(&mut fields, scope)?,
            "code" => self.code(&mut fields, scope)?,
            "math" => self.math(&mut fields, scope)?,
            "quote" => self.quote(&mut fields, scope)?,
            "callout" => self.callout(&mut fields, scope)?,
            "card" | "group" => self.card(&mut fields, scope, kind == "card")?,
            "columns" => self.columns(&mut fields, scope)?,
            "stats" => self.stats(&mut fields, scope)?,
            "key_value" => self.key_value(&mut fields, scope)?,
            "totals" => self.totals(&mut fields, scope)?,
            "timeline" => self.timeline(&mut fields, scope, false)?,
            "steps" => self.timeline(&mut fields, scope, true)?,
            "progress" => self.progress(&mut fields, scope)?,
            "signature" => self.signature(&mut fields, scope)?,
            "qr" => self.qr(&mut fields, scope)?,
            "banner" => self.banner(&mut fields, scope)?,
            "button" => self.button(&mut fields, scope)?,
            "divider" => {
                let color = fields.color("color")?.unwrap_or(self.theme.line);
                let thickness = fields.number("thickness", 0.2..=20.0)?.unwrap_or(0.7);
                let width = fields.number("width", 0.05..=1.0)?.unwrap_or(1.0) * scope.width;
                let left = (scope.width - width) / 2.0;
                vec![Chunk {
                    gap: scope.size * 1.2,
                    height: thickness + scope.size * 0.3,
                    items: vec![Item::rule(left, thickness / 2.0, width, thickness, color)],
                    ..Chunk::default()
                }]
            }
            "spacer" => vec![Chunk {
                height: fields
                    .number("height", 0.0..=2000.0)?
                    .unwrap_or(scope.size * 2.0),
                ..Chunk::default()
            }],
            "page_break" => vec![Chunk {
                breaks: true,
                ..Chunk::default()
            }],
            "markdown" => {
                let text = fields.text("text")?.unwrap_or_default();
                self.markdown_blocks(text, path, scope)?
            }
            "toc" => {
                let title = fields.text("title")?.map(str::to_owned);
                let depth = fields.number("depth", 1.0..=6.0)?.unwrap_or(3.0) as u8;
                self.contents(title.as_deref(), depth, scope)?
            }
            "section" => {
                return Err("a section can only be at the first level of 'content'.".into());
            }
            _ => {
                return Err(format!(
                    "unknown type '{kind}'. Use one of: {}.",
                    KINDS.join(", ")
                ));
            }
        };
        if let (Some(gap), Some(first)) = (gap, chunks.first_mut()) {
            first.gap = gap;
        }
        fields.finish();
        Ok(chunks)
    }

    fn heading(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let theme = self.theme.clone();
        let level = fields.number("level", 1.0..=6.0)?.unwrap_or(1.0) as u8;
        let text = fields
            .take("text")
            .ok_or_else(|| format!("{} is required.", fields.at("text")))?;
        let mut spans = self.spans(text, &fields.at("text"))?;
        let words = plain(&spans);
        let numbered = fields.flag("numbered")?.unwrap_or(self.number_headings);
        let mut number = String::new();
        if numbered && level <= 4 {
            let at = usize::from(level) - 1;
            self.counters[at] += 1;
            self.counters[at + 1..].fill(0);
            number = self.counters[..=at]
                .iter()
                .skip_while(|count| **count == 0)
                .map(u32::to_string)
                .collect::<Vec<_>>()
                .join(".");
        }
        let mut name = fields
            .text("id")?
            .map_or_else(|| slug(&words), str::to_owned);
        if name.is_empty() {
            name = format!("h{}", self.headings.len() + 1);
        }
        let mut anchor: Rc<str> = name.as_str().into();
        let mut copy = 1;
        while self.headings.iter().any(|known| known.anchor == anchor) {
            copy += 1;
            anchor = format!("{name}-{copy}").into();
        }
        let listed = fields.flag("toc")?.unwrap_or(true);
        if listed {
            self.headings.push(Heading {
                level,
                text: words.clone(),
                number: number.clone(),
                anchor: anchor.clone(),
            });
        }
        let ratio = [2.4, 1.6, 1.25, 1.08, 1.0, 0.92][usize::from(level) - 1];
        let color = fields
            .color("color")?
            .unwrap_or(if scope.paper == theme.paper {
                theme
                    .heading_colors
                    .get(usize::from(level) - 1)
                    .or(theme.heading_colors.last())
                    .copied()
                    .unwrap_or(theme.primary)
            } else {
                scope.ink
            });
        let mut style = self
            .style(scope)
            .size(scope.size * ratio)
            .weight(theme.heading_weight.max(if level > 2 { 600 } else { 0 }))
            .color(color)
            .leading(if level < 3 { 1.14 } else { 1.25 })
            .align(fields.choice("align", &ALIGNS)?.unwrap_or(Align::Left));
        style.family = Family::Heading;
        style.tracking = tight(style.size);
        let title = if number.is_empty() {
            words.clone()
        } else {
            spans.insert(
                0,
                Span {
                    color: Some(self.quiet(scope)),
                    ..Span::plain(format!("{number}\u{2002}"))
                },
            );
            format!("{number} {words}")
        };
        let node = self
            .tree
            .add(scope.node, Role::Heading(level, title.clone()));
        let gap = scope.size * [3.0, 2.3, 1.7, 1.4, 1.2, 1.2][usize::from(level) - 1];
        let mut chunks = self.paragraph(&spans, &style, scope.width, node, gap)?;
        if theme.headings == HeadingStyle::Rule
            && level == 1
            && let Some(first) = chunks.first_mut()
        {
            // A line over the title opens the part, as in reports set on a grid.
            let space = scope.size * 0.75;
            for item in &mut first.items {
                item.y += space;
            }
            first.height += space;
            first
                .items
                .push(Item::rule(0.0, 0.0, scope.width, 0.9, color));
        }
        if let Some(first) = chunks.first_mut()
            && listed
        {
            if title.chars().any(is_emoji) {
                fields.warn("the heading has an emoji: headings look better without them.".into());
            }
            first.outline = Some(outline(level, title, anchor));
        }
        for chunk in &mut chunks {
            chunk.keep = true;
        }
        Ok(chunks)
    }

    fn text_block(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
        lead: bool,
    ) -> Result<Vec<Chunk>, String> {
        let text = fields
            .take("text")
            .ok_or_else(|| format!("{} is required.", fields.at("text")))?;
        let spans = self.spans(text, &fields.at("text"))?;
        let mut style = self.style(scope);
        if lead {
            style = style
                .size(scope.size * 1.35)
                .leading(1.42)
                .align(Align::Left);
            style = self.airy(style);
        }
        let ratio = fields.choice(
            "size",
            &[
                ("tiny", 0.72),
                ("small", 0.86),
                ("normal", 1.0),
                ("large", 1.25),
                ("huge", 2.0),
                ("display", 3.2),
            ],
        )?;
        if let Some(ratio) = ratio {
            style = style.size(scope.size * ratio);
            if ratio >= 2.0 {
                style = style
                    .leading(1.12)
                    .weight(self.theme.heading_weight)
                    .align(Align::Left);
                style.family = Family::Heading;
            }
        }
        if let Some(color) = fields.color("color")? {
            style = style.color(color);
        }
        if fields.flag("muted")?.unwrap_or(false) {
            style = style.color(self.quiet(scope));
        }
        if let Some(align) = fields.choice("align", &ALIGNS)? {
            style = style.align(align);
        }
        let indent = fields.number("indent", 0.0..=300.0)?.unwrap_or(0.0);
        let node = self.tree.add(scope.node, Role::Paragraph);
        let width = scope.width - indent;
        let gap = scope.size * 0.85;
        let mut chunks = if fields.flag("drop_cap")?.unwrap_or(false) && self.float.is_none() {
            self.drop_cap(&spans, &style, width, node, gap)?
        } else {
            self.paragraph_around(&spans, &style, width, node, gap)?
        };
        if indent > 0.0 {
            flow::shift(&mut chunks, indent);
        }
        if fields.flag("keep_with_next")?.unwrap_or(false) {
            chunks.iter_mut().for_each(|chunk| chunk.keep = true);
        }
        Ok(chunks)
    }

    fn list(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let nested = scope.depth > 0;
        let marker = fields
            .choice(
                "style",
                &[
                    ("bullet", Marker::Bullet),
                    ("number", Marker::Number),
                    ("letter", Marker::Letter),
                    ("roman", Marker::Roman),
                    ("check", Marker::Check),
                    ("dash", Marker::Dash),
                    ("none", Marker::None),
                ],
            )?
            .unwrap_or(Marker::Bullet);
        let start = fields.number("start", 0.0..=100_000.0)?.unwrap_or(1.0) as usize;
        let loose = fields.flag("loose")?.unwrap_or(false);
        let items = fields.required_list("items")?;
        let numbering = match marker {
            Marker::Number => ListNumbering::Decimal,
            Marker::Letter => ListNumbering::LowerAlpha,
            Marker::Roman => ListNumbering::LowerRoman,
            Marker::Bullet => ListNumbering::Disc,
            _ => ListNumbering::None,
        };
        let list = self.tree.add(scope.node, Role::List(numbering));
        let mut style = self.style(scope);
        let color = fields.color("color")?;
        if let Some(color) = color {
            style = style.color(color);
        }
        let marks = fields.color("marker_color")?;
        let accent = marks.unwrap_or(self.theme.accent.readable_on(scope.paper));
        let text_of = |index: usize| match marker {
            Marker::Number => format!("{}.", start + index),
            Marker::Letter => format!("{})", letters(start + index)),
            Marker::Roman => format!("{}.", roman(start + index)),
            _ => String::new(),
        };
        let widest = match marker {
            Marker::Number | Marker::Letter | Marker::Roman => {
                let mut widest: f32 = 0.0;
                for index in 0..items.len() {
                    widest = widest.max(self.text_width(&[Span::plain(text_of(index))], &style)?);
                }
                widest + scope.size * 0.6
            }
            Marker::None => 0.0,
            _ => scope.size * 1.5,
        };
        let inner = Scope {
            width: scope.width - widest,
            depth: scope.depth + 1,
            edges: None,
            ..scope
        };
        if inner.width < 20.0 {
            return Err("the list is nested too deep for its width.".into());
        }
        let first_baseline = self.first_baseline(&style)?;
        let middle = first_baseline - scope.size * 0.31;
        let mut chunks: Vec<Chunk> = Vec::new();
        for (index, value) in items.iter().enumerate() {
            let place = format!("{}[{index}]", fields.at("items"));
            let item = self.tree.add(list, Role::ListItem);
            let label = self.tree.add(item, Role::Label);
            let body = self.tree.add(item, Role::ListBody);
            let gap = if index == 0 {
                scope.size * if nested { 0.35 } else { 0.8 }
            } else {
                scope.size * if loose { 0.7 } else { 0.35 }
            };
            let mut checked = None;
            let mut content = Vec::new();
            let mut children = None;
            let mut blocks = None;
            if value.is_object() && value.get("type").is_none() {
                let warnings = self.warnings.clone();
                let mut entry = Fields::new(value, place.clone(), &warnings)?;
                if let Some(text) = entry.take("text") {
                    content = self.spans(text, &entry.at("text"))?;
                }
                checked = entry.flag("checked")?;
                children = entry.list("items")?.cloned();
                blocks = entry.list("blocks")?.cloned();
                entry.finish();
            } else {
                content = self.spans(value, &place)?;
            }
            let mut part = if content.is_empty() {
                Vec::new()
            } else {
                let node = self.tree.add(body, Role::Paragraph);
                self.paragraph(&content, &style, inner.width, node, gap)?
            };
            if let Some(blocks) = blocks {
                let mut list = self.blocks(
                    &blocks,
                    &format!("{place}.blocks"),
                    Scope {
                        node: body,
                        ..inner
                    },
                )?;
                if part.is_empty()
                    && let Some(first) = list.first_mut()
                {
                    first.gap = gap;
                }
                part.append(&mut list);
            }
            if let Some(children) = children {
                let style = match marker {
                    Marker::Number => "letter",
                    Marker::Letter => "roman",
                    Marker::Bullet => "dash",
                    Marker::Check => "check",
                    _ => "bullet",
                };
                let mut value =
                    serde_json::json!({"type": "list", "style": style, "items": children});
                for (name, color) in [("color", color), ("marker_color", marks)] {
                    if let Some(color) = color {
                        value[name] = color.to_string().into();
                    }
                }
                part.extend(self.block(
                    &value,
                    &place,
                    Scope {
                        node: body,
                        ..inner
                    },
                )?);
            }
            if part.is_empty() {
                part.push(Chunk {
                    gap,
                    height: scope.size * style.leading,
                    ..Chunk::default()
                });
            }
            flow::shift(&mut part, widest);
            let first = &mut part[0];
            let state = checked.or((marker == Marker::Check).then_some(false));
            if let Some(done) = state {
                let side = scope.size * 0.92;
                let top = middle - side / 2.0;
                if done {
                    first
                        .items
                        .push(Item::rect(0.0, top, side, side, 2.0, Look::fill(accent)));
                    first
                        .items
                        .push(check(0.0, top, side, scope.paper, side * 0.13));
                } else {
                    let line = self.quiet(scope);
                    first.items.push(Item::rect(
                        0.4,
                        top + 0.4,
                        side - 0.8,
                        side - 0.8,
                        2.0,
                        Look::line(line, 0.8),
                    ));
                }
            } else {
                match marker {
                    Marker::Bullet => first.items.push(Item::circle(
                        scope.size * 0.55,
                        middle,
                        scope.size * 0.17,
                        Look::fill(accent),
                    )),
                    Marker::Dash => first.items.push(Item::rule(
                        scope.size * 0.3,
                        middle,
                        scope.size * 0.55,
                        scope.size * 0.09,
                        accent,
                    )),
                    Marker::Number | Marker::Letter | Marker::Roman => {
                        let (items, _) = self.label(
                            &text_of(index),
                            &style.color(accent).weight(600),
                            widest - scope.size * 0.5,
                            first_baseline,
                            Align::Right,
                            Some(label),
                        )?;
                        first.items.splice(0..0, items);
                    }
                    _ => {}
                }
            }
            chunks.append(&mut part);
        }
        Ok(chunks)
    }

    /// Caption with its number, and the space it leaves.
    pub(super) fn caption(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
        word: &str,
        align: Align,
    ) -> Result<Option<(Vec<Chunk>, String)>, String> {
        let numbered = fields.flag("numbered")?.unwrap_or(true);
        let Some(value) = fields.take("caption") else {
            return Ok(None);
        };
        let mut spans = self.spans(value, &fields.at("caption"))?;
        let text = plain(&spans);
        if numbered {
            let count = if word == "table" {
                &mut self.tables
            } else {
                &mut self.figures
            };
            *count += 1;
            let label = format!("{} {count}. ", words::get(&self.lang, word));
            spans.insert(
                0,
                Span {
                    bold: true,
                    ..Span::plain(label)
                },
            );
        }
        let style = self
            .style(scope)
            .size(scope.size * 0.86)
            .color(self.quiet(scope))
            .align(align)
            .leading(1.35);
        let node = self.tree.add(scope.node, Role::Caption);
        let mut chunks = self.paragraph(&spans, &style, scope.width, node, scope.size * 0.55)?;
        let count = chunks.len();
        for chunk in chunks.iter_mut().take(count.saturating_sub(1)) {
            chunk.keep = true;
        }
        Ok(Some((chunks, text)))
    }

    fn svg(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let picture = if let Some(path) = fields.text("path")? {
            self.picture(path)?
        } else {
            let code = fields
                .text("svg")?
                .ok_or_else(|| format!("{} is required.", fields.at("svg")))?;
            self.drawing(code.as_bytes())?
        };
        let alt = Self::alt(fields)?;
        let align = fields
            .choice("align", &ALIGNS)?
            .unwrap_or(self.caption_align());
        let natural = (picture.width * 0.75 / scope.width).min(1.0);
        let mut width = fields.number("width", 0.02..=1.0)?.unwrap_or(natural) * scope.width;
        let mut height = width * picture.height / picture.width;
        let limit = self.page_height * 0.86;
        if height > limit {
            width *= limit / height;
            height = limit;
        }
        let node = self.tree.add(scope.node, Role::Figure(alt));
        let left = aligned(align, scope.width, width);
        let chunk = Chunk {
            height,
            items: vec![picture.item(left, 0.0, width, height, 0.0, Some(node))],
            ..Chunk::default()
        };
        self.with_caption(chunk, fields, scope)
    }

    fn math(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let tex = fields
            .text("tex")?
            .or(fields.text("text")?)
            .ok_or_else(|| format!("{} is required.", fields.at("tex")))?;
        let size = scope.size * fields.number("scale", 0.5..=4.0)?.unwrap_or(1.15);
        let mut formula = self.formula(tex, size, scope.ink, true)?;
        if formula.width > scope.width {
            let ratio = scope.width / formula.width * 0.98;
            if ratio < 0.6 {
                fields.warn("the formula is much wider than the page; split it in lines.".into());
            }
            formula = self.formula(tex, size * ratio, scope.ink, true)?;
        }
        let alt = fields.text("alt")?.unwrap_or(tex).to_owned();
        let node = self.tree.add(scope.node, Role::Formula(alt));
        let left = (scope.width - formula.width) / 2.0;
        let ascent = formula.ascent;
        let mut items: Vec<Item> = formula
            .items
            .into_iter()
            .map(|item| item.moved(left, ascent).tagged(Some(node)))
            .collect();
        if let Some(label) = fields.text("label")? {
            let style = self.style(scope);
            let node = self.tree.add(scope.node, Role::Paragraph);
            let (label, _) = self.label(
                &format!("({label})"),
                &style,
                scope.width,
                ascent,
                Align::Right,
                Some(node),
            )?;
            items.extend(label);
        }
        Ok(vec![Chunk {
            gap: scope.size * 1.1,
            height: ascent + formula.descent + scope.size * 0.2,
            items,
            ..Chunk::default()
        }])
    }

    fn code(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let source = fields
            .text("code")?
            .ok_or_else(|| format!("{} is required.", fields.at("code")))?
            .trim_end()
            .replace("\r\n", "\n");
        let language = fields.text("language")?.unwrap_or_default().to_owned();
        let title = fields.text("title")?.map(str::to_owned);
        let numbers = fields.flag("numbers")?.unwrap_or(false);
        let theme = self.theme.clone();
        let paper = theme.surface;
        let mut style = Style {
            family: Family::Code,
            leading: 1.45,
            align: Align::Left,
            ..self
                .style(scope)
                .size(scope.size * 0.84)
                .color(theme.text)
                .on(paper)
        };
        style.paper = paper;
        let pad = scope.size * 0.95;
        let count = source.lines().count();
        let gutter = if numbers {
            self.text_width(&[Span::plain(count.to_string())], &style)? + scope.size
        } else {
            0.0
        };
        let deco = Rc::new(Deco {
            x: 0.0,
            width: scope.width,
            pad_top: pad * 0.8,
            pad_bottom: pad * 0.8,
            radius: theme.radius,
            look: Some(Look {
                fill: Some(paper),
                line: None,
                opacity: 1.0,
            }),
            rules: [None; 2],
        });
        let mut chunks = Vec::new();
        if let Some(title) = title {
            let node = self.tree.add(scope.node, Role::Paragraph);
            let small = self
                .style(scope)
                .size(scope.size * 0.82)
                .weight(600)
                .color(self.quiet(scope))
                .align(Align::Left);
            chunks =
                self.paragraph(&[Span::plain(title)], &small, scope.width, node, scope.size)?;
            chunks.iter_mut().for_each(|chunk| chunk.keep = true);
        }
        let titled = !chunks.is_empty();
        let mut lines: Vec<Vec<Span>> = vec![Vec::new()];
        for (token, text) in code::tokens(&source, &language) {
            for (index, part) in text.split('\n').enumerate() {
                if index > 0 {
                    lines.push(Vec::new());
                }
                if !part.is_empty()
                    && let Some(line) = lines.last_mut()
                {
                    line.push(Span {
                        color: Some(token.color(theme.text, theme.muted)),
                        ..Span::plain(part)
                    });
                }
            }
        }
        let node = self.tree.add(scope.node, Role::Code);
        let total = lines.len();
        for (index, spans) in lines.iter().enumerate() {
            let mut chunk = Chunk {
                gap: match index {
                    0 if titled => scope.size * 0.4,
                    0 => scope.size,
                    _ => 0.0,
                },
                decos: vec![deco.clone()],
                keep: index == 0 && total > 1 || index + 2 == total,
                ..Chunk::default()
            };
            let rows = self.lines(spans, &style, scope.width - pad * 2.0 - gutter, Some(node))?;
            for row in rows {
                chunk.items.extend(
                    row.items
                        .into_iter()
                        .map(|item| item.moved(pad + gutter, chunk.height)),
                );
                chunk.height += row.height;
            }
            chunk.height = chunk.height.max(style.size * style.leading);
            if numbers {
                let baseline = self.first_baseline(&style)?;
                let (items, _) = self.label(
                    &(index + 1).to_string(),
                    &style.color(theme.muted),
                    pad + gutter - scope.size * 0.9,
                    baseline,
                    Align::Right,
                    None,
                )?;
                chunk.items.extend(items);
            }
            chunks.push(chunk);
        }
        Ok(chunks)
    }

    /// Content of a container: its text and its blocks.
    pub(super) fn inside(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
        style: Option<Style>,
    ) -> Result<Vec<Chunk>, String> {
        let mut chunks = Vec::new();
        if let Some(value) = fields.take("text") {
            let spans = self.spans(value, &fields.at("text"))?;
            let node = self.tree.add(scope.node, Role::Paragraph);
            let style = style.unwrap_or_else(|| self.style(scope).align(Align::Left));
            chunks = self.paragraph(&spans, &style, scope.width, node, scope.size * 0.45)?;
        }
        if let Some(blocks) = fields.list("blocks")? {
            chunks.extend(self.blocks(blocks, &fields.at("blocks"), scope)?);
        }
        Ok(chunks)
    }

    fn boxed(mut chunks: Vec<Chunk>, deco: Deco, left: f32, gap: f32) -> Vec<Chunk> {
        let deco = Rc::new(deco);
        flow::shift(&mut chunks, left);
        for chunk in &mut chunks {
            chunk.decos.insert(0, deco.clone());
        }
        if let Some(first) = chunks.first_mut() {
            first.gap = gap;
        }
        chunks
    }

    fn quote(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let theme = self.theme.clone();
        let node = self.tree.add(scope.node, Role::Quote);
        let color = fields.color("color")?;
        let spans = match fields.take("text") {
            Some(text) => self.spans(text, &fields.at("text"))?,
            None => Vec::new(),
        };
        let words = plain(&spans);
        // A short quote is a pause in the page; a long one is a paragraph with a margin.
        let short = !spans.is_empty() && words.chars().count() < 200;
        let left = if short { 0.0 } else { scope.size * 2.0 };
        let inner = Scope {
            width: scope.width - left * 2.0,
            node,
            depth: scope.depth + 1,
            edges: None,
            ..scope
        };
        let mut chunks = Vec::new();
        if !spans.is_empty() {
            let mut style = self.style(inner).align(Align::Left);
            let mut spans = spans;
            if short {
                style = style
                    .size(scope.size * if scope.width > 320.0 { 1.75 } else { 1.35 })
                    .leading(1.28)
                    .weight(theme.heading_weight.min(500))
                    .color(if scope.paper == theme.paper {
                        theme.primary
                    } else {
                        scope.ink
                    });
                style.family = Family::Heading;
                style.tracking = tight(style.size);
                if !words
                    .trim_start()
                    .starts_with(['«', '“', '"', '„', '‘', '—'])
                {
                    let (open, close) = quotes(&self.lang);
                    spans.insert(0, Span::plain(open));
                    spans.push(Span::plain(close));
                }
            }
            if let Some(color) = color {
                style = style.color(color);
            }
            let node = self.tree.add(node, Role::Paragraph);
            chunks = self.paragraph(&spans, &style, inner.width, node, 0.0)?;
        }
        chunks.extend(self.inside(fields, inner, None)?);
        if let Some(author) = fields.take("author") {
            let spans = self.spans(author, &fields.at("author"))?;
            let style = self
                .style(inner)
                .size(scope.size * 0.92)
                .color(self.quiet(scope))
                .align(Align::Left);
            let node = self.tree.add(node, Role::Paragraph);
            if let Some(last) = chunks.last_mut() {
                last.keep = true;
            }
            chunks.extend(self.paragraph(&spans, &style, inner.width, node, scope.size * 0.6)?);
        }
        flow::shift(&mut chunks, left);
        if let Some(first) = chunks.first_mut() {
            first.gap = scope.size * if short { 2.0 } else { 1.1 };
        }
        if let Some(last) = chunks.last_mut()
            && short
        {
            last.height += scope.size * 0.9;
        }
        Ok(chunks)
    }

    fn callout(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let kind = fields.text("kind")?.unwrap_or("note");
        if !["note", "tip", "important", "warning", "danger", "success"].contains(&kind) {
            return Err(format!(
                "{} must be note, tip, important, warning, danger or success.",
                fields.at("kind")
            ));
        }
        let (color, word) = message(kind);
        let color = fields
            .color("color")?
            .unwrap_or(color.readable_on(scope.paper));
        let name = words::get(&self.lang, word).to_owned();
        let title = fields.text("title")?.map(str::to_owned);
        let node = self.tree.add(scope.node, Role::Section);
        let small = self
            .style(scope)
            .weight(600)
            .color(color)
            .align(Align::Left);
        // The kind goes in its own column when there is room.
        let column = if scope.width > scope.size * 34.0 {
            (scope.width * 0.2).max(self.text_width(&[Span::plain(name.as_str())], &small)? + 12.0)
        } else {
            0.0
        };
        let inner = Scope {
            width: scope.width - column,
            node,
            depth: scope.depth + 1,
            edges: None,
            ..scope
        };
        let mut chunks = Vec::new();
        let label = self.tree.add(node, Role::Paragraph);
        if column == 0.0 {
            chunks = self.paragraph(
                &[Span::plain(name.as_str())],
                &small,
                inner.width,
                label,
                0.0,
            )?;
        }
        if let Some(title) = title.filter(|title| !title.is_empty() && *title != name) {
            let style = self.style(inner).weight(600).align(Align::Left);
            let node = self.tree.add(node, Role::Paragraph);
            chunks.extend(self.paragraph(&[Span::plain(title)], &style, inner.width, node, 0.0)?);
        }
        chunks.iter_mut().for_each(|chunk| chunk.keep = true);
        let titled = chunks.len();
        chunks.extend(self.inside(fields, inner, None)?);
        if let Some(chunk) = chunks.get_mut(titled) {
            chunk.gap = chunk.gap.min(scope.size * 0.2);
        }
        if chunks.is_empty() {
            return Err("the callout is empty: give 'text' or 'blocks'.".into());
        }
        flow::shift(&mut chunks, column);
        if column > 0.0 {
            let baseline = self.first_baseline(&small)?;
            let (items, _) = self.label(&name, &small, 0.0, baseline, Align::Left, Some(label))?;
            chunks[0].items.splice(0..0, items);
        }
        let deco = Deco {
            x: 0.0,
            width: scope.width,
            pad_top: scope.size * 0.75,
            pad_bottom: scope.size * 0.9,
            radius: 0.0,
            look: None,
            rules: [Some((color, 1.4)), Some((self.theme.line, 0.6))],
        };
        Ok(Self::boxed(chunks, deco, 0.0, scope.size * 1.5))
    }

    fn card(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
        drawn: bool,
    ) -> Result<Vec<Chunk>, String> {
        let theme = self.theme.clone();
        let fill = fields.color("fill")?;
        let accent = fields.color("accent")?;
        let image = self.picture_field(fields, "image")?;
        let look = fields
            .choice(
                "style",
                &[
                    ("line", CardStyle::Line),
                    ("fill", CardStyle::Fill),
                    ("outline", CardStyle::Outline),
                ],
            )?
            .unwrap_or(if fill.is_some() {
                CardStyle::Fill
            } else {
                CardStyle::Line
            });
        let paper = fill.unwrap_or(if drawn && look == CardStyle::Fill {
            theme.surface
        } else {
            scope.paper
        });
        let ink = if paper.contrast(theme.text) >= 5.0 {
            theme.text
        } else {
            paper.ink()
        };
        let boxed = drawn && look != CardStyle::Line || fill.is_some();
        let pad = fields.number("padding", 0.0..=100.0)?.unwrap_or(if boxed {
            scope.size * 1.5
        } else {
            0.0
        });
        let node = self.tree.add(scope.node, Role::Section);
        let inner = Scope {
            width: scope.width - pad * 2.0,
            node,
            paper,
            ink,
            depth: scope.depth + 1,
            edges: None,
            ..scope
        };
        let mut chunks = Vec::new();
        if let Some((source, treatment, alt)) = &image {
            if alt.is_empty() {
                fields.warn("give the image an 'alt' for people who cannot see it.".into());
            }
            let node = self.tree.add(node, Role::Figure(alt.clone()));
            let tall = scope.width / fields.number("image_ratio", 0.2..=6.0)?.unwrap_or(1.5);
            let corner = if boxed { theme.radius } else { 0.0 };
            let place = [-pad, -pad, scope.width, tall];
            let radius = [corner, corner, 0.0, 0.0];
            chunks.push(Chunk {
                height: tall - pad,
                items: vec![self.placed(source, treatment, place, radius, Some(node))?],
                keep: true,
                ..Chunk::default()
            });
        }
        let pictured = chunks.len();
        chunks.extend(self.opening(fields, inner, 1.25)?);
        chunks.extend(self.inside(fields, inner, None)?);
        if let (true, Some(chunk)) = (pictured > 0, chunks.get_mut(pictured)) {
            chunk.gap = scope.size * if boxed { 1.2 } else { 0.8 };
        }
        let whole = fields.flag("keep_together")?.unwrap_or(drawn);
        if chunks.is_empty() {
            return Err("the card is empty: give 'title', 'text' or 'blocks'.".into());
        }
        let height: f32 = chunks.iter().map(|chunk| chunk.height + chunk.gap).sum();
        if whole && height < self.page_height * 0.7 {
            let count = chunks.len();
            for chunk in chunks.iter_mut().take(count - 1) {
                chunk.keep = true;
            }
        }
        let border = fields
            .flag("border")?
            .unwrap_or(drawn && look == CardStyle::Outline);
        let lined = drawn && !boxed && image.is_none();
        let deco = Deco {
            x: 0.0,
            width: scope.width,
            pad_top: if lined { scope.size * 0.7 } else { pad },
            pad_bottom: pad,
            radius: if accent.is_some() { 0.0 } else { theme.radius },
            look: (boxed || border).then_some(Look {
                fill: Some(paper),
                line: border.then_some(Line {
                    color: theme.line,
                    width: 0.7,
                    dash: Dash::Solid,
                }),
                opacity: 1.0,
            }),
            rules: [
                match accent {
                    Some(color) => Some((color, 2.0)),
                    None => lined.then_some((ink, 0.8)),
                },
                None,
            ],
        };
        Ok(Self::boxed(chunks, deco, pad, scope.size * 1.4))
    }

    /// Joins several columns in a chunk. Boxes that fill their column end at the same height.
    pub(super) fn side_by_side(&self, columns: Vec<(f32, Vec<Chunk>)>, middle: bool) -> Chunk {
        let mut built: Vec<_> = columns
            .into_iter()
            .map(|(left, chunks)| {
                let boxed = chunks
                    .first()
                    .and_then(|first| first.decos.first())
                    .cloned();
                let single = boxed.filter(|deco| {
                    deco.look.is_some()
                        && chunks.iter().all(|chunk| {
                            chunk
                                .decos
                                .first()
                                .is_some_and(|other| Rc::ptr_eq(other, deco))
                        })
                });
                let notes: Vec<usize> = chunks
                    .iter()
                    .flat_map(|chunk| chunk.notes.iter().copied())
                    .collect();
                let outlines = chunks.iter().find_map(|chunk| chunk.outline.clone());
                (left, flow::build(&chunks, &[]), single, notes, outlines)
            })
            .collect();
        let height = built
            .iter()
            .map(|(_, column, ..)| column.height)
            .fold(0.0, f32::max);
        let mut chunk = Chunk {
            height,
            ..Chunk::default()
        };
        for (left, column, single, notes, outline) in &mut built {
            let free = height - column.height;
            if single.is_some() {
                // The first items are the box and its bar.
                for item in column.items.iter_mut().take(2) {
                    if let Kind::Rect { height: size, .. } = &mut item.kind
                        && item.y == 0.0
                        && (*size - column.height).abs() < 0.01
                    {
                        *size = height;
                    }
                }
            }
            let drop = if middle && single.is_none() {
                free / 2.0
            } else {
                0.0
            };
            chunk
                .items
                .extend(column.items.drain(..).map(|item| item.moved(*left, drop)));
            chunk.notes.append(notes);
            if chunk.outline.is_none() {
                chunk.outline = outline.take();
            }
        }
        chunk
    }

    fn columns(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let list = fields.required_list("columns")?;
        if list.len() > 6 {
            return Err(format!("{} admits up to 6 columns.", fields.at("columns")));
        }
        let gap = fields
            .number("column_gap", 0.0..=200.0)?
            .unwrap_or(scope.size * 1.8);
        let middle = fields
            .choice("vertical", &[("top", false), ("center", true)])?
            .unwrap_or(false);
        let weights: Vec<f32> = match fields.list("widths")? {
            Some(widths) if widths.len() == list.len() => widths
                .iter()
                .map(|width| width.as_f64().map(|width| width as f32))
                .map(|width| width.filter(|width| *width > 0.0))
                .collect::<Option<_>>()
                .ok_or_else(|| format!("{} must contain positive numbers.", fields.at("widths")))?,
            Some(_) => {
                return Err(format!(
                    "{} must have one number for each column.",
                    fields.at("widths")
                ));
            }
            None => vec![1.0; list.len()],
        };
        let total: f32 = weights.iter().sum();
        let room = scope.width - gap * (list.len() - 1) as f32;
        let mut left = 0.0;
        let mut columns = Vec::new();
        for (index, (value, weight)) in list.iter().zip(&weights).enumerate() {
            let width = room * weight / total;
            if width < 24.0 {
                return Err("the columns are too narrow.".into());
            }
            let single;
            let blocks: &[Value] = match value {
                Value::Array(blocks) => blocks,
                value => {
                    single = [value.clone()];
                    &single
                }
            };
            let inner = Scope {
                width,
                depth: scope.depth + 1,
                edges: None,
                ..scope
            };
            let place = format!("{}[{index}]", fields.at("columns"));
            columns.push((left, self.blocks(blocks, &place, inner)?));
            left += width + gap;
        }
        let chunk = self.side_by_side(columns.clone(), middle);
        if chunk.height <= self.page_height {
            return Ok(vec![Chunk {
                gap: scope.size * 1.1,
                ..chunk
            }]);
        }
        fields
            .warn("the columns are taller than a page; they are placed one after another.".into());
        Ok(columns.into_iter().flat_map(|(_, chunks)| chunks).collect())
    }

    fn stats(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let theme = self.theme.clone();
        let list = fields.required_list("items")?;
        let default = if list.len() <= 4 {
            list.len()
        } else {
            list.len().div_ceil(2).min(4)
        };
        let across = fields
            .number("columns", 1.0..=6.0)?
            .map_or(default, |count| count as usize);
        let plain_style = !fields.flag("boxed")?.unwrap_or(false);
        let gap = scope.size * if plain_style { 2.0 } else { 1.0 };
        let width = (scope.width - gap * (across - 1) as f32) / across as f32;
        let pad = if plain_style { 0.0 } else { scope.size * 1.15 };
        let paper = if plain_style {
            scope.paper
        } else {
            theme.surface
        };
        let mut chunks = Vec::new();
        for (row, group) in list.chunks(across).enumerate() {
            let mut columns = Vec::new();
            for (index, value) in group.iter().enumerate() {
                let warnings = self.warnings.clone();
                let place = format!("{}[{}]", fields.at("items"), row * across + index);
                let mut item = Fields::new(value, place, &warnings)?;
                let node = self.tree.add(scope.node, Role::Paragraph);
                let inner = Scope {
                    width: width - pad * 2.0,
                    paper,
                    ..scope
                };
                let base = self.style(inner).align(Align::Left);
                let quiet = self.quiet(inner);
                let mut parts = Vec::new();
                if let Some(label) = item.take("label") {
                    let spans = self.spans(label, "label")?;
                    parts.extend(self.paragraph(
                        &spans,
                        &base.size(scope.size * 0.88).color(quiet).leading(1.3),
                        inner.width,
                        node,
                        0.0,
                    )?);
                }
                let value = item
                    .take("value")
                    .ok_or_else(|| format!("{} is required.", item.at("value")))?;
                let spans = self.spans(value, "value")?;
                let color = item.color("color")?;
                let mut style = base
                    .size(scope.size * 3.0)
                    .weight(theme.heading_weight)
                    .leading(1.1)
                    .color(color.unwrap_or(if scope.paper == theme.paper {
                        theme.primary
                    } else {
                        scope.ink
                    }));
                style.family = Family::Heading;
                style.tracking = tight(style.size);
                // A long figure gets smaller instead of breaking in two lines.
                let natural = self.text_width(&spans, &style)?;
                if natural > inner.width {
                    style = style.size((style.size * inner.width / natural * 0.98).max(scope.size));
                }
                parts.extend(self.paragraph(
                    &spans,
                    &style,
                    inner.width,
                    node,
                    scope.size * 0.2,
                )?);
                let delta = item.take("delta");
                let trend = item.choice("trend", &[("up", 1), ("down", -1), ("flat", 0)])?;
                let good = item.flag("good")?;
                if let Some(delta) = delta {
                    let trend = trend.unwrap_or_else(|| match delta.as_str().map(str::trim) {
                        Some(text) if text.starts_with(['-', '−']) => -1,
                        Some(text) if text.starts_with('+') => 1,
                        _ => 0,
                    });
                    let spans = self.spans(delta, "delta")?;
                    let color = match good.unwrap_or(trend >= 0) {
                        _ if trend == 0 => quiet,
                        true => Color::hex(0x1f7a35).readable_on(paper),
                        false => Color::hex(0xc22f2f).readable_on(paper),
                    };
                    parts.extend(
                        self.paragraph(
                            &spans,
                            &base
                                .size(scope.size * 0.9)
                                .weight(600)
                                .color(color)
                                .leading(1.3),
                            inner.width,
                            node,
                            scope.size * 0.2,
                        )?,
                    );
                }
                if let Some(note) = item.take("note") {
                    let spans = self.spans(note, "note")?;
                    parts.extend(self.paragraph(
                        &spans,
                        &base.size(scope.size * 0.82).color(quiet).leading(1.3),
                        inner.width,
                        node,
                        scope.size * 0.2,
                    )?);
                }
                if let Some(values) = item.list("spark")? {
                    let values: Vec<f32> = values
                        .iter()
                        .filter_map(Value::as_f64)
                        .map(|value| value as f32)
                        .collect();
                    if values.len() > 1 {
                        parts.push(self.spark(&values, inner.width, scope.size * 2.2, paper));
                    }
                }
                item.finish();
                let left = index as f32 * (width + gap);
                let parts = if plain_style {
                    let deco = Deco {
                        x: 0.0,
                        width,
                        pad_top: scope.size * 0.7,
                        pad_bottom: 0.0,
                        radius: 0.0,
                        look: None,
                        rules: [Some((scope.ink, 0.8)), None],
                    };
                    Self::boxed(parts, deco, 0.0, 0.0)
                } else {
                    let deco = Deco {
                        x: 0.0,
                        width,
                        pad_top: pad * 0.9,
                        pad_bottom: pad * 0.9,
                        radius: theme.radius,
                        look: Some(Look {
                            fill: Some(paper),
                            line: None,
                            opacity: 1.0,
                        }),
                        rules: [None; 2],
                    };
                    Self::boxed(parts, deco, pad, 0.0)
                };
                columns.push((left, parts));
            }
            chunks.push(Chunk {
                gap: if row == 0 { scope.size * 2.2 } else { gap },
                ..self.side_by_side(columns, false)
            });
        }
        Ok(chunks)
    }

    fn key_value(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let pairs: Vec<(Value, Value)> = match fields.take("items") {
            Some(Value::Object(map)) => map
                .iter()
                .map(|(key, value)| (key.clone().into(), value.clone()))
                .collect(),
            Some(Value::Array(list)) => list
                .iter()
                .map(|pair| match pair {
                    Value::Array(pair) if pair.len() == 2 => {
                        Some((pair[0].clone(), pair[1].clone()))
                    }
                    Value::Object(pair) => {
                        let key = pair.get("label").or(pair.get("key"))?;
                        Some((key.clone(), pair.get("value")?.clone()))
                    }
                    _ => None,
                })
                .collect::<Option<_>>()
                .ok_or_else(|| format!("{} must be pairs [label, value].", fields.at("items")))?,
            _ => {
                return Err(format!(
                    "{} is required: an object or a list of pairs.",
                    fields.at("items")
                ));
            }
        };
        let across = fields.number("columns", 1.0..=4.0)?.unwrap_or(1.0) as usize;
        let stacked = fields
            .choice("layout", &[("side", false), ("stacked", true)])?
            .unwrap_or(false);
        let rules = fields.flag("lines")?.unwrap_or(!stacked && across == 1);
        let gap = scope.size * 2.0;
        let width = (scope.width - gap * (across - 1) as f32) / across as f32;
        let base = self.style(scope).align(Align::Left);
        let label_style = base.color(self.quiet(scope));
        let mut label_width: f32 = 0.0;
        for (key, _) in &pairs {
            let spans = self.spans(key, "label")?;
            label_width = label_width.max(self.text_width(&spans, &label_style)?);
        }
        let label_width = (label_width + scope.size * 1.4).min(width * 0.46);
        let mut chunks = Vec::new();
        for (row, group) in pairs.chunks(across).enumerate() {
            let mut columns = Vec::new();
            for (index, (key, value)) in group.iter().enumerate() {
                let node = self.tree.add(scope.node, Role::Paragraph);
                let left = index as f32 * (width + gap);
                let key = self.spans(key, "label")?;
                let value = self.spans(value, "value")?;
                if stacked {
                    let mut parts = self.paragraph(
                        &key,
                        &label_style.size(scope.size * 0.84).leading(1.3),
                        width,
                        node,
                        0.0,
                    )?;
                    parts.extend(self.paragraph(
                        &value,
                        &base.weight(600).leading(1.35),
                        width,
                        node,
                        1.0,
                    )?);
                    columns.push((left, parts));
                } else {
                    columns.push((
                        left,
                        self.paragraph(&key, &label_style, label_width - 6.0, node, 0.0)?,
                    ));
                    columns.push((
                        left + label_width,
                        self.paragraph(&value, &base, width - label_width, node, 0.0)?,
                    ));
                }
            }
            let mut chunk = self.side_by_side(columns, false);
            chunk.gap = scope.size
                * match (row, stacked, rules) {
                    (0, ..) => 0.9,
                    (_, true, _) => 0.9,
                    (_, _, true) => 0.35,
                    _ => 0.2,
                };
            if rules && row + 1 < pairs.len().div_ceil(across) {
                chunk.height += scope.size * 0.35;
                chunk.items.push(Item::rule(
                    0.0,
                    chunk.height,
                    scope.width,
                    0.5,
                    self.theme.line,
                ));
            }
            chunks.push(chunk);
        }
        Ok(chunks)
    }

    fn totals(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let list = fields.required_list("items")?;
        let width = scope.width * fields.number("width", 0.2..=1.0)?.unwrap_or(0.44);
        let left = scope.width - width;
        let theme = self.theme.clone();
        let mut chunks: Vec<Chunk> = Vec::new();
        for (index, value) in list.iter().enumerate() {
            let warnings = self.warnings.clone();
            let place = format!("{}[{index}]", fields.at("items"));
            let mut item = Fields::new(value, place, &warnings)?;
            let strong = item.flag("strong")?.unwrap_or(false);
            let label = item.take("label").cloned().unwrap_or_default();
            let amount = item
                .take("value")
                .cloned()
                .ok_or_else(|| format!("{} is required.", item.at("value")))?;
            item.finish();
            let inner = Scope {
                size: scope.size * if strong { 1.3 } else { 1.0 },
                ..scope
            };
            let pad = 0.0;
            let style = self
                .style(inner)
                .align(Align::Left)
                .weight(if strong { 700 } else { 400 });
            let node = self.tree.add(scope.node, Role::Paragraph);
            let label = self.spans(&label, "label")?;
            let amount = self.spans(&amount, "value")?;
            let amount_width = self.text_width(&amount, &style)?.min(width * 0.6);
            let label_color = if strong { scope.ink } else { self.quiet(scope) };
            let columns = vec![
                (
                    left + pad,
                    self.paragraph(
                        &label,
                        &style.color(label_color),
                        width - amount_width - scope.size,
                        node,
                        0.0,
                    )?,
                ),
                (
                    left + width - pad - amount_width - 1.0,
                    self.paragraph(
                        &amount,
                        &style.align(Align::Right),
                        amount_width + 1.0,
                        node,
                        0.0,
                    )?,
                ),
            ];
            let mut chunk = self.side_by_side(columns, false);
            let air = scope.size * if strong { 0.6 } else { 0.32 };
            chunk.items = chunk
                .items
                .into_iter()
                .map(|item| item.moved(0.0, air))
                .collect();
            chunk.height += air * 2.0;
            if strong {
                chunk
                    .items
                    .push(Item::rule(left, 0.0, width, 1.2, scope.ink));
            } else {
                chunk
                    .items
                    .push(Item::rule(left, chunk.height, width, 0.5, theme.line));
            }
            chunk.gap = match index {
                0 => scope.size,
                _ => 0.0,
            };
            chunk.keep = index + 1 < list.len();
            chunks.push(chunk);
        }
        Ok(chunks)
    }

    /// Dates, or numbers, in a column and what happens in the other one.
    fn timeline(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
        steps: bool,
    ) -> Result<Vec<Chunk>, String> {
        let theme = self.theme.clone();
        let list = fields.required_list("items")?;
        let size = scope.size;
        let mut number = self
            .style(scope)
            .size(size * 2.1)
            .weight(theme.heading_weight)
            .color(theme.accent.readable_on(scope.paper))
            .align(Align::Left)
            .leading(1.0);
        number.family = Family::Heading;
        number.tracking = tight(number.size);
        let quiet = self
            .style(scope)
            .color(self.quiet(scope))
            .align(Align::Left);
        let left = if steps {
            self.text_width(&[Span::plain(list.len().to_string())], &number)? + size * 1.8
        } else {
            (scope.width * 0.22).max(size * 6.0)
        };
        let inner = Scope {
            width: scope.width - left,
            depth: scope.depth + 1,
            edges: None,
            ..scope
        };
        let mut chunks: Vec<Chunk> = Vec::new();
        for (index, value) in list.iter().enumerate() {
            let warnings = self.warnings.clone();
            let place = format!("{}[{index}]", fields.at("items"));
            let mut item = Fields::new(value, place, &warnings)?;
            let node = self.tree.add(scope.node, Role::Section);
            let inner = Scope { node, ..inner };
            let mark = self.tree.add(node, Role::Paragraph);
            let date = item.take("date");
            let side = if steps {
                self.paragraph(
                    &[Span::plain((index + 1).to_string())],
                    &number,
                    left,
                    mark,
                    0.0,
                )?
            } else {
                match date {
                    Some(date) => {
                        let spans = self.spans(date, "date")?;
                        self.paragraph(&spans, &quiet, left - size, mark, 0.0)?
                    }
                    None => Vec::new(),
                }
            };
            let mut parts = Vec::new();
            if let Some(title) = item.take("title") {
                let spans = self.spans(title, "title")?;
                let node = self.tree.add(node, Role::Paragraph);
                let mut style = self
                    .style(inner)
                    .size(size * if steps { 1.15 } else { 1.0 })
                    .weight(600)
                    .align(Align::Left);
                if steps {
                    style.family = Family::Heading;
                    style.leading = 1.3;
                }
                parts.extend(self.paragraph(&spans, &style, inner.width, node, 0.0)?);
            }
            let titled = parts.len();
            parts.extend(self.inside(&mut item, inner, None)?);
            if let (true, Some(chunk)) = (titled > 0, parts.get_mut(titled)) {
                chunk.gap = chunk.gap.min(size * 0.2);
            }
            item.finish();
            if parts.is_empty() {
                return Err(format!("{}[{index}] is empty.", fields.at("items")));
            }
            let mut chunk = self.side_by_side(vec![(0.0, side), (left, parts)], false);
            let air = size * 0.75;
            for item in &mut chunk.items {
                item.y += air;
            }
            chunk.height += air * 1.6;
            chunk
                .items
                .push(Item::rule(0.0, 0.0, scope.width, 0.6, theme.line));
            chunk.gap = if index == 0 { size * 1.3 } else { 0.0 };
            chunks.push(chunk);
        }
        Ok(chunks)
    }

    fn progress(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let list = fields.required_list("items")?;
        let mut chunks = Vec::new();
        let color = fields.color("color")?.unwrap_or(self.theme.accent);
        for (index, value) in list.iter().enumerate() {
            let warnings = self.warnings.clone();
            let place = format!("{}[{index}]", fields.at("items"));
            let mut item = Fields::new(value, place, &warnings)?;
            let label = item.take("label").cloned().unwrap_or_default();
            let max = item.number("max", 0.0001..=1.0e12)?.unwrap_or(100.0);
            let amount = item
                .number("value", 0.0..=1.0e12)?
                .ok_or_else(|| format!("{} is required.", item.at("value")))?;
            let shown = match item.text("text")? {
                Some(text) => text.to_owned(),
                None => format!("{:.0} %", amount / max * 100.0),
            };
            let color = item.color("color")?.unwrap_or(color);
            item.finish();
            let node = self.tree.add(scope.node, Role::Paragraph);
            let style = self.style(scope).align(Align::Left);
            let label = self.spans(&label, "label")?;
            let shown = [Span {
                bold: true,
                ..Span::plain(shown)
            }];
            let number = self.text_width(&shown, &style)? + 2.0;
            let columns = vec![
                (
                    0.0,
                    self.paragraph(&label, &style, scope.width - number - 10.0, node, 0.0)?,
                ),
                (
                    scope.width - number,
                    self.paragraph(&shown, &style.align(Align::Right), number, node, 0.0)?,
                ),
            ];
            let mut chunk = self.side_by_side(columns, false);
            let thick = scope.size * 0.36;
            let y = chunk.height + scope.size * 0.2;
            let part = (amount / max).clamp(0.0, 1.0) * scope.width;
            chunk.items.push(Item::rect(
                0.0,
                y,
                scope.width,
                thick,
                0.0,
                Look::fill(scope.paper.mix(scope.ink, 0.1)),
            ));
            if part > 0.0 {
                chunk
                    .items
                    .push(Item::rect(0.0, y, part, thick, 0.0, Look::fill(color)));
            }
            chunk.height = y + thick;
            chunk.gap = scope.size * if index == 0 { 1.0 } else { 0.8 };
            chunks.push(chunk);
        }
        Ok(chunks)
    }

    fn signature(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let list = fields.required_list("items")?;
        let across = list.len().clamp(1, 3);
        let gap = scope.size * 3.0;
        let width = ((scope.width - gap * (across - 1) as f32) / across as f32).min(230.0);
        let align = fields.choice("align", &ALIGNS)?.unwrap_or(Align::Left);
        let step = if across == 1 {
            0.0
        } else {
            (scope.width - width) / (across - 1) as f32
        };
        let space = scope.size * 4.2;
        let mut chunks = Vec::new();
        for (row, group) in list.chunks(across).enumerate() {
            let mut columns = Vec::new();
            let mut marks = Vec::new();
            for (index, value) in group.iter().enumerate() {
                let warnings = self.warnings.clone();
                let place = format!("{}[{}]", fields.at("items"), row * across + index);
                let mut item = Fields::new(value, place, &warnings)?;
                let left = if across == 1 {
                    aligned(align, scope.width, width)
                } else {
                    index as f32 * step
                };
                let node = self.tree.add(scope.node, Role::Paragraph);
                let base = self.style(scope).align(Align::Center).leading(1.4);
                let mut parts = Vec::new();
                for (name, style) in [
                    ("name", base.weight(600)),
                    ("role", base.size(scope.size * 0.9).color(self.quiet(scope))),
                    ("date", base.size(scope.size * 0.9).color(self.quiet(scope))),
                ] {
                    if let Some(value) = item.take(name) {
                        let spans = self.spans(value, name)?;
                        parts.extend(self.paragraph(&spans, &style, width, node, 0.0)?);
                    }
                }
                if let Some(path) = item.text("image")? {
                    let picture = self.picture(path)?;
                    let height = (space * 0.9).min(width * picture.height / picture.width);
                    let across = height * picture.width / picture.height;
                    let figure = self.tree.add(scope.node, Role::Figure("Firma".to_owned()));
                    marks.push(picture.item(
                        left + (width - across) / 2.0,
                        space - height - 2.0,
                        across,
                        height,
                        0.0,
                        Some(figure),
                    ));
                }
                item.finish();
                marks.push(Item::rule(left, space, width, 0.8, self.theme.muted));
                columns.push((left, parts));
            }
            let mut chunk = self.side_by_side(columns, false);
            chunk.items = marks
                .into_iter()
                .chain(
                    chunk
                        .items
                        .into_iter()
                        .map(|item| item.moved(0.0, space + scope.size * 0.4)),
                )
                .collect();
            chunk.height += space + scope.size * 0.4;
            chunk.gap = scope.size * 1.5;
            chunks.push(chunk);
        }
        Ok(chunks)
    }

    fn qr(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let data = fields
            .text("data")?
            .ok_or_else(|| format!("{} is required.", fields.at("data")))?;
        let size = fields.number("size", 30.0..=600.0)?.unwrap_or(96.0);
        let align = fields.choice("align", &ALIGNS)?.unwrap_or(Align::Center);
        let code = qrcodegen::QrCode::encode_text(data, qrcodegen::QrCodeEcc::Medium)
            .map_err(|_| "the text is too long for a QR code.")?;
        let alt = fields
            .text("alt")?
            .map_or_else(|| format!("QR: {data}"), str::to_owned);
        let count = code.size();
        // The quiet border is part of the code.
        let cell = size / (count + 8) as f32;
        let left = aligned(align, scope.width, size);
        let mut segments = Vec::new();
        for y in 0..count {
            let mut x = 0;
            while x < count {
                if !code.get_module(x, y) {
                    x += 1;
                    continue;
                }
                let start = x;
                while x < count && code.get_module(x, y) {
                    x += 1;
                }
                let (l, r) = ((start + 4) as f32 * cell, (x + 4) as f32 * cell);
                let (t, b) = ((y + 4) as f32 * cell, (y + 5) as f32 * cell);
                segments.extend([
                    Segment::Move(l, t),
                    Segment::Line(r, t),
                    Segment::Line(r, b),
                    Segment::Line(l, b),
                    Segment::Close,
                ]);
            }
        }
        let node = self.tree.add(scope.node, Role::Figure(alt));
        let chunk = Chunk {
            height: size,
            items: vec![
                Item::rect(left, 0.0, size, size, 0.0, Look::fill(Color::WHITE)),
                Item::path(left, 0.0, segments, Look::fill(Color::hex(0))).tagged(Some(node)),
            ],
            ..Chunk::default()
        };
        self.with_caption(chunk, fields, scope)
    }

    fn banner(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let theme = self.theme.clone();
        let paper = fields.color("fill")?.unwrap_or(theme.primary);
        let ink = paper.ink();
        let align = fields.choice("align", &ALIGNS)?.unwrap_or(Align::Left);
        let pad = scope.size * 2.2;
        let node = self.tree.add(scope.node, Role::Section);
        let inner = Scope {
            width: scope.width - pad * 2.0,
            node,
            paper,
            ink,
            depth: scope.depth + 1,
            edges: None,
            ..scope
        };
        let mut chunks = Vec::new();
        if let Some(title) = fields.take("title") {
            let spans = self.spans(title, "title")?;
            let mut style = self
                .style(inner)
                .size(scope.size * 1.9)
                .weight(theme.heading_weight)
                .leading(1.2)
                .align(align);
            style.family = Family::Heading;
            let node = self.tree.add(node, Role::Paragraph);
            chunks = self.paragraph(&spans, &style, inner.width, node, 0.0)?;
        }
        let style = self
            .style(inner)
            .size(scope.size * 1.1)
            .align(align)
            .color(ink.mix(paper, 0.12));
        chunks.extend(self.inside(fields, inner, Some(style))?);
        if chunks.is_empty() {
            return Err("the banner is empty: give 'title', 'text' or 'blocks'.".into());
        }
        let count = chunks.len();
        for chunk in chunks.iter_mut().take(count - 1) {
            chunk.keep = true;
        }
        let deco = Deco {
            x: 0.0,
            width: scope.width,
            pad_top: pad * 0.95,
            pad_bottom: pad,
            radius: theme.radius,
            look: Some(Look::fill(paper)),
            rules: [None; 2],
        };
        Ok(Self::boxed(chunks, deco, pad, scope.size * 1.3))
    }

    fn button(&mut self, fields: &mut Fields<'_>, scope: Scope) -> Result<Vec<Chunk>, String> {
        let text = fields
            .text("text")?
            .ok_or_else(|| format!("{} is required.", fields.at("text")))?;
        let url = fields
            .text("url")?
            .ok_or_else(|| format!("{} is required.", fields.at("url")))?;
        let align = fields.choice("align", &ALIGNS)?.unwrap_or(Align::Left);
        let fill = fields
            .color("fill")?
            .unwrap_or(if scope.paper == self.theme.paper {
                self.theme.accent
            } else {
                scope.ink
            });
        let paragraph = self.tree.add(scope.node, Role::Paragraph);
        let node = self.tree.inline(paragraph, Role::Link);
        let style = self.style(scope).weight(600).color(fill.ink());
        let height = scope.size * 2.6;
        let face = self.face(Family::Body, 600, false)?;
        let baseline = height / 2.0 + face.cap_height * scope.size / 2.0;
        let (items, width) = self.label(text, &style, 0.0, baseline, Align::Left, Some(node))?;
        let full = width + scope.size * 3.0;
        let left = aligned(align, scope.width, full);
        let mut all = vec![Item::rect(
            left,
            0.0,
            full,
            height,
            self.theme.radius.min(height / 2.0),
            Look::fill(fill),
        )];
        all.extend(
            items
                .into_iter()
                .map(|item| item.moved(left + scope.size * 1.5, 0.0)),
        );
        all.push(Item::new(
            left,
            0.0,
            Some(node),
            Kind::Link {
                width: full,
                height,
                target: url.into(),
            },
        ));
        Ok(vec![Chunk {
            gap: scope.size * 1.1,
            height,
            items: all,
            ..Chunk::default()
        }])
    }
}

pub(super) fn aligned(align: Align, room: f32, width: f32) -> f32 {
    match align {
        Align::Center => (room - width) / 2.0,
        Align::Right => room - width,
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_count_in_letters_and_roman_numbers() {
        assert_eq!(roman(1994), "mcmxciv");
        assert_eq!(
            [1, 26, 27, 52, 703].map(letters),
            ["a", "z", "aa", "az", "aaa"]
        );
        assert_eq!(slug("¿Qué es KGen 2.0?"), "qué-es-kgen-2-0");
    }
}

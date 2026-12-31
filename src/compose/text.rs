//! Rich text: from marked up strings to lines of glyphs. Each paragraph chooses all its line ends
//! together, so words do not leave rivers or loose lines.
use std::{ops::Range, rc::Rc};

use hypher::Lang;
use krilla::text::KrillaGlyph;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use serde_json::{Map, Value};

use super::{
    Composer,
    draw::{Item, Kind, Look, NodeId, TextRun},
    fonts::{self, Face},
    json,
    theme::Color,
    tree::Role,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Rise {
    #[default]
    None,
    Super,
    Sub,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub underline: bool,
    /// Background, as with a marker pen.
    pub mark: Option<Color>,
    pub small: bool,
    /// Points. The one of the paragraph by default.
    pub size: Option<f32>,
    pub rise: Rise,
    pub color: Option<Color>,
    pub link: Option<String>,
    /// Identifier of a footnote. The text is ignored.
    pub note: Option<String>,
    pub note_text: Option<Value>,
    /// The text is a formula.
    pub math: bool,
}

impl Span {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("text".into(), self.text.clone().into());
        for (name, value) in [
            ("bold", self.bold),
            ("italic", self.italic),
            ("code", self.code),
            ("strike", self.strike),
            ("underline", self.underline),
            ("small", self.small),
            ("superscript", self.rise == Rise::Super),
            ("subscript", self.rise == Rise::Sub),
            ("math", self.math),
        ] {
            if value {
                map.insert(name.into(), true.into());
            }
        }
        for (name, color) in [("color", self.color), ("highlight", self.mark)] {
            if let Some(color) = color {
                map.insert(name.into(), color.to_string().into());
            }
        }
        if let Some(size) = self.size {
            map.insert("size".into(), size.into());
        }
        if let Some(link) = &self.link {
            map.insert("link".into(), link.clone().into());
        }
        if let Some(note) = &self.note {
            map.insert("note".into(), note.clone().into());
        }
        Value::Object(map)
    }
}

/// Yellow of a marker pen.
const MARKER: Color = Color::hex(0xffe58a);

/// What the attributes of a tag say, also the ones of its `style`: `color="red"` and
/// `style="color: red"` are the same.
fn declarations(tag: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut rest = tag.split_once(char::is_whitespace).map_or("", |tag| tag.1);
    while let Some((name, after)) = rest.split_once('=') {
        let name = name.trim().to_ascii_lowercase();
        let after = after.trim_start();
        let (value, next) = match after.chars().next() {
            Some(quote @ ('"' | '\'')) => after[1..].split_once(quote).unwrap_or((&after[1..], "")),
            _ => after.split_once(char::is_whitespace).unwrap_or((after, "")),
        };
        if name == "style" {
            found.extend(
                value
                    .split(';')
                    .filter_map(|part| part.split_once(':'))
                    .map(|(name, value)| {
                        (name.trim().to_ascii_lowercase(), value.trim().to_owned())
                    }),
            );
        } else {
            found.push((name, value.trim().to_owned()));
        }
        rest = next;
    }
    found
}

/// Applies the style of a `<span>`, `<font>` or `<mark>`.
fn restyle(span: &mut Span, tag: &str, marker: bool) {
    for (name, value) in declarations(tag) {
        match name.as_str() {
            // In a marker, its only color is the one of the background.
            "color" if marker && !tag.contains("style") => {
                span.mark = Color::parse(&value).or(span.mark);
            }
            "color" => span.color = Color::parse(&value).or(span.color),
            "background" | "background-color" => span.mark = Color::parse(&value).or(span.mark),
            "font-size" => {
                let end = value
                    .find(|part: char| !part.is_ascii_digit() && part != '.')
                    .unwrap_or(value.len());
                let size = value[..end].parse::<f32>().ok();
                span.size = match (size, value[end..].trim()) {
                    (Some(size), "" | "pt") => Some(size),
                    (Some(size), "px") => Some(size * 0.75),
                    _ => None,
                }
                .filter(|size| SIZES.contains(size))
                .or(span.size);
            }
            "font-weight" => {
                span.bold = value.starts_with("bold") || value.parse().is_ok_and(|w: u16| w >= 600);
            }
            "font-style" => span.italic = value == "italic",
            "text-decoration" => {
                span.underline |= value.contains("underline");
                span.strike |= value.contains("line-through");
            }
            _ => {}
        }
    }
}

const SIZES: std::ops::RangeInclusive<f32> = 4.0..=200.0;

pub(super) const MARKDOWN: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_OLD_FOOTNOTES)
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_HEADING_ATTRIBUTES)
    .union(Options::ENABLE_YAML_STYLE_METADATA_BLOCKS)
    .union(Options::ENABLE_MATH)
    .union(Options::ENABLE_GFM)
    .union(Options::ENABLE_DEFINITION_LIST);

/// Follows the inline events of Markdown and keeps the style of each piece of text.
#[derive(Default)]
pub(super) struct Inline {
    pub spans: Vec<Span>,
    stack: Vec<(&'static str, Span)>,
    now: Span,
}

impl Inline {
    fn open(&mut self, name: &'static str, change: impl FnOnce(&mut Span)) {
        self.stack.push((name, self.now.clone()));
        change(&mut self.now);
    }

    fn close(&mut self, name: &str) {
        if let Some(at) = self.stack.iter().rposition(|(open, _)| *open == name) {
            self.now = self.stack.swap_remove(at).1;
            self.stack.truncate(at);
        }
    }

    fn push(&mut self, text: &str) {
        match self.spans.last_mut() {
            Some(last)
                if last.note.is_none()
                    && !last.math
                    && Span {
                        text: String::new(),
                        ..last.clone()
                    } == self.now =>
            {
                last.text.push_str(text);
            }
            _ => self.spans.push(Span {
                text: text.to_owned(),
                ..self.now.clone()
            }),
        }
    }

    /// Returns false when the event is not inline.
    pub fn event(&mut self, event: &Event<'_>) -> bool {
        match event {
            Event::Text(text) => self.push(text),
            Event::Code(text) => {
                self.open("code", |span| span.code = true);
                self.push(text);
                self.close("code");
            }
            Event::SoftBreak => self.push(" "),
            Event::HardBreak => self.push("\n"),
            Event::InlineMath(text) | Event::DisplayMath(text) => self.spans.push(Span {
                text: text.to_string(),
                math: true,
                ..self.now.clone()
            }),
            Event::FootnoteReference(name) => self.spans.push(Span {
                note: Some(name.to_string()),
                ..self.now.clone()
            }),
            Event::Start(Tag::Strong) => self.open("strong", |span| span.bold = true),
            Event::Start(Tag::Emphasis) => self.open("em", |span| span.italic = true),
            Event::Start(Tag::Strikethrough) => self.open("del", |span| span.strike = true),
            Event::Start(Tag::Link { dest_url, .. }) => {
                let target = dest_url.to_string();
                self.open("a", |span| span.link = Some(target));
            }
            Event::End(TagEnd::Strong) => self.close("strong"),
            Event::End(TagEnd::Emphasis) => self.close("em"),
            Event::End(TagEnd::Strikethrough) => self.close("del"),
            Event::End(TagEnd::Link) => self.close("a"),
            Event::InlineHtml(html) => self.html(html),
            _ => return false,
        }
        true
    }

    fn html(&mut self, html: &str) {
        let tag = html.trim_matches(['<', '>', '/', ' ']);
        let name = tag
            .split([' ', '='])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let closing = html.starts_with("</");
        let mut style = |name: &'static str, change: fn(&mut Span)| {
            if closing {
                self.close(name);
            } else {
                self.open(name, change);
            }
        };
        match name.as_str() {
            "br" => self.push("\n"),
            "b" => style("b", |span| span.bold = true),
            "i" => style("i", |span| span.italic = true),
            "u" => style("u", |span| span.underline = true),
            "s" => style("s", |span| span.strike = true),
            "sub" => style("sub", |span| span.rise = Rise::Sub),
            "sup" => style("sup", |span| span.rise = Rise::Super),
            "small" => style("small", |span| span.small = true),
            "kbd" => style("kbd", |span| span.code = true),
            "mark" | "span" | "font" => {
                let name = if name == "mark" { "mark" } else { "span" };
                if closing {
                    self.close(name);
                } else {
                    let marker = name == "mark";
                    self.open(name, |span| {
                        if marker {
                            span.mark = Some(MARKER);
                        }
                        restyle(span, tag, marker);
                    });
                }
            }
            _ => self.push(html),
        }
    }
}

/// Markdown inside a sentence. Line breaks are kept.
pub(super) fn parse_inline(text: &str) -> Vec<Span> {
    let mut inline = Inline::default();
    for (index, line) in text.split('\n').enumerate() {
        if index > 0 {
            inline.push("\n");
        }
        let line = line.trim_end_matches('\r');
        let start = line.trim_start();
        let is_paragraph = |line: &str| {
            let mut events = Parser::new_ext(line, MARKDOWN);
            matches!(events.next(), Some(Event::Start(Tag::Paragraph)))
                && !events.any(|event| matches!(event, Event::Start(Tag::Paragraph)))
        };
        // A sentence may start like a list or a heading: "2024. Year", "# 5".
        let escaped;
        let source = if start.is_empty() || is_paragraph(start) {
            start
        } else if let Some(at) = start.find(|value: char| value.is_ascii_punctuation()) {
            escaped = format!("{}\\{}", &start[..at], &start[at..]);
            &escaped
        } else {
            start
        };
        for event in Parser::new_ext(source, MARKDOWN) {
            inline.event(&event);
        }
    }
    inline.spans
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

pub(super) const ALIGNS: [(&str, Align); 4] = [
    ("left", Align::Left),
    ("center", Align::Center),
    ("right", Align::Right),
    ("justify", Align::Justify),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Family {
    Body,
    Heading,
    Code,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Style {
    pub family: Family,
    pub size: f32,
    pub leading: f32,
    pub color: Color,
    pub weight: u16,
    pub italic: bool,
    pub align: Align,
    pub tracking: f32,
    /// Background, to choose readable colors.
    pub paper: Color,
}

impl Style {
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
    pub fn color(mut self, color: Color) -> Self {
        self.color = color;
        self
    }
    pub fn weight(mut self, weight: u16) -> Self {
        self.weight = weight;
        self
    }
    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }
    pub fn leading(mut self, leading: f32) -> Self {
        self.leading = leading;
        self
    }
    pub fn on(mut self, paper: Color) -> Self {
        self.paper = paper;
        self
    }
}

/// Content that behaves like a word.
#[derive(Clone)]
pub(super) struct InlineBox {
    /// `y` is relative to the baseline.
    pub items: Vec<Item>,
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
}

/// One line. The items start at its top left corner.
pub(super) struct TextLine {
    pub items: Vec<Item>,
    pub height: f32,
    pub width: f32,
    /// Distance from the top to the baseline.
    pub baseline: f32,
    pub notes: Vec<usize>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Break {
    None,
    Space,
    Hyphen,
    Free,
    Forced,
}

struct Piece {
    text: String,
    look: usize,
    width: f32,
    space: f32,
    hyphen: f32,
    after: Break,
    /// 0 goes to the right, 1 to the left and 2 is a number or foreign word inside it.
    level: u8,
    inline: Option<Rc<InlineBox>>,
    note: Option<usize>,
}

struct SpanLook {
    face: &'static Face,
    weight: u16,
    italic: bool,
    size: f32,
    color: Color,
    rise: f32,
    span: Span,
    node: Option<NodeId>,
}

pub(super) struct Shaped {
    pub parts: Vec<(&'static Face, String, Vec<KrillaGlyph>)>,
    /// Relative to the size.
    pub width: f32,
}

fn is_rtl(value: char) -> bool {
    matches!(value, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{feff}')
}

/// Writing systems without spaces.
fn is_ideograph(value: char) -> bool {
    matches!(value, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ff60}' | '\u{20000}'..='\u{3ffff}')
}

/// Characters that cannot start a line.
fn closes(value: char) -> bool {
    "、。，．：；！？）】」』〉》”’%‰".contains(value)
}

impl Composer {
    pub fn face(
        &mut self,
        family: Family,
        weight: u16,
        italic: bool,
    ) -> Result<&'static Face, String> {
        if let Some(face) = self.faces.get(&(family, weight, italic)) {
            return Ok(face);
        }
        let names = match family {
            Family::Body => &self.theme.body_fonts,
            Family::Heading => &self.theme.heading_fonts,
            Family::Code => &self.theme.code_fonts,
        };
        let face = fonts::face(names, weight, italic, family == Family::Heading)?;
        self.faces.insert((family, weight, italic), face);
        Ok(face)
    }

    pub fn shape(
        &mut self,
        text: &str,
        face: &'static Face,
        weight: u16,
        italic: bool,
    ) -> Rc<Shaped> {
        let key = (std::ptr::from_ref(face) as usize, text.to_owned());
        if let Some(shaped) = self.shapes.get(&key) {
            return shaped.clone();
        }
        let mut width = 0.0;
        let parts = fonts::split_by_face(text, face, weight, italic, &mut self.missing)
            .into_iter()
            .map(|(face, text)| {
                let (glyphs, advance) = face.shape(&text);
                width += advance;
                (face, text, glyphs)
            })
            .collect();
        let shaped = Rc::new(Shaped { parts, width });
        self.shapes.insert(key, shaped.clone());
        shaped
    }

    /// Reads a text: a string with Markdown, or a list of spans.
    pub fn spans(&self, value: &Value, path: &str) -> Result<Vec<Span>, String> {
        let one = |value: &Value, path: &str| -> Result<Vec<Span>, String> {
            match value {
                Value::String(text) => Ok(parse_inline(text)),
                Value::Number(number) => Ok(vec![Span::plain(number.to_string())]),
                Value::Bool(value) => Ok(vec![Span::plain(if *value { "✓" } else { "✗" })]),
                Value::Null => Ok(Vec::new()),
                Value::Object(_) => {
                    let mut fields = json::Fields::new(value, path.to_owned(), &self.warnings)?;
                    let mut span = Span::plain(fields.text("text")?.unwrap_or_default());
                    for (name, slot) in [
                        ("bold", &mut span.bold),
                        ("italic", &mut span.italic),
                        ("code", &mut span.code),
                        ("strike", &mut span.strike),
                        ("underline", &mut span.underline),
                        ("small", &mut span.small),
                        ("math", &mut span.math),
                    ] {
                        *slot = fields.flag(name)?.unwrap_or(false);
                    }
                    if fields.flag("superscript")?.unwrap_or(false) {
                        span.rise = Rise::Super;
                    }
                    if fields.flag("subscript")?.unwrap_or(false) {
                        span.rise = Rise::Sub;
                    }
                    span.color = fields.color("color")?;
                    span.mark = match fields.take("highlight") {
                        None | Some(Value::Bool(false)) => None,
                        Some(Value::Bool(true)) => Some(MARKER),
                        Some(value) => {
                            Some(value.as_str().and_then(Color::parse).ok_or_else(|| {
                                format!("{} must be true or a color.", fields.at("highlight"))
                            })?)
                        }
                    };
                    span.size = fields.number("size", SIZES)?;
                    span.link = fields.text("link")?.map(str::to_owned);
                    span.note = fields.text("note")?.map(str::to_owned);
                    // Notes written in Markdown carry their text.
                    span.note_text = fields.take("note_text").cloned();
                    fields.finish();
                    Ok(vec![span])
                }
                Value::Array(_) => Err(format!("{path} must be text.")),
            }
        };
        match value {
            Value::Array(list) => {
                let mut spans = Vec::new();
                for (index, value) in list.iter().enumerate() {
                    spans.extend(one(value, &format!("{path}[{index}]"))?);
                }
                Ok(spans)
            }
            value => one(value, path),
        }
    }

    fn look(
        &mut self,
        span: &Span,
        style: &Style,
        node: Option<NodeId>,
    ) -> Result<SpanLook, String> {
        let family = if span.code {
            Family::Code
        } else {
            style.family
        };
        let weight = if span.bold {
            style.weight.max(400) + if style.weight >= 600 { 100 } else { 300 }
        } else {
            style.weight
        };
        let italic = span.italic || style.italic;
        let mut size = span.size.unwrap_or(style.size);
        if span.code && style.family != Family::Code {
            size *= 0.92;
        }
        if span.small {
            size *= 0.84;
        }
        let note = span.note.is_some();
        let raised = if note { Rise::Super } else { span.rise };
        let rise = match raised {
            Rise::None => 0.0,
            Rise::Super => size * 0.36,
            Rise::Sub => size * -0.14,
        };
        if raised != Rise::None {
            size *= 0.66;
        }
        let link = span.link.is_some() || span.note.is_some();
        let color = span
            .color
            .unwrap_or(if link && style.color != Color::WHITE {
                self.theme.accent.readable_on(style.paper)
            } else {
                style.color
            });
        let below = span.mark.unwrap_or(style.paper);
        if span.color.is_some() && color.contrast(below) < 2.0 && !span.text.trim().is_empty() {
            let start: String = span.text.trim().chars().take(30).collect();
            json::warn(
                &self.warnings,
                format!("the color of \"{start}\" is hard to read over its background."),
            );
        }
        // Over a marker the letters stay dark also in pages with a dark background.
        let color = if span.mark.is_some() && span.color.is_none() && color.contrast(below) < 4.5 {
            below.ink()
        } else {
            color
        };
        let node = match (&span.link, node) {
            (Some(_), Some(parent)) => Some(self.tree.inline(parent, Role::Link)),
            _ => node,
        };
        let mut span = span.clone();
        // Over a dark background only the line tells a link apart.
        span.underline |= span.link.is_some() && color == style.color;
        Ok(SpanLook {
            face: self.face(family, weight.min(900), italic)?,
            weight: weight.min(900),
            italic,
            size,
            color,
            rise,
            span,
            node,
        })
    }

    fn measure(&mut self, text: &str, look: &SpanLook, tracking: f32) -> f32 {
        self.shape(text, look.face, look.weight, look.italic).width * look.size
            + tracking * text.chars().count() as f32
    }

    /// Width of a text in a single line.
    pub fn text_width(&mut self, spans: &[Span], style: &Style) -> Result<f32, String> {
        let mut widest: f32 = 0.0;
        for line in self.lines(spans, style, f32::INFINITY, None)? {
            widest = widest.max(line.width);
        }
        Ok(widest)
    }

    /// Width of the longest piece that cannot be broken.
    pub fn word_width(&mut self, spans: &[Span], style: &Style) -> Result<f32, String> {
        let looks = self.looks(spans, style, None)?;
        let pieces = self.pieces(&looks, style, f32::INFINITY)?;
        let (mut widest, mut run): (f32, f32) = (0.0, 0.0);
        for piece in &pieces {
            run += piece.width;
            if piece.after != Break::None {
                widest = widest.max(run);
                run = 0.0;
            }
        }
        Ok(widest.max(run))
    }

    fn looks(
        &mut self,
        spans: &[Span],
        style: &Style,
        node: Option<NodeId>,
    ) -> Result<Vec<SpanLook>, String> {
        spans
            .iter()
            .map(|span| self.look(span, style, node))
            .collect()
    }

    fn pieces(
        &mut self,
        looks: &[SpanLook],
        style: &Style,
        width: f32,
    ) -> Result<Vec<Piece>, String> {
        let hyphenate = self
            .hyphens
            .filter(|_| style.align == Align::Justify && style.family == Family::Body);
        let mut pieces: Vec<Piece> = Vec::new();
        let mut base = None;
        let mut inside = false;
        for (index, look) in looks.iter().enumerate() {
            let blank = |text: String, width: f32| Piece {
                text,
                look: index,
                width,
                space: 0.0,
                hyphen: 0.0,
                after: Break::None,
                level: 0,
                inline: None,
                note: None,
            };
            if look.span.math {
                let inline = self.formula(&look.span.text, look.size, look.color, false)?;
                pieces.push(Piece {
                    inline: Some(Rc::new(inline.clone())),
                    ..blank(String::new(), inline.width)
                });
                continue;
            }
            if let Some(name) = &look.span.note {
                if let Some(text) = &look.span.note_text {
                    self.note_texts.insert(name.clone(), text.clone());
                }
                let number = self.note_number(name)?;
                let text = (number + 1).to_string();
                let width = self.measure(&text, look, 0.0);
                pieces.push(Piece {
                    note: Some(number),
                    ..blank(text, width)
                });
                continue;
            }
            let space = self.measure(" ", look, style.tracking);
            let hyphen = self.measure("-", look, style.tracking);
            let text = look.span.text.replace('\t', "    ");
            let mut rest = text.as_str();
            while let Some(first) = rest.chars().next() {
                if first == '\n' || first == ' ' {
                    rest = &rest[1..];
                    if pieces.is_empty()
                        || first == ' '
                            && pieces
                                .last()
                                .is_some_and(|piece| piece.after != Break::None)
                            && style.family == Family::Code
                        || first == '\n'
                            && pieces
                                .last()
                                .is_some_and(|piece| piece.after == Break::Forced)
                    {
                        // Keeps the indentation of code and the empty lines.
                        pieces.push(blank(String::new(), 0.0));
                    }
                    if let Some(last) = pieces.last_mut()
                        && last.after != Break::Forced
                    {
                        last.after = if first == '\n' {
                            Break::Forced
                        } else {
                            last.space = space;
                            Break::Space
                        };
                    }
                    continue;
                }
                let end = rest.find([' ', '\n']).unwrap_or(rest.len());
                let (word, after) = rest.split_at(end);
                rest = after;
                for (part, kind) in split_word(word, hyphenate) {
                    let strong = if part.chars().any(is_rtl) {
                        Some(true)
                    } else {
                        part.chars().any(char::is_alphabetic).then_some(false)
                    };
                    if base.is_none() {
                        base = strong;
                    }
                    inside = strong.unwrap_or(inside);
                    let level = match (base.unwrap_or(false), strong) {
                        (_, Some(true)) => 1,
                        (true, _) => 2,
                        (false, Some(false)) => 0,
                        // Numbers continue the direction of the words before them.
                        (false, None) if inside => 2,
                        _ => 0,
                    };
                    let size = self.measure(part, look, style.tracking);
                    if size > width {
                        // Longer than a line: breaks anywhere.
                        for value in part.chars() {
                            let text = value.to_string();
                            let size = self.measure(&text, look, style.tracking);
                            pieces.push(Piece {
                                after: Break::Free,
                                level,
                                ..blank(text, size)
                            });
                        }
                        if let Some(last) = pieces.last_mut() {
                            last.after = kind;
                        }
                        continue;
                    }
                    pieces.push(Piece {
                        after: kind,
                        hyphen: if kind == Break::Hyphen { hyphen } else { 0.0 },
                        level,
                        ..blank(part.to_owned(), size)
                    });
                }
            }
        }
        Ok(pieces)
    }

    pub fn lines(
        &mut self,
        spans: &[Span],
        style: &Style,
        width: f32,
        node: Option<NodeId>,
    ) -> Result<Vec<TextLine>, String> {
        self.lines_beside(spans, style, (width, 0.0), width, node)
            .map(|(lines, _)| lines)
    }

    /// The first lines have another width, until they reach a height. Returns how many are so.
    pub fn lines_beside(
        &mut self,
        spans: &[Span],
        style: &Style,
        (narrow, height): (f32, f32),
        width: f32,
        node: Option<NodeId>,
    ) -> Result<(Vec<TextLine>, usize), String> {
        let looks = self.looks(spans, style, node)?;
        let pieces = self.pieces(&looks, style, narrow.min(width))?;
        if pieces.is_empty() {
            return Ok((Vec::new(), 0));
        }
        let justify = style.align == Align::Justify;
        let beside = (height / (style.size * style.leading)).ceil().max(0.0) as usize;
        let mut ends = Vec::new();
        if beside > 0 {
            ends = break_lines(&pieces, narrow, justify);
            ends.truncate(beside);
        }
        let beside = ends.len();
        let from = ends.last().copied().unwrap_or(0);
        if from < pieces.len() {
            ends.extend(
                break_lines(&pieces[from..], width, justify)
                    .into_iter()
                    .map(|end| end + from),
            );
        }
        let base = pieces
            .iter()
            .find(|piece| piece.text.chars().any(char::is_alphabetic))
            .map_or(0, |piece| piece.level.min(1));
        let mut start = 0;
        let mut lines = Vec::with_capacity(ends.len());
        for (index, end) in ends.into_iter().enumerate() {
            let last = end == pieces.len() || pieces[end - 1].after == Break::Forced;
            let width = if index < beside { narrow } else { width };
            lines.push(self.line(&pieces[start..end], &looks, style, width, last, base)?);
            start = end;
        }
        Ok((lines, beside))
    }

    fn line(
        &mut self,
        pieces: &[Piece],
        looks: &[SpanLook],
        style: &Style,
        width: f32,
        last: bool,
        base: u8,
    ) -> Result<TextLine, String> {
        struct Group {
            look: usize,
            level: u8,
            text: String,
            inline: Option<Rc<InlineBox>>,
            shaped: Option<Rc<Shaped>>,
            width: f32,
            hyphen: bool,
        }
        let mut groups: Vec<Group> = Vec::new();
        let mut notes = Vec::new();
        for (index, piece) in pieces.iter().enumerate() {
            notes.extend(piece.note);
            let ends = index + 1 == pieces.len();
            let joins = piece.inline.is_none()
                && groups.last().is_some_and(|group| {
                    group.look == piece.look && group.level == piece.level && group.inline.is_none()
                });
            if !joins {
                groups.push(Group {
                    look: piece.look,
                    level: piece.level,
                    text: String::new(),
                    inline: piece.inline.clone(),
                    shaped: None,
                    width: 0.0,
                    hyphen: false,
                });
            }
            let group = groups.last_mut().ok_or("Empty line")?;
            group.text.push_str(&piece.text);
            match piece.after {
                Break::Space if !ends => {
                    let turns = pieces[index + 1].level != group.level;
                    if group.inline.is_some() || turns {
                        let look = group.look;
                        let level = if turns { base } else { group.level };
                        groups.push(Group {
                            look,
                            level,
                            text: " ".into(),
                            inline: None,
                            shaped: None,
                            width: 0.0,
                            hyphen: false,
                        });
                    } else {
                        group.text.push(' ');
                    }
                }
                Break::Hyphen if ends => {
                    group.text.push('-');
                    group.hyphen = true;
                }
                _ => {}
            }
        }
        let mut natural = 0.0;
        let mut spaces = 0;
        for group in &mut groups {
            let look = &looks[group.look];
            group.width = if let Some(inline) = &group.inline {
                inline.width
            } else {
                let shaped = self.shape(&group.text, look.face, look.weight, look.italic);
                let width =
                    shaped.width * look.size + style.tracking * group.text.chars().count() as f32;
                group.shaped = Some(shaped);
                width
            };
            natural += group.width;
            spaces += group.text.matches(' ').count();
        }
        let slack = width - natural;
        let fill = style.align == Align::Justify && !last && spaces > 0 && width.is_finite();
        // A line with very few words is not stretched until it looks broken.
        let extra = if fill && slack < width * 0.35 {
            slack / spaces as f32
        } else {
            0.0
        };
        let line_width = natural + extra * spaces as f32;
        let mut x = match style.align {
            _ if width.is_infinite() => 0.0,
            Align::Center => slack / 2.0,
            Align::Right => slack,
            Align::Left | Align::Justify if base == 1 => width - line_width,
            Align::Left | Align::Justify => 0.0,
        };
        let main = self.face(style.family, style.weight, style.italic)?;
        let mut ascent = main.ascent * style.size;
        let mut descent = main.descent * style.size;
        let mut height = style.size * style.leading;
        for group in &groups {
            if let Some(inline) = &group.inline {
                let above = inline.ascent.max(ascent);
                let below = inline.descent.max(descent);
                if above + below > height {
                    height = above + below + style.size * 0.25;
                }
                ascent = above;
                descent = below;
            }
            let look = &looks[group.look];
            if look.span.size.is_some() && look.size > style.size {
                // Larger letters inside the text push the lines apart.
                height = height.max(look.size * style.leading);
                ascent = ascent.max(look.face.ascent * look.size);
                descent = descent.max(look.face.descent * look.size);
            }
        }
        let baseline = (height - ascent - descent) / 2.0 + ascent;
        order(&mut groups, |group| group.level);

        let mut back = Vec::new();
        let mut front = Vec::new();
        for group in groups {
            let look = &looks[group.look];
            let count = group.text.matches(' ').count() as f32;
            let advance = group.width + extra * count;
            // The marks end with the word and not with the space after it.
            let marked = if group.text.ends_with(' ') && group.text.len() > 1 {
                advance - extra - self.measure(" ", look, style.tracking)
            } else {
                advance
            };
            let y = baseline - look.rise;
            let cap = main.cap_height * look.size;
            if look.span.code && style.family != Family::Code {
                back.push(Item::rect(
                    x - 1.5,
                    baseline - cap - look.size * 0.24,
                    marked + 3.0,
                    cap + look.size * 0.48,
                    2.5,
                    Look::fill(style.paper.mix(look.color, 0.09)),
                ));
            }
            if let Some(mark) = look.span.mark {
                back.push(Item::rect(
                    x - 1.0,
                    baseline - cap - look.size * 0.22,
                    marked + 2.0,
                    cap + look.size * 0.44,
                    1.5,
                    Look::fill(mark),
                ));
            }
            if let Some(target) = &look.span.link {
                front.push(Item::new(
                    x,
                    baseline - ascent,
                    look.node,
                    Kind::Link {
                        width: marked,
                        height: ascent + descent,
                        target: target.as_str().into(),
                    },
                ));
            }
            if look.span.underline {
                back.push(Item::rule(
                    x,
                    baseline + look.size * 0.14,
                    marked,
                    (look.size * 0.055).max(0.5),
                    look.color,
                ));
            }
            if let Some(inline) = &group.inline {
                front.extend(inline.items.iter().map(|item| {
                    let node = item.node.or(look.node);
                    item.clone().moved(x, baseline).tagged(node)
                }));
            } else if let Some(shaped) = &group.shaped {
                let mut x = x;
                let parts = shaped.parts.len();
                for (index, (face, text, glyphs)) in shaped.parts.iter().enumerate() {
                    let mut text = text.clone();
                    let mut glyphs = glyphs.clone();
                    if group.hyphen && index + 1 == parts && text.ends_with('-') {
                        text.pop();
                        let start = text.len();
                        text.push('\u{ad}');
                        for glyph in &mut glyphs {
                            if glyph.text_range.end > start {
                                glyph.text_range = start..text.len();
                            }
                        }
                    }
                    let mut width = 0.0;
                    for glyph in &mut glyphs {
                        let Range { start, end } = glyph.text_range.clone();
                        let source = text.get(start..end).unwrap_or_default();
                        if extra != 0.0 && source == " " {
                            glyph.x_advance += extra / look.size;
                        }
                        if style.tracking != 0.0 {
                            glyph.x_advance += style.tracking / look.size;
                        }
                        width += glyph.x_advance * look.size;
                    }
                    if !text.is_empty() {
                        front.push(Item::new(
                            x,
                            y,
                            look.node,
                            Kind::Text(Rc::new(TextRun {
                                face,
                                text,
                                glyphs,
                                size: look.size,
                                color: look.color,
                            })),
                        ));
                    }
                    x += width;
                }
            }
            if look.span.strike {
                front.push(Item::rule(
                    x,
                    baseline - main.cap_height * look.size * 0.42,
                    marked,
                    (look.size * 0.055).max(0.5),
                    look.color,
                ));
            }
            x += advance;
        }
        back.extend(front);
        Ok(TextLine {
            items: back,
            height,
            width: natural,
            baseline,
            notes,
        })
    }

    /// A text in one line. `y` is the baseline; the width decides the alignment.
    pub fn label(
        &mut self,
        text: &str,
        style: &Style,
        x: f32,
        y: f32,
        align: Align,
        node: Option<NodeId>,
    ) -> Result<(Vec<Item>, f32), String> {
        let line = self
            .lines(
                &[Span::plain(text.replace('\n', " "))],
                &style.align(Align::Left),
                f32::INFINITY,
                node,
            )?
            .into_iter()
            .next();
        let Some(line) = line else {
            return Ok((Vec::new(), 0.0));
        };
        let left = match align {
            Align::Left | Align::Justify => x,
            Align::Center => x - line.width / 2.0,
            Align::Right => x - line.width,
        };
        let items = line
            .items
            .into_iter()
            .map(|item| item.moved(left, y - line.baseline))
            .collect();
        Ok((items, line.width))
    }
}

/// Puts the groups in the order they are seen, as the Unicode algorithm does.
fn order<T>(groups: &mut [T], level: impl Fn(&T) -> u8) {
    for current in [2, 1] {
        let mut start = 0;
        while start < groups.len() {
            if level(&groups[start]) < current {
                start += 1;
                continue;
            }
            let end = groups[start..]
                .iter()
                .position(|group| level(group) < current)
                .map_or(groups.len(), |length| start + length);
            groups[start..end].reverse();
            start = end;
        }
    }
}

/// Places where a word may continue in the next line.
fn split_word(word: &str, lang: Option<Lang>) -> Vec<(&str, Break)> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut values = word.char_indices().peekable();
    while let Some((at, value)) = values.next() {
        let Some(&(next, following)) = values.peek() else {
            break;
        };
        let breaks = match value {
            '-' | '–' | '—' => at > start && following.is_alphanumeric(),
            '/' | '\\' | '_' | '&' | '?' | '=' => at > start && word.len() > 14,
            '\u{200b}' => true,
            _ => (is_ideograph(value) || is_ideograph(following)) && !closes(following),
        };
        if breaks {
            parts.push((&word[start..next], Break::Free));
            start = next;
        }
    }
    parts.push((&word[start..], Break::None));
    let Some(lang) = lang else {
        return parts;
    };
    let mut result = Vec::new();
    for (part, after) in parts {
        let core = part.trim_matches(|value: char| !value.is_alphabetic());
        if core.chars().count() < 6
            || !core.chars().all(char::is_alphabetic)
            || core.chars().skip(1).any(char::is_uppercase)
        {
            result.push((part, after));
            continue;
        }
        let offset = core.as_ptr() as usize - part.as_ptr() as usize;
        let mut start = 0;
        let mut at = offset;
        for syllable in hypher::hyphenate(core, lang) {
            at += syllable.len();
            if at < offset + core.len() {
                result.push((&part[start..at], Break::Hyphen));
                start = at;
            }
        }
        result.push((&part[start..], after));
    }
    result
}

/// Ends of the lines: the set of breaks with the least total unevenness.
fn break_lines(pieces: &[Piece], width: f32, justify: bool) -> Vec<usize> {
    #[derive(Clone, Copy)]
    struct Best {
        cost: f64,
        from: usize,
        hyphen: bool,
    }
    const NONE: Best = Best {
        cost: f64::INFINITY,
        from: 0,
        hyphen: false,
    };
    let count = pieces.len();
    let mut best = vec![NONE; count + 1];
    best[0].cost = 0.0;
    for start in 0..count {
        if !best[start].cost.is_finite() {
            continue;
        }
        let from = best[start];
        let mut natural = 0.0;
        let mut spaces = 0.0;
        for end in start + 1..=count {
            let piece = &pieces[end - 1];
            natural += piece.width;
            let last = end == count || piece.after == Break::Forced;
            if piece.after == Break::None && !last {
                continue;
            }
            let total = natural + piece.hyphen * f32::from(u8::from(!last));
            let shrink = if justify { spaces * 0.18 } else { 0.0 };
            let overflow = total - shrink > width + 0.01;
            if overflow && best[end].cost.is_finite() {
                break;
            }
            let slack = f64::from((width - total) / width.min(1.0e6));
            let mut cost = if overflow {
                1.0e7 * -slack.min(-0.001)
            } else if last || width.is_infinite() {
                0.0
            } else if justify {
                let room = f64::from(spaces.max(0.001) * if slack < 0.0 { 0.18 } else { 0.6 });
                let ratio = (f64::from(width - total) / room).abs();
                (1.0 + 100.0 * ratio.min(8.0).powi(3)).powi(2) / 1.0e4
            } else {
                (slack * 10.0).powi(2)
            };
            let hyphen = piece.after == Break::Hyphen;
            if hyphen && !last {
                cost += if from.hyphen { 6.0 } else { 1.5 };
            }
            // One short word alone at the end looks like a mistake.
            if last && end == count && start > 0 && total < width * 0.12 {
                cost += 2.0;
            }
            let total_cost = from.cost + cost + 0.05;
            if total_cost < best[end].cost {
                best[end] = Best {
                    cost: total_cost,
                    from: start,
                    hyphen,
                };
            }
            if last || overflow {
                break;
            }
            if piece.after == Break::Space {
                natural += piece.space;
                spaces += piece.space;
            }
        }
    }
    let mut ends = Vec::new();
    let mut at = count;
    while at > 0 {
        ends.push(at);
        at = best[at].from;
    }
    ends.reverse();
    ends
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_are_written_as_in_a_web_page() {
        let spans = parse_inline(
            "<span style=\"color: red; font-size: 14pt; background:#ff0\">a</span><font color=azul>b</font><mark color='green'>c</mark><mark>d</mark>e",
        );
        assert_eq!(spans.len(), 5);
        assert_eq!(spans[0].color, Color::parse("red"));
        assert_eq!(
            (spans[0].size, spans[0].mark),
            (Some(14.0), Color::parse("#ff0"))
        );
        assert_eq!(spans[1].color, Color::parse("blue"));
        assert_eq!(
            (spans[2].mark, spans[2].color),
            (Color::parse("green"), None)
        );
        assert_eq!(spans[3].mark, Some(MARKER));
        assert_eq!(spans[4], Span::plain("e"));
    }

    #[test]
    fn inline_markdown_becomes_spans() {
        let spans = parse_inline("A **bold *and italic*** and [link](https://a.b) H<sub>2</sub>O");
        let find = |text: &str| spans.iter().find(|span| span.text == text).unwrap();
        assert!(find("bold ").bold && !find("bold ").italic);
        assert!(find("and italic").bold && find("and italic").italic);
        assert_eq!(find("link").link.as_deref(), Some("https://a.b"));
        assert_eq!(find("2").rise, Rise::Sub);
        assert_eq!(find("O").rise, Rise::None);
    }

    #[test]
    fn sentences_that_look_like_blocks_stay_whole() {
        for text in [
            "2024. A year",
            "# 5 is a number",
            "- 3 °C",
            "> 90 %",
            "---",
            "+34 600",
        ] {
            let joined: String = parse_inline(text)
                .iter()
                .map(|span| span.text.as_str())
                .collect();
            assert_eq!(joined, text);
        }
        assert_eq!(parse_inline("a\nb")[0].text, "a\nb");
    }

    #[test]
    fn words_break_in_syllables_and_long_addresses_anywhere_useful() {
        let parts = split_word("(internacional),", Some(Lang::Spanish));
        assert!(parts.len() > 3);
        assert_eq!(
            parts.iter().map(|(part, _)| *part).collect::<String>(),
            "(internacional),"
        );
        assert!(split_word("https://example.com/a/b", None).len() > 2);
        assert_eq!(split_word("casa", Some(Lang::Spanish)).len(), 1);
    }

    #[test]
    fn mixed_directions_are_reordered() {
        let mut groups = [(1, 0), (2, 1), (3, 2), (4, 1), (5, 0)];
        order(&mut groups, |group| group.1);
        assert_eq!(groups.map(|group| group.0), [1, 4, 3, 2, 5]);
        let mut groups = [(1, 1), (2, 2), (3, 2), (4, 1)];
        order(&mut groups, |group| group.1);
        assert_eq!(groups.map(|group| group.0), [4, 2, 3, 1]);
    }
}

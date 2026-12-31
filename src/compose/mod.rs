//! Creates PDF documents from a description. Only the MCP server reaches this module: it is a tool
//! for the assistant and has no place in the interface.
mod blocks;
mod chart;
mod code;
mod cover;
mod draw;
mod flow;
mod fonts;
mod guide;
mod json;
mod markdown;
mod math;
mod media;
mod paint;
mod pictures;
mod table;
mod text;
mod theme;
mod tree;
mod words;

use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    rc::Rc,
};

use hypher::Lang;
use serde_json::Value;

use draw::{Item, Kind, Look};
use flow::{Chunk, Edge, Note, Outline};
use fonts::Face;
use json::Fields;
use paint::{About, Page, STANDARDS};
use text::{Align, Family, Shaped, Span, Style};
use theme::{Color, Theme};
use tree::{Role, Tree};

pub(crate) use guide::{guide, topics};

pub(crate) struct Output {
    pub bytes: Vec<u8>,
    pub pages: usize,
    pub warnings: Vec<String>,
    /// Level, text and page of each heading.
    pub outline: Vec<(u8, String, usize)>,
    pub fonts: Vec<String>,
}

#[derive(Clone)]
struct Heading {
    level: u8,
    text: String,
    number: String,
    anchor: Rc<str>,
}

/// Where a block goes.
#[derive(Clone, Copy)]
struct Scope {
    width: f32,
    node: usize,
    paper: Color,
    ink: Color,
    size: f32,
    depth: u8,
    /// Margins around the content, when it can reach the edges of the paper.
    edges: Option<[f32; 4]>,
}

struct Composer {
    theme: Theme,
    lang: String,
    base: PathBuf,
    hyphens: Option<Lang>,
    warnings: json::Warnings,
    faces: HashMap<(Family, u16, bool), &'static Face>,
    shapes: HashMap<(usize, String), Rc<Shaped>>,
    missing: Vec<char>,
    media: media::Cache,
    tree: Tree,
    counters: [u32; 6],
    figures: u32,
    tables: u32,
    /// Texts of the footnotes by name, and the ones used in order.
    note_texts: HashMap<String, Value>,
    notes_used: Vec<String>,
    headings: Vec<Heading>,
    /// Results of the previous pass, for the table of contents.
    known_headings: Vec<Heading>,
    page_of: HashMap<Rc<str>, usize>,
    page_height: f32,
    number_headings: bool,
    float: Option<pictures::Float>,
}

#[derive(Clone, Copy, Debug)]
struct Geometry {
    width: f32,
    height: f32,
    /// Top, right, bottom and left.
    margins: [f32; 4],
}

impl Geometry {
    fn turned(self) -> Self {
        let [top, right, bottom, left] = self.margins;
        Self {
            width: self.height,
            height: self.width,
            margins: [left, top, right, bottom],
        }
    }

    fn inner_width(self) -> f32 {
        self.width - self.margins[1] - self.margins[3]
    }

    fn inner_height(self) -> f32 {
        self.height - self.margins[0] - self.margins[2]
    }
}

const SIZES: [(&str, (f32, f32)); 10] = [
    ("a3", (841.89, 1190.55)),
    ("a4", (595.28, 841.89)),
    ("a5", (419.53, 595.28)),
    ("a6", (297.64, 419.53)),
    ("letter", (612.0, 792.0)),
    ("legal", (612.0, 1008.0)),
    ("tabloid", (792.0, 1224.0)),
    ("slide", (960.0, 540.0)),
    ("slide-4:3", (960.0, 720.0)),
    ("square", (600.0, 600.0)),
];

/// A run of content with the same columns.
struct Part {
    geometry: Geometry,
    columns: usize,
    gutter: f32,
    new_page: bool,
    /// Place of the content when it does not fill the page.
    vertical: Align,
    background: Option<Color>,
    backdrop: Option<Backdrop>,
    /// Pages without header and footer.
    bare: bool,
    chunks: Vec<Chunk>,
}

/// Photo behind the pages of a section.
struct Backdrop {
    source: String,
    treatment: media::Treatment,
    color: Color,
    veil: f32,
}

struct Strip {
    left: Option<Value>,
    center: Option<Value>,
    right: Option<Value>,
    logo: Option<String>,
    line: bool,
}

struct Watermark {
    text: String,
    color: Color,
    opacity: f32,
}

struct Document {
    title: String,
    geometry: Geometry,
    columns: usize,
    gutter: f32,
    content: Vec<Value>,
    cover: Option<cover::Cover>,
    show_title: bool,
    subtitle: Option<Value>,
    byline: Vec<String>,
    toc: Option<Toc>,
    header: Option<Strip>,
    footer: Option<Strip>,
    watermark: Option<Watermark>,
    border: Option<Color>,
    date: String,
    about: About,
}

struct Toc {
    title: Option<String>,
    depth: u8,
    own_page: bool,
}

/// `source` is the JSON description and `base` the folder of its relative paths.
pub(crate) fn compose(source: &Value, base: &Path) -> Result<Output, String> {
    let warnings: json::Warnings = Rc::new(RefCell::new(Vec::new()));
    let mut root = Fields::new(source, String::new(), &warnings)?;
    if let Some(list) = root.list("fonts")? {
        for (index, value) in list.iter().enumerate() {
            let name = value
                .as_str()
                .ok_or_else(|| format!("fonts[{index}] must be the path of a font file."))?;
            fonts::add_file(&base.join(name))?;
        }
    }
    let mut theme = Theme::read(&mut root)?;
    let mut lang = root.text("lang")?.unwrap_or("es").trim().to_owned();
    if lang.len() < 2 || !lang.is_ascii() {
        json::warn(&warnings, format!("lang: '{lang}' is not a language code."));
        "es".clone_into(&mut lang);
    }
    let hyphens = <[u8; 2]>::try_from(&lang.to_ascii_lowercase().as_bytes()[..2])
        .ok()
        .and_then(Lang::from_iso);
    let document = read(&mut root, &mut theme, &lang, &warnings)?;
    let number_headings = root
        .flag("number_headings")?
        .unwrap_or(theme.number_headings);
    let hyphenate = root.flag("hyphenate")?.unwrap_or(true);
    let mut media = media::Cache::default();
    if let Some(dpi) = root.number("image_dpi", 72.0..=1200.0)? {
        media.quality.dpi = dpi;
    }
    if let Some(quality) = root.number("image_quality", 30.0..=100.0)? {
        media.quality.jpeg = quality as u8;
    }
    let mut composer = Composer {
        theme,
        lang,
        base: base.to_path_buf(),
        hyphens: hyphens.filter(|_| hyphenate),
        warnings: warnings.clone(),
        faces: HashMap::new(),
        shapes: HashMap::new(),
        missing: Vec::new(),
        media,
        tree: Tree::new(),
        counters: [0; 6],
        figures: 0,
        tables: 0,
        note_texts: HashMap::new(),
        notes_used: Vec::new(),
        headings: Vec::new(),
        known_headings: Vec::new(),
        page_of: HashMap::new(),
        page_height: document.geometry.inner_height(),
        number_headings,
        float: None,
    };
    if let Some(notes) = root.take("notes") {
        let notes = notes
            .as_object()
            .ok_or("notes must be an object: identifier and text.")?;
        for (name, text) in notes {
            composer.note_texts.insert(name.clone(), text.clone());
        }
    }
    root.finish();
    composer.run(&document)
}

/// Names of the fonts installed in Windows.
/// Red, green and blue of a color written as "#rrggbb", "rgb(...)" or with its name.
pub(crate) fn color(text: &str) -> Option<[u8; 3]> {
    Color::parse(text).map(|color| color.0)
}

pub(crate) fn font_families() -> Vec<String> {
    fonts::families()
}

pub(crate) fn theme_names() -> impl Iterator<Item = (&'static str, &'static str)> {
    theme::NAMES.into_iter()
}

/// A known name, or width and height in points.
fn paper_size(value: &Value, path: &str) -> Result<(f32, f32), String> {
    let side = |index: usize| {
        value
            .get(index)
            .and_then(Value::as_f64)
            .map(|side| side as f32)
            .filter(|side| (72.0..=5000.0).contains(side))
    };
    if let Some(name) = value.as_str() {
        SIZES
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, size)| *size)
    } else {
        side(0).zip(side(1))
    }
    .ok_or_else(|| {
        let names: Vec<_> = SIZES.iter().map(|(name, _)| *name).collect();
        format!(
            "{path} must be one of {} or [width, height], from 72 to 5000 points.",
            names.join(", ")
        )
    })
}

fn text_list(root: &mut Fields<'_>, name: &str) -> Result<Vec<String>, String> {
    let path = root.at(name);
    match root.take(name) {
        None => Ok(Vec::new()),
        Some(Value::String(text)) => Ok(vec![text.clone()]),
        Some(Value::Array(list)) => list
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("{path} must contain strings."))
            })
            .collect(),
        Some(_) => Err(format!("{path} must be a string or a list of strings.")),
    }
}

fn read<'a>(
    root: &mut Fields<'a>,
    theme: &mut Theme,
    lang: &str,
    warnings: &json::Warnings,
) -> Result<Document, String> {
    let mut content = Vec::new();
    let mut front = markdown::Front::default();
    if let Some(text) = root.text("markdown")? {
        let parsed = markdown::parse(text, "markdown", warnings)?;
        content.extend(parsed.blocks);
        front = parsed.front;
    }
    if let Some(list) = root.list("content")? {
        content.extend(list.iter().cloned());
    }
    if content.is_empty() && root.peek("cover").is_none() {
        return Err("The document is empty: give 'content' (blocks) or 'markdown'.".into());
    }
    let title = root
        .text("title")?
        .map(str::to_owned)
        .or(front.title)
        .unwrap_or_default();
    let subtitle = root
        .take("subtitle")
        .cloned()
        .or(front.subtitle.map(Value::from));
    let mut authors = text_list(root, "author")?;
    authors.extend(text_list(root, "authors")?);
    if authors.is_empty() {
        authors.extend(front.author);
    }
    let date = match root.text("date")?.map(str::to_owned).or(front.date) {
        Some(date) if date == "today" => words::today(lang),
        Some(date) => date,
        None => String::new(),
    };
    let mut geometry = Geometry {
        width: 595.28,
        height: 841.89,
        margins: [64.0, 62.0, 64.0, 62.0],
    };
    let mut columns = 1;
    let mut gutter = 22.0;
    let mut slide = false;
    if let Some(value) = root.take("page") {
        let mut page = root.child("page", value)?;
        if let Some(size) = page.take("size") {
            slide = size
                .as_str()
                .is_some_and(|name| name.to_ascii_lowercase().starts_with("slide"));
            (geometry.width, geometry.height) = paper_size(size, "page.size")?;
        }
        if slide {
            geometry.margins = [54.0, 64.0, 50.0, 64.0];
            if (9.0..=10.5).contains(&theme.size) {
                theme.size = 17.0;
            }
        }
        if page
            .choice("orientation", &[("portrait", false), ("landscape", true)])?
            .is_some_and(|landscape| landscape != (geometry.width > geometry.height))
        {
            (geometry.width, geometry.height) = (geometry.height, geometry.width);
        }
        match page.take("margins") {
            None => {}
            Some(Value::Object(sides)) => {
                let value = Value::Object(sides.clone());
                let mut fields = Fields::new(&value, page.at("margins"), warnings)?;
                for (index, name) in ["top", "right", "bottom", "left"].into_iter().enumerate() {
                    if let Some(size) = fields.number(name, 0.0..=400.0)? {
                        geometry.margins[index] = size;
                    }
                }
                fields.finish();
            }
            Some(value) => {
                let size = value
                    .as_f64()
                    .filter(|size| (0.0..=400.0).contains(size))
                    .ok_or("page.margins must be points, or an object with top, right, bottom and left.")?;
                geometry.margins = [size as f32; 4];
            }
        }
        if let Some(count) = page.number("columns", 1.0..=4.0)? {
            columns = count as usize;
        }
        if let Some(size) = page.number("gutter", 6.0..=100.0)? {
            gutter = size;
        }
        page.finish();
    }
    if geometry.inner_width() < 60.0 || geometry.inner_height() < 60.0 {
        return Err("The margins leave no room for the content.".into());
    }
    let mut byline = authors.clone();
    if !date.is_empty() {
        byline.push(date.clone());
    }
    let cover = match root.take("cover") {
        None | Some(Value::Bool(false)) => None,
        Some(Value::Bool(true)) => Some(cover::Cover::new()),
        Some(value) => Some(cover::Cover::read(root.child("cover", value)?, theme)?),
    };
    let toc = match root.take("toc") {
        None | Some(Value::Bool(false)) => None,
        Some(Value::Bool(true)) => Some(Toc {
            title: None,
            depth: 3,
            own_page: true,
        }),
        Some(value) => {
            let mut fields = root.child("toc", value)?;
            let toc = Toc {
                title: fields.text("title")?.map(str::to_owned),
                depth: fields.number("depth", 1.0..=6.0)?.unwrap_or(3.0) as u8,
                own_page: fields.flag("own_page")?.unwrap_or(true),
            };
            fields.finish();
            Some(toc)
        }
    };
    let strip = |root: &mut Fields<'a>, name: &str, line: bool| -> Result<_, String> {
        match root.take(name) {
            None => Ok(None),
            Some(Value::Bool(false)) => Ok(Some(None)),
            Some(Value::String(text)) => Ok(Some(Some(Strip {
                left: Some(text.clone().into()),
                center: None,
                right: None,
                logo: None,
                line,
            }))),
            Some(value) => {
                let mut fields = root.child(name, value)?;
                let strip = Strip {
                    left: fields.take("left").cloned(),
                    center: fields.take("center").cloned(),
                    right: fields.take("right").cloned(),
                    logo: fields.text("logo")?.map(str::to_owned),
                    line: fields.flag("line")?.unwrap_or(line),
                };
                fields.finish();
                Ok(Some(Some(strip)))
            }
        }
    };
    let header = strip(root, "header", true)?.flatten();
    let footer = strip(root, "footer", false)?.unwrap_or_else(|| {
        Some(Strip {
            // The header usually has the title already.
            left: header.is_none().then(|| "{title}".into()),
            center: None,
            right: Some("{page} / {pages}".into()),
            logo: None,
            line: false,
        })
    });
    let watermark = match root.take("watermark") {
        None | Some(Value::Bool(false)) => None,
        Some(Value::String(text)) => Some(Watermark {
            text: text.clone(),
            color: theme.muted,
            opacity: 0.1,
        }),
        Some(value) => {
            let mut fields = root.child("watermark", value)?;
            let watermark = Watermark {
                text: fields
                    .text("text")?
                    .ok_or("watermark.text is required.")?
                    .to_owned(),
                color: fields.color("color")?.unwrap_or(theme.muted),
                opacity: fields.number("opacity", 0.01..=1.0)?.unwrap_or(0.1),
            };
            fields.finish();
            Some(watermark)
        }
    };
    let border = match root.take("border") {
        None | Some(Value::Bool(false)) => None,
        Some(Value::String(text)) => {
            Some(Color::parse(text).ok_or("border must be true or a color.")?)
        }
        Some(_) => Some(theme.accent),
    };
    let standard = root.choice("standard", &STANDARDS)?.unwrap_or_default();
    if title.is_empty() {
        json::warn(
            warnings,
            "title: the document has no title; readers show it in the window and in searches."
                .into(),
        );
    }
    Ok(Document {
        show_title: root.flag("show_title")?.unwrap_or(true),
        about: About {
            title: title.clone(),
            authors,
            description: root.text("description")?.unwrap_or_default().to_owned(),
            keywords: text_list(root, "keywords")?,
            lang: lang.to_owned(),
            standard,
        },
        title,
        geometry,
        columns,
        gutter,
        content,
        cover,
        subtitle,
        byline,
        toc,
        header,
        footer,
        watermark,
        border,
        date,
    })
}

impl Composer {
    fn style(&self, scope: Scope) -> Style {
        Style {
            family: Family::Body,
            size: scope.size,
            leading: self.theme.leading,
            color: scope.ink,
            weight: 400,
            italic: false,
            align: if self.theme.justify {
                Align::Justify
            } else {
                Align::Left
            },
            tracking: 0.0,
            paper: scope.paper,
        }
    }

    /// Secondary text over the background of the scope.
    fn quiet(&self, scope: Scope) -> Color {
        if scope.paper.luminance() > 0.4 {
            self.theme.muted
        } else {
            scope.ink.mix(scope.paper, 0.25)
        }
    }

    fn note_number(&mut self, name: &str) -> Result<usize, String> {
        if !self.note_texts.contains_key(name) {
            return Err(format!(
                "The note '{name}' has no text: define it in 'notes' or with [^{name}]: in Markdown."
            ));
        }
        if let Some(at) = self.notes_used.iter().position(|known| known == name) {
            return Ok(at);
        }
        self.notes_used.push(name.to_owned());
        Ok(self.notes_used.len() - 1)
    }

    fn run(mut self, document: &Document) -> Result<Output, String> {
        // The contents need page numbers, which are only known after sharing the pages.
        let mut result = self.pass(document)?;
        for _ in 0..3 {
            let mut page_of = HashMap::new();
            for (index, page) in result.iter().enumerate() {
                for (_, outline) in &page.outlines {
                    page_of.insert(outline.anchor.clone(), index + 1);
                }
            }
            let settled = page_of == self.page_of;
            self.page_of = page_of;
            self.known_headings = std::mem::take(&mut self.headings);
            if settled || document.toc.is_none() && !uses_contents(&document.content) {
                break;
            }
            result = self.pass(document)?;
        }
        let pages = result.len();
        let outline = result
            .iter()
            .enumerate()
            .flat_map(|(index, page)| {
                page.outlines
                    .iter()
                    .map(move |(_, entry)| (entry.level, entry.text.clone(), index + 1))
            })
            .collect();
        let tree = std::mem::replace(&mut self.tree, Tree::new());
        let (bytes, lost) = paint::write(result, tree, &document.about)?;
        for name in lost {
            json::warn(
                &self.warnings,
                format!("The link to '#{name}' has no destination."),
            );
        }
        if !self.missing.is_empty() {
            let list: String = self.missing.iter().take(20).collect();
            json::warn(
                &self.warnings,
                format!("No installed font has these characters: {list}"),
            );
        }
        let mut fonts: Vec<_> = self.faces.values().map(|face| face.name.clone()).collect();
        fonts.sort();
        fonts.dedup();
        let warnings = self.warnings.borrow().clone();
        Ok(Output {
            bytes,
            pages,
            warnings,
            outline,
            fonts,
        })
    }

    fn scope(&self, width: f32) -> Scope {
        Scope {
            width,
            node: Tree::ROOT,
            paper: self.theme.paper,
            ink: self.theme.text,
            size: self.theme.size,
            depth: 0,
            edges: None,
        }
    }

    fn pass(&mut self, document: &Document) -> Result<Vec<Page>, String> {
        self.tree = Tree::new();
        self.counters = [0; 6];
        self.figures = 0;
        self.tables = 0;
        self.notes_used.clear();
        self.headings.clear();
        let mut pages = Vec::new();
        if let Some(cover) = &document.cover {
            pages.push(self.cover(cover, document)?);
        }
        let mut parts = Vec::new();
        let mut opening = Vec::new();
        let scope = self.scope(document.geometry.inner_width());
        if document.cover.is_none() && document.show_title && !document.title.is_empty() {
            opening = self.title_block(document, scope)?;
        }
        if let Some(toc) = &document.toc {
            let mut chunks = self.contents(toc.title.as_deref(), toc.depth, scope)?;
            if let Some(first) = chunks.first_mut() {
                first.gap = first.gap.max(20.0);
            }
            opening.append(&mut chunks);
        }
        if !opening.is_empty() {
            parts.push(Part {
                geometry: document.geometry,
                columns: 1,
                gutter: document.gutter,
                new_page: true,
                vertical: Align::Left,
                background: None,
                backdrop: None,
                bare: false,
                chunks: opening,
            });
        }
        let after_toc = document.toc.as_ref().is_some_and(|toc| toc.own_page);
        self.parts(document, &mut parts, after_toc)?;
        let notes = self.notes(document.geometry.inner_width())?;
        let bare = self.share(parts, &notes, document, &mut pages)?;
        self.dress(document, &mut pages, &bare)?;
        Ok(pages)
    }

    fn parts(
        &mut self,
        document: &Document,
        parts: &mut Vec<Part>,
        new_page: bool,
    ) -> Result<(), String> {
        let is_section = |value: &Value| value["type"] == "section";
        let mut start = 0;
        let mut first = true;
        let path = if document.content.is_empty() {
            "markdown"
        } else {
            "content"
        };
        while start < document.content.len() {
            let value = &document.content[start];
            if is_section(value) {
                let warnings = self.warnings.clone();
                let mut fields = Fields::new(value, format!("{path}[{start}]"), &warnings)?;
                fields.take("type");
                let columns = fields
                    .number("columns", 1.0..=4.0)?
                    .map_or(document.columns, |count| count as usize);
                let landscape = fields.flag("landscape")?;
                let mut geometry = document.geometry;
                let resized = fields.take("page_size");
                if let Some(size) = resized {
                    (geometry.width, geometry.height) = paper_size(size, &fields.at("page_size"))?;
                }
                let margin = fields.number("margin", 0.0..=400.0)?;
                if let Some(margin) = margin {
                    geometry.margins = [margin; 4];
                }
                if geometry.inner_width() < 40.0 || geometry.inner_height() < 40.0 {
                    return Err(format!(
                        "{path}[{start}]: the margins leave no room for the content."
                    ));
                }
                if landscape
                    .is_some_and(|landscape| landscape != (geometry.width > geometry.height))
                {
                    geometry = geometry.turned();
                }
                let mut background = fields.color("background")?;
                let mut backdrop = None;
                if let Some((source, treatment, _)) = self.picture_field(&mut fields, "image")? {
                    let color = background.unwrap_or_else(|| self.dark());
                    background = Some(color);
                    backdrop = Some(Backdrop {
                        source,
                        treatment,
                        color,
                        veil: fields.number("veil", 0.0..=1.0)?.unwrap_or(0.6),
                    });
                }
                let vertical = fields
                    .choice(
                        "vertical",
                        &[
                            ("top", Align::Left),
                            ("center", Align::Center),
                            ("bottom", Align::Right),
                        ],
                    )?
                    .unwrap_or_default();
                let whole = background.is_some()
                    || vertical != Align::Left
                    || landscape.is_some()
                    || resized.is_some()
                    || margin.is_some();
                let new_page =
                    fields.flag("new_page")?.unwrap_or(whole) || whole || first && new_page;
                let bare = fields.flag("bare")?.unwrap_or(false);
                let gutter = fields
                    .number("gutter", 6.0..=100.0)?
                    .unwrap_or(document.gutter);
                let blocks = fields.required_list("blocks")?.clone();
                let place = fields.at("blocks");
                fields.finish();
                let mut scope = self.scope(column_width(geometry.inner_width(), columns, gutter));
                scope.edges = (columns == 1).then_some(geometry.margins);
                if let Some(color) = background {
                    scope.paper = color;
                    if color.contrast(scope.ink) < 5.0 {
                        scope.ink = color.ink();
                    }
                }
                self.page_height = geometry.inner_height();
                scope.node = self.tree.add(Tree::ROOT, Role::Section);
                let chunks = self.blocks(&blocks, &place, scope)?;
                self.page_height = document.geometry.inner_height();
                parts.push(Part {
                    geometry,
                    columns,
                    gutter,
                    new_page,
                    vertical,
                    background,
                    backdrop,
                    bare,
                    chunks,
                });
                start += 1;
            } else {
                let end = document.content[start..]
                    .iter()
                    .position(is_section)
                    .map_or(document.content.len(), |length| start + length);
                let width = column_width(
                    document.geometry.inner_width(),
                    document.columns,
                    document.gutter,
                );
                let mut scope = self.scope(width);
                scope.edges = (document.columns == 1).then_some(document.geometry.margins);
                let chunks =
                    self.numbered_blocks(&document.content[start..end], path, start, scope)?;
                let after_whole = parts.last().is_some_and(|part| {
                    part.background.is_some()
                        || part.vertical != Align::Left
                        || part.geometry.width != document.geometry.width
                });
                parts.push(Part {
                    geometry: document.geometry,
                    columns: document.columns,
                    gutter: document.gutter,
                    new_page: first && new_page || after_whole,
                    vertical: Align::Left,
                    background: None,
                    backdrop: None,
                    bare: false,
                    chunks,
                });
                start = end;
            }
            first = false;
        }
        Ok(())
    }

    fn notes(&mut self, width: f32) -> Result<Vec<Note>, String> {
        let mut notes = Vec::new();
        let mut index = 0;
        // A note may mention another one.
        while index < self.notes_used.len() {
            let name = self.notes_used[index].clone();
            let value = self.note_texts.get(&name).cloned().unwrap_or(Value::Null);
            let mut spans = vec![
                Span {
                    rise: text::Rise::Super,
                    ..Span::plain((index + 1).to_string())
                },
                Span::plain(" "),
            ];
            spans.extend(self.spans(&value, &format!("notes.{name}"))?);
            let node = self.tree.add(Tree::ROOT, Role::Note);
            let scope = self.scope(width);
            let style = self
                .style(scope)
                .size(self.theme.size * 0.8)
                .leading(1.35)
                .align(Align::Left);
            let mut note = Note {
                height: 0.0,
                items: Vec::new(),
            };
            for line in self.lines(&spans, &style, width, Some(node))? {
                note.items.extend(
                    line.items
                        .into_iter()
                        .map(|item| item.moved(0.0, note.height)),
                );
                note.height += line.height;
            }
            note.height += 2.0;
            notes.push(note);
            index += 1;
        }
        Ok(notes)
    }

    /// Shares the parts between pages. Returns the pages without header and footer.
    fn share(
        &mut self,
        parts: Vec<Part>,
        notes: &[Note],
        document: &Document,
        pages: &mut Vec<Page>,
    ) -> Result<Vec<usize>, String> {
        let mut bare = Vec::new();
        if document.cover.is_some() {
            bare.push(0);
        }
        let mut y = f32::INFINITY;
        let mut reserved = 0.0;
        for part in parts {
            let geometry = part.geometry;
            let column = column_width(geometry.inner_width(), part.columns, part.gutter);
            let height = geometry.inner_height();
            let mut start = 0;
            let mut fresh = part.new_page
                || pages
                    .last()
                    .is_some_and(|page| (page.width - geometry.width).abs() > 0.1);
            while start < part.chunks.len() {
                let full = y >= height - 1.0;
                if fresh || full || part.chunks[start].breaks && y > 0.0 {
                    let paper = part.background.unwrap_or(self.theme.paper);
                    pages.push(Page {
                        width: geometry.width,
                        height: geometry.height,
                        paper,
                        open: false,
                        items: Vec::new(),
                        outlines: Vec::new(),
                    });
                    if part.chunks[start].edge == Edge::Page && y > 0.0 && y < height * 0.3 {
                        json::warn(
                            &self.warnings,
                            format!(
                                "page {} is almost empty, because a photo with 'bleed: \"page\"' comes next. Move the photo some paragraphs later or earlier.",
                                pages.len() - 1
                            ),
                        );
                    }
                    if pages.len() > 2000 {
                        return Err("The document has more than 2000 pages.".into());
                    }
                    y = 0.0;
                    reserved = 0.0;
                    if paper != Color::WHITE
                        && let Some(page) = pages.last_mut()
                    {
                        page.items.push(Item::rect(
                            0.0,
                            0.0,
                            geometry.width,
                            geometry.height,
                            0.0,
                            Look::fill(paper),
                        ));
                    }
                    if let Some(backdrop) = &part.backdrop {
                        let area = [0.0, 0.0, geometry.width, geometry.height];
                        let photo = self.placed(
                            &backdrop.source,
                            &backdrop.treatment,
                            area,
                            [0.0; 4],
                            None,
                        )?;
                        if let Some(page) = pages.last_mut() {
                            page.items.push(photo);
                            page.items.push(Item::rect(
                                0.0,
                                0.0,
                                geometry.width,
                                geometry.height,
                                0.0,
                                Look::fill(backdrop.color).faded(backdrop.veil),
                            ));
                        }
                    }
                    if part.bare {
                        bare.push(pages.len() - 1);
                    }
                }
                fresh = false;
                let gap = if y > 0.0 {
                    part.chunks[start].gap.max(14.0)
                } else {
                    0.0
                };
                let edge = part.chunks[start].edge;
                // A photo that starts a page goes up to the edge of the paper.
                let lift = if y == 0.0 && edge == Edge::Top {
                    geometry.margins[0]
                } else {
                    0.0
                };
                if y == 0.0
                    && let Some(page) = pages.last_mut()
                {
                    page.open |= edge == Edge::Top;
                    if edge == Edge::Page {
                        bare.push(pages.len() - 1);
                    }
                }
                let room = height - y - gap - reserved + lift;
                let top = y;
                let mut columns = Vec::new();
                let mut at = start;
                for index in 0..part.columns {
                    let (column, end) =
                        flow::fill(&part.chunks, at, room, notes, top == 0.0 && index == 0);
                    if end == at {
                        break;
                    }
                    columns.push(column);
                    at = end;
                    if at == part.chunks.len() || part.chunks[at].breaks {
                        break;
                    }
                }
                if columns.is_empty() {
                    y = f32::INFINITY;
                    continue;
                }
                if at == part.chunks.len() && part.columns > 1 {
                    let level = flow::balance(&part.chunks, start, part.columns, room, notes);
                    let mut from = start;
                    columns.clear();
                    while from < part.chunks.len() && columns.len() < part.columns {
                        let (column, end) = flow::fill(&part.chunks, from, level, notes, true);
                        columns.push(column);
                        from = end;
                    }
                }
                start = at;
                let used = columns
                    .iter()
                    .map(|column| column.height)
                    .fold(0.0, f32::max);
                let slack = (room - used).max(0.0);
                let offset = gap - lift
                    + match part.vertical {
                        Align::Center => slack / 2.0,
                        Align::Right => slack,
                        _ => 0.0,
                    };
                let page = pages.last_mut().ok_or("No page")?;
                let mut foot = 0.0_f32;
                for (index, content) in columns.into_iter().enumerate() {
                    let left = geometry.margins[3] + index as f32 * (column + part.gutter);
                    let top = geometry.margins[0] + y + offset;
                    page.items
                        .extend(content.items.into_iter().map(|item| item.moved(left, top)));
                    page.outlines.extend(
                        content
                            .outlines
                            .into_iter()
                            .map(|(at, outline)| (at + top, outline)),
                    );
                    if content.notes.is_empty() {
                        continue;
                    }
                    let total: f32 = content.notes.iter().map(|note| notes[*note].height).sum();
                    foot = foot.max(total + flow::NOTE_GAP);
                    let mut at = geometry.height - geometry.margins[2] - reserved - total;
                    page.items.push(Item::rule(
                        left,
                        at - 5.0,
                        (column * 0.3).min(140.0),
                        0.6,
                        self.theme.line.mix(self.theme.muted, 0.5),
                    ));
                    for note in content.notes {
                        page.items.extend(
                            notes[note]
                                .items
                                .iter()
                                .map(|item| item.clone().moved(left, at)),
                        );
                        at += notes[note].height;
                    }
                }
                reserved += foot;
                y += offset + used;
            }
        }
        if pages.is_empty() {
            return Err("The document has no visible content.".into());
        }
        Ok(bare)
    }

    fn title_block(&mut self, document: &Document, scope: Scope) -> Result<Vec<Chunk>, String> {
        let theme = self.theme.clone();
        let node = self.tree.add(Tree::ROOT, Role::Title);
        let mut style = self.style(scope);
        style.family = Family::Heading;
        let center = theme.classic;
        let align = if center { Align::Center } else { Align::Left };
        let mut style = style
            .size(scope.size * if center { 2.5 } else { 3.6 })
            .weight(theme.heading_weight)
            .color(theme.primary)
            .leading(1.06)
            .align(align);
        let title = [Span::plain(document.title.clone())];
        while style.size > scope.size * 2.2 && self.text_width(&title, &style)? > scope.width * 2.6
        {
            style.size *= 0.93;
        }
        let word = self.word_width(&title, &style)?;
        if word > scope.width {
            style.size *= scope.width / word * 0.98;
        }
        style.tracking = blocks::tight(style.size);
        let mut chunks = self.paragraph(
            &[Span::plain(document.title.clone())],
            &style,
            scope.width,
            node,
            0.0,
        )?;
        if let Some(subtitle) = &document.subtitle {
            let node = self.tree.add(Tree::ROOT, Role::Paragraph);
            let spans = self.spans(subtitle, "subtitle")?;
            let style = self
                .style(scope)
                .size(scope.size * 1.4)
                .color(theme.muted)
                .leading(1.35)
                .align(align);
            let style = self.airy(style);
            chunks.extend(self.paragraph(&spans, &style, scope.width, node, scope.size * 0.5)?);
        }
        if !center {
            chunks.push(Chunk {
                gap: scope.size * 1.6,
                height: 1.0,
                items: vec![Item::rule(0.0, 0.5, scope.width, 0.8, theme.primary)],
                ..Chunk::default()
            });
        }
        if !document.byline.is_empty() {
            let node = self.tree.add(Tree::ROOT, Role::Paragraph);
            let style = self
                .style(scope)
                .size(scope.size * 0.95)
                .color(theme.muted)
                .align(align);
            let line = document.byline.join(if center { " · " } else { ", " });
            chunks.extend(self.paragraph(
                &[Span::plain(line)],
                &style,
                scope.width,
                node,
                scope.size * 0.7,
            )?);
        }
        if let Some(last) = chunks.last_mut() {
            last.height += scope.size * 1.6;
        }
        for chunk in &mut chunks {
            chunk.keep = true;
        }
        Ok(chunks)
    }

    /// The headings with their pages, from the previous pass.
    fn contents(
        &mut self,
        title: Option<&str>,
        depth: u8,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let theme = self.theme.clone();
        let mut chunks = Vec::new();
        let title = title
            .map(str::to_owned)
            .unwrap_or_else(|| words::get(&self.lang, "contents").to_owned());
        if !title.is_empty() {
            let node = self.tree.add(scope.node, Role::Paragraph);
            let mut style = self
                .style(scope)
                .size(scope.size * 2.4)
                .weight(theme.heading_weight)
                .color(theme.primary)
                .align(Align::Left)
                .leading(1.2);
            style.family = Family::Heading;
            style.tracking = blocks::tight(style.size);
            chunks.extend(self.paragraph(&[Span::plain(title)], &style, scope.width, node, 0.0)?);
            for chunk in &mut chunks {
                chunk.keep = true;
            }
        }
        let list = self.tree.add(scope.node, Role::Contents);
        let headings = self.known_headings.clone();
        let base = headings
            .iter()
            .map(|heading| heading.level)
            .min()
            .unwrap_or(1);
        let numbers = headings
            .iter()
            .filter(|heading| heading.level < base + depth)
            .map(|heading| heading.number.chars().count())
            .max()
            .unwrap_or(0) as f32;
        for heading in headings
            .iter()
            .filter(|heading| heading.level < base + depth)
        {
            let level = heading.level - base;
            let node = self.tree.add(list, Role::ContentsItem);
            let node = self.tree.inline(node, Role::Link);
            let main = level == 0;
            let style = self
                .style(scope)
                .align(Align::Left)
                .weight(if main { 600 } else { 400 })
                .color(if main { theme.primary } else { scope.ink })
                .size(scope.size * if main { 1.05 } else { 1.0 })
                .leading(1.3);
            let indent = f32::from(level) * 14.0;
            let page = self.page_of.get(&heading.anchor).copied().unwrap_or(0);
            let page_text = if page == 0 {
                String::new()
            } else {
                page.to_string()
            };
            let number_width = if heading.number.is_empty() {
                0.0
            } else {
                (numbers * style.size * 0.55 + 8.0).min(60.0)
            };
            let left = indent + number_width;
            let room = scope.width - left - 34.0;
            let lines = self.lines(
                &[Span::plain(heading.text.clone())],
                &style,
                room,
                Some(node),
            )?;
            let mut chunk = Chunk {
                gap: if main {
                    scope.size * if theme.classic { 0.75 } else { 1.0 }
                } else {
                    scope.size * 0.28
                },
                ..Chunk::default()
            };
            if main && !theme.classic {
                chunk.height = scope.size * 0.6;
                chunk
                    .items
                    .push(Item::rule(0.0, 0.0, scope.width, 0.6, theme.line));
            }
            let top = chunk.height;
            let mut end = 0.0;
            let mut baseline = 0.0;
            for line in lines {
                end = left + line.width;
                baseline = chunk.height + line.baseline;
                chunk.items.extend(
                    line.items
                        .into_iter()
                        .map(|item| item.moved(left, chunk.height)),
                );
                chunk.height += line.height;
            }
            if number_width > 0.0 {
                let (items, _) = self.label(
                    &heading.number,
                    &style,
                    indent,
                    style.size * 1.3 * 0.75,
                    Align::Left,
                    Some(node),
                )?;
                // Same baseline as the first line.
                let first = self.first_baseline(&style)?;
                chunk.items.splice(
                    0..0,
                    items
                        .into_iter()
                        .map(|item| item.moved(0.0, top + first - style.size * 1.3 * 0.75)),
                );
            }
            let (items, width) = self.label(
                &page_text,
                &style.weight(400),
                scope.width,
                baseline,
                Align::Right,
                Some(node),
            )?;
            let (from, to) = (end + 6.0, scope.width - width - 6.0);
            if theme.classic && to > from + 8.0 {
                chunk.items.push(leader(from, to, baseline - 1.0, &theme));
            }
            chunk.items.extend(items);
            chunk.items.push(Item::new(
                0.0,
                0.0,
                Some(node),
                Kind::Link {
                    width: scope.width,
                    height: chunk.height,
                    target: format!("#{}", heading.anchor).into(),
                },
            ));
            chunks.push(chunk);
        }
        Ok(chunks)
    }

    fn first_baseline(&mut self, style: &Style) -> Result<f32, String> {
        let face = self.face(style.family, style.weight, style.italic)?;
        let (ascent, descent) = (face.ascent * style.size, face.descent * style.size);
        Ok((style.size * style.leading - ascent - descent) / 2.0 + ascent)
    }

    /// Headers, footers, borders and watermarks.
    fn dress(
        &mut self,
        document: &Document,
        pages: &mut [Page],
        bare: &[usize],
    ) -> Result<(), String> {
        let total = pages.len();
        let mut section = String::new();
        for (index, page) in pages.iter_mut().enumerate() {
            let starts = page
                .outlines
                .iter()
                .find(|(_, outline)| outline.level == 1)
                .map(|(_, outline)| outline.text.clone());
            if let Some(name) = &starts {
                section.clone_from(name);
            }
            let covered = document.cover.is_some() && index == 0;
            if let Some(color) = document.border {
                let edge = document
                    .geometry
                    .margins
                    .iter()
                    .copied()
                    .fold(f32::INFINITY, f32::min)
                    * 0.45;
                for (inset, width) in [(edge, 1.6), (edge + 5.0, 0.5)] {
                    page.items.push(Item::rect(
                        inset,
                        inset,
                        page.width - inset * 2.0,
                        page.height - inset * 2.0,
                        0.0,
                        Look::line(color, width),
                    ));
                }
            }
            if let Some(mark) = &document.watermark {
                page.items
                    .extend(self.watermark(mark, page.width, page.height)?);
            }
            if covered || bare.contains(&index) {
                continue;
            }
            let geometry = if (page.width - document.geometry.width).abs() < 0.1 {
                document.geometry
            } else {
                document.geometry.turned()
            };
            let fill = |value: &Value| -> Value {
                match value {
                    Value::String(text) => text
                        .replace("{page}", &(index + 1).to_string())
                        .replace("{pages}", &total.to_string())
                        .replace("{title}", &document.title)
                        .replace("{section}", &section)
                        .replace("{date}", &document.date)
                        .into(),
                    value => value.clone(),
                }
            };
            for (strip, top) in [(&document.header, true), (&document.footer, false)] {
                let Some(strip) = strip else { continue };
                if top && page.open {
                    continue;
                }
                if !top
                    && total == 1
                    && strip
                        .right
                        .as_ref()
                        .is_some_and(|v| v == "{page} / {pages}")
                    && strip.left.as_ref().is_some_and(|v| v == "{title}")
                {
                    // The default footer says nothing useful in a single page.
                    continue;
                }
                let margin = geometry.margins[if top { 0 } else { 2 }];
                let left = geometry.margins[3];
                let width = geometry.inner_width();
                let mut scope = self.scope(width);
                scope.size = (self.theme.size * 0.8).max(6.5);
                scope.paper = page.paper;
                if page.paper.contrast(scope.ink) < 4.5 {
                    scope.ink = page.paper.ink();
                }
                let style = self
                    .style(scope)
                    .color(self.quiet(scope))
                    .align(Align::Left)
                    .leading(1.3);
                let middle = if top {
                    margin * 0.56
                } else {
                    page.height - margin * 0.5
                };
                let mut x = left;
                if let Some(path) = &strip.logo {
                    let height = (margin * 0.42).clamp(12.0, 44.0);
                    let picture = self.picture(path)?;
                    let logo = height * picture.width / picture.height;
                    page.items.push(picture.item(
                        left,
                        middle - height / 2.0,
                        logo,
                        height,
                        0.0,
                        None,
                    ));
                    x += logo + 8.0;
                }
                for (value, align) in [
                    (&strip.left, Align::Left),
                    (&strip.center, Align::Center),
                    (&strip.right, Align::Right),
                ] {
                    let Some(value) = value else { continue };
                    let spans = self.spans(&fill(value), if top { "header" } else { "footer" })?;
                    let lines = self.lines(&spans, &style, width * 0.6, None)?;
                    let height: f32 = lines.iter().map(|line| line.height).sum();
                    let mut y = middle - height / 2.0;
                    for line in lines {
                        let at = match align {
                            Align::Center => left + (width - line.width) / 2.0,
                            Align::Right => left + width - line.width,
                            _ => x,
                        };
                        page.items
                            .extend(line.items.into_iter().map(|item| item.moved(at, y)));
                        y += line.height;
                    }
                }
                if strip.line {
                    let y = if top {
                        margin * 0.56 + (margin * 0.21).max(scope.size * 1.1).min(26.0)
                    } else {
                        page.height - margin * 0.5 - scope.size * 1.25
                    };
                    page.items.push(Item::rule(
                        left,
                        y,
                        width,
                        0.5,
                        scope.paper.mix(scope.ink, 0.18),
                    ));
                }
            }
        }
        Ok(())
    }

    fn watermark(
        &mut self,
        mark: &Watermark,
        width: f32,
        height: f32,
    ) -> Result<Vec<Item>, String> {
        let face = self.face(Family::Heading, 700, false)?;
        let shaped = self.shape(&mark.text, face, 700, false);
        let diagonal = width.hypot(height);
        let size = (diagonal * 0.62 / shaped.width.max(0.1)).min(height * 0.2);
        let angle = -height.atan2(width);
        let mut segments = Vec::new();
        let mut x = -shaped.width * size / 2.0;
        let lift = face.cap_height * size / 2.0;
        for (face, _, glyphs) in &shaped.parts {
            for glyph in glyphs {
                face.outline(glyph.glyph_id.to_u32() as u16, |segment| {
                    let turn = |px: f32, py: f32| {
                        let (px, py) = (x + px * size, lift - py * size);
                        (
                            width / 2.0 + px * angle.cos() - py * angle.sin(),
                            height / 2.0 + px * angle.sin() + py * angle.cos(),
                        )
                    };
                    segments.push(fonts::turned(segment, turn));
                });
                x += glyph.x_advance * size;
            }
        }
        Ok(vec![Item::path(
            0.0,
            0.0,
            segments,
            Look::fill(mark.color).faded(mark.opacity),
        )])
    }
}

fn leader(from: f32, to: f32, y: f32, theme: &Theme) -> Item {
    let mut look = Look::line(theme.muted.mix(theme.paper, 0.3), 0.9);
    if let Some(line) = &mut look.line {
        line.dash = draw::Dash::Dotted;
    }
    Item::path(
        0.0,
        0.0,
        vec![draw::Segment::Move(from, y), draw::Segment::Line(to, y)],
        look,
    )
}

fn column_width(width: f32, columns: usize, gutter: f32) -> f32 {
    let columns = columns.max(1) as f32;
    (width - gutter * (columns - 1.0)) / columns
}

fn uses_contents(content: &[Value]) -> bool {
    content.iter().any(|value| {
        value["type"] == "toc"
            || value["blocks"]
                .as_array()
                .is_some_and(|blocks| uses_contents(blocks))
    })
}

fn plain(spans: &[Span]) -> String {
    spans
        .iter()
        .filter(|span| span.note.is_none())
        .map(|span| span.text.as_str())
        .collect::<String>()
        .replace('\n', " ")
}

fn outline(level: u8, text: String, anchor: Rc<str>) -> Outline {
    Outline {
        level,
        text,
        anchor,
    }
}

#[cfg(test)]
mod tests;

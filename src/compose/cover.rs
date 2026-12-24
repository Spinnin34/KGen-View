//! Covers.
use serde_json::Value;

use super::{
    Align, Color, Composer, Document, Family, Item, Kind, Look, Page, Role, Span, Style, Tree,
    blocks::tight,
    json::Fields,
    media::Treatment,
    pictures::veil_over,
    text,
    theme::{COVERS, CoverStyle, Theme},
};

pub(super) struct Cover {
    style: Option<CoverStyle>,
    label: Option<Value>,
    title: Option<Value>,
    subtitle: Option<Value>,
    footer: Option<Value>,
    image: Option<(String, Treatment, String)>,
    logo: Option<String>,
    color: Option<Color>,
}

impl Cover {
    pub fn new() -> Self {
        Self {
            style: None,
            label: None,
            title: None,
            subtitle: None,
            footer: None,
            image: None,
            logo: None,
            color: None,
        }
    }

    pub fn read(mut fields: Fields<'_>, theme: &Theme) -> Result<Self, String> {
        let image = match fields.take("image") {
            None => None,
            Some(Value::String(path)) => Some((path.clone(), Treatment::default(), String::new())),
            Some(value) => {
                let mut inner = fields.child("image", value)?;
                let path = inner
                    .text("path")?
                    .or(inner.text("data")?)
                    .ok_or_else(|| format!("{} is required.", inner.at("path")))?
                    .to_owned();
                let treatment = Treatment::read(&mut inner, theme.primary, theme.paper)?;
                let alt = inner.text("alt")?.unwrap_or_default().to_owned();
                inner.finish();
                Some((path, treatment, alt))
            }
        };
        let cover = Self {
            style: fields.choice("style", &COVERS)?,
            label: fields.take("label").cloned(),
            title: fields.take("title").cloned(),
            subtitle: fields.take("subtitle").cloned(),
            footer: fields.take("footer").cloned(),
            image,
            logo: fields.text("logo")?.map(str::to_owned),
            color: fields.color("color")?,
        };
        if cover.image.is_none()
            && let Some(style) = cover.style
            && !matches!(style, CoverStyle::Type | CoverStyle::Minimal)
        {
            fields.warn(
                "this style needs an 'image'; without one use \"type\" or \"minimal\".".into(),
            );
        }
        fields.finish();
        Ok(cover)
    }
}

/// Texts of a cover, from top to bottom.
struct Stack {
    items: Vec<Item>,
    height: f32,
}

impl Composer {
    fn stack(
        &mut self,
        cover: &Cover,
        document: &Document,
        width: f32,
        title_size: f32,
        ink: Color,
        paper: Color,
        align: Align,
        labelled: bool,
    ) -> Result<Stack, String> {
        let theme = self.theme.clone();
        let quiet = ink.mix(paper, 0.24);
        let base = Style {
            color: ink,
            paper,
            align,
            ..self.style(self.scope(width))
        };
        let title = match &cover.title {
            Some(title) => title.clone(),
            None if document.title.is_empty() => {
                return Err("the cover needs a title.".into());
            }
            None => document.title.clone().into(),
        };
        let subtitle = cover.subtitle.clone().or(document.subtitle.clone());
        let unit = title_size;
        let mut stack = Stack {
            items: Vec::new(),
            height: 0.0,
        };
        let mut heading = base
            .size(title_size)
            .weight(theme.heading_weight)
            .leading(1.04);
        heading.family = Family::Heading;
        let mut parts = Vec::new();
        if let Some(label) = cover.label.as_ref().filter(|_| labelled) {
            let spans = self.spans(label, "cover.label")?;
            parts.push((
                spans,
                base.size((unit * 0.26).clamp(9.5, 15.0)).color(quiet),
                0.0,
                Role::Paragraph,
            ));
        }
        let spans = self.spans(&title, "cover.title")?;
        // The longest word sets the size: a title is not cut.
        let word = self.word_width(&spans, &heading)?;
        if word > width {
            heading = heading.size(heading.size * width / word * 0.98);
        }
        // A long title gets smaller, so it is still a title and not a paragraph.
        while heading.size > 22.0 && self.text_width(&spans, &heading)? > width * 3.4 {
            heading = heading.size(heading.size * 0.93);
        }
        let unit = heading.size;
        heading.tracking = tight(unit) * 1.4;
        parts.push((spans, heading, unit * 0.4, Role::Title));
        if let Some(subtitle) = subtitle {
            let spans = self.spans(&subtitle, "cover.subtitle")?;
            parts.push((
                spans,
                self.airy(base.size((unit * 0.34).clamp(12.0, 24.0)))
                    .leading(1.35)
                    .color(quiet),
                unit * 0.5,
                Role::Paragraph,
            ));
        }
        for (spans, style, gap, role) in parts {
            if stack.height > 0.0 {
                stack.height += gap;
            }
            let node = self.tree.add(Tree::ROOT, role);
            for line in self.lines(&spans, &style, width, Some(node))? {
                stack.items.extend(
                    line.items
                        .into_iter()
                        .map(|item| item.moved(0.0, stack.height)),
                );
                stack.height += line.height;
            }
        }
        Ok(stack)
    }

    /// Author, date and the free text.
    fn credits(
        &mut self,
        cover: &Cover,
        document: &Document,
        width: f32,
        ink: Color,
        paper: Color,
        align: Align,
    ) -> Result<Stack, String> {
        let base = Style {
            color: ink,
            paper,
            align,
            ..self.style(self.scope(width))
        };
        let size = self.theme.size * 1.05;
        let mut stack = Stack {
            items: Vec::new(),
            height: 0.0,
        };
        let mut rows: Vec<(Vec<Span>, Style)> = Vec::new();
        if !document.about.authors.is_empty() {
            rows.push((
                vec![Span::plain(document.about.authors.join(", "))],
                base.size(size).weight(600),
            ));
        }
        if !document.date.is_empty() {
            rows.push((
                vec![Span::plain(document.date.clone())],
                base.size(size).color(ink.mix(paper, 0.24)),
            ));
        }
        if let Some(footer) = &cover.footer {
            rows.push((
                text_of(self, footer)?,
                base.size(size * 0.92).color(ink.mix(paper, 0.24)),
            ));
        }
        for (spans, style) in rows {
            let node = self.tree.add(Tree::ROOT, Role::Paragraph);
            for line in self.lines(&spans, &style, width, Some(node))? {
                stack.items.extend(
                    line.items
                        .into_iter()
                        .map(|item| item.moved(0.0, stack.height)),
                );
                stack.height += line.height;
            }
        }
        Ok(stack)
    }

    /// The photo of the cover in an area.
    fn cover_photo(&mut self, cover: &Cover, area: [f32; 4]) -> Result<Vec<Item>, String> {
        let Some((path, treatment, alt)) = &cover.image else {
            let [x, y, width, height] = area;
            let color = cover.color.unwrap_or(self.theme.primary);
            return Ok(vec![Item::rect(
                x,
                y,
                width,
                height,
                0.0,
                Look::fill(color),
            )]);
        };
        let node = (!alt.is_empty()).then(|| self.tree.add(Tree::ROOT, Role::Figure(alt.clone())));
        Ok(vec![self.placed(path, treatment, area, [0.0; 4], node)?])
    }

    /// Texts at both ends of a line with a rule, as in the masthead of a magazine.
    fn masthead(
        &mut self,
        [left, right]: [Option<Value>; 2],
        [x, y, width]: [f32; 3],
        ink: Color,
        paper: Color,
    ) -> Result<Vec<Item>, String> {
        if left.is_none() && right.is_none() {
            return Ok(Vec::new());
        }
        let style = Style {
            color: ink,
            paper,
            align: Align::Left,
            ..self.style(self.scope(width))
        };
        let style = style.size(self.theme.size * 1.05).leading(1.35);
        let mut items = vec![Item::rule(x, y, width, 0.8, ink)];
        for (value, align) in [(left, Align::Left), (right, Align::Right)] {
            let Some(value) = value else { continue };
            let spans = self.spans(&value, "cover")?;
            let node = self.tree.add(Tree::ROOT, Role::Paragraph);
            let mut top = y + self.theme.size * 0.8;
            for line in self.lines(&spans, &style, width * 0.48, Some(node))? {
                let at = if align == Align::Right {
                    x + width - line.width
                } else {
                    x
                };
                items.extend(line.items.into_iter().map(|item| item.moved(at, top)));
                top += line.height;
            }
        }
        Ok(items)
    }

    pub(super) fn cover(&mut self, cover: &Cover, document: &Document) -> Result<Page, String> {
        let theme = self.theme.clone();
        let (width, height) = (document.geometry.width, document.geometry.height);
        // The cover shares the margins of the pages, so everything is on the same grid.
        let margin = document.geometry.margins[3].clamp(34.0, 90.0);
        let style = cover.style.unwrap_or(if cover.image.is_some() {
            theme.photo_cover
        } else {
            theme.cover
        });
        let wide = width > height;
        let unit = (width.min(height * 0.95) * 0.108).clamp(26.0, 92.0);
        let inner = width - margin * 2.0;
        let authors = (!document.about.authors.is_empty())
            .then(|| Value::from(document.about.authors.join(", ")));
        let date = (!document.date.is_empty()).then(|| Value::from(document.date.clone()));
        let mut paper = theme.paper;
        let mut items = Vec::new();
        let place = |stack: Stack, x: f32, y: f32, items: &mut Vec<Item>| {
            items.extend(stack.items.into_iter().map(|item| item.moved(x, y)));
        };
        // Where the logo goes.
        let mut logo_at = (margin, margin * 0.9, Align::Left);
        match style {
            CoverStyle::Type => {
                if let Some(color) = cover.color {
                    paper = color;
                } else if theme.deep_cover {
                    paper = theme.primary;
                }
                items.push(Item::rect(0.0, 0.0, width, height, 0.0, Look::fill(paper)));
                let ink = if paper == theme.paper {
                    theme.primary
                } else {
                    paper.ink()
                };
                let quiet = ink.mix(paper, 0.2);
                let head = margin
                    + if cover.logo.is_some() {
                        margin * 0.9
                    } else {
                        0.0
                    };
                items.extend(self.masthead(
                    [cover.label.clone(), date],
                    [margin, head, inner],
                    ink,
                    paper,
                )?);
                let stack =
                    self.stack(cover, document, inner, unit, ink, paper, Align::Left, false)?;
                let foot = height - margin - theme.size * 3.6;
                let y = (foot - margin * 0.7 - stack.height).max(head + margin * 0.8);
                place(stack, margin, y, &mut items);
                if authors.is_some() || cover.footer.is_some() {
                    items.extend(self.masthead(
                        [authors, cover.footer.clone()],
                        [margin, foot, inner],
                        quiet,
                        paper,
                    )?);
                }
            }
            CoverStyle::Photo => {
                items.push(Item::rect(0.0, 0.0, width, height, 0.0, Look::fill(paper)));
                let stack = self.stack(
                    cover,
                    document,
                    inner,
                    unit * 0.86,
                    theme.primary,
                    paper,
                    Align::Left,
                    true,
                )?;
                let foot = height - margin * 0.8 - theme.size * 3.2;
                // The photo takes what the title leaves.
                let edge = (foot - stack.height - margin * 1.3).max(height * 0.25);
                items.extend(self.cover_photo(cover, [0.0, 0.0, width, edge])?);
                place(stack, margin, edge + margin * 0.6, &mut items);
                let credits = [authors.or(cover.footer.clone()), date];
                items.extend(self.masthead(credits, [margin, foot, inner], theme.text, paper)?);
            }
            CoverStyle::Full => {
                paper = cover.color.unwrap_or_else(|| self.dark());
                items.extend(self.cover_photo(cover, [0.0, 0.0, width, height])?);
                if cover.image.is_some() {
                    items.push(veil_over([0.0, 0.0, width, height], paper, 0.86, true));
                }
                let ink = paper.ink();
                let stack = self.stack(
                    cover,
                    document,
                    inner,
                    unit * 1.05,
                    ink,
                    paper,
                    Align::Left,
                    true,
                )?;
                let foot = height - margin - theme.size * 2.4;
                let y = foot - margin * 0.6 - stack.height;
                place(stack, margin, y, &mut items);
                let credits = [authors.or(cover.footer.clone()), date];
                items.extend(self.masthead(credits, [margin, foot, inner], ink, paper)?);
            }
            CoverStyle::Split => {
                items.push(Item::rect(0.0, 0.0, width, height, 0.0, Look::fill(paper)));
                let half = width * if wide { 0.5 } else { 0.46 };
                items.extend(self.cover_photo(cover, [width - half, 0.0, half, height])?);
                let room = width - half - margin * 1.5;
                let stack = self.stack(
                    cover,
                    document,
                    room,
                    unit * 0.78,
                    theme.primary,
                    paper,
                    Align::Left,
                    true,
                )?;
                let top = margin * if cover.logo.is_some() { 2.2 } else { 0.9 };
                place(stack, margin, top, &mut items);
                let credits =
                    self.credits(cover, document, room, theme.text, paper, Align::Left)?;
                let y = height - margin - credits.height;
                place(credits, margin, y, &mut items);
            }
            CoverStyle::Inset => {
                items.push(Item::rect(0.0, 0.0, width, height, 0.0, Look::fill(paper)));
                let align = if theme.classic {
                    Align::Center
                } else {
                    Align::Left
                };
                let stack = self.stack(
                    cover,
                    document,
                    inner,
                    unit * 0.7,
                    theme.primary,
                    paper,
                    align,
                    true,
                )?;
                let credits = self.credits(cover, document, inner, theme.text, paper, align)?;
                let bottom = height - margin - credits.height;
                let top = margin * if cover.logo.is_some() { 2.0 } else { 1.0 };
                let edge = (bottom - margin * 1.4 - stack.height).max(top + height * 0.2);
                items.extend(self.cover_photo(cover, [margin, top, inner, edge - top])?);
                place(stack, margin, edge + margin * 0.55, &mut items);
                place(credits, margin, bottom, &mut items);
            }
            CoverStyle::Minimal => {
                items.push(Item::rect(0.0, 0.0, width, height, 0.0, Look::fill(paper)));
                let room = inner * 0.86;
                let left = (width - room) / 2.0;
                let stack = self.stack(
                    cover,
                    document,
                    room,
                    unit * 0.68,
                    theme.primary,
                    paper,
                    Align::Center,
                    true,
                )?;
                let mut y = (height * 0.4 - stack.height / 2.0).max(margin * 1.8);
                if let Some((path, treatment, _)) = &cover.image {
                    let size = self.picture(path)?.size(treatment);
                    let tall = (height * 0.32).min(room * size.1 / size.0);
                    let across = tall * size.0 / size.1;
                    y = y.max(margin * 1.6 + tall + 34.0);
                    let area = [(width - across) / 2.0, y - tall - 34.0, across, tall];
                    items.extend(self.cover_photo(cover, area)?);
                }
                place(stack, left, y, &mut items);
                let credits =
                    self.credits(cover, document, room, theme.text, paper, Align::Center)?;
                let y = height - margin * 1.2 - credits.height;
                place(credits, left, y, &mut items);
                logo_at = (width / 2.0, margin * 0.9, Align::Center);
            }
        }
        if let Some(path) = &cover.logo {
            let picture = self.picture(path)?;
            let tall = (height * 0.045).clamp(20.0, 48.0);
            let across = (tall * picture.width / picture.height).min(width * 0.4);
            let tall = across * picture.height / picture.width;
            let x = if logo_at.2 == Align::Center {
                logo_at.0 - across / 2.0
            } else {
                logo_at.0
            };
            items.push(picture.item(x, logo_at.1, across, tall, 0.0, None));
        }
        items.push(Item::new(0.0, 0.0, None, Kind::Anchor("cover".into())));
        Ok(Page {
            width,
            height,
            paper,
            open: true,
            items,
            outlines: Vec::new(),
        })
    }
}

fn text_of(composer: &Composer, value: &Value) -> Result<Vec<Span>, String> {
    match value {
        Value::String(text) => Ok(text::parse_inline(text)),
        value => composer.spans(value, "cover.footer"),
    }
}

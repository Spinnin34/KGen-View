//! Blocks made of pictures: photos with text around, galleries, features and photos that reach the
//! edges of the page.
use serde_json::Value;

use super::{
    Chunk, Color, Composer, Item, Kind, Look, Role, Scope, Span,
    blocks::aligned,
    flow::{self, Edge},
    json::Fields,
    media::{Fit, Treatment},
    text::{ALIGNS, Align, Family, Style},
};

/// A picture that has text next to it.
#[derive(Clone, Copy)]
pub(super) struct Float {
    /// The picture is on the left side.
    left: bool,
    /// Width of the picture with its margin.
    width: f32,
    /// Height that still has no text beside.
    rest: f32,
    fresh: bool,
}

/// A picture of a gallery.
struct Shot {
    source: String,
    treatment: Treatment,
    alt: String,
    caption: Option<Value>,
    link: Option<String>,
    aspect: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layout {
    Justified,
    Grid,
    Mosaic,
    Logos,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bleed {
    None,
    /// From one side of the paper to the other.
    Wide,
    /// The whole page.
    Page,
}

/// `16:9`, `3/2` or a number.
fn ratio(value: &Value, path: &str) -> Result<f32, String> {
    let ratio = match value {
        Value::String(text) => text
            .split_once([':', '/'])
            .and_then(|(width, height)| {
                let (width, height): (f32, f32) =
                    (width.trim().parse().ok()?, height.trim().parse().ok()?);
                Some(width / height)
            })
            .or_else(|| (text == "square").then_some(1.0)),
        value => value.as_f64().map(|value| value as f32),
    };
    ratio
        .filter(|ratio| (0.1..=10.0).contains(ratio))
        .ok_or_else(|| format!("{path} must be a proportion such as \"16:9\" or 1.5."))
}

/// Shares pictures between rows of the same height without cropping them. Returns where each row
/// ends.
fn rows(aspects: &[f32], room: f32, spacing: f32, target: f32) -> Vec<usize> {
    let count = aspects.len();
    let height = |from: usize, to: usize| {
        let total: f32 = aspects[from..to].iter().sum();
        (room - spacing * (to - from - 1) as f32) / total
    };
    let mut best = vec![(f32::INFINITY, 0); count + 1];
    best[0].0 = 0.0;
    for end in 1..=count {
        for start in end.saturating_sub(8)..end {
            let ratio = height(start, end) / target;
            // Twice as tall is as bad as half as tall.
            let cost = best[start].0 + ratio.max(0.01).ln().powi(2);
            if cost < best[end].0 {
                best[end] = (cost, start);
            }
        }
    }
    let mut ends = Vec::new();
    let mut at = count;
    while at > 0 {
        ends.push(at);
        at = best[at].1;
    }
    ends.reverse();
    ends
}

impl Composer {
    fn treatment(&self, fields: &mut Fields<'_>) -> Result<Treatment, String> {
        Treatment::read(fields, self.theme.primary, self.theme.paper)
    }

    /// Path of a picture, alone or in `path` or `data`.
    fn source(fields: &mut Fields<'_>) -> Result<String, String> {
        let source = fields.text("path")?.or(fields.text("data")?);
        source
            .map(str::to_owned)
            .ok_or_else(|| format!("{} is required.", fields.at("path")))
    }

    /// `image` inside another block: a path or an object with its treatment.
    pub(super) fn picture_field(
        &self,
        fields: &mut Fields<'_>,
        name: &str,
    ) -> Result<Option<(String, Treatment, String)>, String> {
        let Some(value) = fields.take(name) else {
            return Ok(None);
        };
        if let Some(path) = value.as_str() {
            return Ok(Some((path.to_owned(), Treatment::default(), String::new())));
        }
        let mut inner = fields.child(name, value)?;
        let source = Self::source(&mut inner)?;
        let treatment = self.treatment(&mut inner)?;
        let alt = inner.text("alt")?.unwrap_or_default().to_owned();
        inner.finish();
        Ok(Some((source, treatment, alt)))
    }

    /// Warns when a photo has too few pixels for the size it is printed at.
    fn check_resolution(
        &mut self,
        source: &str,
        treatment: &Treatment,
        (width, height): (f32, f32),
        fields: &Fields<'_>,
    ) -> Result<(), String> {
        let picture = self.picture(source)?;
        if !picture.is_raster() {
            return Ok(());
        }
        let size = picture.size(treatment);
        let dpi = match treatment.fit {
            Fit::Cover => (size.0 / width).min(size.1 / height),
            Fit::Contain => (size.0 / width).max(size.1 / height),
        } * 72.0;
        if dpi < 100.0 {
            fields.warn(format!(
                "'{}' will print at {dpi:.0} dpi and look blurred: use a larger file, a smaller size or enlarge it with image_upscale.",
                source.chars().take(80).collect::<String>()
            ));
        }
        Ok(())
    }

    pub(super) fn alt(fields: &mut Fields<'_>) -> Result<String, String> {
        let alt = fields
            .text("alt")?
            .or_else(|| fields.peek("caption").and_then(Value::as_str))
            .map(str::to_owned);
        if alt.is_none() {
            fields.warn("add 'alt' with a description for people who cannot see it.".into());
        }
        Ok(alt.unwrap_or_else(|| "Imagen".to_owned()))
    }

    /// The place of a caption in this theme.
    pub(super) fn caption_align(&self) -> Align {
        if self.theme.classic {
            Align::Center
        } else {
            Align::Left
        }
    }

    pub(super) fn with_caption(
        &mut self,
        mut chunk: Chunk,
        fields: &mut Fields<'_>,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let caption = self.caption(fields, scope, "figure", self.caption_align())?;
        chunk.gap = scope.size * 1.5;
        chunk.keep = caption.is_some();
        let mut chunks = vec![chunk];
        chunks.extend(caption.into_iter().flat_map(|(chunks, _)| chunks));
        if let Some(last) = chunks.last_mut() {
            last.height += scope.size * 0.6;
        }
        Ok(chunks)
    }

    pub(super) fn image(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let source = Self::source(fields)?;
        let picture = self.picture(&source)?;
        let treatment = self.treatment(fields)?;
        let alt = Self::alt(fields)?;
        let natural = picture.size(&treatment);
        let mut bleed = match fields.take("bleed") {
            None | Some(Value::Bool(false)) => Bleed::None,
            Some(Value::Bool(true)) => Bleed::Wide,
            Some(Value::String(name)) if name == "page" => Bleed::Page,
            Some(_) => return Err(format!("{} must be true or \"page\".", fields.at("bleed"))),
        };
        if bleed != Bleed::None && (scope.edges.is_none() || scope.depth > 0) {
            fields.warn("'bleed' only works at the first level and with one column.".into());
            bleed = Bleed::None;
        }
        let edges = scope.edges.unwrap_or_default();
        if bleed == Bleed::Page {
            let size = (
                scope.width + edges[1] + edges[3],
                self.page_height + edges[0] + edges[2],
            );
            self.check_resolution(&source, &treatment, size, fields)?;
            let node = self.tree.add(scope.node, Role::Figure(alt));
            let place = [-edges[3], -edges[0], size.0, size.1];
            fields.take("caption");
            return Ok(vec![Chunk {
                height: self.page_height,
                breaks: true,
                edge: Edge::Page,
                items: vec![self.placed(&source, &treatment, place, [0.0; 4], Some(node))?],
                ..Chunk::default()
            }]);
        }
        let wrap = fields.choice("wrap", &[("left", true), ("right", false)])?;
        let side = fields
            .choice("caption_position", &[("below", false), ("side", true)])?
            .unwrap_or(false)
            && wrap.is_none();
        let ratio_path = fields.at("ratio");
        let wanted = fields
            .take("ratio")
            .map(|value| ratio(value, &ratio_path))
            .transpose()?;
        // A small picture is not enlarged beyond 96 dots per inch unless it is asked.
        let default = match (wrap, side) {
            (Some(_), _) => 0.42,
            (_, true) => 0.68,
            _ if picture.is_raster() => (natural.0 * 0.75 / scope.width).min(1.0),
            _ => (picture.width * 0.75 / scope.width).min(1.0),
        };
        let mut width = fields.number("width", 0.02..=1.0)?.unwrap_or(default) * scope.width;
        if bleed == Bleed::Wide {
            width = scope.width + edges[1] + edges[3];
        }
        let height = fields.number("height", 4.0..=3000.0)?;
        let mut aspect = wanted.unwrap_or(natural.0 / natural.1);
        let mut height = height.unwrap_or(width / aspect);
        let limit = self.page_height * if bleed == Bleed::Wide { 0.7 } else { 0.84 };
        if height > limit {
            height = limit;
            if bleed == Bleed::None && wanted.is_none() {
                width = width.min(height * aspect);
            }
        }
        aspect = width / height;
        self.check_resolution(&source, &treatment, (width, height), fields)?;
        let default_align = if self.theme.classic {
            Align::Center
        } else {
            Align::Left
        };
        let align = fields.choice("align", &ALIGNS)?.unwrap_or(default_align);
        let left = if bleed == Bleed::Wide {
            -edges[3]
        } else {
            aligned(align, scope.width, width)
        };
        let round = fields.flag("circle")?.unwrap_or(false);
        let radius = match fields.number("radius", 0.0..=300.0)? {
            _ if bleed == Bleed::Wide => 0.0,
            _ if round => width.min(width / aspect) / 2.0,
            Some(radius) => radius,
            None => self.theme.radius,
        };
        let node = self.tree.add(scope.node, Role::Figure(alt));
        let place = [left, 0.0, width, height];
        let mut items = vec![self.placed(&source, &treatment, place, [radius; 4], Some(node))?];
        if fields.flag("border")?.unwrap_or(false) {
            items.push(Item::rect(
                left,
                0.0,
                width,
                height,
                radius,
                Look::line(self.theme.line, 0.7),
            ));
        }
        if let Some(link) = fields.text("link")? {
            items.push(self.link(node, place, link));
        }
        let legend = self.marks(fields, scope, place, &mut items)?;
        let mut chunk = Chunk {
            height,
            items,
            ..Chunk::default()
        };
        if let Some(on_left) = wrap {
            if scope.width - width < scope.size * 11.0 {
                fields.warn(
                    "there is no room for text beside the image: use a smaller 'width'.".into(),
                );
            } else {
                return self.floating(chunk, fields, scope, width, left, on_left);
            }
        }
        if side {
            let space = scope.size * 1.6;
            let narrow = Scope {
                width: scope.width - width - space,
                ..scope
            };
            if narrow.width < scope.size * 7.0 {
                return Err(
                    "there is no room for the caption at the side: use a smaller 'width'.".into(),
                );
            }
            if let Some((caption, _)) = self.caption(fields, narrow, "figure", Align::Left)? {
                let column = flow::build(&caption, &[]);
                // The caption ends where the picture ends.
                let drop = (height - column.height).max(0.0);
                chunk.height = height.max(column.height);
                chunk.notes = column.notes;
                chunk.items = chunk
                    .items
                    .into_iter()
                    .map(|item| item.moved(-left, 0.0))
                    .chain(
                        column
                            .items
                            .into_iter()
                            .map(|item| item.moved(width + space, drop)),
                    )
                    .collect();
            }
            chunk.gap = scope.size * 1.5;
            chunk.height += scope.size * 0.6;
            return Ok(vec![chunk]);
        }
        if bleed == Bleed::Wide {
            chunk.edge = Edge::Top;
        }
        chunk.keep = !legend.is_empty();
        let mut chunks = self.with_caption(chunk, fields, scope)?;
        chunks.extend(legend);
        Ok(chunks)
    }

    fn link(&mut self, node: usize, [x, y, width, height]: [f32; 4], target: &str) -> Item {
        let node = self.tree.inline(node, Role::Link);
        Item::new(
            x,
            y,
            Some(node),
            Kind::Link {
                width,
                height,
                target: target.into(),
            },
        )
    }

    /// Numbers over a picture and the list that explains them.
    fn marks(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
        [left, top, width, height]: [f32; 4],
        items: &mut Vec<Item>,
    ) -> Result<Vec<Chunk>, String> {
        let Some(list) = fields.list("marks")? else {
            return Ok(Vec::new());
        };
        let size = scope.size * 0.82;
        let radius = size * 0.95;
        let style = Style {
            align: Align::Left,
            ..self.style(scope).size(size).weight(700).color(Color::WHITE)
        };
        let face = self.face(Family::Body, 700, false)?;
        let mut texts = Vec::new();
        for (index, value) in list.iter().enumerate() {
            let warnings = self.warnings.clone();
            let place = format!("{}[{index}]", fields.at("marks"));
            let mut mark = Fields::new(value, place, &warnings)?;
            let (Some(x), Some(y)) = (mark.number("x", 0.0..=1.0)?, mark.number("y", 0.0..=1.0)?)
            else {
                return Err(format!("{} and y are required, from 0 to 1.", mark.at("x")));
            };
            texts.push(mark.take("text").cloned().unwrap_or_default());
            mark.finish();
            let (x, y) = (left + x * width, top + y * height);
            items.push(Item::circle(x, y, radius + 1.3, Look::fill(Color::WHITE)));
            items.push(Item::circle(x, y, radius, Look::fill(Color::hex(0x16181d))));
            let (label, _) = self.label(
                &(index + 1).to_string(),
                &style,
                x,
                y + face.cap_height * size / 2.0,
                Align::Center,
                None,
            )?;
            items.extend(label);
        }
        if texts.iter().all(|text| text.as_str() == Some("")) {
            return Ok(Vec::new());
        }
        let list = serde_json::json!({"type": "list", "style": "number", "items": texts});
        self.block(&list, &fields.at("marks"), scope)
    }

    /// Starts a picture with the next blocks beside it.
    fn floating(
        &mut self,
        mut chunk: Chunk,
        fields: &mut Fields<'_>,
        scope: Scope,
        width: f32,
        left: f32,
        on_left: bool,
    ) -> Result<Vec<Chunk>, String> {
        let narrow = Scope { width, ..scope };
        let mut height = chunk.height;
        if let Some((caption, _)) = self.caption(fields, narrow, "figure", Align::Left)? {
            let column = flow::build(&caption, &[]);
            let top = height + scope.size * 0.55;
            height = top + column.height;
            chunk.notes = column.notes;
            chunk
                .items
                .extend(column.items.into_iter().map(|item| item.moved(left, top)));
        }
        let style = self.style(scope);
        let face = self.face(Family::Body, 400, false)?;
        // The top of the picture meets the top of the letters.
        let drop = self.first_baseline(&style)? - face.cap_height * scope.size;
        let at = if on_left { 0.0 } else { scope.width - width };
        chunk.items = chunk
            .items
            .into_iter()
            .map(|item| item.moved(at - left, drop))
            .collect();
        chunk.height = 0.0;
        chunk.gap = scope.size * 1.1;
        chunk.keep = true;
        self.float = Some(Float {
            left: on_left,
            width: width + scope.size * 1.7,
            rest: height + drop + scope.size * 0.3,
            fresh: true,
        });
        Ok(vec![chunk])
    }

    /// Ends the picture that had text beside it.
    pub(super) fn land(&mut self) -> Vec<Chunk> {
        self.float
            .take()
            .filter(|float| float.rest > 0.0)
            .map(|float| Chunk {
                height: float.rest,
                ..Chunk::default()
            })
            .into_iter()
            .collect()
    }

    /// Counts the height of the text beside a picture.
    fn consume(&mut self, chunks: &mut [Chunk]) {
        let Some(float) = &mut self.float else { return };
        if float.fresh
            && let Some(first) = chunks.first_mut()
        {
            first.gap = 0.0;
            float.fresh = false;
        }
        for chunk in chunks {
            float.rest -= chunk.gap + chunk.height;
            // Whatever is beside the picture goes in its page.
            chunk.keep |= float.rest > 0.0;
        }
        if float.rest <= 0.0 {
            self.float = None;
        }
    }

    /// A paragraph that continues under the picture with the whole width.
    pub(super) fn paragraph_around(
        &mut self,
        spans: &[Span],
        style: &Style,
        width: f32,
        node: usize,
        gap: f32,
    ) -> Result<Vec<Chunk>, String> {
        let Some(float) = self.float else {
            return self.paragraph(spans, style, width, node, gap);
        };
        let gap = if float.fresh { 0.0 } else { gap };
        let (lines, beside) = self.lines_beside(
            spans,
            style,
            (width - float.width, float.rest - gap),
            width,
            Some(node),
        )?;
        let count = lines.len();
        let mut chunks: Vec<_> = lines
            .into_iter()
            .enumerate()
            .map(|(index, line)| Chunk {
                gap: if index == 0 { gap } else { 0.0 },
                height: line.height,
                items: line.items,
                notes: line.notes,
                keep: index + 1 < count && (index == 0 || index + 2 == count),
                ..Chunk::default()
            })
            .collect();
        if float.left {
            flow::shift(&mut chunks[..beside], float.width);
        }
        self.consume(&mut chunks);
        Ok(chunks)
    }

    /// A block that stays narrow beside the picture.
    pub(super) fn narrow(
        &mut self,
        value: &Value,
        path: &str,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let Some(float) = self.float.take() else {
            return self.plain_block(value, path, scope);
        };
        let inner = Scope {
            width: scope.width - float.width,
            edges: None,
            ..scope
        };
        let mut chunks = self.plain_block(value, path, inner)?;
        if float.left {
            flow::shift(&mut chunks, float.width);
        }
        self.float = Some(float);
        self.consume(&mut chunks);
        Ok(chunks)
    }

    /// The first letter takes several lines.
    pub(super) fn drop_cap(
        &mut self,
        spans: &[Span],
        style: &Style,
        width: f32,
        node: usize,
        gap: f32,
    ) -> Result<Vec<Chunk>, String> {
        const LINES: f32 = 3.0;
        let letter = spans.first().and_then(|span| {
            let text = span.text.trim_start();
            text.chars()
                .next()
                .filter(|letter| letter.is_alphanumeric())
        });
        let Some(letter) = letter else {
            return self.paragraph(spans, style, width, node, gap);
        };
        let mut spans = spans.to_vec();
        spans[0].text = spans[0].text.trim_start().chars().skip(1).collect();
        let line = style.size * style.leading;
        let first = self.first_baseline(style)?;
        let body = self.face(style.family, style.weight, false)?.cap_height * style.size;
        let weight = self.theme.heading_weight;
        let face = self.face(Family::Heading, weight, false)?;
        // From the top of the first line to the baseline of the last one.
        let size = (line * (LINES - 1.0) + body) / face.cap_height;
        let mut large = style.size(size).weight(weight).align(Align::Left);
        large.family = Family::Heading;
        large.color = if style.paper == self.theme.paper {
            self.theme.primary
        } else {
            style.color
        };
        let (items, across) = self.label(
            &letter.to_string(),
            &large,
            0.0,
            first + line * (LINES - 1.0),
            Align::Left,
            Some(node),
        )?;
        let outer = self.float.replace(Float {
            left: true,
            width: across + style.size * 0.55,
            rest: line * LINES - 0.1,
            fresh: false,
        });
        let chunks = self.paragraph_around(&spans, style, width, node, 0.0);
        let rest = self.land();
        self.float = outer;
        let mut chunks = chunks?;
        chunks.extend(rest);
        if let Some(chunk) = chunks.first_mut() {
            chunk.items.splice(0..0, items);
            chunk.gap = gap;
        }
        Ok(chunks)
    }

    fn shot(&mut self, value: &Value, path: String) -> Result<Shot, String> {
        if let Some(source) = value.as_str() {
            let picture = self.picture(source)?;
            return Ok(Shot {
                source: source.to_owned(),
                treatment: Treatment::default(),
                alt: String::new(),
                caption: None,
                link: None,
                aspect: picture.width / picture.height,
            });
        }
        let warnings = self.warnings.clone();
        let mut fields = Fields::new(value, path, &warnings)?;
        let source = Self::source(&mut fields)?;
        let picture = self.picture(&source)?;
        let treatment = self.treatment(&mut fields)?;
        let size = picture.size(&treatment);
        let caption = fields.take("caption").cloned();
        let shot = Shot {
            source,
            treatment,
            alt: fields
                .text("alt")?
                .or(caption.as_ref().and_then(Value::as_str))
                .unwrap_or_default()
                .to_owned(),
            caption,
            link: fields.text("link")?.map(str::to_owned),
            aspect: size.0 / size.1,
        };
        fields.finish();
        Ok(shot)
    }

    /// A picture of a gallery with its caption.
    fn frame(
        &mut self,
        shot: &Shot,
        place: [f32; 4],
        radius: f32,
        scope: Scope,
        fields: &Fields<'_>,
    ) -> Result<(Vec<Item>, f32), String> {
        let [left, top, width, height] = place;
        let alt = if shot.alt.is_empty() {
            "Imagen".to_owned()
        } else {
            shot.alt.clone()
        };
        let node = self.tree.add(scope.node, Role::Figure(alt));
        self.check_resolution(&shot.source, &shot.treatment, (width, height), fields)?;
        let mut items = vec![self.placed(
            &shot.source,
            &shot.treatment,
            place,
            [radius; 4],
            Some(node),
        )?];
        if let Some(link) = &shot.link {
            items.push(self.link(node, place, link));
        }
        let mut bottom = top + height;
        if let Some(caption) = &shot.caption {
            let spans = self.spans(caption, "caption")?;
            let style = self
                .style(scope)
                .size(scope.size * 0.82)
                .color(self.quiet(scope))
                .leading(1.35)
                .align(Align::Left);
            let node = self.tree.add(scope.node, Role::Caption);
            bottom += scope.size * 0.45;
            for line in self.lines(&spans, &style, width, Some(node))? {
                items.extend(line.items.into_iter().map(|item| item.moved(left, bottom)));
                bottom += line.height;
            }
        }
        Ok((items, bottom))
    }

    pub(super) fn gallery(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let list = fields.required_list("images")?;
        if list.len() > 400 {
            return Err(format!("{} admits up to 400 images.", fields.at("images")));
        }
        let mut shots = Vec::new();
        for (index, value) in list.iter().enumerate() {
            shots.push(self.shot(value, format!("{}[{index}]", fields.at("images")))?);
        }
        if shots.iter().any(|shot| shot.alt.is_empty()) {
            fields.warn("give each image an 'alt' for people who cannot see it.".into());
        }
        let layout = fields
            .choice(
                "layout",
                &[
                    ("justified", Layout::Justified),
                    ("grid", Layout::Grid),
                    ("mosaic", Layout::Mosaic),
                    ("logos", Layout::Logos),
                ],
            )?
            .unwrap_or(Layout::Justified);
        let spacing = fields
            .number("spacing", 0.0..=100.0)?
            .unwrap_or(scope.size * if layout == Layout::Logos { 3.0 } else { 0.7 });
        let across = fields
            .number("columns", 1.0..=8.0)?
            .map(|count| count as usize);
        let path = fields.at("ratio");
        let wanted = fields
            .take("ratio")
            .map(|value| ratio(value, &path))
            .transpose()?;
        let tall = fields.number("row_height", 10.0..=2000.0)?;
        let radius = fields
            .number("radius", 0.0..=300.0)?
            .unwrap_or(self.theme.radius);
        let mut left = 0.0;
        let mut room = scope.width;
        let mut wide = fields.flag("bleed")?.unwrap_or(false);
        if wide {
            if let (Some(edges), 0) = (scope.edges, scope.depth) {
                left = -edges[3];
                room += edges[1] + edges[3];
            } else {
                fields.warn("'bleed' only works at the first level and with one column.".into());
                wide = false;
            }
        }
        let limit = self.page_height * 0.8;
        let mut chunks = Vec::new();
        match layout {
            Layout::Justified => {
                let target = tall.unwrap_or(room * 0.32);
                let aspects: Vec<_> = shots.iter().map(|shot| shot.aspect).collect();
                let mut start = 0;
                for end in rows(&aspects, room, spacing, target) {
                    let total: f32 = aspects[start..end].iter().sum();
                    let height = ((room - spacing * (end - start - 1) as f32) / total).min(limit);
                    let mut chunk = Chunk::default();
                    let mut x = left;
                    for shot in &shots[start..end] {
                        let width = height * shot.aspect;
                        let (items, bottom) =
                            self.frame(shot, [x, 0.0, width, height], radius, scope, fields)?;
                        chunk.items.extend(items);
                        chunk.height = chunk.height.max(bottom);
                        x += width + spacing;
                    }
                    chunks.push(chunk);
                    start = end;
                }
            }
            Layout::Grid => {
                let across = across.unwrap_or(match shots.len() {
                    1..=4 => shots.len(),
                    5 | 6 | 9 => 3,
                    _ => 4,
                });
                let width = (room - spacing * (across - 1) as f32) / across as f32;
                let height = (width / wanted.unwrap_or(4.0 / 3.0)).min(limit);
                for group in shots.chunks(across) {
                    let mut chunk = Chunk::default();
                    for (index, shot) in group.iter().enumerate() {
                        let x = left + index as f32 * (width + spacing);
                        let (items, bottom) =
                            self.frame(shot, [x, 0.0, width, height], radius, scope, fields)?;
                        chunk.items.extend(items);
                        chunk.height = chunk.height.max(bottom);
                    }
                    chunks.push(chunk);
                }
            }
            Layout::Mosaic => {
                if !(3..=5).contains(&shots.len()) {
                    return Err("the mosaic layout needs from 3 to 5 images.".into());
                }
                if shots.iter().any(|shot| shot.caption.is_some()) {
                    fields.warn("a mosaic does not show the captions of its images: use 'caption' of the gallery.".into());
                }
                let height = (room / wanted.unwrap_or(1.6)).min(limit);
                let mut chunk = Chunk {
                    height,
                    ..Chunk::default()
                };
                // One large picture and the others in one or two columns next to it.
                let side = shots.len() - 1;
                let columns = side.div_ceil(3).max(if side == 4 { 2 } else { 1 });
                let down = side.div_ceil(columns);
                let main = (room - spacing) * if columns == 2 { 0.5 } else { 0.64 };
                let small = (room - main - spacing * columns as f32) / columns as f32;
                let part = (height - spacing * (down - 1) as f32) / down as f32;
                for (index, shot) in shots.iter_mut().enumerate() {
                    shot.caption = None;
                    let place = if index == 0 {
                        [left, 0.0, main, height]
                    } else {
                        let at = index - 1;
                        [
                            left + main + spacing + (at % columns) as f32 * (small + spacing),
                            (at / columns) as f32 * (part + spacing),
                            small,
                            part,
                        ]
                    };
                    let (items, _) = self.frame(shot, place, radius, scope, fields)?;
                    chunk.items.extend(items);
                }
                chunks.push(chunk);
            }
            Layout::Logos => {
                let across = across.unwrap_or(shots.len().min(5));
                let tall = tall.unwrap_or(scope.size * 2.6);
                let cell = (room - spacing * (across - 1) as f32) / across as f32;
                for group in shots.chunks(across) {
                    let mut chunk = Chunk {
                        height: tall * 1.3,
                        ..Chunk::default()
                    };
                    for (index, shot) in group.iter().enumerate() {
                        // Logos of very different shapes look the same size with the same area.
                        let area = tall * tall * 2.2;
                        let height = (area / shot.aspect)
                            .sqrt()
                            .min(tall * 1.3)
                            .min(cell / shot.aspect);
                        let width = height * shot.aspect;
                        let x = left + index as f32 * (cell + spacing) + (cell - width) / 2.0;
                        let y = (tall * 1.3 - height) / 2.0;
                        let alone = Shot {
                            caption: None,
                            source: shot.source.clone(),
                            treatment: shot.treatment.clone(),
                            alt: shot.alt.clone(),
                            link: shot.link.clone(),
                            aspect: shot.aspect,
                        };
                        let place = [x, y, width, height];
                        let (items, _) = self.frame(&alone, place, 0.0, scope, fields)?;
                        chunk.items.extend(items);
                    }
                    chunks.push(chunk);
                }
            }
        }
        for chunk in chunks.iter_mut().skip(1) {
            chunk.gap = spacing;
        }
        if wide && let Some(first) = chunks.first_mut() {
            first.edge = Edge::Top;
        }
        let Some(last) = chunks.pop() else {
            return Ok(chunks);
        };
        let gap = last.gap;
        let mut tail = self.with_caption(last, fields, scope)?;
        if let (false, Some(first)) = (chunks.is_empty(), tail.first_mut()) {
            first.gap = gap;
        }
        chunks.append(&mut tail);
        if let Some(first) = chunks.first_mut() {
            first.gap = scope.size * 1.5;
        }
        Ok(chunks)
    }

    /// A photo next to a text, both with the same height.
    pub(super) fn feature(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let (source, treatment, alt) = self
            .picture_field(fields, "image")?
            .ok_or_else(|| format!("{} is required.", fields.at("image")))?;
        if alt.is_empty() {
            fields.warn("give the image an 'alt' for people who cannot see it.".into());
        }
        let right = fields
            .choice("side", &[("left", false), ("right", true)])?
            .unwrap_or(false);
        let share = fields.number("share", 0.2..=0.8)?.unwrap_or(0.5);
        let space = scope.size * 2.4;
        let width = (scope.width - space) * share;
        let text = scope.width - space - width;
        if text < scope.size * 9.0 {
            return Err(
                "there is no room for the text: use a smaller 'share' or no columns.".into(),
            );
        }
        let path = fields.at("ratio");
        let wanted = fields
            .take("ratio")
            .map(|value| ratio(value, &path))
            .transpose()?;
        let picture = self.picture(&source)?;
        let size = picture.size(&treatment);
        let aspect = wanted.unwrap_or((size.0 / size.1).clamp(0.75, 1.6));
        let mut place = [if right { text + space } else { 0.0 }, 0.0, width, 0.0];
        let mut radius = self.theme.radius;
        if fields.flag("bleed")?.unwrap_or(false) {
            if let (Some(edges), 0) = (scope.edges, scope.depth) {
                // The photo reaches the side of the paper.
                if right {
                    place[2] += edges[1];
                } else {
                    place[0] -= edges[3];
                    place[2] += edges[3];
                }
                radius = 0.0;
            } else {
                fields.warn("'bleed' only works at the first level and with one column.".into());
            }
        }
        let figure = self.tree.add(scope.node, Role::Figure(alt));
        let node = self.tree.add(scope.node, Role::Section);
        let inner = Scope {
            width: text,
            node,
            depth: scope.depth + 1,
            edges: None,
            ..scope
        };
        let mut content = self.opening(fields, inner, 1.5)?;
        content.extend(self.inside(fields, inner, None)?);
        let column = flow::build(&content, &[]);
        let height = (place[2] / aspect).max(column.height);
        if height > self.page_height {
            return Err("the text is taller than a page: use an image with 'wrap' instead.".into());
        }
        place[3] = height;
        self.check_resolution(&source, &treatment, (place[2], height), fields)?;
        let left = if right { 0.0 } else { width + space };
        let drop = match fields
            .choice(
                "vertical",
                &[
                    ("top", Align::Left),
                    ("center", Align::Center),
                    ("bottom", Align::Right),
                ],
            )?
            .unwrap_or(Align::Center)
        {
            Align::Center => (height - column.height) / 2.0,
            Align::Right => height - column.height,
            _ => 0.0,
        };
        let mut items = vec![self.placed(&source, &treatment, place, [radius; 4], Some(figure))?];
        items.extend(column.items.into_iter().map(|item| item.moved(left, drop)));
        Ok(vec![Chunk {
            gap: scope.size * 1.8,
            height: height + scope.size * 0.4,
            items,
            notes: column.notes,
            ..Chunk::default()
        }])
    }

    /// `title` of a container, in the font of the headings.
    pub(super) fn opening(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
        ratio: f32,
    ) -> Result<Vec<Chunk>, String> {
        let mut chunks = Vec::new();
        if let Some(label) = fields.take("label") {
            let spans = self.spans(label, &fields.at("label"))?;
            let style = self
                .style(scope)
                .size(scope.size * 0.86)
                .color(self.quiet(scope))
                .align(Align::Left)
                .leading(1.3);
            let node = self.tree.add(scope.node, Role::Paragraph);
            chunks.extend(self.paragraph(&spans, &style, scope.width, node, 0.0)?);
        }
        if let Some(title) = fields.take("title") {
            let spans = self.spans(title, &fields.at("title"))?;
            let mut style = self
                .style(scope)
                .size(scope.size * ratio)
                .weight(self.theme.heading_weight)
                .align(Align::Left)
                .leading(if ratio > 1.4 { 1.15 } else { 1.3 });
            style.family = Family::Heading;
            if scope.paper == self.theme.paper || scope.paper == self.theme.surface {
                style.color = self.theme.primary;
            }
            let node = self.tree.add(scope.node, Role::Paragraph);
            chunks.extend(self.paragraph(&spans, &style, scope.width, node, scope.size * 0.35)?);
        }
        chunks.iter_mut().for_each(|chunk| chunk.keep = true);
        Ok(chunks)
    }

    /// Text over a photo that reaches both sides of the paper.
    pub(super) fn hero(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let (source, treatment, alt) = self
            .picture_field(fields, "image")?
            .ok_or_else(|| format!("{} is required.", fields.at("image")))?;
        let share = fields.number("height", 0.15..=1.0)?.unwrap_or(0.5);
        let veil = fields.number("veil", 0.0..=1.0)?.unwrap_or(0.78);
        let color = fields.color("color")?.unwrap_or_else(|| self.dark());
        let place = fields
            .choice("position", &[("bottom", true), ("center", false)])?
            .unwrap_or(true);
        let edges = scope.edges.filter(|_| scope.depth == 0);
        let [top, right, bottom, left] = edges.unwrap_or_default();
        let whole = share >= 1.0 && edges.is_some();
        let width = scope.width + left + right;
        let height = if whole {
            self.page_height + top + bottom
        } else {
            (self.page_height + top) * share
        };
        let pad = if edges.is_some() {
            0.0
        } else {
            scope.size * 2.0
        };
        let node = self.tree.add(scope.node, Role::Section);
        let inner = Scope {
            width: (scope.width - pad * 2.0) * if scope.width > 420.0 { 0.78 } else { 1.0 },
            node,
            paper: color,
            ink: color.ink(),
            depth: scope.depth + 1,
            edges: None,
            ..scope
        };
        let mut content = self.opening(fields, inner, 3.0)?;
        let style = self
            .style(inner)
            .size(scope.size * 1.25)
            .align(Align::Left)
            .leading(1.45);
        content.extend(self.inside(fields, inner, Some(style))?);
        let column = flow::build(&content, &[]);
        let below = if whole { bottom } else { scope.size * 2.6 };
        if column.height + below > height {
            return Err("the text does not fit over the photo: use a larger 'height'.".into());
        }
        let y = if whole { -top } else { 0.0 };
        let area = [-left, y, width, height];
        self.check_resolution(&source, &treatment, (width, height), fields)?;
        let figure = (!alt.is_empty()).then(|| self.tree.add(scope.node, Role::Figure(alt)));
        let radius = if edges.is_some() {
            0.0
        } else {
            self.theme.radius
        };
        let mut items = vec![self.placed(&source, &treatment, area, [radius; 4], figure)?];
        if !column.items.is_empty() && veil > 0.0 {
            items.push(veil_over(area, color, veil, place));
        }
        let drop = if place {
            y + height - below - column.height
        } else {
            y + (height - column.height) / 2.0
        };
        items.extend(column.items.into_iter().map(|item| item.moved(pad, drop)));
        Ok(vec![Chunk {
            gap: scope.size * 1.6,
            height: if whole {
                self.page_height
            } else {
                height + scope.size * 1.2
            },
            items,
            breaks: whole,
            edge: match (whole, edges) {
                (true, _) => Edge::Page,
                (_, Some(_)) => Edge::Top,
                _ => Edge::None,
            },
            notes: column.notes,
            ..Chunk::default()
        }])
    }

    /// Large text in the cut that the font has for titles, when the text uses the same font.
    pub(super) fn airy(&self, mut style: Style) -> Style {
        if self.theme.body_fonts.first() == self.theme.heading_fonts.first() {
            style.family = Family::Heading;
        }
        style
    }

    /// Dark color of the theme, for text over photos.
    pub(super) fn dark(&self) -> Color {
        if self.theme.primary.luminance() < 0.08 {
            self.theme.primary
        } else {
            Color::hex(0x14161a)
        }
    }
}

/// Darkens a photo only where the text is.
pub(super) fn veil_over(
    [x, y, width, height]: [f32; 4],
    color: Color,
    veil: f32,
    bottom: bool,
) -> Item {
    if !bottom {
        return Item::rect(
            x,
            y,
            width,
            height,
            0.0,
            Look::fill(color).faded(veil * 0.75),
        );
    }
    Item::new(
        x,
        y,
        None,
        Kind::Fade {
            width,
            height,
            color,
            stops: vec![
                (0.0, veil * 0.1),
                (0.35, veil * 0.22),
                (0.62, veil * 0.72),
                (1.0, veil),
            ],
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_have_similar_heights() {
        let aspects = [1.5, 0.66, 1.5, 1.0, 1.77, 0.75, 1.5];
        let ends = rows(&aspects, 470.0, 7.0, 150.0);
        assert_eq!(ends.last(), Some(&aspects.len()));
        let mut start = 0;
        for end in ends {
            let height = 470.0 / aspects[start..end].iter().sum::<f32>();
            assert!((90.0..260.0).contains(&height), "{height}");
            start = end;
        }
    }

    #[test]
    fn proportions_are_understood() {
        let read = |value: Value| ratio(&value, "ratio").ok();
        assert_eq!(read("16:8".into()), Some(2.0));
        assert_eq!(read("3/2".into()), Some(1.5));
        assert_eq!(read(1.25.into()), Some(1.25));
        assert_eq!(read("wide".into()), None);
        assert_eq!(read("1:0".into()), None);
    }
}

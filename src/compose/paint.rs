//! Turns the pages into a PDF.
use std::{collections::HashMap, rc::Rc};

use krilla::{
    SerializeSettings,
    action::{Action, LinkAction},
    annotation::{Annotation, LinkAnnotation, Target},
    configure::{Accessibility, Archival, Configuration, ConfigurationBuilder},
    destination::XyzDestination,
    geom::{Path, PathBuilder, Point, Rect, Size, Transform},
    metadata::{DateTime, Metadata},
    num::NormalizedF32,
    outline::{Outline as PdfOutline, OutlineNode},
    page::PageSettings,
    paint::{
        Fill, FillRule, LineCap, LineJoin, LinearGradient, SpreadMethod, Stop, Stroke, StrokeDash,
    },
    surface::Surface,
    tagging::{Artifact, ArtifactType, ContentTag, SpanTag},
};
use krilla_svg::{SurfaceExt, SvgSettings};

use super::{
    draw::{Dash, Item, Kind, Look, Segment, rounded},
    flow::Outline,
    theme::Color,
    tree::Tree,
};

pub(super) struct Page {
    pub width: f32,
    pub height: f32,
    pub paper: Color,
    /// A picture reaches the top edge, so there is no place for a header.
    pub open: bool,
    pub items: Vec<Item>,
    pub outlines: Vec<(f32, Outline)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Standard {
    #[default]
    Tagged,
    /// Archive.
    A2b,
    A2a,
    A3b,
    /// Accessibility.
    Ua1,
    /// Archive and accessibility at the same time.
    A2aUa1,
}

pub(super) const STANDARDS: [(&str, Standard); 6] = [
    ("tagged", Standard::Tagged),
    ("pdf/a-2b", Standard::A2b),
    ("pdf/a-2a", Standard::A2a),
    ("pdf/a-3b", Standard::A3b),
    ("pdf/ua-1", Standard::Ua1),
    ("pdf/a-2a+ua-1", Standard::A2aUa1),
];

pub(super) struct About {
    pub title: String,
    pub authors: Vec<String>,
    pub description: String,
    pub keywords: Vec<String>,
    pub lang: String,
    pub standard: Standard,
}

fn settings(standard: Standard) -> Result<SerializeSettings, String> {
    let builder = ConfigurationBuilder::new();
    let configuration = match standard {
        Standard::Tagged => Ok(Configuration::default()),
        Standard::A2b => builder.with_archival_validator(Archival::A2_B).finish(),
        Standard::A2a => builder.with_archival_validator(Archival::A2_A).finish(),
        Standard::A3b => builder.with_archival_validator(Archival::A3_B).finish(),
        Standard::Ua1 => builder
            .with_accessibility_validator(Accessibility::UA1)
            .finish(),
        Standard::A2aUa1 => builder
            .with_archival_validator(Archival::A2_A)
            .with_accessibility_validator(Accessibility::UA1)
            .finish(),
    }
    .map_err(|error| format!("Could not configure the PDF standard: {error:?}"))?;
    Ok(SerializeSettings {
        configuration,
        ..SerializeSettings::default()
    })
}

fn unit(value: f32) -> NormalizedF32 {
    NormalizedF32::new(value.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ONE)
}

fn paint(color: Color) -> krilla::paint::Paint {
    let [red, green, blue] = color.0;
    krilla::color::rgb::Color::new(red, green, blue).into()
}

fn outline_path(segments: &[Segment]) -> Option<Path> {
    let mut path = PathBuilder::new();
    for segment in segments {
        match *segment {
            Segment::Move(x, y) => path.move_to(x, y),
            Segment::Line(x, y) => path.line_to(x, y),
            Segment::Curve(ax, ay, bx, by, x, y) => path.cubic_to(ax, ay, bx, by, x, y),
            Segment::Close => path.close(),
        }
    }
    path.finish()
}

fn draw_path(surface: &mut Surface<'_>, segments: &[Segment], look: Look) {
    let Some(path) = outline_path(segments) else {
        return;
    };
    surface.set_fill(look.fill.map(|color| Fill {
        paint: paint(color),
        opacity: unit(look.opacity),
        rule: FillRule::NonZero,
    }));
    surface.set_stroke(look.line.map(|line| {
        Stroke {
            paint: paint(line.color),
            width: line.width,
            opacity: unit(look.opacity),
            line_cap: if line.dash == Dash::Dashed {
                LineCap::Butt
            } else {
                LineCap::Round
            },
            line_join: LineJoin::Round,
            dash: match line.dash {
                Dash::Solid => None,
                Dash::Dashed => Some(vec![4.0, 3.0]),
                Dash::Dotted => Some(vec![0.01, line.width * 4.0]),
            }
            .map(|array| StrokeDash { array, offset: 0.0 }),
            ..Stroke::default()
        }
    }));
    if look.fill.is_some() || look.line.is_some() {
        surface.draw_path(&path);
    }
}

fn draw(surface: &mut Surface<'_>, item: &Item) {
    match &item.kind {
        Kind::Text(run) => {
            surface.set_stroke(None);
            surface.set_fill(Some(Fill {
                paint: paint(run.color),
                opacity: NormalizedF32::ONE,
                rule: FillRule::NonZero,
            }));
            surface.draw_glyphs(
                Point::from_xy(item.x, item.y),
                &run.glyphs,
                run.face.font.clone(),
                &run.text,
                run.size,
                false,
            );
        }
        Kind::Rect {
            width,
            height,
            radius,
            look,
        } => {
            if *width <= 0.0 || *height <= 0.0 {
                return;
            }
            surface.push_transform(&Transform::from_translate(item.x, item.y));
            draw_path(surface, &rounded(*width, *height, *radius), *look);
            surface.pop();
        }
        Kind::Path { segments, look } => {
            surface.push_transform(&Transform::from_translate(item.x, item.y));
            draw_path(surface, segments, *look);
            surface.pop();
        }
        Kind::Image {
            width,
            height,
            radius,
            frame: [left, top, across, down],
            image,
        } => {
            let Some(size) = Size::from_wh(*across, *down) else {
                return;
            };
            let Some(clip) = outline_path(&rounded(*width, *height, *radius)) else {
                return;
            };
            surface.push_transform(&Transform::from_translate(item.x, item.y));
            let crops = radius.iter().any(|radius| *radius > 0.0)
                || *left < -0.05
                || *top < -0.05
                || left + across > width + 0.05
                || top + down > height + 0.05;
            if crops {
                surface.push_clip_path(&clip, &FillRule::NonZero);
            }
            surface.push_transform(&Transform::from_translate(*left, *top));
            surface.draw_image(image.clone(), size);
            surface.pop();
            if crops {
                surface.pop();
            }
            surface.pop();
        }
        Kind::Fade {
            width,
            height,
            color,
            stops,
        } => {
            let Some(path) = outline_path(&rounded(*width, *height, [0.0; 4])) else {
                return;
            };
            let [red, green, blue] = color.0;
            surface.push_transform(&Transform::from_translate(item.x, item.y));
            surface.set_stroke(None);
            surface.set_fill(Some(Fill {
                paint: LinearGradient {
                    x1: 0.0,
                    y1: 0.0,
                    x2: 0.0,
                    y2: *height,
                    transform: Transform::identity(),
                    spread_method: SpreadMethod::Pad,
                    stops: stops
                        .iter()
                        .map(|(offset, opacity)| Stop {
                            offset: unit(*offset),
                            color: krilla::color::rgb::Color::new(red, green, blue).into(),
                            opacity: unit(*opacity),
                        })
                        .collect(),
                    anti_alias: false,
                }
                .into(),
                opacity: NormalizedF32::ONE,
                rule: FillRule::NonZero,
            }));
            surface.draw_path(&path);
            surface.pop();
        }
        Kind::Svg {
            width,
            height,
            tree,
        } => {
            if let Some(size) = Size::from_wh(*width, *height) {
                surface.push_transform(&Transform::from_translate(item.x, item.y));
                // Only fails for drawings without area.
                let _ = surface.draw_svg(tree, size, SvgSettings::default());
                surface.pop();
            }
        }
        Kind::Link { .. } | Kind::Anchor(_) => {}
    }
}

fn now() -> DateTime {
    let time = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    let mut zone = windows::Win32::System::Time::TIME_ZONE_INFORMATION::default();
    let state = unsafe { windows::Win32::System::Time::GetTimeZoneInformation(&mut zone) };
    let minutes = -(zone.Bias
        + if state == 2 {
            zone.DaylightBias
        } else {
            zone.StandardBias
        });
    DateTime::new(time.wYear)
        .month(time.wMonth as u8)
        .day(time.wDay as u8)
        .hour(time.wHour as u8)
        .minute(time.wMinute as u8)
        .second(time.wSecond as u8)
        .utc_offset_hour((minutes / 60) as i8)
        .utc_offset_minute((minutes % 60).unsigned_abs() as u8)
}

fn nest(entries: &[(u8, String, usize, f32)]) -> Vec<OutlineNode> {
    let mut nodes = Vec::new();
    let mut at = 0;
    while at < entries.len() {
        let (level, text, page, y) = &entries[at];
        let end = entries[at + 1..]
            .iter()
            .position(|(other, ..)| other <= level)
            .map_or(entries.len(), |length| at + 1 + length);
        let mut node = OutlineNode::new(
            text.clone(),
            XyzDestination::new(*page, Point::from_xy(0.0, *y)),
        )
        .with_open(*level < 2);
        for child in nest(&entries[at + 1..end]) {
            node.push_child(child);
        }
        nodes.push(node);
        at = end;
    }
    nodes
}

/// Writes the document. Returns the links that lead nowhere too.
pub(super) fn write(
    pages: Vec<Page>,
    mut tree: Tree,
    about: &About,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let mut document = krilla::Document::new_with(settings(about.standard)?);
    let mut anchors: HashMap<Rc<str>, (usize, f32)> = HashMap::new();
    let mut entries = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        for item in &page.items {
            if let Kind::Anchor(name) = &item.kind {
                anchors.entry(name.clone()).or_insert((index, item.y));
            }
        }
        for (y, outline) in &page.outlines {
            let y = (y - 12.0).max(0.0);
            anchors.entry(outline.anchor.clone()).or_insert((index, y));
            entries.push((outline.level, outline.text.clone(), index, y));
        }
    }
    let mut lost = Vec::new();
    for page in &pages {
        let settings =
            PageSettings::from_wh(page.width, page.height).ok_or("The page size is not valid.")?;
        let mut target = document.start_page_with(settings);
        let mut surface = target.surface();
        let mut at = 0;
        while at < page.items.len() {
            let node = page.items[at].node;
            let end = page.items[at..]
                .iter()
                .position(|item| item.node != node)
                .map_or(page.items.len(), |length| at + length);
            let items = &page.items[at..end];
            at = end;
            let visible = |item: &Item| !matches!(item.kind, Kind::Link { .. } | Kind::Anchor(_));
            if !items.iter().any(visible) {
                continue;
            }
            let tag = match node {
                Some(node) if tree.is_formula(node) => ContentTag::Other,
                Some(_) if items.iter().any(|item| matches!(item.kind, Kind::Text(_))) => {
                    ContentTag::Span(SpanTag::empty())
                }
                Some(_) => ContentTag::Other,
                None => ContentTag::Artifact(Artifact::with_kind(ArtifactType::Other)),
            };
            let identifier = surface.start_tagged(tag);
            for item in items {
                draw(&mut surface, item);
            }
            surface.end_tagged();
            if let Some(node) = node {
                tree.content(node, identifier);
            }
        }
        surface.finish();
        for item in &page.items {
            let Kind::Link {
                width,
                height,
                target: address,
            } = &item.kind
            else {
                continue;
            };
            let destination = if let Some(name) = address.strip_prefix('#') {
                let Some((index, y)) = anchors.get(name) else {
                    if !lost.iter().any(|known| known == name) {
                        lost.push(name.to_owned());
                    }
                    continue;
                };
                Target::Destination(XyzDestination::new(*index, Point::from_xy(0.0, *y)).into())
            } else {
                Target::Action(Action::Link(LinkAction::new(address.to_string())))
            };
            let Some(area) = Rect::from_xywh(item.x, item.y, *width, *height) else {
                continue;
            };
            let annotation = Annotation::new_link(
                LinkAnnotation::new(area, destination),
                Some(address.trim_start_matches('#').to_owned()),
            );
            match item.node {
                Some(node) => {
                    let identifier = target.add_tagged_annotation(annotation);
                    tree.content(node, identifier);
                }
                None => target.add_annotation(annotation),
            }
        }
        target.finish();
    }
    let mut outline = PdfOutline::new();
    for node in nest(&entries) {
        outline.push_child(node);
    }
    document.set_outline(outline);
    let mut metadata = Metadata::new()
        .title(about.title.clone())
        .language(about.lang.clone())
        .creator("KGen View".to_owned())
        .producer(format!("KGen View {}", env!("CARGO_PKG_VERSION")))
        .creation_date(now());
    if !about.authors.is_empty() {
        metadata = metadata.authors(about.authors.clone());
    }
    if !about.description.is_empty() {
        metadata = metadata.description(about.description.clone());
    }
    if !about.keywords.is_empty() {
        metadata = metadata.keywords(about.keywords.clone());
    }
    document.set_metadata(metadata);
    document.set_tag_tree(tree.finish(&about.lang));
    let bytes = document.finish().map_err(|error| match error {
        krilla::error::KrillaError::Validation(errors) => {
            let mut reasons: Vec<_> = errors
                .iter()
                .map(|(error, _)| format!("{error:?}").chars().take(160).collect::<String>())
                .collect();
            reasons.sort();
            reasons.dedup();
            reasons.truncate(6);
            format!(
                "The document does not meet the requested standard: {}.",
                reasons.join("; ")
            )
        }
        error => format!("Could not write the PDF: {error}"),
    })?;
    Ok((bytes, lost))
}

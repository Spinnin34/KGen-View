//! Marks over the text of a page: highlights, lines and colors of the letters. All of them are
//! standard annotations, so other readers show them and the text of the file never changes.
use pdfium_render::prelude::{
    PdfPageAnnotation, PdfPageAnnotationAttachmentPoints, PdfPageHighlightAnnotation,
    PdfPageObjectBlendMode, PdfPagePathObject, PdfPageStrikeoutAnnotation,
    PdfPageUnderlineAnnotation,
};

use super::*;
use crate::pdf::MarkStyle;

/// Author of the marks whose color or kind cannot be known in another way.
const AUTHOR: &str = "KGen View";

fn message(error: PdfiumError) -> String {
    error.to_string()
}

fn mark_color(value: u32) -> PdfColor {
    let [_, red, green, blue] = value.to_be_bytes();
    PdfColor::new(red, green, blue, 255)
}

/// Keeps the color in the annotation: PDFium cannot read it back once it has been drawn.
fn signature(style: MarkStyle, color: u32) -> String {
    let kind = if style == MarkStyle::Text {
        " text"
    } else {
        ""
    };
    format!("{AUTHOR}{kind} #{color:06x}")
}

fn signed_color(annotation: &PdfPageAnnotation<'_>, style: MarkStyle) -> Option<u32> {
    let author = annotation.creator()?;
    let color = u32::from_str_radix(author.get(author.len().checked_sub(6)?..)?, 16).ok()?;
    (author == signature(style, color)).then_some(color)
}

/// The kind of mark of an annotation, if it is one.
fn style_of(annotation: &PdfPageAnnotation<'_>) -> Option<MarkStyle> {
    match annotation.annotation_type() {
        PdfPageAnnotationType::Highlight => Some(MarkStyle::Highlight),
        PdfPageAnnotationType::Underline => Some(MarkStyle::Underline),
        PdfPageAnnotationType::Strikeout => Some(MarkStyle::Strike),
        // Other stamps are pictures and signatures.
        PdfPageAnnotationType::Stamp => {
            signed_color(annotation, MarkStyle::Text).map(|_| MarkStyle::Text)
        }
        _ => None,
    }
}

fn mark_rects(annotation: &PdfPageAnnotation<'_>, space: &PageSpace) -> Vec<PageRect> {
    let mut rects: Vec<_> = annotation
        .attachment_points()
        .iter()
        .map(|quad| display_rect(space, &quad.to_rect()))
        .collect();
    if let Some(stamp) = annotation.as_stamp_annotation() {
        // Each color of the letters below has its own shapes, one for each line.
        for object in stamp.objects().iter() {
            if let Ok(rect) = object.bounds() {
                let rect = display_rect(space, &rect.to_rect());
                if !rects.contains(&rect) {
                    rects.push(rect);
                }
            }
        }
    }
    if rects.is_empty()
        && let Ok(rect) = annotation.bounds()
    {
        rects.push(display_rect(space, &rect));
    }
    rects
}

/// The mark that an annotation shows. `find_mark_colors` completes the highlights.
pub(super) fn read(annotation: &PdfPageAnnotation<'_>, space: &PageSpace) -> Option<PdfMark> {
    let style = style_of(annotation)?;
    let color = signed_color(annotation, style)
        .and_then(|color| style.colors().iter().position(|known| *known == color));
    Some(PdfMark {
        rects: mark_rects(annotation, space),
        style,
        color,
    })
}

/// Finds the color of each highlight in a picture of the page. The library reads it from the
/// annotation as if it was another kind of object, which breaks the memory of PDFium.
pub(super) fn find_mark_colors(page: &PdfPage<'_>, marks: &mut [PdfMark]) {
    let unknown = |mark: &PdfMark| mark.style == MarkStyle::Highlight && mark.color.is_none();
    if !marks.iter().any(unknown) {
        return;
    }
    let points = (page.width().value, page.height().value);
    let size = fitted(points, points);
    let Ok(picture) = render(page, size, (0, 0), size, 0, false) else {
        return;
    };
    let (x, y) = (size.0 as f32 / points.0, size.1 as f32 / points.1);
    for mark in marks.iter_mut().filter(|mark| unknown(mark)) {
        let mut counts = [0_usize; MARK_COLORS.len()];
        for rect in &mark.rects {
            let columns = (rect.left * x).max(0.0) as u32..(rect.right * x).max(0.0) as u32;
            let rows =
                (rect.top * y).max(0.0) as u32..((rect.bottom * y).max(0.0) as u32).min(size.1);
            for row in rows {
                for column in columns.clone().take_while(|column| *column < size.0) {
                    let at = (row as usize * size.0 as usize + column as usize) * 4;
                    let Some(&[blue, green, red]) = picture.bgra.get(at..at + 3) else {
                        break;
                    };
                    for (count, color) in counts.iter_mut().zip(MARK_COLORS) {
                        let [_, r, g, b] = color.to_be_bytes();
                        let far = red.abs_diff(r).max(green.abs_diff(g)).max(blue.abs_diff(b));
                        *count += usize::from(far < 4);
                    }
                }
            }
        }
        mark.color = (0..counts.len())
            .max_by_key(|color| counts[*color])
            .filter(|color| counts[*color] > 0);
    }
}

/// Marks text with a style and a color, or removes the marks that it touches when there is no
/// color. Without a style it removes all of them.
pub(super) fn mark(
    document: &Document,
    start: TextPosition,
    end: TextPosition,
    style: Option<MarkStyle>,
    color: Option<u32>,
) -> Result<(), String> {
    let last_page = end.0.min((document.pages().len().max(1) - 1) as usize);
    for index in start.0..=last_page {
        let mut page = get_page(document, index)?;
        let space = page_space(&page);
        let first = if index == start.0 { start.1 } else { 0 };
        let last = if index == end.0 { end.1 } else { usize::MAX };
        let rects = {
            let text = page.text().map_err(message)?;
            line_rects(
                text.chars()
                    .iter()
                    .take(last.saturating_add(1).min(MAX_PAGE_CHARS))
                    .skip(first)
                    .filter(|char| char.unicode_char().is_some_and(|c| !c.is_whitespace()))
                    .filter_map(|char| char.loose_bounds().ok())
                    .map(|rect| display_rect(&space, &rect)),
            )
        };
        let Some(bounds) = rects.iter().copied().reduce(|a, b| a.union(&b)) else {
            continue;
        };
        // Marking the same text again only changes its color.
        let replaced = |marks: Vec<PageRect>| {
            let touches = |mark: &PageRect| {
                rects
                    .iter()
                    .any(|rect| mark.is_inside(rect, color.is_some()))
            };
            if color.is_some() {
                marks.iter().all(touches)
            } else {
                marks.iter().any(touches)
            }
        };
        for annotation_index in (0..page.annotations().len()).rev() {
            let Ok(annotation) = page.annotations_mut().get(annotation_index) else {
                continue;
            };
            let Some(known) = style_of(&annotation) else {
                continue;
            };
            if style.is_none_or(|style| style == known) && replaced(mark_rects(&annotation, &space))
            {
                page.annotations_mut()
                    .delete_annotation(annotation)
                    .map_err(message)?;
            }
        }
        let (Some(style), Some(color)) = (style, color) else {
            continue;
        };
        if style == MarkStyle::Text {
            paint_letters(document, &mut page, &space, (first, last), color)?;
            continue;
        }
        let annotations = page.annotations_mut();
        match style {
            MarkStyle::Underline => annotations
                .create_underline_annotation()
                .map_err(message)
                .and_then(|mark| place(mark, &space, &bounds, &rects, style, color)),
            MarkStyle::Strike => annotations
                .create_strikeout_annotation()
                .map_err(message)
                .and_then(|mark| place(mark, &space, &bounds, &rects, style, color)),
            _ => annotations
                .create_highlight_annotation()
                .map_err(message)
                .and_then(|mark| place(mark, &space, &bounds, &rects, style, color)),
        }?;
    }
    Ok(())
}

/// Annotations with a box for each line of text.
trait Quads<'a> {
    fn quads(&mut self) -> &mut PdfPageAnnotationAttachmentPoints<'a>;
}

macro_rules! quads {
    ($($name:ident),*) => {$(
        impl<'a> Quads<'a> for $name<'a> {
            fn quads(&mut self) -> &mut PdfPageAnnotationAttachmentPoints<'a> {
                self.attachment_points_mut()
            }
        }
    )*};
}
quads!(
    PdfPageHighlightAnnotation,
    PdfPageUnderlineAnnotation,
    PdfPageStrikeoutAnnotation
);

/// Gives a new annotation its color and its lines.
fn place<'a>(
    mut annotation: impl PdfPageAnnotationCommon + Quads<'a>,
    space: &PageSpace,
    bounds: &PageRect,
    rects: &[PageRect],
    style: MarkStyle,
    color: u32,
) -> Result<(), String> {
    annotation
        .set_stroke_color(mark_color(color))
        .map_err(message)?;
    annotation
        .set_creator(&signature(style, color))
        .map_err(message)?;
    let (left, bottom, right, top) = space.user_rect(bounds);
    annotation
        .set_bounds(PdfRect::new_from_values(bottom, left, top, right))
        .map_err(message)?;
    for rect in rects {
        // Some space between the lines.
        let trim = (rect.bottom - rect.top) * 0.06;
        let rect = PageRect::new(rect.left, rect.top + trim, rect.right, rect.bottom - trim);
        let (left, bottom, right, top) = space.user_rect(&rect);
        let points = [left, top, right, top, left, bottom, right, bottom].map(PdfPoints::new);
        let [x1, y1, x2, y2, x3, y3, x4, y4] = points;
        annotation
            .quads()
            .create_attachment_point_at_end(PdfQuadPoints::new(x1, y1, x2, y2, x3, y3, x4, y4))
            .map_err(message)?;
    }
    let _ = annotation.set_is_printed(true);
    Ok(())
}

/// One flat color over the text, with the way it mixes with what is below.
type Layer = (PdfPageObjectBlendMode, [f32; 3]);

/// Letters lighter than this are over a dark background.
const LIGHT: f32 = 0.85;

fn luminosity([red, green, blue]: [f32; 3]) -> f32 {
    red * 0.3 + green * 0.59 + blue * 0.11
}

pub(super) fn is_light(color: &PdfColor) -> bool {
    luminosity([color.red(), color.green(), color.blue()].map(|value| f32::from(value) / 255.0))
        > LIGHT
}

/// Colors that turn letters from one color into another and leave white paper as it is, also in the
/// soft edges of the letters.
fn layers(from: [f32; 3], to: [f32; 3]) -> Vec<Layer> {
    let gray = luminosity(from);
    if gray > LIGHT {
        // Light letters are over a dark background, which has to stay dark.
        return vec![(PdfPageObjectBlendMode::Darken, to)];
    }
    let mut layers = Vec::new();
    let mut base = from;
    // A channel that is already full in the letters is the same as in the paper: without their
    // color, both are different again.
    if (0..3).any(|at| from[at] > 0.85 && to[at] < from[at] - 0.02) {
        layers.push((PdfPageObjectBlendMode::HSLSaturation, [0.5; 3]));
        base = [gray; 3];
    }
    // How much farther from white each channel has to go.
    let ratio: [f32; 3] =
        std::array::from_fn(|at| (1.0 - to[at]) / (1.0 - base[at]).max(1.0 / 255.0));
    if ratio.iter().any(|ratio| *ratio > 1.004) {
        layers.push((
            PdfPageObjectBlendMode::ColorBurn,
            ratio.map(|ratio| 1.0 / ratio.max(1.0)),
        ));
    }
    if ratio.iter().any(|ratio| *ratio < 0.996) {
        layers.push((
            PdfPageObjectBlendMode::Screen,
            ratio.map(|ratio| 1.0 - ratio.min(1.0)),
        ));
    }
    layers
}

fn channels(color: u32) -> [f32; 3] {
    let [_, red, green, blue] = color.to_be_bytes();
    [red, green, blue].map(|value| f32::from(value) / 255.0)
}

/// Leaves no part of the page under two rectangles, where the colors would count twice.
fn separate(places: &mut Vec<(u32, PageRect)>) {
    let mut at = 0;
    while at < places.len() {
        let (before, rest) = places.split_at_mut(at);
        let rect = &mut rest[0].1;
        for (_, other) in before {
            if !rect.overlaps(other) {
                continue;
            }
            let across = rect.right.min(other.right) - rect.left.max(other.left);
            let down = rect.bottom.min(other.bottom) - rect.top.max(other.top);
            if down <= across {
                if rect.top + rect.bottom >= other.top + other.bottom {
                    rect.top = other.bottom;
                } else {
                    rect.bottom = other.top;
                }
            } else if rect.left + rect.right >= other.left + other.right {
                rect.left = other.right;
            } else {
                rect.right = other.left;
            }
        }
        if rect.right - rect.left > 0.05 && rect.bottom - rect.top > 0.05 {
            at += 1;
        } else {
            places.remove(at);
        }
    }
}

/// The colors of the letters of a page and where they are.
fn letters(
    page: &PdfPage<'_>,
    space: &PageSpace,
    (first, last): (usize, usize),
) -> Result<Vec<(u32, PageRect)>, String> {
    // Letters that already have another color.
    let painted: Vec<_> = page
        .annotations()
        .iter()
        .filter_map(|annotation| {
            let color = signed_color(&annotation, MarkStyle::Text)?;
            Some((color, mark_rects(&annotation, space)))
        })
        .collect();
    let text = page.text().map_err(message)?;
    let mut runs: Vec<(u32, Vec<PageRect>)> = Vec::new();
    for char in text
        .chars()
        .iter()
        .take(last.saturating_add(1).min(MAX_PAGE_CHARS))
        .skip(first)
        .filter(|char| char.unicode_char().is_some_and(|c| !c.is_whitespace()))
    {
        // The ink and not the whole line: two close lines share part of their boxes.
        let Ok(rect) = char.tight_bounds() else {
            continue;
        };
        let rect = display_rect(space, &rect);
        let middle = (
            (rect.left + rect.right) / 2.0,
            (rect.top + rect.bottom) / 2.0,
        );
        let color = painted
            .iter()
            .rev()
            .find(|(_, rects)| rects.iter().any(|rect| rect.contains(middle.0, middle.1)))
            .map(|(color, _)| *color)
            .or_else(|| {
                let color = char.fill_color().ok()?;
                Some(u32::from_be_bytes([
                    0,
                    color.red(),
                    color.green(),
                    color.blue(),
                ]))
            })
            .unwrap_or(0);
        match runs.last_mut() {
            Some(run) if run.0 == color => run.1.push(rect),
            _ => runs.push((color, vec![rect])),
        }
    }
    // The soft edges of the letters go a bit farther than their outline.
    const EDGE: f32 = 0.6;
    let mut places = Vec::new();
    for (color, rects) in runs {
        places.extend(line_rects(rects).into_iter().map(|rect| {
            let rect = PageRect::new(
                rect.left - EDGE,
                rect.top - EDGE,
                rect.right + EDGE,
                rect.bottom + EDGE,
            );
            (color, rect)
        }));
    }
    separate(&mut places);
    Ok(places)
}

fn paint_letters(
    document: &Document,
    page: &mut PdfPage<'_>,
    space: &PageSpace,
    range: (usize, usize),
    color: u32,
) -> Result<(), String> {
    let places = letters(page, space, range)?;
    let Some(bounds) = places
        .iter()
        .map(|(_, rect)| *rect)
        .reduce(|a, b| a.union(&b))
    else {
        return Ok(());
    };
    let mut stamp = page
        .annotations_mut()
        .create_stamp_annotation()
        .map_err(message)?;
    stamp
        .set_creator(&signature(MarkStyle::Text, color))
        .map_err(message)?;
    let (left, bottom, right, top) = space.user_rect(&bounds);
    stamp
        .set_bounds(PdfRect::new_from_values(bottom, left, top, right))
        .map_err(message)?;
    for (from, rect) in &places {
        let mut layers = layers(channels(*from), channels(color));
        if layers.is_empty() {
            // The letters have this color: an empty layer still remembers them.
            layers.push((PdfPageObjectBlendMode::Screen, [0.0; 3]));
        }
        for (blend, fill) in layers {
            let [red, green, blue] = fill.map(|value| (value * 255.0).round() as u8);
            let (left, bottom, right, top) = space.user_rect(rect);
            let mut path = PdfPagePathObject::new_rect(
                document,
                PdfRect::new_from_values(bottom, left, top, right),
                None,
                None,
                Some(PdfColor::new(red, green, blue, 255)),
            )
            .map_err(message)?;
            path.set_blend_mode(blend).map_err(message)?;
            stamp.objects_mut().add_path_object(path).map_err(message)?;
        }
    }
    let _ = stamp.set_is_printed(true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The formulas of the PDF standard.
    fn mix(layers: &[Layer], mut below: [f32; 3]) -> [f32; 3] {
        for (blend, color) in layers {
            let gray = luminosity(below);
            below = std::array::from_fn(|at| match blend {
                PdfPageObjectBlendMode::Darken => below[at].min(color[at]),
                PdfPageObjectBlendMode::Screen => 1.0 - (1.0 - below[at]) * (1.0 - color[at]),
                PdfPageObjectBlendMode::ColorBurn => 1.0 - ((1.0 - below[at]) / color[at]).min(1.0),
                _ => gray,
            });
        }
        below
    }

    #[test]
    fn letters_of_any_color_take_the_new_one_and_the_paper_stays_white() {
        let colors = [0x000000, 0x23272f, 0xd92d20, 0x1d5fd1, 0x808080, 0xff0000];
        for from in colors {
            for to in [0xd92d20, 0x1d5fd1, 0x15803d, 0x000000, 0xffd400] {
                let layers = layers(channels(from), channels(to));
                let letter = mix(&layers, channels(from));
                for (seen, wanted) in letter.into_iter().zip(channels(to)) {
                    assert!((seen - wanted).abs() < 0.01, "{from:06x} {to:06x}");
                }
                let paper = mix(&layers, [1.0; 3]);
                assert!(paper.iter().all(|value| *value > 0.995), "{to:06x}");
            }
        }
        // White letters over black.
        let layers = layers([1.0; 3], channels(0xd92d20));
        assert_eq!(mix(&layers, [0.0; 3]), [0.0; 3]);
        assert_eq!(mix(&layers, [1.0; 3]), channels(0xd92d20));
    }

    #[test]
    fn no_part_of_the_page_is_painted_twice() {
        let mut places = vec![
            (0, PageRect::new(0.0, 0.0, 100.0, 11.0)),
            (0, PageRect::new(0.0, 10.0, 100.0, 21.0)),
            (1, PageRect::new(99.0, 0.0, 140.0, 11.0)),
            (1, PageRect::new(10.0, 2.0, 20.0, 8.0)),
        ];
        separate(&mut places);
        assert_eq!(places.len(), 3);
        for (at, (_, rect)) in places.iter().enumerate() {
            assert!(places[..at].iter().all(|(_, other)| !rect.overlaps(other)));
        }
    }
}

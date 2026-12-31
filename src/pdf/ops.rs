//! PDF operations that need no window. Each one opens its own copy of the file, so they work next
//! to the reader.
use std::path::{Path, PathBuf};

use pdfium_render::prelude::{
    PdfPageContentRegenerationStrategy, PdfPageImageObject, PdfPageObjectsCommon, PdfPageTextObject,
};

use super::*;
use crate::pdf::{MarkStyle, PageDetails as Details, Pixels};

pub(crate) struct Pdf {
    document: Document,
    pub info: PdfOpenInfo,
    password: Option<String>,
}

/// Text drawn over the pages.
pub(crate) struct Stamp {
    pub text: String,
    pub size: f32,
    pub color: [u8; 3],
    /// From 0, invisible, to 1.
    pub opacity: f32,
    /// Degrees, against the clock.
    pub angle: f32,
    pub place: Place,
    pub margin: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Place {
    Center,
    /// Horizontal and vertical: -1 is left or bottom, 0 center and 1 right or top.
    Edge(i8, i8),
    /// Left and top edges, from the top left corner of the page.
    At(f32, f32),
}

pub(crate) enum OpenError {
    Password,
    Other(String),
}

fn text(error: PdfiumError) -> String {
    error.to_string()
}

impl Pdf {
    pub fn open(path: &Path, password: Option<&str>) -> Result<Self, OpenError> {
        let (document, info) = open_document(path, password).map_err(|(error, needs)| {
            if needs {
                OpenError::Password
            } else {
                OpenError::Other(error)
            }
        })?;
        Ok(Self {
            document,
            info,
            password: password.map(str::to_owned),
        })
    }

    pub fn page_count(&self) -> usize {
        self.document.pages().len() as usize
    }

    /// Clean text of a page.
    pub fn text(&self, page: usize) -> Result<String, String> {
        document_text(&self.document, (page, 0), (page, usize::MAX), || true)
    }

    pub fn details(&self, page: usize) -> Result<Details, String> {
        page_details(&self.document, page)
    }

    pub fn matches(&self, page: usize, query: &str) -> Result<Vec<PdfMatch>, String> {
        let needle = Needle::new(query).ok_or("The text to search is empty.")?;
        page_matches(&self.document, page, &needle)
    }

    /// `side` limits the longest side in pixels.
    pub fn render(&self, page: usize, dpi: f32, side: Option<u32>) -> Result<Pixels, String> {
        let page = get_page(&self.document, page)?;
        render_at(&page, dpi, side)
    }

    /// Marks the parts of a page where a text appears.
    pub fn mark(
        &self,
        page: usize,
        query: &str,
        style: MarkStyle,
        color: u32,
    ) -> Result<usize, String> {
        let needle = Needle::new(query).ok_or("The text to search is empty.")?;
        let found = needle.find(&page_chars(&self.document, page)?);
        for (first, last) in &found {
            marks::mark(
                &self.document,
                (page, *first),
                (page, *last),
                Some(style),
                Some(color),
            )?;
        }
        Ok(found.len())
    }

    /// Changes the color of the text itself, all but the light one or only the one with a color
    /// close to `from`. Returns how many pieces changed and how many the file keeps out of reach, inside
    /// shared drawings.
    pub fn recolor(
        &self,
        page: usize,
        from: Option<[u8; 3]>,
        [red, green, blue]: [u8; 3],
    ) -> Result<(usize, usize), String> {
        let mut page = get_page(&self.document, page)?;
        // Writing the page again after each piece would take minutes in a long one.
        page.set_content_regeneration_strategy(PdfPageContentRegenerationStrategy::Manual);
        let (mut changed, mut hidden) = (0, 0);
        for mut object in page.objects().iter().take(MAX_PAGE_ITEMS) {
            if let Some(form) = object.as_x_object_form_object() {
                hidden += form
                    .iter()
                    .filter(|part| part.object_type() == PdfPageObjectType::Text)
                    .count();
            }
            let Some(object) = object.as_text_object_mut() else {
                continue;
            };
            let now = object.fill_color().map_err(text)?;
            let far = |a: u8, b: u8| a.abs_diff(b) > 12;
            let kept = match from {
                Some([red, green, blue]) => {
                    far(now.red(), red) || far(now.green(), green) || far(now.blue(), blue)
                }
                // Over a dark background the new color could be impossible to read.
                None => marks::is_light(&now),
            };
            if kept {
                continue;
            }
            object
                .set_fill_color(PdfColor::new(red, green, blue, now.alpha()))
                .map_err(text)?;
            changed += 1;
        }
        if changed > 0 {
            page.regenerate_content().map_err(text)?;
        }
        Ok((changed, hidden))
    }

    /// Draws a picture over a page: a logo, a stamp or a signature.
    pub fn add_image(
        &self,
        page: usize,
        image: &image::DynamicImage,
        width: f32,
        place: Place,
        margin: f32,
    ) -> Result<(), String> {
        let mut page = get_page(&self.document, page)?;
        let space = page_space(&page);
        let height = width * image.height() as f32 / image.width().max(1) as f32;
        let mut object = PdfPageImageObject::new_with_size(
            &self.document,
            image,
            PdfPoints::new(width),
            PdfPoints::new(height),
        )
        .map_err(text)?;
        object
            .translate(PdfPoints::new(-width / 2.0), PdfPoints::new(-height / 2.0))
            .map_err(text)?;
        object
            .rotate_counter_clockwise_degrees(f32::from(space.quarters % 4) * 90.0)
            .map_err(text)?;
        let (x, y) = place_center(&space, place, margin, (width, height));
        object.translate(x, y).map_err(text)?;
        page.objects_mut().add_image_object(object).map_err(text)?;
        Ok(())
    }

    pub fn edit_field(
        &mut self,
        page: usize,
        annotation: usize,
        edit: &FieldEdit,
    ) -> Result<(), String> {
        self.document = edit_field(
            &self.document,
            self.password.as_deref(),
            page,
            annotation,
            edit,
        )?;
        Ok(())
    }

    /// Turns a page to the right, in quarters.
    pub fn rotate(&self, page: usize, quarters: u16) -> Result<(), String> {
        let mut page = get_page(&self.document, page)?;
        let now = page_space(&page).quarters;
        page.set_rotation(rotation(now + quarters));
        Ok(())
    }

    pub fn stamp(&mut self, page: usize, stamp: &Stamp) -> Result<(), String> {
        let font = self.document.fonts_mut().helvetica_bold();
        let mut page = get_page(&self.document, page)?;
        let space = page_space(&page);
        let mut object = PdfPageTextObject::new(
            &self.document,
            &stamp.text,
            font,
            PdfPoints::new(stamp.size),
        )
        .map_err(text)?;
        let [red, green, blue] = stamp.color;
        let alpha = (stamp.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        object
            .set_fill_color(PdfColor::new(red, green, blue, alpha))
            .map_err(text)?;
        let bounds = object.bounds().map_err(text)?.to_rect();
        let (width, height) = (bounds.width().value, bounds.height().value);
        // The text is centered in the origin, turned, and then taken to its place.
        object
            .translate(
                PdfPoints::new(-bounds.left().value - width / 2.0),
                PdfPoints::new(-bounds.bottom().value - height / 2.0),
            )
            .map_err(text)?;
        let turn = stamp.angle + f32::from(space.quarters % 4) * 90.0;
        object
            .rotate_counter_clockwise_degrees(turn)
            .map_err(text)?;
        let (x, y) = place_center(&space, stamp.place, stamp.margin, (width, height));
        object.translate(x, y).map_err(text)?;
        page.objects_mut().add_text_object(object).map_err(text)?;
        Ok(())
    }

    /// Pictures of a page, with their real size.
    pub fn images(&self, page: usize) -> Result<Vec<image::DynamicImage>, String> {
        let page = get_page(&self.document, page)?;
        let mut images = Vec::new();
        for object in page.objects().iter().take(MAX_PAGE_ITEMS) {
            if let Some(object) = object.as_image_object()
                && let Ok(image) = object.get_raw_image()
            {
                images.push(image);
            }
        }
        Ok(images)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        write_safely(path, |file| save_to(&self.document, file))
    }

    /// Whether some page can be written over: a copy would lose the outline and the fields.
    pub fn is_whole(&self, pages: &[usize]) -> bool {
        pages.len() == self.page_count() && pages.iter().enumerate().all(|(at, page)| at == *page)
    }
}

/// Middle of something with the given size, in the coordinates of the page.
fn place_center(
    space: &PageSpace,
    place: Place,
    margin: f32,
    (width, height): (f32, f32),
) -> (PdfPoints, PdfPoints) {
    let shown = if space.quarters % 2 == 1 {
        (space.size.1, space.size.0)
    } else {
        space.size
    };
    let at = |side: i8, room: f32, size: f32| match side {
        -1 => margin + size / 2.0,
        1 => room - margin - size / 2.0,
        _ => room / 2.0,
    };
    let (x, y) = match place {
        Place::Center => (shown.0 / 2.0, shown.1 / 2.0),
        Place::Edge(across, up) => (at(across, shown.0, width), at(-up, shown.1, height)),
        Place::At(left, top) => (left + width / 2.0, top + height / 2.0),
    };
    let (left, bottom, right, top) = space.user_rect(&PageRect::new(x, y, x, y));
    (
        PdfPoints::new((left + right) / 2.0),
        PdfPoints::new((bottom + top) / 2.0),
    )
}

/// A new document with pages of others, in the given order.
pub(crate) fn assemble(parts: &[(&Pdf, Vec<usize>)], path: &Path) -> Result<usize, String> {
    let mut result = engine()?.create_new_pdf().map_err(text)?;
    for (source, pages) in parts {
        if pages.is_empty() {
            continue;
        }
        let list: Vec<_> = pages.iter().map(|page| (page + 1).to_string()).collect();
        let end = result.pages().len();
        result
            .pages_mut()
            .copy_pages_from_document(&source.document, &list.join(","), end)
            .map_err(text)?;
    }
    let count = result.pages().len() as usize;
    if count == 0 {
        return Err("There are no pages to save.".into());
    }
    write_safely(path, |file| save_to(&result, file))?;
    Ok(count)
}

fn render_at(page: &PdfPage<'_>, dpi: f32, side: Option<u32>) -> Result<Pixels, String> {
    let shown = (page.width().value, page.height().value);
    let mut scale = dpi / 72.0;
    if let Some(side) = side {
        scale = scale.min(side as f32 / shown.0.max(shown.1));
    }
    let size = fitted(shown, (shown.0 * scale, shown.1 * scale));
    render(page, size, (0, 0), size, 0, false)
}

/// Pictures of a document that is not in a file yet.
pub(crate) fn preview(bytes: &[u8], pages: &[usize], side: u32) -> Result<Vec<Pixels>, String> {
    let document = engine()?
        .load_pdf_from_byte_vec(bytes.to_vec(), None)
        .map_err(text)?;
    pages
        .iter()
        .map(|page| render_at(&get_page(&document, *page)?, 200.0, Some(side)))
        .collect()
}

/// Writes in a temporary file first, so a failure never leaves half a document.
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> Result<(), String> {
    write_safely(path, |file| {
        std::io::Write::write_all(file, bytes).map_err(|error| error.to_string())
    })
}

/// Saves a page as a picture.
pub(crate) fn write_page_png(pixels: Pixels, path: &Path) -> Result<PathBuf, String> {
    write_png(pixels, path)?;
    Ok(path.to_path_buf())
}

#[cfg(test)]
pub(crate) fn test_text(bytes: &[u8]) -> Option<Vec<String>> {
    let document = engine()
        .ok()?
        .load_pdf_from_byte_vec(bytes.to_vec(), None)
        .unwrap();
    Some(
        (0..document.pages().len() as usize)
            .map(|page| document_text(&document, (page, 0), (page, usize::MAX), || true).unwrap())
            .collect(),
    )
}

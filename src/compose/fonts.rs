//! Fonts installed in Windows, with a fallback for every script. Faces stay loaded for the life of
//! the process: a document uses few of them and the server creates many documents.
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard},
};

use krilla::text::{Font, GlyphId, KrillaGlyph};
use resvg::usvg::fontdb::{Database, Family, ID, Query, Stretch, Style, Weight};
use rustybuzz::{
    UnicodeBuffer,
    ttf_parser::{self, GlyphId as GlyphIndex, OutlineBuilder, Tag},
};

use super::draw::Segment;

/// Families that complete the alphabet of the chosen font, in order.
const FALLBACK: [&str; 12] = [
    "Segoe UI",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
    "Cambria Math",
    "Microsoft YaHei",
    "Yu Gothic",
    "MS Gothic",
    "Malgun Gothic",
    "Nirmala UI",
    "Leelawadee UI",
    "Ebrima",
    "Arial",
];

pub(super) struct Face {
    pub font: Font,
    pub name: String,
    /// Relative to the font size. The descent is positive.
    pub ascent: f32,
    pub descent: f32,
    pub cap_height: f32,
    shaper: rustybuzz::Face<'static>,
}

struct Library {
    db: Database,
    /// Files that a document brought.
    files: Vec<PathBuf>,
    /// A variable font gives a face for each weight and use.
    faces: HashMap<(ID, u16, bool), &'static Face>,
}

static LIBRARY: LazyLock<Mutex<Library>> = LazyLock::new(|| {
    let mut db = Database::new();
    db.load_system_fonts();
    Mutex::new(Library {
        db,
        files: Vec::new(),
        faces: HashMap::new(),
    })
});

fn library() -> MutexGuard<'static, Library> {
    LIBRARY.lock().unwrap_or_else(|error| error.into_inner())
}

/// Copy for the text inside SVG drawings.
pub(super) fn database() -> Database {
    library().db.clone()
}

pub(super) fn add_file(path: &Path) -> Result<(), String> {
    let mut library = library();
    if library.files.iter().any(|known| known == path) {
        return Ok(());
    }
    library
        .db
        .load_font_file(path)
        .map_err(|error| format!("Could not load the font {}: {error}", path.display()))?;
    library.files.push(path.to_path_buf());
    Ok(())
}

pub(super) fn families() -> Vec<String> {
    let library = library();
    let mut names: Vec<_> = library
        .db
        .faces()
        .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
        .collect();
    names.sort();
    names.dedup();
    names
}

pub(super) fn is_installed(family: &str) -> bool {
    library().db.faces().any(|face| {
        face.families
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case(family))
    })
}

impl Library {
    fn load(&mut self, id: ID, weight: u16, display: bool) -> Option<&'static Face> {
        let axes = self
            .db
            .with_face_data(id, |data, index| axes(data, index, weight, display))?;
        let key = if axes.is_empty() {
            (id, 0, false)
        } else {
            (id, weight, display)
        };
        if let Some(face) = self.faces.get(&key) {
            return Some(face);
        }
        let (data, index) = self
            .db
            .with_face_data(id, |data, index| (data.to_vec(), index))?;
        let name = self.db.face(id)?.families.first()?.0.clone();
        // The number of installed fonts limits this memory.
        let data: &'static [u8] = Box::leak(data.into_boxed_slice());
        let mut shaper = rustybuzz::Face::from_slice(data, index)?;
        shaper.set_variations(
            &axes
                .iter()
                .map(|(tag, value)| rustybuzz::Variation {
                    tag: Tag::from_bytes(tag),
                    value: *value,
                })
                .collect::<Vec<_>>(),
        );
        let place: Vec<_> = axes
            .iter()
            .map(|(tag, value)| (krilla::text::Tag::new(tag), *value))
            .collect();
        let font = Font::new_variable(krilla::Data::from(data.to_vec()), index, &place)?;
        let units = shaper.units_per_em() as f32;
        let face: &'static Face = Box::leak(Box::new(Face {
            font,
            name,
            ascent: f32::from(shaper.ascender()) / units,
            descent: -f32::from(shaper.descender()) / units,
            cap_height: shaper
                .capital_height()
                .filter(|height| *height > 0)
                .map_or(0.7, |height| f32::from(height) / units),
            shaper,
        }));
        self.faces.insert(key, face);
        Some(face)
    }

    fn query(
        &mut self,
        family: &str,
        weight: u16,
        italic: bool,
        display: bool,
    ) -> Option<&'static Face> {
        let id = self.db.query(&Query {
            families: &[Family::Name(family)],
            weight: Weight(weight),
            stretch: Stretch::Normal,
            style: if italic { Style::Italic } else { Style::Normal },
        })?;
        if italic && self.db.face(id)?.style == Style::Normal {
            return None;
        }
        self.load(id, weight, display)
    }
}

/// Values for the axes of a variable font. Titles use the cut drawn for large sizes.
fn axes(data: &[u8], index: u32, weight: u16, display: bool) -> Vec<([u8; 4], f32)> {
    let Ok(face) = ttf_parser::Face::parse(data, index) else {
        return Vec::new();
    };
    face.variation_axes()
        .into_iter()
        .filter_map(|axis| {
            let wanted = match &axis.tag.to_bytes() {
                b"wght" => f32::from(weight),
                b"opsz" if display => axis.max_value,
                b"opsz" => 10.5,
                _ => return None,
            };
            Some((
                axis.tag.to_bytes(),
                wanted.clamp(axis.min_value, axis.max_value),
            ))
        })
        .collect()
}

/// The first family of the list that is installed.
pub(super) fn face(
    families: &[String],
    weight: u16,
    italic: bool,
    display: bool,
) -> Result<&'static Face, String> {
    let mut library = library();
    let mut find = |italic| {
        families
            .iter()
            .map(String::as_str)
            .chain(FALLBACK)
            .find_map(|family| library.query(family, weight, italic, display))
    };
    // Some families have no italics: those of the next one are better than none.
    find(italic)
        .or_else(|| find(false))
        .ok_or_else(|| "Windows has no usable fonts for the document.".to_owned())
}

/// Collects the outline of a glyph, relative to the font size and with `y` upwards.
struct Pen<F> {
    units: f32,
    at: (f32, f32),
    emit: F,
}

impl<F: FnMut(Segment)> OutlineBuilder for Pen<F> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = (x / self.units, y / self.units);
        (self.emit)(Segment::Move(self.at.0, self.at.1));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.at = (x / self.units, y / self.units);
        (self.emit)(Segment::Line(self.at.0, self.at.1));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (cx, cy, x, y) = (
            cx / self.units,
            cy / self.units,
            x / self.units,
            y / self.units,
        );
        let toward = |from: f32, control: f32| from + (control - from) * 2.0 / 3.0;
        (self.emit)(Segment::Curve(
            toward(self.at.0, cx),
            toward(self.at.1, cy),
            toward(x, cx),
            toward(y, cy),
            x,
            y,
        ));
        self.at = (x, y);
    }
    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.at = (x / self.units, y / self.units);
        (self.emit)(Segment::Curve(
            ax / self.units,
            ay / self.units,
            bx / self.units,
            by / self.units,
            self.at.0,
            self.at.1,
        ));
    }
    fn close(&mut self) {
        (self.emit)(Segment::Close);
    }
}

pub(super) fn turned(segment: Segment, turn: impl Fn(f32, f32) -> (f32, f32)) -> Segment {
    match segment {
        Segment::Move(x, y) => {
            let (x, y) = turn(x, y);
            Segment::Move(x, y)
        }
        Segment::Line(x, y) => {
            let (x, y) = turn(x, y);
            Segment::Line(x, y)
        }
        Segment::Curve(ax, ay, bx, by, x, y) => {
            let ((ax, ay), (bx, by), (x, y)) = (turn(ax, ay), turn(bx, by), turn(x, y));
            Segment::Curve(ax, ay, bx, by, x, y)
        }
        Segment::Close => Segment::Close,
    }
}

impl Face {
    pub fn outline(&self, glyph: u16, emit: impl FnMut(Segment)) {
        let mut pen = Pen {
            units: self.shaper.units_per_em() as f32,
            at: (0.0, 0.0),
            emit,
        };
        self.shaper.outline_glyph(GlyphIndex(glyph), &mut pen);
    }

    /// Real height above and below the baseline, relative to the font size.
    pub fn extent(&self, text: &str) -> (f32, f32) {
        let units = self.shaper.units_per_em() as f32;
        text.chars()
            .filter_map(|value| self.shaper.glyph_index(value))
            .filter_map(|glyph| self.shaper.glyph_bounding_box(glyph))
            .fold((0.0, 0.0), |(above, below), area| {
                (
                    f32::max(above, f32::from(area.y_max) / units),
                    f32::max(below, -f32::from(area.y_min) / units),
                )
            })
    }

    pub fn covers(&self, value: char) -> bool {
        self.shaper.glyph_index(value).is_some()
    }

    /// Glyphs for a text of one direction. Every measure is relative to the font size.
    pub fn shape(&self, text: &str) -> (Vec<KrillaGlyph>, f32) {
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let output = rustybuzz::shape(&self.shaper, &[], buffer);
        let units = self.shaper.units_per_em() as f32;
        let infos = output.glyph_infos();
        let mut starts: Vec<usize> = infos.iter().map(|info| info.cluster as usize).collect();
        starts.sort_unstable();
        starts.dedup();
        let mut width = 0.0;
        let glyphs = infos
            .iter()
            .zip(output.glyph_positions())
            .map(|(info, position)| {
                let start = info.cluster as usize;
                let next = starts.partition_point(|other| *other <= start);
                let end = starts.get(next).copied().unwrap_or(text.len());
                let advance = position.x_advance as f32 / units;
                width += advance;
                KrillaGlyph::new(
                    GlyphId::new(info.glyph_id),
                    advance,
                    position.x_offset as f32 / units,
                    position.y_offset as f32 / units,
                    position.y_advance as f32 / units,
                    start..end,
                    None,
                )
            })
            .collect();
        (glyphs, width)
    }
}

/// Characters that only change the ones around them.
fn is_invisible(value: char) -> bool {
    matches!(value, '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{fe00}'..='\u{fe0f}' | '\u{ad}')
}

/// Splits a text where the font has to change. The characters without any font go to `missing`.
pub(super) fn split_by_face(
    text: &str,
    main: &'static Face,
    weight: u16,
    italic: bool,
    missing: &mut Vec<char>,
) -> Vec<(&'static Face, String)> {
    let mut parts: Vec<(&'static Face, String)> = Vec::new();
    for value in text.chars() {
        let current = parts.last().map(|(face, _)| *face);
        let face = if is_invisible(value) {
            current.unwrap_or(main)
        } else if main.covers(value) {
            main
        } else if let Some(face) = current.filter(|face| face.covers(value)) {
            face
        } else {
            let mut library = library();
            FALLBACK
                .iter()
                .filter_map(|family| {
                    library
                        .query(family, weight, italic, false)
                        .or_else(|| library.query(family, weight, false, false))
                })
                .find(|face| face.covers(value))
                .unwrap_or_else(|| {
                    if !missing.contains(&value) {
                        missing.push(value);
                    }
                    main
                })
        };
        match parts.last_mut() {
            Some((last, part)) if std::ptr::eq(*last, face) => part.push(value),
            _ => parts.push((face, value.to_string())),
        }
    }
    parts
}

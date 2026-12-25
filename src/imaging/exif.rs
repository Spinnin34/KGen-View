//! EXIF block reader. WIC exposes only some of these fields and not for every
//! container, so the block is located and parsed here with strict bounds.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

/// Larger blocks only appear in damaged or hostile files.
const MAX_BLOCK: usize = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 512;
const SCAN_BYTES: u64 = 512 * 1024;

const TAG_EXIF: u16 = 0x8769;
const TAG_GPS: u16 = 0x8825;

/// Raw TIFF structure that holds the EXIF directories.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExifBlock(Vec<u8>);

/// Values ready to be shown. Empty fields are absent from the file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExifSummary {
    pub camera: String,
    pub lens: String,
    pub iso: String,
    pub exposure: String,
    pub aperture: String,
    pub focal_length: String,
    pub bias: String,
    pub flash: Option<bool>,
    pub captured: String,
    pub software: String,
    pub altitude: String,
    /// Latitude and longitude in signed degrees.
    pub position: Option<(f64, f64)>,
}

impl ExifSummary {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    tag: u16,
    kind: u16,
    count: u32,
    /// Position of the value inside the block.
    value: usize,
}

impl ExifBlock {
    /// Reads only headers. Returns `None` when the file has no EXIF data.
    pub fn read(path: &Path) -> Option<Self> {
        let mut file = File::open(path).ok()?;
        let mut head = [0u8; 12];
        file.read_exact(&mut head).ok()?;
        file.seek(SeekFrom::Start(0)).ok()?;
        let block = if head.starts_with(&[0xff, 0xd8]) {
            jpeg_block(&mut file, 0)
        } else if head.starts_with(b"FUJIFILM") {
            // A Fujifilm photo keeps its data inside its JPEG.
            let mut at = [0; 4];
            file.seek(SeekFrom::Start(84)).ok()?;
            file.read_exact(&mut at).ok()?;
            jpeg_block(&mut file, u64::from(u32::from_be_bytes(at)))
        } else if matches!(&head[..4], b"IIRO" | b"IIRS" | b"MMOR" | b"IIU\0") {
            // Olympus and Panasonic only change the signature of the TIFF.
            tiff_block(&mut file).map(|mut data| {
                let normal = if data[0] == b'I' { b"II*\0" } else { b"MM\0*" };
                data[..4].copy_from_slice(normal);
                data
            })
        } else if head.starts_with(b"\x89PNG\r\n\x1a\n") {
            chunk_block(&mut file, 8, true)
        } else if head.starts_with(b"RIFF") && &head[8..12] == b"WEBP" {
            chunk_block(&mut file, 12, false)
        } else if is_tiff(&head) {
            // The directories of a TIFF may sit after the pixels.
            tiff_block(&mut file)
        } else if &head[4..8] == b"ftyp" || &head[4..8] == b"JXL " {
            scan_block(&mut file)
        } else {
            None
        }?;
        Self::new(block)
    }

    pub(super) fn from_tiff(data: Vec<u8>) -> Option<Self> {
        Self::new(data)
    }

    fn new(data: Vec<u8>) -> Option<Self> {
        let block = Self(data);
        (is_tiff(&block.0) && block.u32(4).is_some()).then_some(block)
    }

    fn little(&self) -> bool {
        self.0.starts_with(b"II")
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let bytes = self.0.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.little() {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let bytes = self.0.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.little() {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    }

    fn directory(&self, at: usize) -> Vec<Entry> {
        let count = usize::from(self.u16(at).unwrap_or(0)).min(MAX_ENTRIES);
        (0..count)
            .filter_map(|index| {
                let entry = at + 2 + index * 12;
                let kind = self.u16(entry + 2)?;
                let count = self.u32(entry + 4)?;
                let size = (count as usize).checked_mul(kind_size(kind)?)?;
                let value = if size <= 4 {
                    entry + 8
                } else {
                    self.u32(entry + 8)? as usize
                };
                self.0.get(value..value.checked_add(size)?)?;
                Some(Entry {
                    tag: self.u16(entry)?,
                    kind,
                    count,
                    value,
                })
            })
            .collect()
    }

    fn main_directory(&self) -> Vec<Entry> {
        self.directory(self.u32(4).unwrap_or(0) as usize)
    }

    fn child(&self, parent: &[Entry], tag: u16) -> Vec<Entry> {
        self.integer(parent, tag)
            .map(|at| self.directory(at as usize))
            .unwrap_or_default()
    }

    fn find(entries: &[Entry], tag: u16) -> Option<Entry> {
        entries.iter().copied().find(|entry| entry.tag == tag)
    }

    fn integer(&self, entries: &[Entry], tag: u16) -> Option<u32> {
        let entry = Self::find(entries, tag).filter(|entry| entry.count > 0)?;
        match entry.kind {
            1 | 7 => self.0.get(entry.value).map(|value| u32::from(*value)),
            3 => self.u16(entry.value).map(u32::from),
            4 | 13 => self.u32(entry.value),
            _ => None,
        }
    }

    fn rational(&self, entries: &[Entry], tag: u16, index: usize) -> Option<f64> {
        let entry = Self::find(entries, tag).filter(|entry| index < entry.count as usize)?;
        let at = entry.value + index * 8;
        let (top, bottom) = match entry.kind {
            5 => (f64::from(self.u32(at)?), f64::from(self.u32(at + 4)?)),
            10 => (
                f64::from(self.u32(at)? as i32),
                f64::from(self.u32(at + 4)? as i32),
            ),
            _ => return None,
        };
        (bottom != 0.0).then(|| top / bottom)
    }

    fn text(&self, entries: &[Entry], tag: u16) -> String {
        let Some(entry) = Self::find(entries, tag).filter(|entry| entry.kind == 2) else {
            return String::new();
        };
        let bytes = &self.0[entry.value..entry.value + (entry.count as usize).min(256)];
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        String::from_utf8_lossy(&bytes[..end])
            .chars()
            .filter(|character| !character.is_control())
            .collect::<String>()
            .trim()
            .to_owned()
    }

    pub fn summary(&self) -> ExifSummary {
        let main = self.main_directory();
        let exif = self.child(&main, TAG_EXIF);
        let gps = self.child(&main, TAG_GPS);
        let (make, model) = (self.text(&main, 0x010f), self.text(&main, 0x0110));
        // Many cameras repeat the maker inside the model name.
        let camera = if model.to_lowercase().starts_with(&make.to_lowercase()) {
            model
        } else {
            format!("{make} {model}").trim().to_owned()
        };
        let lens = [
            self.text(&exif, 0xa434),
            self.lens_range(&exif),
            self.text(&exif, 0xa433),
        ]
        .into_iter()
        .find(|text| !text.is_empty())
        .unwrap_or_default();
        let captured = [
            self.text(&exif, 0x9003),
            self.text(&exif, 0x9004),
            self.text(&main, 0x0132),
        ]
        .into_iter()
        .map(|text| format_date(&text))
        .find(|text| !text.is_empty())
        .unwrap_or_default();
        let focal_length = self
            .rational(&exif, 0x920a, 0)
            .filter(|value| *value > 0.0)
            .map(|value| {
                let equivalent = self
                    .integer(&exif, 0xa405)
                    .filter(|wide| *wide > 0 && (f64::from(*wide) - value).abs() >= 1.0)
                    .map(|wide| format!(" (35 mm: {wide} mm)"))
                    .unwrap_or_default();
                format!("{} mm{equivalent}", compact(value, 1))
            })
            .unwrap_or_default();
        ExifSummary {
            camera,
            lens,
            iso: self
                .integer(&exif, 0x8827)
                .filter(|value| *value > 0)
                .map(|value| format!("ISO {value}"))
                .unwrap_or_default(),
            exposure: self
                .rational(&exif, 0x829a, 0)
                .filter(|value| *value > 0.0)
                .map(format_exposure)
                .unwrap_or_default(),
            aperture: self
                .rational(&exif, 0x829d, 0)
                .filter(|value| *value > 0.0)
                .map(|value| format!("f/{}", compact(value, 1)))
                .unwrap_or_default(),
            focal_length,
            bias: self
                .rational(&exif, 0x9204, 0)
                .map(|value| format!("{value:+.1} EV"))
                .unwrap_or_default(),
            flash: self.integer(&exif, 0x9209).map(|value| value & 1 != 0),
            captured,
            software: self.text(&main, 0x0131),
            altitude: self
                .rational(&gps, 6, 0)
                .map(|value| {
                    let below = self.integer(&gps, 5) == Some(1);
                    format!("{:.0} m", if below { -value } else { value })
                })
                .unwrap_or_default(),
            position: self
                .coordinate(&gps, 2, 1, b'S', 90.0)
                .zip(self.coordinate(&gps, 4, 3, b'W', 180.0))
                // Cameras without a fix often store zeros.
                .filter(|position| *position != (0.0, 0.0)),
        }
    }

    fn lens_range(&self, exif: &[Entry]) -> String {
        let value = |index| self.rational(exif, 0xa432, index).filter(|v| *v > 0.0);
        let (Some(short), Some(long)) = (value(0), value(1)) else {
            return String::new();
        };
        let range = if short == long {
            format!("{} mm", compact(short, 1))
        } else {
            format!("{}-{} mm", compact(short, 1), compact(long, 1))
        };
        match value(2) {
            Some(open) => format!("{range} f/{}", compact(open, 1)),
            None => range,
        }
    }

    fn coordinate(
        &self,
        gps: &[Entry],
        tag: u16,
        reference: u16,
        negative: u8,
        limit: f64,
    ) -> Option<f64> {
        let part = |index| self.rational(gps, tag, index);
        let degrees = part(0)? + part(1).unwrap_or(0.0) / 60.0 + part(2).unwrap_or(0.0) / 3600.0;
        let side = Self::find(gps, reference).and_then(|entry| self.0.get(entry.value))?;
        (0.0..=limit).contains(&degrees).then(|| {
            if side.eq_ignore_ascii_case(&negative) {
                -degrees
            } else {
                degrees
            }
        })
    }
}

/// Tags that change when a picture is exported or rated.
pub(crate) const TAG_ORIENTATION: u16 = 0x0112;
pub(crate) const TAG_DESCRIPTION: u16 = 0x010e;
pub(crate) const TAG_AUTHOR: u16 = 0x013b;
/// Largest block that fits in a JPEG segment.
const MAX_JPEG_BLOCK: usize = 65_533 - 6;

pub(crate) enum Value {
    Short(u16),
    Text(String),
}

impl ExifBlock {
    /// EXIF orientation, 1 to 8.
    pub fn orientation(&self) -> Option<u32> {
        self.integer(&self.main_directory(), TAG_ORIENTATION)
            .filter(|value| (1..=8).contains(value))
    }

    /// End of the last byte that any directory uses.
    fn extent(&self) -> usize {
        let main = self.main_directory();
        let mut end = 8;
        let mut visit = |at: usize, entries: &[Entry]| {
            end = end.max(at + 2 + usize::from(self.u16(at).unwrap_or(0)) * 12 + 4);
            for entry in entries {
                let size = entry.count as usize * kind_size(entry.kind).unwrap_or(0);
                end = end.max(entry.value + size);
            }
        };
        visit(self.u32(4).unwrap_or(0) as usize, &main);
        let exif = self.child(&main, TAG_EXIF);
        for (parent, tag) in [(&main, TAG_EXIF), (&main, TAG_GPS), (&exif, 0xa005)] {
            if let Some(at) = self.integer(parent, tag) {
                visit(at as usize, &self.child(parent, tag));
            }
        }
        end.min(self.0.len())
    }

    /// Copy with other values in the main directory. The new directory goes at
    /// the end, so every offset, including those inside maker notes, stays
    /// valid. It drops the embedded thumbnail, which would show the old image.
    pub(crate) fn edited(&self, changes: &[(u16, Value)]) -> Option<Self> {
        let little = self.little();
        let short = |value: u16| {
            if little {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        };
        let long = |value: u32| {
            if little {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }
        };
        let mut data = self.0[..self.extent()].to_vec();
        if data.len() % 2 == 1 {
            data.push(0);
        }
        let mut entries: Vec<(u16, [u8; 12])> = Vec::new();
        let at = self.u32(4)? as usize;
        for index in 0..usize::from(self.u16(at)?).min(MAX_ENTRIES) {
            let start = at + 2 + index * 12;
            let raw: [u8; 12] = self.0.get(start..start + 12)?.try_into().ok()?;
            let tag = self.u16(start)?;
            if !changes.iter().any(|(changed, _)| *changed == tag) {
                entries.push((tag, raw));
            }
        }
        for (tag, value) in changes {
            let (kind, count, bytes) = match value {
                Value::Short(value) => (3, 1, short(*value).to_vec()),
                Value::Text(text) if text.is_empty() => continue,
                Value::Text(text) => {
                    let bytes: Vec<u8> = text.bytes().chain(Some(0)).collect();
                    (2, u32::try_from(bytes.len()).ok()?, bytes)
                }
            };
            let mut raw = [0; 12];
            raw[..2].copy_from_slice(&short(*tag));
            raw[2..4].copy_from_slice(&short(kind));
            raw[4..8].copy_from_slice(&long(count));
            if bytes.len() <= 4 {
                raw[8..8 + bytes.len()].copy_from_slice(&bytes);
            } else {
                raw[8..].copy_from_slice(&long(u32::try_from(data.len()).ok()?));
                data.extend(&bytes);
                if data.len() % 2 == 1 {
                    data.push(0);
                }
            }
            entries.push((*tag, raw));
        }
        // The specification requires ascending tags.
        entries.sort_by_key(|(tag, _)| *tag);
        let directory = u32::try_from(data.len()).ok()?;
        data.extend(short(u16::try_from(entries.len()).ok()?));
        for (_, raw) in &entries {
            data.extend(raw);
        }
        data.extend([0; 4]);
        data[4..8].copy_from_slice(&long(directory));
        Self::new(data)
    }

    /// Updates the pixel dimensions that the camera wrote.
    fn set_dimensions(&mut self, (width, height): (u32, u32)) {
        let exif = self.child(&self.main_directory(), TAG_EXIF);
        for (tag, value) in [(0xa002, width), (0xa003, height)] {
            let Some(entry) = Self::find(&exif, tag).filter(|entry| entry.count == 1) else {
                continue;
            };
            let little = self.little();
            match (entry.kind, u16::try_from(value)) {
                (3, Ok(value)) => {
                    self.0[entry.value..entry.value + 2].copy_from_slice(&if little {
                        value.to_le_bytes()
                    } else {
                        value.to_be_bytes()
                    })
                }
                (4, _) => self.0[entry.value..entry.value + 4].copy_from_slice(&if little {
                    value.to_le_bytes()
                } else {
                    value.to_be_bytes()
                }),
                _ => {}
            }
        }
    }
}

/// Copies camera data and location to an exported JPEG or PNG. The pixels are
/// already upright, so the orientation goes back to normal. Returns false when
/// the source has nothing to copy or the format cannot store it.
pub(super) fn copy_metadata(
    source: &Path,
    output: &Path,
    size: (u32, u32),
    author: Option<String>,
    description: Option<String>,
) -> std::io::Result<bool> {
    let Some(block) = ExifBlock::read(source) else {
        return Ok(false);
    };
    let mut changes = vec![(TAG_ORIENTATION, Value::Short(1))];
    changes.extend(author.map(|text| (TAG_AUTHOR, Value::Text(text))));
    changes.extend(description.map(|text| (TAG_DESCRIPTION, Value::Text(text))));
    let Some(mut block) = block.edited(&changes) else {
        return Ok(false);
    };
    block.set_dimensions(size);
    let data = std::fs::read(output)?;
    let result = if data.starts_with(&[0xff, 0xd8]) {
        jpeg_with_exif(&data, &block)
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        png_with_exif(&data, &block)
    } else {
        None
    };
    match result {
        Some(data) => std::fs::write(output, data).map(|()| true),
        None => Ok(false),
    }
}

/// Replaces the EXIF segment and leaves every other byte untouched.
pub(crate) fn jpeg_with_exif(data: &[u8], block: &ExifBlock) -> Option<Vec<u8>> {
    if block.0.len() > MAX_JPEG_BLOCK || !data.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut segment = vec![0xff, 0xe1];
    segment.extend(((block.0.len() + 8) as u16).to_be_bytes());
    segment.extend(b"Exif\0\0");
    segment.extend(&block.0);
    let mut output = Vec::with_capacity(data.len() + segment.len());
    output.extend(&data[..2]);
    let mut at = 2;
    let mut pending = Some(segment);
    loop {
        let head = data.get(at..at + 4)?;
        if head[0] != 0xff {
            return None;
        }
        if head[1] == 0xff {
            at += 1;
            continue;
        }
        // JFIF readers expect their segment first.
        if head[1] != 0xe0
            && let Some(segment) = pending.take()
        {
            output.extend(segment);
        }
        if head[1] == 0xda {
            output.extend(&data[at..]);
            return Some(output);
        }
        let end = at + 2 + usize::from(u16::from_be_bytes([head[2], head[3]]));
        let segment = data.get(at..end)?;
        if head[1] != 0xe1 || !segment[4..].starts_with(b"Exif\0\0") {
            output.extend(segment);
        }
        at = end;
    }
}

fn png_with_exif(data: &[u8], block: &ExifBlock) -> Option<Vec<u8>> {
    let mut output = Vec::with_capacity(data.len() + block.0.len() + 12);
    output.extend(data.get(..8)?);
    let mut at = 8;
    let mut written = false;
    while at < data.len() {
        let length = u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?) as usize;
        let chunk = data.get(at..at.checked_add(length)?.checked_add(12)?)?;
        let name = &chunk[4..8];
        if name == b"IDAT" && !written {
            written = true;
            let body: Vec<u8> = b"eXIf".iter().chain(&block.0).copied().collect();
            output.extend(u32::try_from(block.0.len()).ok()?.to_be_bytes());
            output.extend(&body);
            output.extend(crc32(&body).to_be_bytes());
        }
        if name != b"eXIf" {
            output.extend(chunk);
        }
        at += chunk.len();
    }
    written.then_some(output)
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, byte| {
        (0..8).fold(crc ^ u32::from(*byte), |crc, _| {
            (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg())
        })
    })
}

fn kind_size(kind: u16) -> Option<usize> {
    match kind {
        1 | 2 | 6 | 7 => Some(1),
        3 | 8 => Some(2),
        4 | 9 | 11 | 13 => Some(4),
        5 | 10 | 12 => Some(8),
        _ => None,
    }
}

fn is_tiff(data: &[u8]) -> bool {
    data.starts_with(b"II*\0") || data.starts_with(b"MM\0*")
}

fn compact(value: f64, decimals: usize) -> String {
    let text = format!("{value:.decimals$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

fn format_exposure(seconds: f64) -> String {
    if seconds < 0.3 {
        format!("1/{:.0} s", 1.0 / seconds)
    } else {
        format!("{} s", compact(seconds, 1))
    }
}

/// `2024:05:17 18:30:02` becomes `17/05/2024 · 18:30:02`.
fn format_date(value: &str) -> String {
    let mut parts = value.splitn(2, ' ');
    let date: Vec<_> = parts.next().unwrap_or("").split([':', '-']).collect();
    let [year, month, day] = date[..] else {
        return String::new();
    };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !digits(year) || !digits(month) || !digits(day) || year == "0000" {
        return String::new();
    }
    match parts.next().map(str::trim).filter(|time| !time.is_empty()) {
        Some(time) => format!("{day}/{month}/{year} · {time}"),
        None => format!("{day}/{month}/{year}"),
    }
}

fn read_exact_vec(file: &mut File, length: usize) -> Option<Vec<u8>> {
    if length > MAX_BLOCK {
        return None;
    }
    let mut data = vec![0; length];
    file.read_exact(&mut data).ok()?;
    Some(data)
}

fn without_prefix(mut data: Vec<u8>) -> Vec<u8> {
    if data.starts_with(b"Exif\0\0") {
        data.drain(..6);
    }
    data
}

fn jpeg_block(file: &mut File, start: u64) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(start + 2)).ok()?;
    loop {
        let mut head = [0u8; 4];
        file.read_exact(&mut head).ok()?;
        // Pixels follow the start of scan; no metadata comes after it.
        if head[0] != 0xff || matches!(head[1], 0xda | 0xd9) {
            return None;
        }
        if head[1] == 0xff {
            file.seek(SeekFrom::Current(-3)).ok()?;
            continue;
        }
        let length = usize::from(u16::from_be_bytes([head[2], head[3]])).checked_sub(2)?;
        if head[1] == 0xe1 {
            let data = read_exact_vec(file, length)?;
            if data.starts_with(b"Exif\0\0") {
                return Some(without_prefix(data));
            }
        } else {
            file.seek(SeekFrom::Current(length as i64)).ok()?;
        }
    }
}

/// Walks PNG chunks or RIFF (WebP) chunks until the EXIF one.
fn chunk_block(file: &mut File, start: u64, png: bool) -> Option<Vec<u8>> {
    let total = file.metadata().ok()?.len();
    let mut at = start;
    while at + 8 <= total {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0u8; 8];
        file.read_exact(&mut head).ok()?;
        let (name, length, next) = if png {
            let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
            (&head[4..8], length, at + 12 + u64::from(length))
        } else {
            let length = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
            let padded = u64::from(length) + u64::from(length & 1);
            (&head[..4], length, at + 8 + padded)
        };
        if name == b"eXIf" || name == b"EXIF" {
            return read_exact_vec(file, length as usize).map(without_prefix);
        }
        at = next;
    }
    None
}

fn tiff_block(file: &mut File) -> Option<Vec<u8>> {
    let length = file.metadata().ok()?.len();
    // Offsets are absolute, so a TIFF needs all of its bytes up to the last tag.
    read_exact_vec(file, usize::try_from(length.min(MAX_BLOCK as u64)).ok()?)
}

/// HEIF, AVIF and JPEG XL keep the block near the start or in an item whose
/// location needs a full box parser. The signature is unambiguous enough.
fn scan_block(file: &mut File) -> Option<Vec<u8>> {
    let mut data = Vec::new();
    file.take(SCAN_BYTES).read_to_end(&mut data).ok()?;
    let at = data
        .windows(10)
        .position(|window| window.starts_with(b"Exif\0\0") && is_tiff(&window[6..]))?;
    Some(data.split_off(at + 6))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    type Field<'a> = (u16, u16, u32, &'a [u8]);

    /// Builds a little-endian block with main, EXIF and GPS directories.
    pub(crate) fn sample() -> Vec<u8> {
        let rational = |values: &[(u32, u32)]| -> Vec<u8> {
            values
                .iter()
                .flat_map(|(a, b)| [a.to_le_bytes(), b.to_le_bytes()].concat())
                .collect()
        };
        let mut data = b"II*\0\0\0\0\0".to_vec();
        let write = |data: &mut Vec<u8>, fields: &[Field]| -> u32 {
            let at = data.len();
            let mut extra = at + 2 + fields.len() * 12 + 4;
            let mut tail = Vec::new();
            data.extend((fields.len() as u16).to_le_bytes());
            for (tag, kind, count, value) in fields {
                data.extend(tag.to_le_bytes());
                data.extend(kind.to_le_bytes());
                data.extend(count.to_le_bytes());
                if value.len() <= 4 {
                    let mut inline = value.to_vec();
                    inline.resize(4, 0);
                    data.extend(inline);
                } else {
                    data.extend((extra as u32).to_le_bytes());
                    extra += value.len();
                    tail.extend_from_slice(value);
                }
            }
            data.extend([0; 4]);
            data.extend(tail);
            at as u32
        };
        let exposure = rational(&[(10, 2500)]);
        let aperture = rational(&[(28, 10)]);
        let focal = rational(&[(50, 1)]);
        let exif = write(
            &mut data,
            &[
                (0x829a, 5, 1, &exposure),
                (0x829d, 5, 1, &aperture),
                (0x8827, 3, 1, &400u16.to_le_bytes()),
                (0x9003, 2, 20, b"2024:05:17 18:30:02\0"),
                (0x9209, 3, 1, &1u16.to_le_bytes()),
                (0x920a, 5, 1, &focal),
                (0xa434, 2, 13, b"EF 50mm f/1.8\0"),
            ],
        );
        let latitude = rational(&[(40, 1), (25, 1), (0, 1)]);
        let longitude = rational(&[(3, 1), (42, 1), (0, 1)]);
        let gps = write(
            &mut data,
            &[
                (1, 2, 2, b"N\0"),
                (2, 5, 3, &latitude),
                (3, 2, 2, b"W\0"),
                (4, 5, 3, &longitude),
            ],
        );
        let main = write(
            &mut data,
            &[
                (0x010f, 2, 6, b"Canon\0"),
                (0x0110, 2, 13, b"Canon EOS R6\0"),
                (0x0112, 3, 1, &6u16.to_le_bytes()),
                (TAG_EXIF, 4, 1, &exif.to_le_bytes()),
                (TAG_GPS, 4, 1, &gps.to_le_bytes()),
            ],
        );
        data[4..8].copy_from_slice(&main.to_le_bytes());
        data
    }

    #[test]
    fn summary_formats_camera_exposure_and_position() {
        let summary = ExifBlock::new(sample()).unwrap().summary();
        assert_eq!(summary.camera, "Canon EOS R6");
        assert_eq!(summary.lens, "EF 50mm f/1.8");
        assert_eq!(summary.iso, "ISO 400");
        assert_eq!(summary.exposure, "1/250 s");
        assert_eq!(summary.aperture, "f/2.8");
        assert_eq!(summary.focal_length, "50 mm");
        assert_eq!(summary.captured, "17/05/2024 · 18:30:02");
        assert_eq!(summary.flash, Some(true));
        let (latitude, longitude) = summary.position.unwrap();
        assert!((latitude - 40.416_666).abs() < 1e-4);
        assert!((longitude + 3.7).abs() < 1e-9);
    }

    #[test]
    fn damaged_blocks_never_read_outside_their_bytes() {
        let data = sample();
        for length in 0..data.len() {
            if let Some(block) = ExifBlock::new(data[..length].to_vec()) {
                let _ = block.summary();
            }
        }
        for at in 8..data.len() {
            let mut broken = data.clone();
            broken[at] = 0xff;
            let _ = ExifBlock::new(broken).unwrap().summary();
        }
    }

    #[test]
    fn block_is_found_in_jpeg_png_and_webp() {
        let block = sample();
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, 0xe1];
        jpeg.extend(((block.len() + 8) as u16).to_be_bytes());
        jpeg.extend(b"Exif\0\0");
        jpeg.extend(&block);
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x01IHDR\x07crc_".to_vec();
        png.extend((block.len() as u32).to_be_bytes());
        png.extend(b"eXIf");
        png.extend(&block);
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x01\0\0\0\x09\0EXIF".to_vec();
        webp.extend((block.len() as u32).to_le_bytes());
        webp.extend(&block);
        for (name, data) in [("jpg", jpeg), ("png", png), ("webp", webp)] {
            let path =
                std::env::temp_dir().join(format!("kgen-exif-{}.{name}", std::process::id()));
            std::fs::write(&path, data).unwrap();
            let read = ExifBlock::read(&path);
            std::fs::remove_file(&path).unwrap();
            assert_eq!(read, Some(ExifBlock(block.clone())), "{name}");
        }
    }

    #[test]
    fn edited_block_keeps_camera_data_and_changes_only_the_requested_tags() {
        let block = ExifBlock::new(sample()).unwrap();
        assert_eq!(block.orientation(), Some(6));
        let edited = block
            .edited(&[
                (TAG_ORIENTATION, Value::Short(1)),
                (TAG_AUTHOR, Value::Text("Ángela".into())),
            ])
            .unwrap();
        assert_eq!(edited.orientation(), Some(1));
        assert_eq!(edited.summary(), block.summary());
        assert_eq!(edited.text(&edited.main_directory(), TAG_AUTHOR), "Ángela");
        // Repeating the edit replaces the values instead of adding more.
        let again = edited.edited(&[(TAG_AUTHOR, Value::Text(String::new()))]);
        assert_eq!(again.unwrap().main_directory().len(), 5);
    }

    #[test]
    fn exported_copies_receive_upright_metadata_once() {
        let folder = std::env::temp_dir().join(format!("kgen-exif-copy-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let block = ExifBlock::new(sample()).unwrap();
        for name in ["out.jpg", "out.png"] {
            let output = folder.join(name);
            image::RgbImage::from_pixel(20, 10, image::Rgb([90, 120, 30]))
                .save(&output)
                .unwrap();
            let source = folder.join(format!("source-{name}"));
            let plain = std::fs::read(&output).unwrap();
            let tagged = if name.ends_with("jpg") {
                jpeg_with_exif(&plain, &block)
            } else {
                png_with_exif(&plain, &block)
            };
            std::fs::write(&source, tagged.unwrap()).unwrap();
            for _ in 0..2 {
                assert!(
                    copy_metadata(&source, &output, (20, 10), Some("Ana".into()), None).unwrap()
                );
            }
            let copied = ExifBlock::read(&output).unwrap();
            assert_eq!(copied.orientation(), Some(1));
            assert_eq!(copied.summary(), block.summary());
            assert_eq!(image::open(&output).unwrap().width(), 20);
            let size = std::fs::metadata(&output).unwrap().len() as usize;
            assert!(
                size < plain.len() + sample().len() + 200,
                "duplicated block"
            );
        }
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn pictures_open_upright_in_formats_without_wic_orientation() {
        let initialized = unsafe {
            windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            )
        }
        .is_ok();
        let path = std::env::temp_dir().join(format!("kgen-upright-{}.png", std::process::id()));
        let mut picture = image::RgbImage::new(30, 10);
        picture.put_pixel(0, 0, image::Rgb([255, 0, 0]));
        picture.save(&path).unwrap();
        let block = ExifBlock::new(sample()).unwrap();
        let tagged = png_with_exif(&std::fs::read(&path).unwrap(), &block).unwrap();
        std::fs::write(&path, tagged).unwrap();
        let document = crate::imaging::ImageDocument::decode(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        if initialized {
            unsafe { windows::Win32::System::Com::CoUninitialize() };
        }
        assert_eq!(document.original_size, (10, 30));
        // A quarter turn clockwise moves the first pixel to the top right.
        let pixels = &document.current_frame().pixels;
        assert_eq!(pixels[9 * 4..10 * 4], [0, 0, 255, 255]);
    }

    #[test]
    fn long_exposures_and_empty_dates_are_readable() {
        assert_eq!(format_exposure(2.5), "2.5 s");
        assert_eq!(format_exposure(30.0), "30 s");
        assert_eq!(format_exposure(0.004), "1/250 s");
        assert_eq!(format_date("0000:00:00 00:00:00"), "");
        assert_eq!(format_date("    :  :     :  :  "), "");
    }
}

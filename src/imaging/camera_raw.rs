//! Photos as the camera took them. Cameras store a finished JPEG next to the
//! sensor data, usually at full size, and it opens far sooner than developing
//! the sensor data. The Windows codec does that when the JPEG is too small.
use super::*;
use std::{collections::HashSet, fs::File, os::windows::fs::FileExt};

/// Larger pictures only appear in damaged files.
const MAX_JPEG_BYTES: u64 = 128 * 1024 * 1024;
/// Files without known directories are searched in full.
const MAX_SEARCH_BYTES: u64 = 256 * 1024 * 1024;
const MAX_CR3_INDEX_BYTES: u64 = 8 * 1024 * 1024;
const MAX_DIRECTORIES: usize = 64;
const MAX_ENTRIES: u16 = 512;
const MAX_JPEG_SEGMENTS: usize = 512;

/// Whether the file is a camera original, which is never written.
pub fn is_camera_raw(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| {
            crate::formats::RAW_EXTENSIONS
                .iter()
                .any(|known| value.eq_ignore_ascii_case(known))
        })
}

pub(super) struct Photo {
    /// The largest finished picture and its longest side.
    pub jpeg: Option<(Vec<u8>, u32)>,
    /// How the camera was held, when the file says it.
    pub orientation: Option<u32>,
    /// Longest side of the sensor picture, or 0 when it is unknown.
    sensor: u32,
}

impl Photo {
    pub fn read(path: &Path) -> Option<Self> {
        let source = Source::open(path)?;
        let start = source.bytes(0, 12)?;
        let mut sensor = 0;
        let mut orientation = None;
        let mut found = if start.starts_with(b"FUJIFILM") {
            let value = |at| Some(u32::from_be_bytes(source.array(at)?));
            value(84)
                .zip(value(88))
                .and_then(|(at, length)| source.picture(u64::from(at), u64::from(length)))
        } else if &start[4..8] == b"ftyp" {
            let index = source.cr3_index().unwrap_or_default();
            orientation = position(&index, b"CMT1")
                .and_then(|at| ExifBlock::from_tiff(index[at + 4..].to_vec())?.orientation());
            source.cr3_picture(&index)
        } else {
            let tiff = source.tiff_picture();
            orientation = tiff.orientation;
            sensor = tiff.sensor;
            tiff.picture
        };
        if found.is_none() {
            found = source.search();
        }
        let jpeg = found.and_then(|found| {
            let data = source.bytes(found.at, usize::try_from(found.length).ok()?)?;
            Some((data, found.size.0.max(found.size.1)))
        });
        Some(Self {
            jpeg,
            orientation,
            sensor,
        })
    }

    /// Whether the JPEG shows the photo well enough to skip the sensor data.
    pub fn is_detailed(&self) -> bool {
        self.jpeg.as_ref().is_some_and(|(_, longest)| {
            *longest >= self.sensor / 2 && (self.sensor > 0 || *longest >= 1024)
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Picture {
    at: u64,
    length: u64,
    size: (u32, u32),
}

impl Picture {
    fn area(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1)
    }
}

fn larger(current: Option<Picture>, next: Option<Picture>) -> Option<Picture> {
    match (current, next) {
        (Some(current), Some(next)) if next.area() > current.area() => Some(next),
        (None, next) => next,
        (current, _) => current,
    }
}

#[derive(Default)]
struct TiffPicture {
    picture: Option<Picture>,
    sensor: u32,
    orientation: Option<u32>,
}

struct Source {
    file: File,
    length: u64,
}

impl Source {
    fn open(path: &Path) -> Option<Self> {
        let file = File::open(path).ok()?;
        let length = file.metadata().ok()?.len();
        Some(Self { file, length })
    }

    fn read_into(&self, mut at: u64, mut data: &mut [u8]) -> Option<()> {
        while !data.is_empty() {
            let count = self.file.seek_read(data, at).ok().filter(|n| *n > 0)?;
            at += count as u64;
            data = &mut data[count..];
        }
        Some(())
    }

    fn array<const N: usize>(&self, at: u64) -> Option<[u8; N]> {
        let mut data = [0; N];
        self.read_into(at, &mut data)?;
        Some(data)
    }

    /// Checks the length against the file before reserving memory for it.
    fn bytes(&self, at: u64, length: usize) -> Option<Vec<u8>> {
        (at.checked_add(length as u64)? <= self.length).then_some(())?;
        let mut data = vec![0; length];
        self.read_into(at, &mut data)?;
        Some(data)
    }

    /// Accepts a JPEG that any decoder can show. Sensor data often uses
    /// lossless JPEG, which looks the same until its frame header.
    fn picture(&self, at: u64, length: u64) -> Option<Picture> {
        let length = length.min(self.length.checked_sub(at)?);
        ((4..=MAX_JPEG_BYTES).contains(&length) && self.array::<2>(at)? == [0xff, 0xd8])
            .then_some(())?;
        let mut next = at + 2;
        for _ in 0..MAX_JPEG_SEGMENTS {
            let [marker, kind, high, low] = self.array(next)?;
            if marker != 0xff {
                return None;
            }
            match kind {
                0xff => next += 1,
                0xc0..=0xc2 => {
                    let [bits, h1, h0, w1, w0, channels] = self.array(next + 4)?;
                    let size = (
                        u32::from(u16::from_be_bytes([w1, w0])),
                        u32::from(u16::from_be_bytes([h1, h0])),
                    );
                    return (bits == 8 && matches!(channels, 1 | 3) && size.0 > 0 && size.1 > 0)
                        .then_some(Picture { at, length, size });
                }
                // Other frame types, or pixels without a frame.
                0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf | 0xd8..=0xda => return None,
                _ => next += 2 + u64::from(u16::from_be_bytes([high, low]).max(2)),
            }
        }
        None
    }

    fn tiff_picture(&self) -> TiffPicture {
        self.walk_tiff().unwrap_or_default()
    }

    fn walk_tiff(&self) -> Option<TiffPicture> {
        let start: [u8; 8] = self.array(0)?;
        let little = match &start[..2] {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let long = |bytes: [u8; 4]| {
            if little {
                u32::from_le_bytes(bytes)
            } else {
                u32::from_be_bytes(bytes)
            }
        };
        let short = |bytes: [u8; 2]| {
            if little {
                u16::from_le_bytes(bytes)
            } else {
                u16::from_be_bytes(bytes)
            }
        };
        let mut result = TiffPicture::default();
        let mut pending = vec![long([start[4], start[5], start[6], start[7]])];
        let mut visited = HashSet::new();
        while let Some(at) = pending.pop() {
            if at == 0 || visited.len() >= MAX_DIRECTORIES || !visited.insert(at) {
                continue;
            }
            let at = u64::from(at);
            let Some(count) = self.array(at).map(short).filter(|n| *n <= MAX_ENTRIES) else {
                continue;
            };
            let Some(entries) = self.bytes(at + 2, usize::from(count) * 12) else {
                continue;
            };
            pending.extend(self.array(at + 2 + u64::from(count) * 12).map(long));
            let (mut width, mut height, mut compression) = (0, 0, 0);
            let (mut old, mut strip) = ((None, None), (None, None));
            for entry in entries.as_chunks::<12>().0 {
                let tag = short([entry[0], entry[1]]);
                let kind = short([entry[2], entry[3]]);
                let count = long([entry[4], entry[5], entry[6], entry[7]]);
                let raw = [entry[8], entry[9], entry[10], entry[11]];
                let value = if kind == 3 {
                    u32::from(short([raw[0], raw[1]]))
                } else {
                    long(raw)
                };
                let single = (count == 1).then_some(value);
                match tag {
                    // Panasonic stores the whole JPEG in one field.
                    0x002e => {
                        result.picture = larger(
                            result.picture,
                            self.picture(u64::from(value), u64::from(count)),
                        );
                    }
                    0x0100 | 0xa002 => width = single.unwrap_or(0),
                    0x0101 | 0xa003 => height = single.unwrap_or(0),
                    0x0103 => compression = value,
                    // The main directory goes first.
                    0x0112 if visited.len() == 1 => {
                        result.orientation = single.filter(|value| (1..=8).contains(value));
                    }
                    0x0111 => strip.0 = single,
                    0x0117 => strip.1 = single,
                    0x0201 => old.0 = single,
                    0x0202 => old.1 = single,
                    0x8769 => pending.extend(single),
                    0x014a if count == 1 => pending.push(value),
                    0x014a if count as usize <= MAX_DIRECTORIES => {
                        if let Some(list) = self.bytes(u64::from(value), count as usize * 4) {
                            pending.extend(list.as_chunks::<4>().0.iter().copied().map(long));
                        }
                    }
                    _ => {}
                }
            }
            if width.max(height) <= 100_000 {
                result.sensor = result.sensor.max(width).max(height);
            }
            if !matches!(compression, 6 | 7) {
                strip = (None, None);
            }
            for (at, length) in [old, strip] {
                if let Some((at, length)) = at.zip(length) {
                    result.picture = larger(
                        result.picture,
                        self.picture(u64::from(at), u64::from(length)),
                    );
                }
            }
        }
        Some(result)
    }

    /// The `moov` box, which says where Canon keeps each picture.
    fn cr3_index(&self) -> Option<Vec<u8>> {
        let mut at = 0u64;
        while at < self.length {
            let head: [u8; 16] = self.array(at)?;
            let short = u32::from_be_bytes(head[..4].try_into().ok()?);
            let size = match short {
                0 => self.length - at,
                1 => u64::from_be_bytes(head[8..].try_into().ok()?),
                size => u64::from(size),
            };
            if size < 8 {
                return None;
            }
            if &head[4..8] == b"moov" {
                return (size <= MAX_CR3_INDEX_BYTES)
                    .then(|| self.bytes(at, size as usize))
                    .flatten();
            }
            at = at.checked_add(size)?;
        }
        None
    }

    /// The first track of a CR3 file is the full size JPEG.
    fn cr3_picture(&self, index: &[u8]) -> Option<Picture> {
        let sizes = position(index, b"stsz")? + 8;
        let places = position(index, b"co64")? + 12;
        let length = u32::from_be_bytes(index.get(sizes..sizes + 4)?.try_into().ok()?);
        let at = u64::from_be_bytes(index.get(places..places + 8)?.try_into().ok()?);
        self.picture(at, u64::from(length))
    }

    /// Looks at every byte for the start of a JPEG.
    fn search(&self) -> Option<Picture> {
        (self.length <= MAX_SEARCH_BYTES).then_some(())?;
        const CHUNK: usize = 1024 * 1024;
        let mut best = None;
        let mut data = vec![0; CHUNK + 2];
        let mut at = 0;
        while at + 4 < self.length {
            let count = usize::try_from(self.length - at).ok()?.min(CHUNK + 2);
            self.read_into(at, &mut data[..count])?;
            for index in 0..count.saturating_sub(2).min(CHUNK) {
                if data[index] == 0xff && data[index + 1] == 0xd8 && data[index + 2] == 0xff {
                    // The end is unknown. Decoders ignore what follows it.
                    best = larger(best, self.picture(at + index as u64, MAX_JPEG_BYTES));
                }
            }
            at += CHUNK as u64;
        }
        best
    }
}

fn position(data: &[u8], name: &[u8; 4]) -> Option<usize> {
    data.windows(4).position(|part| part == name)
}

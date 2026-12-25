//! Photoshop documents. They carry a finished picture after their layers,
//! which is the one shown here.
use super::*;
use image::{DynamicImage, Rgb32FImage, RgbaImage};
use moxcms::{ColorProfile, Layout, TransformOptions};
use std::io::{BufReader, Seek, SeekFrom};

const MAX_RESOURCE_BYTES: u32 = 64 * 1024 * 1024;
const VERSION_INFO: u16 = 1057;
const ICC_PROFILE: u16 = 1039;

const BITMAP: u16 = 0;
const GRAY: u16 = 1;
const INDEXED: u16 = 2;
const RGB: u16 = 3;
const CMYK: u16 = 4;
const MULTICHANNEL: u16 = 7;
const DUOTONE: u16 = 8;
const LAB: u16 = 9;

pub(super) struct Decoded {
    pub image: DynamicImage,
    pub hdr: bool,
    pub memory: crate::resources::Reservation,
}

struct Reader(BufReader<fs::File>);

impl Reader {
    fn array<const N: usize>(&mut self) -> ImageResult<[u8; N]> {
        let mut data = [0; N];
        self.0.read_exact(&mut data)?;
        Ok(data)
    }
    fn u16(&mut self) -> ImageResult<u16> {
        self.array().map(u16::from_be_bytes)
    }
    fn u32(&mut self) -> ImageResult<u32> {
        self.array().map(u32::from_be_bytes)
    }
    /// Lengths that large documents store with 64 bits.
    fn length(&mut self, large: bool) -> ImageResult<u64> {
        if large {
            self.array().map(u64::from_be_bytes)
        } else {
            self.u32().map(u64::from)
        }
    }
    fn position(&mut self) -> ImageResult<u64> {
        Ok(self.0.stream_position()?)
    }
    fn seek(&mut self, at: u64) -> ImageResult<()> {
        self.0.seek(SeekFrom::Start(at))?;
        Ok(())
    }
}

fn damaged() -> ImageError {
    ImageError("El documento de Photoshop está incompleto o dañado.".into())
}

#[derive(Default)]
struct Resources {
    profile: Option<Vec<u8>>,
    /// Photoshop can leave out the finished picture to save space.
    without_picture: bool,
}

fn read_resources(reader: &mut Reader, end: u64) -> ImageResult<Resources> {
    let mut found = Resources::default();
    while reader.position()? + 12 <= end {
        if !matches!(
            &reader.array()?,
            b"8BIM" | b"MeSa" | b"AgHg" | b"PHUT" | b"DCSR"
        ) {
            break;
        }
        let id = reader.u16()?;
        let [name] = reader.array()?;
        // The name and the data are padded to an even size.
        let after_name = reader.position()? + u64::from(name | 1);
        reader.seek(after_name)?;
        let size = reader.u32()?;
        let start = reader.position()?;
        if start + u64::from(size) > end {
            break;
        }
        match id {
            ICC_PROFILE if size <= MAX_RESOURCE_BYTES => {
                let mut data = vec![0; size as usize];
                reader.0.read_exact(&mut data)?;
                found.profile = Some(data);
            }
            VERSION_INFO if size >= 5 => {
                let [_, _, _, _, present] = reader.array()?;
                found.without_picture = present == 0;
            }
            _ => {}
        }
        reader.seek(start + u64::from(size) + u64::from(size & 1))?;
    }
    Ok(found)
}

pub(super) fn decode(
    path: &Path,
    should_cancel: &impl Fn() -> bool,
    request: &DecodeRequest,
) -> ImageResult<Decoded> {
    let mut reader = Reader(BufReader::new(fs::File::open(path)?));
    if &reader.array()? != b"8BPS" {
        return Err(damaged());
    }
    let large = match reader.u16()? {
        1 => false,
        2 => true,
        _ => return Err(damaged()),
    };
    reader.seek(12)?;
    let channels = usize::from(reader.u16()?);
    let (height, width) = (reader.u32()?, reader.u32()?);
    let (depth, mode) = (reader.u16()?, reader.u16()?);
    validate_dimensions(width, height)?;
    let colors = match mode {
        BITMAP | GRAY | INDEXED | DUOTONE => 1,
        RGB | LAB => 3,
        CMYK => 4,
        MULTICHANNEL => channels.min(4),
        _ => return Err(damaged()),
    };
    let depth_fits = if mode == BITMAP {
        depth == 1
    } else {
        matches!(depth, 8 | 16 | 32)
    };
    if !(colors.max(1)..=56).contains(&channels) || !depth_fits {
        return Err(damaged());
    }

    let palette_length = reader.u32()?;
    let palette_end = reader.position()? + u64::from(palette_length);
    let palette: Option<[u8; 768]> = if mode == INDEXED {
        Some(reader.array()?)
    } else {
        None
    };
    reader.seek(palette_end)?;
    let resources_length = reader.u32()?;
    let resources_end = reader.position()? + u64::from(resources_length);
    let resources = read_resources(&mut reader, resources_end)?;
    if resources.without_picture {
        return Err(ImageError(
            "Este documento de Photoshop se guardó sin la opción «Maximizar compatibilidad» y no incluye la imagen acabada.".into(),
        ));
    }
    reader.seek(resources_end)?;
    let layers_length = reader.length(large)?;
    let layers_end = reader
        .position()?
        .checked_add(layers_length)
        .ok_or_else(damaged)?;
    // A negative number of layers marks the first extra channel as the
    // transparency of the finished picture.
    let transparent = layers_length >= 6
        && reader.length(large)? >= 2
        && (reader.u16()? as i16) < 0
        && channels > colors
        && mode != MULTICHANNEL;
    reader.seek(layers_end)?;

    let used = colors + usize::from(transparent);
    let pixels = width as usize * height as usize;
    let sample = usize::from(depth / 8).max(1);
    let row = if depth == 1 {
        (width as usize).div_ceil(8)
    } else {
        width as usize * sample
    };
    let plane = row * height as usize;
    let output = if depth == 32 && matches!(mode, RGB | GRAY) {
        12
    } else {
        4
    };
    let picture_bytes = pixels.checked_mul(output).ok_or_else(damaged)?;
    if request.prefetch_only && picture_bytes > crate::resources::PREFETCH_LIMIT {
        return Err(ImageError(
            "Imagen demasiado grande para la precarga.".into(),
        ));
    }
    let _planes_memory = crate::resources::cpu_budget().reserve(plane * used)?;
    let memory = crate::resources::cpu_budget().reserve(picture_bytes)?;
    let mut data = vec![0u8; plane * used];
    match reader.u16()? {
        0 => {
            for rows in data.chunks_mut((row * 64).max(1)) {
                if should_cancel() {
                    return Err(ImageError("Carga cancelada.".into()));
                }
                reader.0.read_exact(rows)?;
            }
        }
        1 => {
            let count = channels * height as usize;
            let mut lengths = Vec::new();
            for index in 0..count {
                let length = if large {
                    reader.u32()?
                } else {
                    u32::from(reader.u16()?)
                };
                if index < used * height as usize {
                    lengths.push(length as usize);
                }
            }
            let mut packed = Vec::new();
            for (index, (target, length)) in data.chunks_mut(row).zip(lengths).enumerate() {
                if index % 64 == 0 && should_cancel() {
                    return Err(ImageError("Carga cancelada.".into()));
                }
                // The worst case adds one byte to each run of 128.
                if length > row * 2 + 16 {
                    return Err(damaged());
                }
                packed.resize(length, 0);
                reader.0.read_exact(&mut packed)?;
                unpack(&packed, target).ok_or_else(damaged)?;
            }
        }
        _ => {
            return Err(ImageError(
                "Este documento de Photoshop usa una compresión no compatible.".into(),
            ));
        }
    }
    let planes: Vec<&[u8]> = data.chunks(plane).collect();

    if depth == 32 && matches!(mode, RGB | GRAY) {
        let value = |channel: usize, index: usize| {
            let at = index * 4;
            let raw: [u8; 4] = std::array::from_fn(|byte| planes[channel][at + byte]);
            f32::from_be_bytes(raw)
        };
        let mut picture = Rgb32FImage::new(width, height);
        for (index, pixel) in picture.pixels_mut().enumerate() {
            pixel.0 = std::array::from_fn(|channel| value(channel.min(colors - 1), index));
        }
        return Ok(Decoded {
            image: DynamicImage::ImageRgb32F(picture),
            hdr: true,
            memory,
        });
    }

    // Eight bits are enough for the screen. Samples start with the high byte.
    let value = |channel: usize, index: usize| -> u8 {
        match depth {
            1 => {
                let (x, y) = (index % width as usize, index / width as usize);
                if planes[channel][y * row + x / 8] & (0x80 >> (x % 8)) == 0 {
                    255
                } else {
                    0
                }
            }
            32 => {
                let raw: [u8; 4] = std::array::from_fn(|byte| planes[channel][index * 4 + byte]);
                (f32::from_be_bytes(raw).clamp(0.0, 1.0) * 255.0).round() as u8
            }
            _ => planes[channel][index * sample],
        }
    };
    let mut picture = RgbaImage::new(width, height);
    for (index, pixel) in picture.pixels_mut().enumerate() {
        if index % 1_048_576 == 0 && should_cancel() {
            return Err(ImageError("Carga cancelada.".into()));
        }
        let first = value(0, index);
        pixel.0 = match (&palette, mode) {
            (Some(palette), _) => {
                let color = usize::from(first);
                [
                    palette[color],
                    palette[color + 256],
                    palette[color + 512],
                    255,
                ]
            }
            (_, RGB) => [first, value(1, index), value(2, index), 255],
            (_, LAB) => lab_to_rgb([first, value(1, index), value(2, index)]),
            // Four inks until the colors are converted below.
            (_, CMYK) => [first, value(1, index), value(2, index), value(3, index)],
            (_, MULTICHANNEL) => {
                let ink = |channel| {
                    if channel < colors {
                        value(channel, index)
                    } else {
                        255
                    }
                };
                flat_inks([ink(0), ink(1), ink(2), ink(3)])
            }
            _ => [first, first, first, 255],
        };
    }
    convert_colors(
        &mut picture,
        mode,
        resources.profile.as_deref(),
        should_cancel,
    )?;
    if transparent {
        for (index, pixel) in picture.pixels_mut().enumerate() {
            let alpha = value(colors, index);
            pixel.0 = without_white(pixel.0, alpha);
        }
    }
    Ok(Decoded {
        image: DynamicImage::ImageRgba8(picture),
        hdr: false,
        memory,
    })
}

/// Expands one row compressed with PackBits.
fn unpack(mut packed: &[u8], target: &mut [u8]) -> Option<()> {
    let mut at = 0;
    while at < target.len() {
        let (&head, rest) = packed.split_first()?;
        packed = rest;
        match head {
            0..=127 => {
                let count = usize::from(head) + 1;
                target
                    .get_mut(at..at + count)?
                    .copy_from_slice(packed.get(..count)?);
                packed = &packed[count..];
                at += count;
            }
            128 => {}
            _ => {
                let count = 257 - usize::from(head);
                let (&value, rest) = packed.split_first()?;
                packed = rest;
                target.get_mut(at..at + count)?.fill(value);
                at += count;
            }
        }
    }
    Some(())
}

/// Photoshop mixes the finished picture with white where it is transparent.
fn without_white([red, green, blue, _]: [u8; 4], alpha: u8) -> [u8; 4] {
    if alpha == 0 {
        return [0; 4];
    }
    let restore = |value: u8| {
        let color = u32::from(value).saturating_sub(u32::from(255 - alpha));
        (color * 255 / u32::from(alpha)).min(255) as u8
    };
    [restore(red), restore(green), restore(blue), alpha]
}

/// Inks without a color profile. The file stores 255 where there is no ink.
fn flat_inks([cyan, magenta, yellow, black]: [u8; 4]) -> [u8; 4] {
    let mix = |ink: u8| ((u16::from(ink) * u16::from(black) + 127) / 255) as u8;
    [mix(cyan), mix(magenta), mix(yellow), 255]
}

fn lab_to_rgb([lightness, a, b]: [u8; 3]) -> [u8; 4] {
    let y = (f32::from(lightness) * 100.0 / 255.0 + 16.0) / 116.0;
    let x = y + (f32::from(a) - 128.0) / 500.0;
    let z = y - (f32::from(b) - 128.0) / 200.0;
    let linear = |value: f32| {
        if value > 6.0 / 29.0 {
            value.powi(3)
        } else {
            (value - 16.0 / 116.0) / 7.787
        }
    };
    // White point D50, adapted to the D65 of sRGB.
    let (x, y, z) = (linear(x) * 0.9642, linear(y), linear(z) * 0.8249);
    let encode = |value: f32| {
        let value = value.clamp(0.0, 1.0);
        let encoded = if value <= 0.003_130_8 {
            value * 12.92
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        };
        (encoded * 255.0).round() as u8
    };
    [
        encode(3.133_856 * x - 1.616_867 * y - 0.490_615 * z),
        encode(-0.978_768 * x + 1.916_142 * y + 0.033_454 * z),
        encode(0.071_945 * x - 0.228_991 * y + 1.405_243 * z),
        255,
    ]
}

/// Converts the colors of the document to the ones of the screen.
fn convert_colors(
    picture: &mut RgbaImage,
    mode: u16,
    profile: Option<&[u8]>,
    should_cancel: &impl Fn() -> bool,
) -> ImageResult<()> {
    if !matches!(mode, RGB | CMYK) {
        return Ok(());
    }
    // Profiles measure ink, the opposite of what the file stores.
    if mode == CMYK {
        for pixel in picture.pixels_mut() {
            pixel.0 = pixel.0.map(|ink| 255 - ink);
        }
    }
    let transform = profile
        .and_then(|data| ColorProfile::new_from_slice(data).ok())
        .and_then(|profile| {
            profile
                .create_transform_8bit(
                    // Four inks also use the layout of four channels.
                    Layout::Rgba,
                    &ColorProfile::new_srgb(),
                    Layout::Rgba,
                    TransformOptions::default(),
                )
                .ok()
        });
    const CHUNK: usize = 64 * 1024;
    let mut source = vec![0; CHUNK];
    for target in picture.chunks_mut(CHUNK) {
        if should_cancel() {
            return Err(ImageError("Carga cancelada.".into()));
        }
        let source = &mut source[..target.len()];
        source.copy_from_slice(target);
        let converted = transform
            .as_ref()
            .is_some_and(|transform| transform.transform(source, target).is_ok());
        if mode == CMYK {
            for (target, inks) in target
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(source.as_chunks::<4>().0)
            {
                if converted {
                    target[3] = 255;
                } else {
                    *target = flat_inks(inks.map(|ink| 255 - ink));
                }
            }
        } else if !converted {
            target.copy_from_slice(source);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_rows_never_leave_their_bounds() {
        let mut row = [0; 6];
        // Two literal bytes, a filler and a run of four.
        assert!(unpack(&[1, 7, 8, 128, 253, 9], &mut row).is_some());
        assert_eq!(row, [7, 8, 9, 9, 9, 9]);
        for broken in [&[5, 1][..], &[129, 3], &[], &[253]] {
            assert!(unpack(broken, &mut row).is_none());
        }
    }

    #[test]
    fn transparency_restores_the_original_color() {
        // Pure red at half opacity over white.
        assert_eq!(without_white([255, 127, 127, 255], 128), [255, 0, 0, 128]);
        assert_eq!(without_white([255, 255, 255, 255], 0), [0; 4]);
        assert_eq!(without_white([10, 20, 30, 255], 255), [10, 20, 30, 255]);
    }

    #[test]
    fn lab_keeps_neutral_colors_neutral() {
        assert_eq!(lab_to_rgb([0, 128, 128]), [0, 0, 0, 255]);
        let [red, green, blue, _] = lab_to_rgb([255, 128, 128]);
        assert!(
            red >= 253 && green >= 253 && blue >= 253,
            "{red} {green} {blue}"
        );
    }
}

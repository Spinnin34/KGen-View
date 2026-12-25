//! Formats that neither Windows nor the main codecs read.
use super::*;
use hayro_jpeg2000::integration::Jp2Decoder;
use image::codecs::{ico::IcoDecoder, png::PngDecoder};
use image_extras::{dds, icns, otb, pcx, sgi, wbmp, xbm, xpm};
use std::io::{BufReader, Cursor};

const MAX_TEXT_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ICON_BYTES: u64 = 16 * 1024 * 1024;
/// Finished picture inside a drawing of Krita or another OpenRaster program.
const MERGED_PICTURE: &str = "mergedimage.png";
const JP2_START: &[u8] = b"\0\0\0\x0cjP  \r\n\x87\n";
const J2K_START: &[u8] = &[0xff, 0x4f, 0xff, 0x51];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OtherFormat {
    AppleIcon,
    Cursor,
    Jpeg2000,
    Layered,
    Metafile,
    Otb,
    Pcx,
    Photoshop,
    Sgi,
    Texture,
    Wbmp,
    Xbm,
    Xpm,
}

impl OtherFormat {
    /// The first bytes decide when they are known, because files are often
    /// renamed. The rest of the formats have no reliable signature.
    pub fn of(path: &Path, start: &[u8]) -> Option<Self> {
        for (signature, format) in [
            (&b"8BPS"[..], Self::Photoshop),
            (b"DDS ", Self::Texture),
            (b"icns", Self::AppleIcon),
            (JP2_START, Self::Jpeg2000),
            (J2K_START, Self::Jpeg2000),
        ] {
            if start.starts_with(signature) {
                return Some(format);
            }
        }
        let common = [&b"\x89PNG"[..], b"\xff\xd8\xff", b"RIFF", b"BM"];
        if common.iter().any(|known| start.starts_with(known)) {
            return None;
        }
        let extension = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match extension.as_str() {
            "cur" => Self::Cursor,
            "emf" | "wmf" => Self::Metafile,
            "kra" | "ora" => Self::Layered,
            "otb" => Self::Otb,
            "pcx" => Self::Pcx,
            "sgi" | "rgb" | "rgba" | "bw" => Self::Sgi,
            "wbmp" => Self::Wbmp,
            "xbm" => Self::Xbm,
            "xpm" => Self::Xpm,
            _ => return None,
        })
    }
}

fn library_error(error: impl fmt::Display) -> ImageError {
    ImageError(error.to_string())
}

/// Icons of old Apple systems keep their larger sizes in JPEG 2000.
fn decode_icon_member(
    data: &[u8],
    size: u32,
    target: &mut [u8],
    _limit: u64,
) -> image::ImageResult<()> {
    let decoder = Jp2Decoder::new(Cursor::new(data))?;
    if image::ImageDecoder::dimensions(&decoder) != (size, size) {
        return Err(image::ImageError::Parameter(
            image::error::ParameterError::from_kind(
                image::error::ParameterErrorKind::DimensionMismatch,
            ),
        ));
    }
    let picture = image::DynamicImage::from_decoder(decoder)?.into_rgba8();
    if picture.len() != target.len() {
        return Err(image::ImageError::Parameter(
            image::error::ParameterError::from_kind(
                image::error::ParameterErrorKind::DimensionMismatch,
            ),
        ));
    }
    target.copy_from_slice(&picture);
    Ok(())
}

fn decode_with(
    mut decoder: impl image::ImageDecoder,
    request: &DecodeRequest,
) -> ImageResult<(image::DynamicImage, crate::resources::Reservation)> {
    let (width, height) = image::ImageDecoder::dimensions(&decoder);
    validate_dimensions(width, height)?;
    let bytes = usize::try_from(image::ImageDecoder::total_bytes(&decoder))
        .ok()
        .filter(|bytes| *bytes <= crate::resources::CPU_LIMIT)
        .ok_or_else(|| {
            ImageError("La imagen supera el límite de memoria de los códecs integrados.".into())
        })?;
    if request.prefetch_only && bytes > crate::resources::PREFETCH_LIMIT {
        return Err(ImageError(
            "Imagen demasiado grande para la precarga.".into(),
        ));
    }
    let memory = crate::resources::cpu_budget().reserve(bytes)?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(crate::resources::CPU_LIMIT as u64);
    image::ImageDecoder::set_limits(&mut decoder, limits).map_err(library_error)?;
    let image = image::DynamicImage::from_decoder(decoder).map_err(library_error)?;
    Ok((image, memory))
}

/// A cursor is an icon with the pointer position where icons describe colors.
fn cursor_as_icon(path: &Path) -> ImageResult<Vec<u8>> {
    if fs::metadata(path)?.len() > MAX_ICON_BYTES {
        return Err(ImageError("El cursor supera el límite de 16 MiB.".into()));
    }
    let mut data = fs::read(path)?;
    if !data.starts_with(&[0, 0, 2, 0]) || data.len() < 6 {
        return Err(ImageError("El cursor está dañado.".into()));
    }
    data[2] = 1;
    let count = usize::from(u16::from_le_bytes([data[4], data[5]]));
    for entry in data[6..].as_chunks_mut::<16>().0.iter_mut().take(count) {
        entry[4..8].fill(0);
    }
    Ok(data)
}

fn merged_picture(path: &Path) -> ImageResult<Vec<u8>> {
    let mut archive =
        zip::ZipArchive::new(BufReader::new(fs::File::open(path)?)).map_err(library_error)?;
    let member = archive.by_name(MERGED_PICTURE).map_err(|_| {
        ImageError(
            "El dibujo no incluye la imagen acabada. Vuelve a guardarlo en su programa.".into(),
        )
    })?;
    let mut data = Vec::new();
    // The size that the archive declares may be false.
    member.take(MAX_DECODE_BYTES + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX_DECODE_BYTES {
        return Err(ImageError("El dibujo supera el límite de 512 MiB.".into()));
    }
    Ok(data)
}

/// Drawings written as C code. Their decoders reject Windows line ends.
fn drawing_text(path: &Path) -> std::io::Result<Cursor<Vec<u8>>> {
    if fs::metadata(path)?.len() > MAX_TEXT_BYTES {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    let mut text = fs::read(path)?;
    text.retain(|byte| *byte != b'\r');
    Ok(Cursor::new(text))
}

fn file_decoder(
    path: &Path,
    format: OtherFormat,
) -> image::ImageResult<Box<dyn image::ImageDecoder>> {
    if fs::metadata(path)?.len() > MAX_DECODE_BYTES {
        return Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge).into());
    }
    let file = BufReader::new(fs::File::open(path)?);
    Ok(match format {
        OtherFormat::AppleIcon => Box::new(icns::IcnsDecoder::new_with_decode_func(
            file,
            Box::new(decode_icon_member),
        )?),
        OtherFormat::Jpeg2000 => Box::new(Jp2Decoder::new(file)?),
        OtherFormat::Otb => Box::new(otb::OtbDecoder::new(file)?),
        OtherFormat::Pcx => Box::new(pcx::PCXDecoder::new(file)?),
        OtherFormat::Sgi => Box::new(sgi::SgiDecoder::new(file)?),
        OtherFormat::Wbmp => Box::new(wbmp::WbmpDecoder::new(file)?),
        OtherFormat::Xbm => Box::new(xbm::XbmDecoder::new(drawing_text(path)?)?),
        OtherFormat::Xpm => Box::new(xpm::XpmDecoder::new(drawing_text(path)?)?),
        _ => Box::new(dds::DdsDecoder::new(file)?),
    })
}

pub(super) fn decode(
    path: &Path,
    format: OtherFormat,
    should_cancel: &impl Fn() -> bool,
    request: &DecodeRequest,
) -> ImageResult<ImageDocument> {
    let source = ImageSource::open(path)?;
    let mut hdr = false;
    let (picture, memory) = match format {
        OtherFormat::Cursor => decode_with(
            IcoDecoder::new(Cursor::new(cursor_as_icon(path)?)).map_err(library_error)?,
            request,
        )?,
        OtherFormat::Layered => decode_with(
            PngDecoder::new(Cursor::new(merged_picture(path)?)).map_err(library_error)?,
            request,
        )?,
        OtherFormat::Photoshop => {
            let decoded = photoshop::decode(path, should_cancel, request)?;
            hdr = decoded.hdr;
            (decoded.image, decoded.memory)
        }
        OtherFormat::Metafile => {
            let (picture, memory) = metafile::decode(path)?;
            (image::DynamicImage::ImageRgba8(picture), memory)
        }
        _ => {
            let decoder = file_decoder(path, format).map_err(library_error)?;
            decode_with(decoder, request)?
        }
    };
    builtin_codec::document_from(path, source, picture, hdr, memory, should_cancel, request)
}

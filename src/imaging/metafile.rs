//! Windows drawings, EMF and WMF, played by GDI over white paper.
use super::*;
use image::RgbaImage;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
    DeleteDC, DeleteEnhMetaFile, DeleteObject, ENHMETAHEADER, GdiFlush, GetEnhMetaFileHeader,
    HBITMAP, HDC, HENHMETAFILE, MM_ANISOTROPIC, PlayEnhMetaFile, SelectObject, SetEnhMetaFileBits,
};
use windows::Win32::System::DataExchange::{METAFILEPICT, SetWinMetaFileBits};

const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// Drawings have no pixels. Small ones are enlarged so that they look sharp.
const MIN_SIDE: f64 = 1024.0;
const MAX_SIDE: f64 = 8192.0;
const PLACEABLE_KEY: [u8; 4] = 0x9ac6_cdd7u32.to_le_bytes();

struct Drawing(HENHMETAFILE);
impl Drop for Drawing {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteEnhMetaFile(Some(self.0));
        }
    }
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            // A bitmap can only be deleted once its context is gone.
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

fn unreadable() -> ImageError {
    ImageError("No se pudo leer el dibujo de Windows.".into())
}

/// Some drawings have no orders for GDI, which would show an empty page. They
/// say it in a comment after the header.
fn needs_gdi_plus(data: &[u8]) -> bool {
    const COMMENT: [u8; 4] = 70u32.to_le_bytes();
    const PLUS_HEADER: [u8; 2] = 0x4001u16.to_le_bytes();
    let comment = data
        .get(4..8)
        .and_then(|size| size.try_into().ok())
        .and_then(|size| data.get(u32::from_le_bytes(size) as usize..));
    comment.is_some_and(|comment| {
        comment.starts_with(&COMMENT)
            && comment.get(12..16) == Some(b"EMF+")
            && comment.get(16..18) == Some(&PLUS_HEADER)
            && comment.get(18).is_some_and(|flags| flags & 1 == 0)
    })
}

fn open(data: &[u8]) -> ImageResult<Drawing> {
    let word = |at: usize| Some(i16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]));
    let drawing = if data.get(40..44) == Some(b" EMF") {
        if needs_gdi_plus(data) {
            return Err(ImageError(
                "Este dibujo EMF usa solo órdenes de GDI+, que no son compatibles.".into(),
            ));
        }
        unsafe { SetEnhMetaFileBits(data) }
    } else if data.starts_with(&PLACEABLE_KEY) {
        // This header, which GDI does not know, says the size on paper.
        let side = |from, to| Some((f64::from(word(to)?) - f64::from(word(from)?)).abs());
        let (width, height) = side(6, 10).zip(side(8, 12)).ok_or_else(unreadable)?;
        let inch = word(14).filter(|inch| *inch > 0).ok_or_else(unreadable)?;
        let hundredths = |value: f64| (value * 2540.0 / f64::from(inch)) as i32;
        let paper = METAFILEPICT {
            mm: MM_ANISOTROPIC.0,
            xExt: hundredths(width),
            yExt: hundredths(height),
            ..Default::default()
        };
        unsafe { SetWinMetaFileBits(&data[22..], None, Some(&paper)) }
    } else {
        unsafe { SetWinMetaFileBits(data, None, None) }
    };
    if drawing.is_invalid() {
        Err(unreadable())
    } else {
        Ok(Drawing(drawing))
    }
}

/// Size on paper at 96 points per inch, within reasonable limits.
fn drawing_size(drawing: &Drawing) -> ImageResult<(u32, u32)> {
    let mut header = ENHMETAHEADER::default();
    let size = size_of::<ENHMETAHEADER>() as u32;
    if unsafe { GetEnhMetaFileHeader(drawing.0, size, Some(&mut header)) } == 0 {
        return Err(unreadable());
    }
    let side = |from: i32, to: i32| (f64::from(to) - f64::from(from)) * 96.0 / 2540.0;
    let width = side(header.rclFrame.left, header.rclFrame.right);
    let height = side(header.rclFrame.top, header.rclFrame.bottom);
    if width <= 0.0 || height <= 0.0 {
        return Err(unreadable());
    }
    let longest = width.max(height);
    let scale = longest.clamp(MIN_SIDE, MAX_SIDE) / longest;
    let pixels = |side: f64| ((side * scale).round() as u32).max(1);
    Ok((pixels(width), pixels(height)))
}

pub(super) fn decode(path: &Path) -> ImageResult<(RgbaImage, crate::resources::Reservation)> {
    if fs::metadata(path)?.len() > MAX_FILE_BYTES {
        return Err(ImageError("El dibujo supera el límite de 64 MiB.".into()));
    }
    let drawing = open(&fs::read(path)?)?;
    let (width, height) = drawing_size(&drawing)?;
    let length = width as usize * height as usize * 4;
    // One copy belongs to GDI and the other one to the result.
    let memory = crate::resources::cpu_budget().reserve(length * 2)?;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let dc = unsafe { CreateCompatibleDC(None) };
    if dc.is_invalid() {
        return Err(unreadable());
    }
    let mut surface = Surface {
        dc,
        bitmap: HBITMAP::default(),
    };
    surface.bitmap =
        unsafe { CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)? };
    if bits.is_null() {
        return Err(unreadable());
    }
    let bounds = windows::Win32::Foundation::RECT {
        left: 0,
        top: 0,
        right: width as i32,
        bottom: height as i32,
    };
    // SAFETY: the section holds `length` bytes until `surface` is dropped, and
    // GDI has finished drawing after the flush.
    let pixels = unsafe {
        SelectObject(dc, surface.bitmap.into());
        std::ptr::write_bytes(bits.cast::<u8>(), 255, length);
        // Some valid drawings contain orders that GDI skips and reports.
        let _ = PlayEnhMetaFile(dc, drawing.0, &bounds);
        let _ = GdiFlush();
        std::slice::from_raw_parts(bits.cast::<u8>(), length)
    };
    let mut rgba = Vec::with_capacity(length);
    for [blue, green, red, _] in pixels.as_chunks::<4>().0 {
        rgba.extend_from_slice(&[*red, *green, *blue, 255]);
    }
    let picture = RgbaImage::from_raw(width, height, rgba).ok_or_else(unreadable)?;
    Ok((picture, memory))
}

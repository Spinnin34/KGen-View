use std::{mem::size_of, ptr, slice};

use windows::Win32::{
    Foundation::{POINT, RECT},
    Graphics::Gdi::{
        AC_SRC_OVER, AlphaBlend, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLACKNESS, BLENDFUNCTION,
        BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, ExcludeClipRect, GdiFlush, GetDC, GetPixel, HBITMAP, HDC, HGDIOBJ, PatBlt,
        ReleaseDC, RestoreDC, SRCCOPY, SaveDC, SelectObject,
    },
    UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    },
};

use super::DESKTOP_SHADE_ALPHA;
use crate::resources::{CPU_LIMIT, Reservation, cpu_budget};

#[path = "dxgi.rs"]
mod dxgi;

pub(super) fn intersect(a: RECT, b: RECT) -> RECT {
    RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    }
}

pub(super) fn dimensions(rect: RECT) -> (i32, i32) {
    (
        rect.right.saturating_sub(rect.left),
        rect.bottom.saturating_sub(rect.top),
    )
}

fn pixel_length(width: i32, height: i32) -> Result<usize, String> {
    if width <= 0 || height <= 0 {
        return Err("El área seleccionada está vacía.".into());
    }
    let length = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|&bytes| bytes <= CPU_LIMIT / 2)
        .ok_or("El área seleccionada supera el límite de memoria de captura (256 MiB).")?;
    Ok(length)
}

/// Captures the virtual desktop into a temporary DIB and discards it on exit.
pub(super) fn benchmark_capture(backend: &str) -> Result<(), String> {
    use std::time::Instant;

    let backend = match backend {
        "dxgi" | "bitblt" => backend,
        _ => return Err("El backend de captura debe ser dxgi o bitblt.".into()),
    };
    let left = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let top = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) };
    let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) };
    let desktop = RECT {
        left,
        top,
        right: left.saturating_add(width),
        bottom: top.saturating_add(height),
    };
    let started = Instant::now();
    let mut bitmap = Dib::new(width, height)?;
    let _ = unsafe { GdiFlush() };
    if backend == "dxgi" {
        dxgi::capture(desktop, bitmap.pixels_mut())?;
        if !bitmap
            .pixels_mut()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[..3] != [0, 0, 0])
        {
            return Err("DXGI returned a completely black image.".into());
        }
    } else {
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() {
                return Err("The desktop DC is unavailable for capture.".into());
            }
            let result = BitBlt(
                bitmap.dc,
                0,
                0,
                width,
                height,
                Some(screen),
                desktop.left,
                desktop.top,
                SRCCOPY | CAPTUREBLT,
            );
            let _ = ReleaseDC(None, screen);
            result.map_err(|error| format!("The desktop could not be read: {error}"))?;
            if !GdiFlush().as_bool() {
                return Err("The desktop blit did not finish successfully.".into());
            }
        }
    }
    let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    let memory = crate::diagnostics::process_memory_snapshot()?;
    println!(
        "{{\"backend\":\"{backend}\",\"elapsed_ms\":{elapsed_ms:.3},\"width\":{},\"height\":{},\"pixel_bytes\":{},\"private_bytes\":{},\"peak_private_bytes\":{},\"peak_working_set_bytes\":{},\"managed_peak_bytes\":{}}}",
        width,
        height,
        bitmap.length,
        memory.private_bytes,
        memory.peak_private_bytes,
        memory.peak_working_set_bytes,
        cpu_budget().peak()
    );
    Ok(())
}

pub(super) struct CapturePixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
    _memory: Reservation,
}

pub(super) fn sample_color(frame: Option<&DesktopFrame>, point: POINT) -> Result<[u8; 4], String> {
    let color = unsafe {
        if let Some(frame) = frame {
            GetPixel(
                frame.screen.dc,
                point.x - frame.desktop.left,
                point.y - frame.desktop.top,
            )
        } else {
            let dc = GetDC(None);
            if dc.is_invalid() {
                return Err("No se pudo acceder al escritorio.".into());
            }
            let pixel = GetPixel(dc, point.x, point.y);
            let _ = ReleaseDC(None, dc);
            pixel
        }
    };
    if color.0 == u32::MAX {
        return Err("No se pudo leer el color de ese punto.".into());
    }
    let [r, g, b, _] = color.0.to_le_bytes();
    Ok([b, g, r, 255])
}

pub(super) fn color_hex(bgra: [u8; 4]) -> String {
    format!("#{:02X}{:02X}{:02X}", bgra[2], bgra[1], bgra[0])
}

pub(super) struct DesktopFrame {
    screen: Dib,
    desktop: RECT,
    shade: Option<Dib>,
}

impl DesktopFrame {
    pub(super) fn grab(desktop: RECT, frozen: bool) -> Result<Self, String> {
        let (width, height) = dimensions(desktop);
        let mut bitmap = Dib::new(width, height)?;
        // Flush GDI before accessing the shared DIB bits directly.
        let _ = unsafe { GdiFlush() };
        let dxgi_result = dxgi::capture(desktop, bitmap.pixels_mut()).and_then(|()| {
            if bitmap
                .pixels_mut()
                .as_chunks::<4>()
                .0
                .iter()
                .any(|pixel| pixel[..3] != [0, 0, 0])
            {
                Ok(())
            } else {
                Err("DXGI devolvió una imagen completamente negra.".to_owned())
            }
        });
        if let Err(dxgi_error) = dxgi_result {
            if crate::diagnostics::enabled() {
                eprintln!(
                    "KGen View capture: DXGI unavailable, falling back to BitBlt ({dxgi_error})"
                );
            }
            unsafe {
                let screen = GetDC(None);
                if screen.is_invalid() {
                    return Err(
                        "No se pudo acceder al escritorio para capturar la selección.".into(),
                    );
                }
                let result = BitBlt(
                    bitmap.dc,
                    0,
                    0,
                    width,
                    height,
                    Some(screen),
                    desktop.left,
                    desktop.top,
                    SRCCOPY | CAPTUREBLT,
                );
                let _ = ReleaseDC(None, screen);
                result.map_err(|error| {
                    format!("No se pudo leer la imagen de la pantalla: {error}; DXGI: {dxgi_error}")
                })?;
            }
        }
        let shade = if frozen {
            // Precompose the dimmed desktop once, never blend the whole
            // bounding rectangle on every pointer event.
            let shade = Dib::new(width, height)?;
            unsafe {
                PatBlt(shade.dc, 0, 0, width, height, BLACKNESS)
                    .ok()
                    .map_err(|error| error.to_string())?;
                AlphaBlend(
                    shade.dc,
                    0,
                    0,
                    width,
                    height,
                    bitmap.dc,
                    0,
                    0,
                    width,
                    height,
                    BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        SourceConstantAlpha: 255 - DESKTOP_SHADE_ALPHA,
                        ..Default::default()
                    },
                )
                .ok()
                .map_err(|error| error.to_string())?;
            }
            Some(shade)
        } else {
            None
        };
        Ok(Self {
            screen: bitmap,
            desktop,
            shade,
        })
    }

    pub(super) fn into_pixels(mut self, rect: RECT) -> Result<CapturePixels, String> {
        // Release the display copy before reserving the output, including full desktop saves.
        self.shade = None;
        self.pixels(rect)
    }

    pub(super) fn pixels(&self, rect: RECT) -> Result<CapturePixels, String> {
        let rect = intersect(self.desktop, rect);
        let (width, height) = dimensions(rect);
        let length = pixel_length(width, height)?;
        let memory = cpu_budget().reserve(length).map_err(str::to_string)?;
        let mut bgra = Vec::new();
        bgra.try_reserve_exact(length)
            .map_err(|_| "No se pudo reservar memoria para la captura.")?;
        if !unsafe { GdiFlush() }.as_bool() {
            return Err("No se pudo completar la lectura de la captura.".into());
        }
        let source = unsafe { slice::from_raw_parts(self.screen.pixels, self.screen.length) };
        let stride = (self.desktop.right - self.desktop.left) as usize * 4;
        let first = (rect.top - self.desktop.top) as usize * stride
            + (rect.left - self.desktop.left) as usize * 4;
        let row = width as usize * 4;
        for y in 0..height as usize {
            let offset = first + y * stride;
            bgra.extend_from_slice(&source[offset..offset + row]);
        }
        for pixel in bgra.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(CapturePixels {
            width: width as u32,
            height: height as u32,
            bgra,
            _memory: memory,
        })
    }

    pub(super) fn paint(&self, target: HDC, dirty: RECT, selection: Option<RECT>) {
        let copy = |source: &Dib, area: RECT| {
            let (width, height) = dimensions(area);
            if width > 0 && height > 0 {
                let _ = unsafe {
                    BitBlt(
                        target,
                        area.left,
                        area.top,
                        width,
                        height,
                        Some(source.dc),
                        area.left,
                        area.top,
                        SRCCOPY,
                    )
                };
            }
        };
        let Some(shade) = &self.shade else {
            copy(&self.screen, dirty);
            return;
        };
        let Some(rect) = selection else {
            copy(shade, dirty);
            return;
        };
        unsafe {
            let saved = SaveDC(target);
            if saved != 0 {
                ExcludeClipRect(target, rect.left, rect.top, rect.right, rect.bottom);
                copy(shade, dirty);
                let _ = RestoreDC(target, saved);
            } else {
                copy(shade, dirty);
            }
        }
        copy(&self.screen, intersect(rect, dirty));
    }
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: *const u8,
    length: usize,
    _memory: Reservation,
}

impl Dib {
    fn new(width: i32, height: i32) -> Result<Self, String> {
        let length = pixel_length(width, height)?;
        let memory = cpu_budget().reserve(length).map_err(str::to_string)?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.is_invalid() {
                return Err("No se pudo preparar la captura de pantalla.".into());
            }
            let mut pixels = ptr::null_mut();
            let bitmap =
                match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0) {
                    Ok(bitmap) => bitmap,
                    Err(error) => {
                        let _ = DeleteDC(dc);
                        return Err(format!(
                            "No se pudo reservar memoria para la captura: {error}"
                        ));
                    }
                };
            let previous = SelectObject(dc, HGDIOBJ(bitmap.0));
            if previous.is_invalid() || pixels.is_null() {
                let _ = DeleteDC(dc);
                let _ = DeleteObject(HGDIOBJ(bitmap.0));
                return Err("No se pudo preparar la imagen de captura.".into());
            }
            Ok(Self {
                dc,
                bitmap,
                previous,
                pixels: pixels.cast(),
                length,
                _memory: memory,
            })
        }
    }

    fn pixels_mut(&mut self) -> &mut [u8] {
        // The DIB section owns a stable, uniquely accessed buffer for its lifetime.
        unsafe { slice::from_raw_parts_mut(self.pixels.cast_mut(), self.length) }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            let _ = SelectObject(self.dc, self.previous);
            let _ = DeleteObject(HGDIOBJ(self.bitmap.0));
            let _ = DeleteDC(self.dc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frozen_crop_uses_desktop_coordinates_and_correct_rows() {
        let bitmap = Dib::new(4, 3).unwrap();
        let _ = unsafe { GdiFlush() };
        for y in 0..3 {
            for x in 0..4 {
                let offset = (y * 4 + x) * 4;
                unsafe {
                    bitmap
                        .pixels
                        .cast_mut()
                        .add(offset)
                        .write((y * 10 + x) as u8)
                };
            }
        }
        let desktop = RECT {
            left: -4,
            top: -3,
            right: 0,
            bottom: 0,
        };
        let frame = DesktopFrame {
            screen: bitmap,
            desktop,
            shade: None,
        };
        assert_eq!(
            sample_color(Some(&frame), POINT { x: -3, y: -2 }).unwrap()[0],
            11
        );
        assert!(sample_color(Some(&frame), POINT { x: 0, y: -2 }).is_err());
        let crop = frame
            .pixels(RECT {
                left: -3,
                top: -2,
                right: 2,
                bottom: 0,
            })
            .unwrap();
        assert_eq!((crop.width, crop.height), (3, 2));
        let (pixels, _) = crop.bgra.as_chunks::<4>();
        assert_eq!(
            pixels.iter().map(|pixel| pixel[0]).collect::<Vec<_>>(),
            [11, 12, 13, 21, 22, 23]
        );
        assert!(pixels.iter().all(|pixel| pixel[3] == 255));
    }

    #[test]
    fn oversized_or_empty_capture_returns_an_error() {
        assert!(pixel_length(0, 3840).is_err());
        assert!(pixel_length(16384, 16384).is_err());
        assert_eq!(pixel_length(3840, 2160).unwrap(), 33_177_600);
    }

    #[test]
    fn sampled_bgra_pixel_formats_as_rgb_hex() {
        assert_eq!(color_hex([0x33, 0x22, 0x11, 0xff]), "#112233");
    }
}

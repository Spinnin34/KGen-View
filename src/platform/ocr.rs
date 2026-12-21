//! Text recognition with the engine and the languages installed in Windows.
use crate::imaging::{
    DecodeRequest, EditOperation, ImageDocument, ResampleFilter, ResizeOptions, fitted_size,
};
use windows::{
    Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
};

/// Reads one part of the image with its pending edits. The text is empty when
/// there is nothing to read.
pub fn read(
    document: ImageDocument,
    region: Option<(u32, u32, u32, u32)>,
    cancel: impl Fn() -> bool + Send,
) -> Result<String, String> {
    // Windows Runtime waits must not block the apartment of the file worker.
    std::thread::scope(|scope| {
        scope
            .spawn(move || {
                let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
                let result = recognize(document, region, &cancel);
                if initialized {
                    unsafe { CoUninitialize() };
                }
                result
            })
            .join()
            .unwrap_or_else(|_| Err("El lector de texto se ha interrumpido.".into()))
    })
}

fn recognize(
    mut document: ImageDocument,
    region: Option<(u32, u32, u32, u32)>,
    cancel: &impl Fn() -> bool,
) -> Result<String, String> {
    // Windows reports a missing engine as an error without details.
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| {
        "Windows no tiene instalado el reconocimiento de texto para tus idiomas. Añádelo en Configuración → Hora e idioma → Idioma y región."
            .to_owned()
    })?;
    if let Some((left, top, right, bottom)) = region {
        document.crop(left, top, right, bottom);
    }
    let size = document.view_dimensions();
    let limit = OcrEngine::MaxImageDimension().unwrap_or(2600);
    let target = reading_size(size, limit);
    if target != size {
        document.apply_edit(EditOperation::Resize {
            size: target,
            options: ResizeOptions {
                ai: None,
                filter: ResampleFilter::Cubic,
                linear_light: false,
                sharpen: false,
                dpi: None,
            },
        });
    }
    let rendered = document
        .render_view(DecodeRequest::original(document.frame_index), cancel, None)
        .map_err(|error| error.to_string())?;
    let frame = rendered.current_frame();
    let gray: Vec<u8> = frame
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[blue, green, red, alpha]| {
            let light = u32::from(blue) * 29 + u32::from(green) * 150 + u32::from(red) * 77;
            // Transparent pixels show the white paper behind the text.
            ((light >> 8) + 255 - u32::from(alpha)).min(255) as u8
        })
        .collect();
    let lines = || -> windows::core::Result<Vec<String>> {
        let writer = DataWriter::new()?;
        writer.WriteBytes(&gray)?;
        let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Gray8,
            frame.width as i32,
            frame.height as i32,
        )?;
        engine
            .RecognizeAsync(&bitmap)?
            .join()?
            .Lines()?
            .into_iter()
            .map(|line| Ok(line.Text()?.to_string()))
            .collect()
    };
    lines()
        .map(|lines| lines.join("\r\n"))
        .map_err(|error| format!("No se pudo leer el texto: {error}"))
}

/// The engine misses small print, so small areas are enlarged first.
fn reading_size(size: (u32, u32), limit: u32) -> (u32, u32) {
    let longest = size.0.max(size.1);
    if longest > limit {
        return fitted_size(size, (limit, limit), crate::resources::CPU_LIMIT);
    }
    let scale = match longest {
        0..=700 => 3,
        701..=1600 => 2,
        _ => 1,
    }
    .min(limit / longest.max(1))
    .max(1);
    (size.0 * scale, size.1 * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_areas_grow_and_large_ones_fit_the_engine() {
        assert_eq!(reading_size((200, 40), 10_000), (600, 120));
        assert_eq!(reading_size((1200, 40), 2_000), (1200, 40));
        assert_eq!(reading_size((8_000, 4_000), 2_000), (2_000, 1_000));
    }

    #[test]
    #[ignore = "Needs a text recognition language and KGEN_OCR_IMAGE"]
    fn reads_an_image() {
        let path = std::env::var_os("KGEN_OCR_IMAGE").unwrap();
        let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let document = ImageDocument::decode(std::path::Path::new(&path)).unwrap();
        println!("{}", read(document, None, || false).unwrap());
        if initialized {
            unsafe { CoUninitialize() };
        }
    }
}

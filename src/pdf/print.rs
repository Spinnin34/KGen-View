//! Printing, one page at a time so that the document can still be read meanwhile.

use std::{collections::VecDeque, ffi::c_void};

use pdfium_render::prelude::PdfDocument;
use windows::Win32::{
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteDC, GetDeviceCaps, HALFTONE,
        HDC, HORZRES, LOGPIXELSX, SRCCOPY, SetStretchBltMode, StretchDIBits, VERTRES,
    },
    Storage::Xps::{AbortDoc, DOCINFOW, EndDoc, EndPage, StartDocW, StartPage},
};

use super::worker::render_print_page;

/// Resolution that is enough for text on paper.
const PRINT_DPI: f32 = 300.0;

/// What the Windows print dialog returned. It owns the printer context.
pub(crate) struct PrintSettings {
    pub hdc: PrinterDc,
    pub title: String,
    pub first: usize,
    pub last: usize,
    pub copies: usize,
    pub collate: bool,
}

pub(crate) struct PrinterDc(usize);

impl PrinterDc {
    pub fn new(hdc: HDC) -> Self {
        Self(hdc.0 as usize)
    }

    fn get(&self) -> HDC {
        HDC(self.0 as *mut c_void)
    }
}

impl Drop for PrinterDc {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.get());
        }
    }
}

fn page_order(first: usize, last: usize, copies: usize, collate: bool) -> VecDeque<usize> {
    let copies = copies.clamp(1, 999);
    if collate {
        (0..copies).flat_map(|_| first..=last).collect()
    } else {
        (first..=last)
            .flat_map(|page| std::iter::repeat_n(page, copies))
            .collect()
    }
}

pub(super) struct PrintJob {
    pub generation: u64,
    /// Kept here when the viewer closes the document before the end.
    pub document: Option<PdfDocument<'static>>,
    settings: PrintSettings,
    pages: VecDeque<usize>,
    started: bool,
    finished: bool,
}

impl PrintJob {
    pub fn new(generation: u64, settings: PrintSettings) -> Self {
        Self {
            generation,
            document: None,
            pages: page_order(
                settings.first,
                settings.last,
                settings.copies,
                settings.collate,
            ),
            settings,
            started: false,
            finished: false,
        }
    }

    /// Prints the next page. The job is over when the result is true.
    pub fn step(&mut self, open: Option<&PdfDocument<'static>>) -> Result<bool, String> {
        let document = match (&self.document, open) {
            (Some(document), _) => document,
            (None, Some(document)) => document,
            (None, None) => return Err("El documento se cerró antes de imprimir.".into()),
        };
        let hdc = self.settings.hdc.get();
        if !self.started {
            let title: Vec<u16> = self.settings.title.encode_utf16().chain([0]).collect();
            let info = DOCINFOW {
                cbSize: size_of::<DOCINFOW>() as i32,
                lpszDocName: windows::core::PCWSTR(title.as_ptr()),
                ..Default::default()
            };
            if unsafe { StartDocW(hdc, &info) } <= 0 {
                return Err("Windows no pudo iniciar la impresión.".into());
            }
            self.started = true;
        }
        if let Some(page) = self.pages.pop_front() {
            print_page(document, hdc, page)?;
        }
        if !self.pages.is_empty() {
            return Ok(false);
        }
        self.finished = true;
        if unsafe { EndDoc(hdc) } <= 0 {
            return Err("Windows no pudo terminar la impresión.".into());
        }
        Ok(true)
    }
}

impl Drop for PrintJob {
    fn drop(&mut self) {
        if self.started && !self.finished {
            unsafe {
                let _ = AbortDoc(self.settings.hdc.get());
            }
        }
    }
}

fn print_page(document: &PdfDocument<'_>, hdc: HDC, page: usize) -> Result<(), String> {
    let caps = |index| unsafe { GetDeviceCaps(Some(hdc), index) };
    let dpi = caps(LOGPIXELSX).max(72) as f32;
    let area = (caps(HORZRES).max(1), caps(VERTRES).max(1));
    let quality = (PRINT_DPI / dpi).min(1.0);
    let limit = (area.0 as f32 * quality, area.1 as f32 * quality);
    let pixels = render_print_page(document, page, limit)?;
    let scale = (area.0 as f32 / pixels.width as f32).min(area.1 as f32 / pixels.height as f32);
    let width = (pixels.width as f32 * scale).round().max(1.0) as i32;
    let height = (pixels.height as f32 * scale).round().max(1.0) as i32;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: pixels.width as i32,
            biHeight: -(pixels.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    if unsafe { StartPage(hdc) } <= 0 {
        return Err("Windows no pudo iniciar una página impresa.".into());
    }
    let copied = unsafe {
        SetStretchBltMode(hdc, HALFTONE);
        StretchDIBits(
            hdc,
            (area.0 - width) / 2,
            (area.1 - height) / 2,
            width,
            height,
            0,
            0,
            pixels.width as i32,
            pixels.height as i32,
            Some(pixels.bgra.as_ptr().cast()),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        )
    };
    if copied == 0 || unsafe { EndPage(hdc) } <= 0 {
        return Err("Windows no pudo enviar una página a la impresora.".into());
    }
    Ok(())
}

#[test]
fn copies_follow_the_collate_option() {
    assert_eq!(page_order(1, 2, 2, true), [1, 2, 1, 2]);
    assert_eq!(page_order(1, 2, 2, false), [1, 1, 2, 2]);
    assert_eq!(page_order(4, 4, 0, true), [4]);
}

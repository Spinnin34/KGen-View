//! Modes in which the next click or drag over the image picks something.
use super::*;
use crate::ui::{
    color_text::ColorFormat,
    layout::PxRect,
    theme::{MenuPalette, rgb},
};
use aux_render::{AuxKind, AuxRequest, AuxResult, AuxSource};
use windows::Win32::Graphics::{
    Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP, DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app::controller) enum Picker {
    Text,
    Color,
}

impl AppState {
    pub(super) fn start_picker(&mut self, picker: Picker) {
        if self.cancel_picker(picker) || !self.shows_images() || self.load_started.is_some() {
            return;
        }
        self.cancel_canvas_pick();
        self.close_compare();
        if self.document.is_none() || self.gallery.open || self.file_busy {
            return;
        }
        self.picker = Some(picker);
        self.show_picker_hint();
    }

    fn show_picker_hint(&mut self) {
        let hint = match self.picker {
            Some(Picker::Text) => self.lang().pick(
                "Arrastra sobre el texto para copiarlo. Intro lee toda la imagen y Esc cancela.",
                "Drag over the text to copy it. Enter reads the whole image and Esc cancels.",
            ),
            Some(Picker::Color) => self.lang().pick(
                "Haz clic para copiar el color. Esc cancela.",
                "Click to copy the color. Esc cancels.",
            ),
            None => return,
        };
        self.update_status(Some(hint));
    }

    /// Returns true when that mode was active.
    fn cancel_picker(&mut self, picker: Picker) -> bool {
        self.picker == Some(picker) && self.leave_picker()
    }

    pub(super) fn leave_picker(&mut self) -> bool {
        let active = self.picker.take().is_some();
        if active {
            self.hovered_color = None;
            self.invalidate();
            self.update_status(None);
        }
        active
    }

    pub(super) fn picker_key(&mut self, key: u32) -> bool {
        match self.picker {
            Some(_) if key == u32::from(VK_ESCAPE.0) => self.leave_picker(),
            Some(Picker::Text) if key == 0x0D => {
                self.read_text_in(None);
                true
            }
            _ => false,
        }
    }

    /// Shows a cross over the image while something can be picked.
    pub(super) fn picker_cursor(&self) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, IDC_CROSS, SetCursor};
        if self.picker.is_none() {
            return false;
        }
        let mut point = POINT::default();
        let area = self.image_area();
        unsafe {
            if GetCursorPos(&mut point).is_err()
                || !ScreenToClient(self.hwnd, &mut point).as_bool()
                || !(area.top..area.bottom).contains(&point.y)
            {
                return false;
            }
            if let Ok(cursor) = LoadCursorW(None, IDC_CROSS) {
                SetCursor(Some(cursor));
            }
        }
        true
    }

    /// Takes a finished drag. Returns false to let it zoom as usual.
    pub(super) fn pick_region(&mut self, region: Option<(u32, u32, u32, u32)>) -> bool {
        if self.picker != Some(Picker::Text) {
            return false;
        }
        if region.is_some() {
            self.read_text_in(region);
        }
        true
    }

    pub(super) fn hover_color(&mut self, point: POINT) {
        if self.picker == Some(Picker::Color) {
            self.hovered_color = self.color_at(point).map(|(_, color)| (point, color));
            self.invalidate();
        }
    }

    /// Takes a click. A reduced view mixes neighbouring pixels, so the exact one
    /// is read from the image.
    pub(super) fn pick_color(&mut self, point: POINT) -> bool {
        if self.picker != Some(Picker::Color) {
            return false;
        }
        let Some(((x, y), color)) = self.color_at(point) else {
            return false;
        };
        self.leave_picker();
        let Some(document) = self
            .document
            .as_ref()
            .filter(|_| self.adjust_window.0.is_null() && self.zoom < 1.0)
        else {
            self.copy_color(color);
            return true;
        };
        let mut request = DecodeRequest::preview((1, 1));
        request.region = Some((x, y, x + 1, y + 1));
        request.page = self.requested_page;
        let work = AuxRequest {
            kind: AuxKind::Pixel,
            id: u64::from(u32::from_be_bytes([0, color[0], color[1], color[2]])),
            source: AuxSource::Document(Box::new(document.clone())),
            request,
        };
        let language = self.lang();
        self.aux.submit(work, self.hwnd, language);
        true
    }

    pub(super) fn accept_pixel(&mut self, payload: AuxResult) {
        // The color on screen travels in the identifier, for a failed reading.
        let [_, red, green, blue] = (payload.id as u32).to_be_bytes();
        let exact = payload
            .result
            .ok()
            .and_then(|document| editing::frame_color(document.current_frame(), 0, 0));
        self.copy_color(exact.unwrap_or([red, green, blue]));
    }

    fn copy_color(&mut self, color: [u8; 3]) {
        let text = Settings::color_format().text(color);
        match crate::platform::clipboard::try_copy_text(self.hwnd, &text) {
            Ok(()) => {
                let label = self.lang().pick("Color copiado", "Color copied");
                self.update_status(Some(&format!("{label}: {text}")));
            }
            Err(error) => self.show_error(&error),
        }
    }

    pub(super) fn set_color_format(&mut self, format: ColorFormat) {
        Settings::set_color_format(format);
        self.invalidate();
    }

    /// The color under the pointer, next to it.
    pub(super) fn draw_hovered_color(&mut self, target: &ID2D1HwndRenderTarget, scale: f32) {
        let Some((point, color)) = self.hovered_color else {
            return;
        };
        let area = self.image_area();
        let palette = MenuPalette::for_dark(self.settings.is_dark());
        let (width, height, gap) = (172.0 * scale, 30.0 * scale, 16.0 * scale);
        // Changes side near the edges to stay visible.
        let place = |at: i32, size: f32, limit: i32| {
            let at = at as f32;
            if at + gap + size > limit as f32 {
                at - gap - size
            } else {
                at + gap
            }
        };
        let left = place(point.x, width, area.right);
        let top = place(point.y, height, area.bottom);
        let card = PxRect::new(left, top, left + width, top + height);
        let edge = 5.0 * scale;
        let swatch = PxRect::new(
            left + edge,
            top + edge,
            left + height - edge,
            top + height - edge,
        );
        let label = PxRect::new(swatch.right + edge, top, card.right - edge, card.bottom);
        let text: Vec<u16> = Settings::color_format()
            .text(color)
            .encode_utf16()
            .collect();
        let value = u32::from_be_bytes([0, color[0], color[1], color[2]]);
        let (Some(fonts), Ok(brush)) = (self.chrome.fonts(scale), unsafe {
            target.CreateSolidColorBrush(&rgb(palette.surface), None)
        }) else {
            return;
        };
        unsafe {
            target.FillRoundedRectangle(&card.as_rounded(4.0 * scale), &brush);
            brush.SetColor(&rgb(value));
            target.FillRectangle(&swatch.as_d2d(), &brush);
            brush.SetColor(&rgb(palette.text));
            target.DrawRectangle(&swatch.as_d2d(), &brush, 1.0, None);
            target.DrawText(
                &text,
                &fonts.label,
                &label.as_d2d(),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn read_text_in(&mut self, region: Option<(u32, u32, u32, u32)>) {
        self.picker = None;
        let Some(document) = self.document.as_ref().map(ImageDocument::export_snapshot) else {
            return;
        };
        self.file_busy = self
            .file_service
            .submit(FileTask::ReadText { document, region });
        if self.file_busy {
            let message = self.lang().pick("Leyendo el texto…", "Reading the text…");
            self.update_status(Some(message));
        }
    }

    pub(super) fn accept_text(&self, result: Result<String, String>) -> Result<String, String> {
        let text = result?;
        let language = self.lang();
        if text.trim().is_empty() {
            return Ok(language
                .pick(
                    "No se ha encontrado texto en esa zona",
                    "No text was found in that area",
                )
                .into());
        }
        crate::platform::clipboard::try_copy_text(self.hwnd, &text)?;
        let label = language.pick("Texto copiado", "Text copied");
        Ok(format!("{label}: {}", preview(&text)))
    }
}

/// The first words, on one line.
fn preview(text: &str) -> String {
    const LENGTH: usize = 70;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= LENGTH {
        line
    } else {
        line.chars().take(LENGTH).chain(['…']).collect()
    }
}

#[test]
fn text_preview_is_one_short_line() {
    assert_eq!(preview("Hola\r\n  mundo"), "Hola mundo");
    assert_eq!(preview(&"a".repeat(200)).chars().count(), 71);
}

#[test]
fn reduced_views_still_give_the_exact_pixel() {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let path = std::env::temp_dir().join(format!("kgen-pixel-{}.png", std::process::id()));
    image::RgbImage::from_fn(400, 300, |x, y| {
        image::Rgb([(x % 251) as u8, (y % 241) as u8, ((x + y) % 2 * 200) as u8])
    })
    .save(&path)
    .unwrap();
    let factory = ImageDocument::create_wic_factory().ok();
    let decode = |request: &DecodeRequest| {
        ImageDocument::decode_request(&path, &|| false, factory.as_ref(), request).unwrap()
    };
    let document = decode(&DecodeRequest::preview((100, 75)));
    let mut request = DecodeRequest::preview((1, 1));
    request.region = Some((123, 45, 124, 46));
    let pixel = document
        .render_view(request, &|| false, factory.as_ref())
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        editing::frame_color(pixel.current_frame(), 0, 0),
        Some([123, 45, 0])
    );
    drop(factory);
    if initialized {
        unsafe { CoUninitialize() };
    }
}

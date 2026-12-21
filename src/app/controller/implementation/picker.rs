//! Modes in which the next click or drag over the image picks something.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app::controller) enum Picker {
    Text,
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

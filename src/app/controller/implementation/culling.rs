//! Fast selection of the good photos: keep or discard each one with a key and
//! move or delete them together at the end.
use super::*;
use crate::{
    platform::shell_files,
    ui::{layout::PxRect, theme::rgb},
};
use windows::Win32::Graphics::{
    Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP, DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app::controller) enum Mark {
    Keep,
    Discard,
}

impl Mark {
    fn symbol(self) -> &'static str {
        match self {
            Self::Keep => "✓",
            Self::Discard => "✕",
        }
    }

    fn color(self) -> u32 {
        match self {
            Self::Keep => 0x2f9e5b,
            Self::Discard => 0xd64545,
        }
    }

    pub(super) fn label(self, language: Language) -> &'static str {
        match self {
            Self::Keep => language.pick("Mantener", "Keep"),
            Self::Discard => language.pick("Descartar", "Discard"),
        }
    }
}

/// Where the marked files go.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Destination {
    Folder,
    RecycleBin,
}

impl AppState {
    pub(super) fn mark_image(&mut self, mark: Option<Mark>) {
        if !self.require_local_images() {
            return;
        }
        let Some(path) = self.chosen_image() else {
            return;
        };
        match mark {
            Some(mark) => self.library.marks.insert(path, mark),
            None => self.library.marks.remove(&path),
        };
        if self.gallery.open {
            self.refilter();
            if mark.is_some() {
                self.select_gallery_item(self.gallery.selected() + 1);
            }
        } else {
            self.advance_after_mark(mark.is_some());
        }
        self.update_status(None);
    }

    /// Goes to the next image, but does not start again after the last one.
    fn advance_after_mark(&mut self, advance: bool) {
        let last = self.nav_index().map(|index| index + 1) == Some(self.nav_len());
        if advance && !last {
            self.navigate(1);
        } else {
            self.refilter();
        }
    }

    pub(super) fn marked_files(&self, wanted: Mark) -> Vec<PathBuf> {
        self.catalog
            .all_files()
            .iter()
            .filter(|path| self.library.marks.get(*path) == Some(&wanted))
            .cloned()
            .collect()
    }

    pub(super) fn clear_marks(&mut self) {
        self.library.marks.clear();
        if matches!(self.library.filter, Filter::Marked(_)) {
            self.library.filter = Filter::None;
        }
        self.refilter();
        self.update_status(None);
    }

    /// Moves or deletes every image of this folder with that mark.
    pub(super) fn finish_culling(&mut self, mark: Mark, destination: Destination) {
        if self.file_busy || self.load_started.is_some() || !self.require_local_images() {
            return;
        }
        let paths = self.marked_files(mark);
        let language = self.lang();
        if paths.is_empty() {
            self.update_status(Some(language.pick(
                "No hay imágenes con esa marca. P las mantiene y X las descarta.",
                "No images have that mark. P keeps and X discards them.",
            )));
            return;
        }
        let unsaved = self.document.as_ref().is_some_and(|document| {
            (document.dirty || document.metadata_dirty) && paths.contains(&document.path)
        });
        if unsaved {
            self.show_error(language.pick(
                "La imagen abierta tiene cambios sin guardar. Guárdala o deshaz los cambios antes de continuar.",
                "The open image has unsaved changes. Save it or undo the changes first.",
            ));
            return;
        }
        let folder = match destination {
            Destination::Folder => {
                let title = format!(
                    "{} ({})",
                    language.pick("Mover imágenes a", "Move images to"),
                    paths.len()
                );
                match shell_files::pick_folder(self.hwnd, Some(&title)) {
                    Ok(Some(folder)) => Some(folder),
                    Ok(None) => return,
                    Err(error) => return self.show_error(&error.to_string()),
                }
            }
            Destination::RecycleBin => {
                let question = format!(
                    "{} {}",
                    paths.len(),
                    language.pick(
                        "imágenes descartadas irán a la Papelera. ¿Continuar?",
                        "discarded images will go to the Recycle Bin. Continue?",
                    )
                );
                if !self.confirm(&question) {
                    return;
                }
                None
            }
        };
        self.cancel_wheel_navigation();
        self.file_busy = self
            .file_service
            .submit(FileTask::Relocate { paths, folder });
        if self.file_busy {
            self.update_status(Some(
                language.pick("Moviendo las imágenes…", "Moving the images…"),
            ));
        }
    }

    fn confirm(&self, question: &str) -> bool {
        let text = wide(question);
        let answer = unsafe {
            MessageBoxW(
                Some(self.hwnd),
                PCWSTR(text.as_ptr()),
                w!("KGen View"),
                MB_YESNO | MB_ICONQUESTION | windows::Win32::UI::WindowsAndMessaging::MB_DEFBUTTON2,
            )
        };
        answer == windows::Win32::UI::WindowsAndMessaging::IDYES
    }

    /// Forgets files that are no longer in the folder and leaves the open image
    /// when it was one of them.
    pub(super) fn accept_relocated(&mut self, gone: &[PathBuf], folder: Option<&Path>) -> String {
        for path in gone {
            self.library.marks.remove(path);
        }
        let current = self.current_path().map(Path::to_path_buf);
        if current.as_ref().is_some_and(|path| gone.contains(path)) && self.loading_path.is_none() {
            self.drop_open_files(gone);
        } else {
            self.catalog.remove_all(gone);
            if let Some(current) = current {
                self.catalog.update_index(&current);
            }
            self.refilter();
        }
        let language = self.lang();
        let count = gone.len();
        match folder {
            Some(folder) => format!(
                "{count} {} {}",
                language.pick("imágenes movidas a", "images moved to"),
                display_path(folder)
            ),
            None => format!(
                "{count} {}",
                language.pick(
                    "imágenes enviadas a la Papelera",
                    "images moved to the Recycle Bin"
                )
            ),
        }
    }

    /// The mark over the open image, which also shows in full screen.
    pub(super) fn draw_open_mark(&mut self, target: &ID2D1HwndRenderTarget, scale: f32) {
        let Some(mark) = self
            .current_path()
            .and_then(|path| self.library.marks.get(path).copied())
        else {
            return;
        };
        if self.gallery.open || !self.local_images() {
            return;
        }
        let area = self.whole_image_area();
        let text = format!("{}  {}", mark.symbol(), mark.label(self.lang()));
        let rect = PxRect::new(
            area.right as f32 - 124.0 * scale,
            area.top as f32 + 12.0 * scale,
            area.right as f32 - 12.0 * scale,
            area.top as f32 + 38.0 * scale,
        );
        self.draw_mark(target, scale, mark, &text, rect);
    }

    pub(super) fn draw_cell_mark(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        scale: f32,
        path: &Path,
        cell: PxRect,
    ) {
        if let Some(mark) = self.library.marks.get(path).copied() {
            let rect = PxRect::new(
                cell.right - 24.0 * scale,
                cell.top + 4.0 * scale,
                cell.right - 4.0 * scale,
                cell.top + 22.0 * scale,
            );
            self.draw_mark(target, scale, mark, mark.symbol(), rect);
        }
    }

    fn draw_mark(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        scale: f32,
        mark: Mark,
        text: &str,
        rect: PxRect,
    ) {
        let (Some(fonts), Ok(brush)) = (self.chrome.fonts(scale), unsafe {
            target.CreateSolidColorBrush(&rgb(mark.color()), None)
        }) else {
            return;
        };
        unsafe {
            target.FillRoundedRectangle(&rect.as_rounded(4.0 * scale), &brush);
            brush.SetColor(&rgb(0xffffff));
            target.DrawText(
                &text.encode_utf16().collect::<Vec<_>>(),
                &fonts.label,
                &rect.as_d2d(),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

//! Fast selection of the good photos: keep or discard each one with a key and
//! move or delete them together at the end.
use super::*;
use crate::{
    platform::shell_files,
    ui::{layout::PxRect, overlay, theme::rgb},
};
use windows::Win32::Graphics::DirectWrite::IDWriteTextFormat;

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
        self.relocate(paths, folder);
    }

    /// Moves files to a folder, or to the Recycle Bin without one.
    pub(super) fn relocate(&mut self, paths: Vec<PathBuf>, folder: Option<PathBuf>) {
        let language = self.lang();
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

    /// The mark over the open image, which also shows in full screen: a
    /// coloured dot and its name on the same glass as the other labels.
    pub(super) fn draw_open_mark(&mut self, target: &ID2D1HwndRenderTarget, scale: f32) {
        let Some(path) = self.current_path().map(Path::to_path_buf) else {
            return;
        };
        let Some(mark) = self.library.marks.get(&path).copied() else {
            return;
        };
        if self.gallery.open || !self.local_images() {
            return;
        }
        let Some(fonts) = self.chrome.fonts(scale) else {
            return;
        };
        let area = self.whole_image_area();
        let text = mark.label(self.lang());
        let (width, height) = overlay::pill_size(&fonts.value, text, scale);
        let dot = 16.0 * scale;
        let rect = overlay::place(
            (width + dot, height),
            area.right as f32 - 12.0 * scale,
            area.top as f32 + 12.0 * scale,
            overlay::Anchor::Right,
        );
        let radius = height / 2.0;
        overlay::pill(target, &fonts.value, "", rect);
        let label = PxRect::new(rect.left + dot, rect.top, rect.right, rect.bottom);
        if let Ok(brush) = unsafe { target.CreateSolidColorBrush(&overlay::WHITE, None) } {
            overlay::text(target, &brush, &fonts.value, text, label);
        }
        self.draw_mark_dot(
            target,
            &path,
            (rect.left + radius + 2.0 * scale, rect.top + radius),
            4.5 * scale,
            None,
        );
    }

    /// A round mark centred on `point`, with its symbol when there is a font for it.
    pub(super) fn draw_mark_dot(
        &self,
        target: &ID2D1HwndRenderTarget,
        path: &Path,
        (x, y): (f32, f32),
        radius: f32,
        symbol: Option<&IDWriteTextFormat>,
    ) {
        let Some(mark) = self.library.marks.get(path).copied() else {
            return;
        };
        let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&rgb(mark.color()), None) }) else {
            return;
        };
        unsafe { target.FillEllipse(&overlay::ellipse(x, y, radius), &brush) };
        if let Some(format) = symbol {
            unsafe { brush.SetColor(&overlay::WHITE) };
            let rect = PxRect::new(x - radius, y - radius, x + radius, y + radius);
            overlay::text(target, &brush, format, mark.symbol(), rect);
        }
    }
}

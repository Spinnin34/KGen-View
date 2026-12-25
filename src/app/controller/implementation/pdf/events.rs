//! Results of the PDF worker.

use super::*;
use crate::pdf::{PdfEvent, PdfTask};

/// Pages whose text stays in memory.
const MAX_DETAILS: usize = 40;

impl AppState {
    pub(in super::super) fn accept_pdf_results(&mut self) {
        for (generation, event) in self.pdf_service.take_results() {
            // A dialog of an earlier result can change the document.
            if generation == self.generation && self.pdf.is_some() {
                self.accept_pdf_event(event);
            } else if let PdfEvent::Done {
                task: PdfTask::Printed,
                result: Err(error),
            } = event
            {
                self.show_error(&error);
            }
        }
        self.invalidate();
    }

    fn accept_pdf_event(&mut self, event: PdfEvent) {
        let spanish = self.spanish();
        let pick = |a: &'static str, b: &'static str| if spanish { a } else { b };
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        match event {
            PdfEvent::Opened {
                result: Ok(info), ..
            } => {
                view.geometry.set_pages(&info.pages);
                view.side.set_bookmarks(&info.bookmarks);
                self.active_path = Some(info.path.clone());
                view.info = *info;
                self.loading_path = None;
                self.load_time_ms = self
                    .load_started
                    .take()
                    .map_or(0, |time| time.elapsed().as_millis());
                self.update_title();
                self.restore_pdf_place();
                self.pdf_page_changed();
            }
            PdfEvent::Opened {
                result: Err(error),
                needs_password,
            } => {
                if needs_password
                    && let Some(password) = self
                        .assistant
                        .as_mut()
                        .and_then(|assistant| assistant.password.take())
                {
                    let (generation, path) = (view.generation, view.info.path.clone());
                    self.pdf_service.open(generation, path, Some(password));
                    return;
                }
                if needs_password {
                    let title = if view.password_tries == 0 {
                        pick("Contraseña del PDF", "PDF password")
                    } else {
                        pick(
                            "Contraseña incorrecta. Inténtalo de nuevo",
                            "Wrong password. Try again",
                        )
                    };
                    view.password_tries += 1;
                    let (generation, path) = (view.generation, view.info.path.clone());
                    let answer = crate::platform::text_prompt::secret(self.hwnd, title);
                    if self.generation != generation {
                        return;
                    }
                    if let Some(password) = answer {
                        self.pdf_service.open(generation, path, Some(password));
                        return;
                    }
                }
                self.pdf = None;
                self.loading_path = None;
                self.load_started = None;
                self.active_path = None;
                self.update_title();
                self.update_status(None);
                if !needs_password {
                    self.show_error(&error);
                }
            }
            PdfEvent::BookmarkPlaces(places) => {
                for (bookmark, y) in view.info.bookmarks.iter_mut().zip(places) {
                    if let Some(target) = &mut bookmark.target {
                        target.y = y;
                    }
                }
            }
            PdfEvent::Rendered { request, result } => {
                let error = match result {
                    Ok(pixels) => view.rasters.insert(request, pixels).err(),
                    Err(error) => Some(error),
                };
                if let Some(error) = error {
                    view.failed.insert(Wanted::Raster(request));
                    view.error = Some(error);
                    self.update_pdf_status();
                }
            }
            PdfEvent::Details {
                page,
                revision,
                result,
            } => match result {
                Ok(details) => {
                    view.details.insert(page, (revision, details));
                    let current = view.geometry.current();
                    if view.details.len() > MAX_DETAILS
                        && let Some(far) = view
                            .details
                            .keys()
                            .copied()
                            .max_by_key(|known| known.abs_diff(current))
                    {
                        view.details.remove(&far);
                    }
                }
                Err(error) => {
                    view.failed.insert(Wanted::Details { page, revision });
                    view.error = Some(error);
                    self.update_pdf_status();
                }
            },
            PdfEvent::Text(Ok(text)) if text.trim().is_empty() => {
                self.pdf_notice(pick("Aquí no hay texto", "There is no text here"));
            }
            PdfEvent::Text(Ok(text)) => {
                match crate::platform::clipboard::try_copy_text(self.hwnd, &text) {
                    Ok(()) => self.pdf_notice(pick("Texto copiado", "Text copied")),
                    Err(error) => self.show_error(&error),
                }
            }
            PdfEvent::CopiedImage(result) => {
                match result.and_then(|image| image.publish(self.hwnd)) {
                    Ok(()) => self.pdf_notice(pick("Imagen copiada", "Image copied")),
                    Err(error) => self.show_error(&error),
                }
            }
            PdfEvent::Found {
                search,
                matches,
                scanned,
                done,
            } => {
                if search == view.find.id {
                    let first = view.find.add(matches);
                    view.find.done |= done;
                    view.find.scanned = scanned;
                    if first {
                        self.pdf_show_match();
                    }
                }
            }
            PdfEvent::FieldChanged(result) => self.accept_pdf_edit(result),
            PdfEvent::Highlighted(result) => self.accept_pdf_edit(result.map(|_| ())),
            PdfEvent::Saved {
                path,
                result: Ok(size),
            } => {
                view.dirty = false;
                view.saving = false;
                view.info.path.clone_from(&path);
                view.info.file_size = size;
                updater::register_restart(Some(&path), None);
                self.active_path = Some(path);
                self.loading_path = None;
                self.update_title();
                self.update_pdf_status();
                self.pdf_notice(pick("Documento guardado", "Document saved"));
                if let Some(action) = self.pending_action.take() {
                    // Ask again about the changes that came after the save.
                    self.request_leave(action);
                }
            }
            PdfEvent::Saved {
                result: Err(error), ..
            } => {
                view.saving = false;
                self.pending_action = None;
                self.show_error(&error);
            }
            PdfEvent::Text(Err(error))
            | PdfEvent::Done {
                result: Err(error), ..
            } => self.show_error(&error),
            PdfEvent::Done {
                task,
                result: Ok(()),
            } => match task {
                PdfTask::Printed => self.pdf_notice(pick(
                    "Documento enviado a la impresora",
                    "Document sent to the printer",
                )),
                PdfTask::Exported(path) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    self.pdf_notice(format!("{} {name}", pick("Guardado:", "Saved:")));
                }
            },
        }
    }

    fn accept_pdf_edit(&mut self, result: Result<(), String>) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        let Some(edit) = view.pending.pop_front() else {
            return;
        };
        // After an error the page shows its real content again.
        for page in edit.pages {
            *view.revisions.entry(page).or_default() += 1;
        }
        if result.is_ok() {
            view.dirty = true;
            if let Some(undo) = edit.undo {
                view.undo.push(undo);
                if view.undo.len() > MAX_HISTORY {
                    view.undo.remove(0);
                }
            }
        }
        self.update_title();
        self.update_pdf_status();
        if let Err(error) = result {
            self.show_error(&error);
        }
    }
}

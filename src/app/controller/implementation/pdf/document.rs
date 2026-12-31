//! Opening, saving, printing and editing the document.

use super::*;
use crate::{
    pdf::{PdfFieldKind, PrintSettings, PrinterDc},
    platform::text_prompt,
};
use history::Item;
use windows::Win32::{
    Foundation::GlobalFree,
    UI::Controls::Dialogs::{PD_COLLATE, PD_NOSELECTION},
};

/// Reading place as text for the history: page and part of its height.
fn write_place(page: usize, part: f32) -> String {
    format!("{}:{part:.3}", page + 1)
}

fn read_place(text: &str) -> Option<(usize, f32)> {
    let (page, part) = text.split_once(':')?;
    let part: f32 = part.parse().ok()?;
    Some((
        page.parse::<usize>().ok()?.checked_sub(1)?,
        part.clamp(0.0, 1.0),
    ))
}

/// Pages like "3" or "2-5", as indexes.
fn read_pages(text: &str, count: usize) -> Option<(usize, usize)> {
    let (first, last) = text.split_once(['-', '–']).unwrap_or((text, text));
    let first = first.trim().parse::<usize>().ok()?;
    let last = last.trim().parse::<usize>().ok()?;
    (first >= 1 && first <= last && last <= count).then(|| (first - 1, last - 1))
}

impl AppState {
    pub(in super::super) fn start_pdf(&mut self, path: PathBuf, generation: u64) {
        // PDFium starts while the window takes its place.
        self.pdf_service.open(generation, path.clone(), None);
        if std::mem::take(&mut self.startup_window_pending) {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_STARTUP_WINDOW) };
        }
        self.chrome.toolbar.hovered = None;
        self.chrome.toolbar.pressed = None;
        if Settings::fits_window() && !self.fullscreen && !unsafe { IsZoomed(self.hwnd).as_bool() }
        {
            unsafe {
                let _ = ShowWindow(
                    self.hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_MAXIMIZE,
                );
            }
        }
        self.document = None;
        self.fast_preview = None;
        self.fast_preview_bitmap = None;
        self.bitmaps.clear();
        self.active_path = Some(path.clone());
        self.loading_path = Some(path.clone());
        self.pdf = Some(PdfView::loading(path.clone(), generation));
        updater::register_restart(Some(&path), None);
        self.update_title();
        self.update_pdf_status();
    }

    /// Notes the page before the document goes away.
    pub(in super::super) fn remember_pdf_place(&mut self) {
        let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) else {
            return;
        };
        let (page, y) = view.geometry.reading_place();
        let height = view.info.pages[page].height.max(1.0);
        let path = view.info.path.canonicalize();
        if let Some(item) = path.ok().and_then(|path| Item::new(&path, None)) {
            self.history.set_page(item, write_place(page, y / height));
        }
    }

    /// Returns to the page of the last time.
    pub(super) fn restore_pdf_place(&mut self) {
        let place = self
            .pdf
            .as_ref()
            .and_then(|view| view.info.path.canonicalize().ok())
            .and_then(|path| self.history.page(&Item::new(&path, None)?))
            .and_then(|place| read_place(&place));
        if self.pdf_regions().is_some()
            && let Some((page, part)) = place
            && let Some(view) = self.pdf.as_mut()
            && let Some(size) = view.info.pages.get(page).copied()
        {
            view.geometry
                .jump(page, (part > 0.0).then_some(part * size.height));
        }
    }

    /// Asks where to save. The answer always has the extension.
    fn pdf_ask_path(&self, name: &str, extension: &str, label: &str) -> Option<PathBuf> {
        let mut buffer = vec![0u16; 32768];
        let name = wide(name);
        let count = name.len().min(buffer.len() - 1);
        buffer[..count].copy_from_slice(&name[..count]);
        let filter = wide_with_nuls(&format!("{label} (*.{extension})\0*.{extension}\0\0"));
        let default = wide(extension);
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.hwnd,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: PWSTR(buffer.as_mut_ptr()),
            nMaxFile: buffer.len() as u32,
            Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR,
            lpstrDefExt: PCWSTR(default.as_ptr()),
            ..Default::default()
        };
        if !unsafe { GetSaveFileNameW(&mut dialog) }.as_bool() {
            return None;
        }
        let path = PathBuf::from(OsString::from_wide(&buffer[..nul_pos(&buffer)]));
        if path
            .extension()
            .is_some_and(|found| found.eq_ignore_ascii_case(extension))
        {
            Some(path)
        } else {
            crate::platform::save_path::complete(self.hwnd, path, extension, self.lang())
        }
    }

    fn pdf_stem(&self) -> String {
        self.pdf
            .as_ref()
            .and_then(|view| view.info.path.file_stem())
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    pub(in super::super) fn pdf_save(&mut self) {
        self.pdf_commit_field();
        let spanish = self.spanish();
        let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) else {
            return;
        };
        if view.saving {
            return;
        }
        if !view.modified() {
            self.pdf_notice(if spanish {
                "No hay cambios que guardar"
            } else {
                "There are no changes to save"
            });
            return;
        }
        view.saving = true;
        self.pdf_service
            .save(view.generation, view.info.path.clone());
    }

    /// Returns whether the file is being saved.
    pub(in super::super) fn pdf_save_as(&mut self) -> bool {
        self.pdf_commit_field();
        if !self
            .pdf
            .as_ref()
            .is_some_and(|view| view.ready() && !view.saving)
        {
            return false;
        }
        let label = self.lang().pick("Documento PDF", "PDF document");
        let name = format!("{}.pdf", self.pdf_stem());
        let Some(path) = self.pdf_ask_path(&name, "pdf", label) else {
            return false;
        };
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        view.saving = true;
        self.pdf_service.save(view.generation, path);
        true
    }

    pub(in super::super) fn pdf_print(&mut self) {
        self.pdf_commit_field();
        let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) else {
            return;
        };
        let count = view.info.pages.len();
        let limit = count.min(usize::from(u16::MAX)) as u16;
        let current = (view.geometry.current() + 1).min(usize::from(limit)) as u16;
        let mut dialog = PRINTDLGW {
            lStructSize: size_of::<PRINTDLGW>() as u32,
            hwndOwner: self.hwnd,
            Flags: PD_RETURNDC | PD_NOSELECTION | PD_COLLATE,
            nFromPage: current,
            nToPage: current,
            nMinPage: 1,
            nMaxPage: limit,
            nCopies: 1,
            ..Default::default()
        };
        let accepted = unsafe { PrintDlgW(&mut dialog) }.as_bool();
        unsafe {
            let _ = GlobalFree((!dialog.hDevMode.0.is_null()).then_some(dialog.hDevMode));
            let _ = GlobalFree((!dialog.hDevNames.0.is_null()).then_some(dialog.hDevNames));
        }
        if !accepted {
            return;
        }
        let spanish = self.spanish();
        if dialog.hDC.0.is_null() {
            self.show_error(if spanish {
                "Windows no devolvió una impresora."
            } else {
                "Windows did not provide a printer."
            });
            return;
        }
        let hdc = PrinterDc::new(dialog.hDC);
        let (first, last) = if dialog.Flags.contains(PD_PAGENUMS) {
            (
                usize::from(dialog.nFromPage.max(1)) - 1,
                usize::from(dialog.nToPage.max(1)) - 1,
            )
        } else {
            (0, count - 1)
        };
        let title = self.pdf_stem();
        let Some(view) = self.pdf.as_ref() else {
            return;
        };
        self.pdf_service.print(
            view.generation,
            PrintSettings {
                hdc,
                title,
                first: first.min(last).min(count - 1),
                last: last.max(first).min(count - 1),
                copies: usize::from(dialog.nCopies.max(1)),
                collate: dialog.Flags.contains(PD_COLLATE),
            },
        );
        self.pdf_notice(if spanish {
            "Imprimiendo…"
        } else {
            "Printing…"
        });
    }

    // Copies

    /// Copies the selection, or the page when nothing is selected.
    pub(in super::super) fn pdf_copy_text(&mut self) {
        if let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) {
            let page = view.geometry.current();
            let (start, end) = view
                .selection
                .map_or(((page, 0), (page, usize::MAX)), |selection| {
                    selection.ordered()
                });
            self.pdf_service.text(view.generation, start, end);
        }
    }

    pub(in super::super) fn pdf_copy_page_image(&mut self) {
        if let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) {
            self.pdf_service.copy_image(
                view.generation,
                view.geometry.current(),
                view.geometry.quarters(),
            );
        }
    }

    pub(in super::super) fn pdf_save_page_image(&mut self) {
        let Some(page) = self
            .pdf
            .as_ref()
            .filter(|view| view.ready())
            .map(|view| view.geometry.current())
        else {
            return;
        };
        let label = self.lang().pick("Imagen PNG", "PNG image");
        let name = format!("{} - {}.png", self.pdf_stem(), page + 1);
        if let Some(path) = self.pdf_ask_path(&name, "png", label)
            && let Some(view) = self.pdf.as_ref()
        {
            self.pdf_service
                .export_image(view.generation, page, view.geometry.quarters(), path);
        }
    }

    pub(in super::super) fn pdf_extract(&mut self) {
        let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) else {
            return;
        };
        let count = view.info.pages.len();
        let current = (view.geometry.current() + 1).to_string();
        let title = if self.spanish() {
            format!("Páginas que quieres extraer, por ejemplo 1-{count}")
        } else {
            format!("Pages to extract, for example 1-{count}")
        };
        let Some(answer) = text_prompt::prompt(self.hwnd, &title, &current) else {
            return;
        };
        let Some((first, last)) = read_pages(&answer, count) else {
            self.pdf_notice(if self.spanish() {
                format!("Escribe páginas entre 1 y {count}, por ejemplo 1-{count}")
            } else {
                format!("Enter pages between 1 and {count}, for example 1-{count}")
            });
            return;
        };
        let range = if first == last {
            format!("{}", first + 1)
        } else {
            format!("{}-{}", first + 1, last + 1)
        };
        let label = self.lang().pick("Documento PDF", "PDF document");
        let name = format!("{} ({range}).pdf", self.pdf_stem());
        if let Some(path) = self.pdf_ask_path(&name, "pdf", label)
            && let Some(view) = self.pdf.as_ref()
        {
            self.pdf_service
                .extract_pages(view.generation, first, last, path);
        }
    }

    // Edits

    /// Sends an edit. `undo` goes back to the present state.
    pub(super) fn pdf_submit(&mut self, edit: Undo, undo: Option<Undo>) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        let last_page = view.info.pages.len().saturating_sub(1);
        let pages = match edit {
            Undo::Field {
                page,
                annotation,
                edit,
            } => {
                self.pdf_service
                    .edit_field(view.generation, page, annotation, edit);
                // Fields with the same name can be on any page.
                0..=last_page
            }
            Undo::Mark {
                start,
                end,
                style,
                color,
            } => {
                self.pdf_service
                    .mark(view.generation, start, end, style, color);
                start.0..=end.0.min(last_page)
            }
        };
        view.marking = None;
        view.pending.push_back(PendingEdit { pages, undo });
        self.update_title();
        self.update_pdf_status();
    }

    pub(in super::super) fn pdf_undo(&mut self) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        // The edit on its way decides what comes next.
        if view.pending.is_empty()
            && let Some(edit) = view.undo.pop()
        {
            self.pdf_submit(edit, None);
        }
    }

    /// Marks the selection, or turns the marker on and off when there is none.
    pub(super) fn pdf_marker(&mut self) {
        let spanish = self.spanish();
        let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) else {
            return;
        };
        if view.selection.is_some() {
            self.pdf_mark_selection();
            return;
        }
        view.marker = !view.marker;
        if view.marker {
            self.pdf_marker_notice(spanish);
        }
        self.invalidate();
    }

    fn pdf_marker_notice(&mut self, spanish: bool) {
        let Some(style) = self.pdf.as_ref().map(|view| view.mark_style) else {
            return;
        };
        self.pdf_notice(match (style, spanish) {
            (MarkStyle::Highlight, true) => {
                "Arrastra sobre el texto para resaltarlo. Esc para terminar"
            }
            (MarkStyle::Highlight, false) => "Drag over the text to highlight it. Esc to finish",
            (MarkStyle::Underline, true) => {
                "Arrastra sobre el texto para subrayarlo. Esc para terminar"
            }
            (MarkStyle::Underline, false) => "Drag over the text to underline it. Esc to finish",
            (MarkStyle::Strike, true) => "Arrastra sobre el texto para tacharlo. Esc para terminar",
            (MarkStyle::Strike, false) => "Drag over the text to strike it through. Esc to finish",
            (MarkStyle::Text, true) => {
                "Arrastra sobre el texto para cambiar su color. Esc para terminar"
            }
            (MarkStyle::Text, false) => "Drag over the text to change its color. Esc to finish",
        });
    }

    /// The same with a given kind of mark. The marker only turns off with its own kind.
    pub(in super::super) fn pdf_mark(&mut self, style: MarkStyle) {
        let spanish = self.spanish();
        let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) else {
            return;
        };
        let changed = view.mark_style != style;
        view.mark_style = style;
        if changed {
            view.save_preferences();
        }
        if changed && view.marker && view.selection.is_none() {
            self.pdf_marker_notice(spanish);
            self.invalidate();
        } else {
            self.pdf_marker();
        }
    }

    /// Changes what the colors do.
    pub(super) fn pdf_choose_style(&mut self, style: MarkStyle) {
        if let Some(view) = self.pdf.as_mut() {
            view.mark_style = style;
            view.save_preferences();
        }
        self.invalidate();
    }

    /// Uses the color for the selected text, if there is any, and for the next marks.
    pub(super) fn pdf_choose_marker(&mut self, color: usize) {
        if let Some(view) = self.pdf.as_mut() {
            view.mark_color = color;
            view.save_preferences();
            if view.selection.is_some() {
                self.pdf_mark_selection();
            }
        }
    }

    pub(super) fn pdf_mark_selection(&mut self) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        let (style, color) = (view.mark_style, view.mark_color);
        // Changing the color of a mark can go back to the color before.
        let before = view.selected_mark(Some(style)).and_then(|mark| mark.color);
        if let Some(selection) = view.selection.take() {
            let (start, end) = selection.ordered();
            let edit = |color| Undo::Mark {
                start,
                end,
                style: Some(style),
                color,
            };
            self.pdf_submit(edit(Some(color)), Some(edit(before)));
            if let Some(view) = self.pdf.as_mut() {
                view.marking = Some((selection, style, color));
            }
        }
    }

    /// Removes the marks of the selection, or the one under the mouse.
    pub(in super::super) fn pdf_unmark(&mut self) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        if view.selected_marks().next().is_none() {
            view.selection = view.mark_under(view.pointer);
        }
        // Of several marks over the same text, the last one goes away first. Without the whole
        // mark there is no exact way back.
        let whole = view
            .selected_mark(None)
            .map(|mark| (mark.style, mark.color));
        if let Some(selection) = view.selection.take() {
            let (start, end) = selection.ordered();
            let style = whole.map(|(style, _)| style);
            let edit = |color| Undo::Mark {
                start,
                end,
                style,
                color,
            };
            let undo = whole
                .and_then(|(_, color)| color)
                .map(|color| edit(Some(color)));
            self.pdf_submit(edit(None), undo);
        }
    }

    pub(super) fn pdf_edit_field(&mut self, field: PdfField) {
        self.pdf_commit_field();
        match field.kind {
            PdfFieldKind::Text { multiline } => {
                if let Some(view) = self.pdf.as_mut() {
                    view.selection = None;
                    view.field_edit = Some(FieldEditor {
                        edit: EditBox::new(&field.value, multiline),
                        field,
                    });
                }
                self.pdf_type(Typing::Field);
            }
            PdfFieldKind::CheckBox | PdfFieldKind::Radio => {
                let click = |annotation| Undo::Field {
                    page: field.page,
                    annotation,
                    edit: FieldEdit::Click,
                };
                let undo = if field.kind == PdfFieldKind::CheckBox {
                    Some(click(field.annotation))
                } else {
                    self.pdf_chosen_radio(&field).map(click)
                };
                self.pdf_submit(click(field.annotation), undo);
            }
            PdfFieldKind::Choice => {
                let Some(view) = self.pdf.as_mut() else {
                    return;
                };
                let Some(area) = view.geometry.place(field.page, &field.rect) else {
                    return;
                };
                let entries = field
                    .options
                    .iter()
                    .take(cmd::PDF_OPTION_LAST - cmd::PDF_OPTION_FIRST + 1)
                    .enumerate()
                    .map(|(index, option)| {
                        // A tab would start the column of the shortcuts.
                        let name = option.replace('\t', " ");
                        let name = if name.is_empty() { "—".into() } else { name };
                        MenuEntry::item(cmd::PDF_OPTION_FIRST + index, name)
                            .checked(*option == field.value)
                    })
                    .collect::<Vec<_>>();
                if !entries.is_empty() {
                    view.choosing = Some(field);
                    self.pdf_popup(entries, area);
                }
            }
        }
    }

    /// The button of the same group that is on.
    fn pdf_chosen_radio(&self, field: &PdfField) -> Option<usize> {
        let details = self.pdf.as_ref()?.details(field.page)?;
        details
            .fields
            .iter()
            .find(|other| {
                other.kind == PdfFieldKind::Radio
                    && other.name == field.name
                    && !other.value.is_empty()
                    && other.annotation != field.annotation
            })
            .map(|other| other.annotation)
    }

    pub(in super::super) fn pdf_choose_option(&mut self, index: usize) {
        let Some(field) = self.pdf.as_mut().and_then(|view| view.choosing.take()) else {
            return;
        };
        if field
            .options
            .get(index)
            .is_none_or(|option| *option == field.value)
        {
            return;
        }
        let edit = |index| Undo::Field {
            page: field.page,
            annotation: field.annotation,
            edit: FieldEdit::Choose(index),
        };
        let undo = field
            .options
            .iter()
            .position(|option| *option == field.value)
            .map(edit);
        self.pdf_submit(edit(index), undo);
    }

    /// Keeps the text of the open field.
    pub(in super::super) fn pdf_commit_field(&mut self) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        let Some(editor) = view.field_edit.take() else {
            return;
        };
        if view.typing == Typing::Field {
            view.typing = Typing::Nothing;
        }
        let FieldEditor { field, edit } = editor;
        let text = edit.line.text().to_owned();
        if text != field.value {
            // The new value counts at once, before the page is read again.
            if let Some((_, details)) = view.details.get_mut(&field.page)
                && let Some(known) = details
                    .fields
                    .iter_mut()
                    .find(|known| known.annotation == field.annotation)
            {
                known.value.clone_from(&text);
            }
            let edit = |text| Undo::Field {
                page: field.page,
                annotation: field.annotation,
                edit: FieldEdit::Text(text),
            };
            self.pdf_submit(edit(text), Some(edit(field.value.clone())));
        }
        self.invalidate();
    }

    /// Goes to the next text field, also on other pages that are already read.
    pub(in super::super) fn pdf_next_field(&mut self, forward: bool) {
        let spanish = self.spanish();
        let from = self.pdf.as_ref().map(|view| {
            view.field_edit
                .as_ref()
                .map_or((view.geometry.current(), None), |editor| {
                    (editor.field.page, Some(editor.field.annotation))
                })
        });
        self.pdf_commit_field();
        let (Some(from), Some(view)) = (from, self.pdf.as_ref()) else {
            return;
        };
        let mut fields: Vec<_> = view
            .details
            .iter()
            .filter(|(page, _)| {
                // Without a field to start from, only the page on screen counts.
                from.1.is_some() || **page == from.0
            })
            .flat_map(|(_, (_, details))| &details.fields)
            .filter(|field| matches!(field.kind, PdfFieldKind::Text { .. }))
            .collect();
        fields.sort_by_key(|field| (field.page, field.annotation));
        let position = |field: &PdfField| (field.page, Some(field.annotation));
        let next = if forward {
            fields.iter().find(|field| position(field) > from)
        } else {
            fields.iter().rev().find(|field| position(field) < from)
        };
        let Some(field) = next.map(|field| (*field).clone()) else {
            if from.1.is_none() {
                self.pdf_notice(if spanish {
                    "Esta página no tiene campos de texto"
                } else {
                    "This page has no text fields"
                });
            }
            return;
        };
        let canvas = view.geometry.viewport();
        let visible = view
            .geometry
            .place(field.page, &field.rect)
            .is_some_and(|area| area.top >= canvas.top && area.bottom <= canvas.bottom);
        if !visible {
            let y = (field.rect.top - 100.0).max(0.0);
            self.pdf_go(field.page, Some(y));
        }
        self.pdf_edit_field(field);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_and_page_ranges_reject_damaged_text() {
        assert_eq!(read_place(&write_place(11, 0.25)), Some((11, 0.25)));
        assert_eq!(read_place("3:7"), Some((2, 1.0)));
        for bad in ["", "0:0.5", "a.jpg", "4", "x:1"] {
            assert_eq!(read_place(bad), None, "{bad}");
        }
        assert_eq!(read_pages("4", 9), Some((3, 3)));
        assert_eq!(read_pages(" 2 - 9", 9), Some((1, 8)));
        for bad in ["", "0", "5-2", "1-10", "1-2-3", "-3"] {
            assert_eq!(read_pages(bad, 9), None, "{bad}");
        }
    }
}

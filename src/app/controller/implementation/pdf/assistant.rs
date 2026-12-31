//! The PDF reader for an assistant.
use super::{selection::Selection, *};
use crate::{
    pdf::{COLOR_NAMES, PdfFieldKind, PdfTextChar},
    tools::args::{Args, writable},
};
use serde_json::{Value, json};

const NO_PDF: &str = "There is no PDF open.";
const MAX_RESULTS: usize = 60;

/// First and last character of a text. Spaces and line breaks do not count.
fn locate(chars: &[PdfTextChar], text: &str) -> Vec<(usize, usize)> {
    let lower = |value: char| value.to_lowercase().next().unwrap_or(value);
    let wanted: Vec<char> = text
        .chars()
        .filter(|value| !value.is_whitespace())
        .map(lower)
        .collect();
    let known: Vec<(usize, char)> = chars
        .iter()
        .enumerate()
        .filter(|(_, char)| !char.value.is_whitespace() && !char.value.is_control())
        .map(|(index, char)| (index, lower(char.value)))
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut at = 0;
    while at + wanted.len() <= known.len() {
        let part = &known[at..at + wanted.len()];
        if part.iter().map(|(_, value)| value).eq(&wanted) {
            found.push((part[0].0, part[part.len() - 1].0));
            at += wanted.len();
        } else {
            at += 1;
        }
    }
    found
}

impl AppState {
    pub(in super::super) fn pdf_busy(&self) -> Option<&'static str> {
        let view = self.pdf.as_ref()?;
        let page = view.geometry.current();
        let read = view.details(page).is_some()
            || view.failed.contains(&Wanted::Details {
                page,
                revision: view.revision(page),
            });
        if !view.ready() {
            Some("opening the file")
        } else if view.saving || !view.pending.is_empty() {
            Some("writing in the document")
        } else if view.find.open && !view.find.edit.line.text().trim().is_empty() && !view.find.done
        {
            Some("searching")
        } else if view.glide.is_some() || !read {
            Some("drawing")
        } else {
            None
        }
    }

    pub(in super::super) fn assist_save_pdf(&mut self, args: &Args) -> Result<PathBuf, String> {
        self.pdf_commit_field();
        let overwrite = args.flag("overwrite");
        if args.flag("copy") {
            return Err("'copy' is for pictures. Use 'output' to save the PDF elsewhere.".into());
        }
        let view = self
            .pdf
            .as_mut()
            .filter(|view| view.ready() && !view.saving)
            .ok_or(NO_PDF)?;
        let path = match args.path("output")? {
            Some(path) => match path.extension() {
                None => path.with_extension("pdf"),
                Some(name) if name.eq_ignore_ascii_case("pdf") => path,
                Some(_) => return Err("The name must end in .pdf.".into()),
            },
            None => view.info.path.clone(),
        };
        writable(&path, overwrite)?;
        view.saving = true;
        self.pdf_service.save(view.generation, path.clone());
        Ok(path)
    }

    pub(in super::super) fn assist_pdf(&mut self, args: &Args) -> Result<(), String> {
        let view = self
            .pdf
            .as_ref()
            .filter(|view| view.ready())
            .ok_or(NO_PDF)?;
        let count = view.info.pages.len();
        let here = view.geometry.current();
        let colors = view.colors;
        let page = args.integer("page").map(|page| page as usize - 1);
        if page.is_some_and(|page| page >= count) {
            return Err(format!("The document has {count} pages."));
        }
        let page = page.unwrap_or(here);
        if args.integer("page").is_some() {
            self.pdf_visit(PdfTarget { page, y: None });
        }
        self.assist_switch(args, "night", colors == PageColors::Night, cmd::PDF_NIGHT);
        let facing = args.get("facing").and_then(Value::as_bool);
        let cover = args.get("cover").and_then(Value::as_bool);
        if (facing.is_some() || cover.is_some())
            && let Some(view) = self.pdf.as_ref()
        {
            let facing = facing.unwrap_or(view.geometry.facing() || cover == Some(true));
            let cover = cover.unwrap_or(view.geometry.cover());
            self.pdf_set_facing(facing, facing && cover);
        }
        if let Some(degrees) = args.number("rotate") {
            self.pdf_rotate((degrees / 90.0) as i32);
        }
        match args.get("zoom") {
            None => {}
            Some(Value::String(name)) if name == "page" => {
                self.pdf_set_zoom_mode(PdfZoomMode::FitPage);
            }
            Some(Value::String(name)) if name == "width" => {
                self.pdf_set_zoom_mode(PdfZoomMode::FitWidth);
            }
            Some(Value::String(name)) if name == "actual" => {
                self.pdf_set_zoom_mode(PdfZoomMode::Actual);
            }
            Some(zoom) => {
                let percent = zoom
                    .as_f64()
                    .or_else(|| zoom.as_str()?.trim_end_matches('%').trim().parse().ok())
                    .filter(|percent| (10.0..=1000.0).contains(percent))
                    .ok_or("The zoom is \"page\", \"width\", \"actual\" or from 10 to 1000.")?;
                self.pdf_arrange(|geometry| geometry.set_zoom((percent / 100.0) as f32, None));
            }
        }
        if let Some(panel) = args.text("panel") {
            self.pdf_show_side(match panel {
                "pages" => Some(Button::Pages),
                "outline" => Some(Button::Outline),
                "results" => Some(Button::Results),
                "info" => Some(Button::Info),
                _ => None,
            });
        }
        if let Some(text) = args.text("search") {
            if text.trim().is_empty() {
                self.pdf_close_search();
            } else if let Some(view) = self.pdf.as_mut() {
                view.find.open = true;
                view.find.edit = EditBox::new(text, false);
                view.typing = Typing::Nothing;
                self.pdf_start_search();
            }
        }
        if let Some(index) = args.integer("match") {
            let found = self.pdf.as_ref().map_or(0, |view| view.find.matches.len());
            if index as usize > found {
                return Err(format!("The search has {found} results."));
            }
            self.pdf_choose_match(index as usize - 1);
        }
        for name in ["select", "highlight"] {
            if let Some(text) = args.text(name) {
                let style = MarkStyle::named(args.text("style").unwrap_or_default());
                let style = (name == "highlight").then_some(style.unwrap_or_default());
                self.assist_mark(page, text, style, args.text("color"))?;
            }
        }
        for field in args.list("fields") {
            self.assist_field(page, &Args::new(field, None))?;
        }
        Ok(())
    }

    /// The text and the form of a page arrive after moving to it.
    fn details_of(&self, page: usize) -> Result<&PageDetails, String> {
        self.pdf
            .as_ref()
            .and_then(|view| view.details(page))
            .ok_or_else(|| {
                format!(
                    "Page {} is not on screen yet. Go to it with 'page' alone and repeat.",
                    page + 1
                )
            })
    }

    fn assist_mark(
        &mut self,
        page: usize,
        text: &str,
        style: Option<MarkStyle>,
        color: Option<&str>,
    ) -> Result<(), String> {
        let places = locate(&self.details_of(page)?.chars, text);
        let Some(&(first, last)) = places.first() else {
            return Err(format!("Page {} does not have that text.", page + 1));
        };
        let Some(style) = style else {
            if let Some(view) = self.pdf.as_mut() {
                view.selection = Some(Selection {
                    anchor: (page, first),
                    head: (page, last),
                });
            }
            self.invalidate();
            return Ok(());
        };
        let color = match color {
            Some("none") => None,
            Some(name) => COLOR_NAMES.iter().position(|known| *known == name),
            None => Some(0),
        };
        for (first, last) in places {
            let edit = |color| Undo::Mark {
                start: (page, first),
                end: (page, last),
                style: Some(style),
                color,
            };
            // Without knowing the color of before there is no exact way back.
            let undo = color.map(|_| edit(None));
            self.pdf_submit(edit(color), undo);
        }
        Ok(())
    }

    fn assist_field(&mut self, page: usize, args: &Args) -> Result<(), String> {
        let name = args.required("name")?;
        let value = args.get("value").cloned().unwrap_or_default();
        let same: Vec<PdfField> = self
            .details_of(page)?
            .fields
            .iter()
            .filter(|field| field.name == name)
            .cloned()
            .collect();
        let field = same
            .first()
            .cloned()
            .ok_or_else(|| format!("Page {} has no field '{name}'.", page + 1))?;
        let text = match &value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        };
        let submit = |app: &mut Self, field: &PdfField, edit, undo: Option<FieldEdit>| {
            let change = |edit| Undo::Field {
                page: field.page,
                annotation: field.annotation,
                edit,
            };
            app.pdf_submit(change(edit), undo.map(change));
        };
        match field.kind {
            PdfFieldKind::Text { .. } => {
                if text != field.value {
                    let before = FieldEdit::Text(field.value.clone());
                    submit(self, &field, FieldEdit::Text(text), Some(before));
                }
            }
            PdfFieldKind::CheckBox => {
                let wanted = value
                    .as_bool()
                    .or(match text.as_str() {
                        "true" => Some(true),
                        "false" => Some(false),
                        _ => None,
                    })
                    .ok_or_else(|| format!("'{name}' is a box: use true or false."))?;
                if wanted == field.value.is_empty() {
                    submit(self, &field, FieldEdit::Click, Some(FieldEdit::Click));
                }
            }
            PdfFieldKind::Radio => {
                let button = value
                    .as_u64()
                    .or_else(|| text.parse().ok())
                    .and_then(|index| same.get((index as usize).checked_sub(1)?))
                    .ok_or_else(|| {
                        format!("'{name}' has {} buttons: use a number from 1.", same.len())
                    })?;
                if button.value.is_empty() {
                    submit(self, button, FieldEdit::Click, None);
                }
            }
            PdfFieldKind::Choice => {
                let index = field
                    .options
                    .iter()
                    .position(|option| *option == text)
                    .ok_or_else(|| {
                        format!("The options of '{name}' are: {}.", field.options.join(", "))
                    })?;
                let before = field
                    .options
                    .iter()
                    .position(|option| *option == field.value);
                if before != Some(index) {
                    submit(
                        self,
                        &field,
                        FieldEdit::Choose(index),
                        before.map(FieldEdit::Choose),
                    );
                }
            }
        }
        Ok(())
    }

    pub(in super::super) fn pdf_state(&self, full: bool) -> Option<Value> {
        let view = self.pdf.as_ref()?;
        let page = view.geometry.current();
        let mut state = json!({
            "page": page + 1,
            "pages": view.info.pages.len(),
            "zoom": (view.geometry.zoom() * 100.0).round(),
            "facing": view.geometry.facing(),
            "night": view.colors == PageColors::Night,
        });
        if view.modified() {
            state["unsaved_changes"] = json!(true);
        }
        if let Some((notice, _)) = &view.notice {
            state["notice"] = json!(notice);
        }
        if view.find.open {
            state["search"] = json!({
                "text": view.find.edit.line.text(),
                "results": view.find.matches.len(),
                "current": view.find.current.map(|index| index + 1),
                "finished": view.find.done,
            });
        }
        if full {
            if view.find.open {
                let results: Vec<_> = view
                    .find
                    .matches
                    .iter()
                    .take(MAX_RESULTS)
                    .map(|found| json!({"page": found.page + 1, "text": found.snippet.text}))
                    .collect();
                state["search"]["first_results"] = json!(results);
            }
            let fields: Vec<_> = view
                .details(page)
                .into_iter()
                .flat_map(|details| &details.fields)
                .map(|field| {
                    let mut entry = json!({
                        "name": field.name,
                        "value": field.value,
                        "kind": match field.kind {
                            PdfFieldKind::Text { .. } => "text",
                            PdfFieldKind::CheckBox => "box",
                            PdfFieldKind::Radio => "option",
                            PdfFieldKind::Choice => "list",
                        },
                    });
                    if !field.options.is_empty() {
                        entry["options"] = json!(field.options);
                    }
                    entry
                })
                .collect();
            if !fields.is_empty() {
                state["fields_of_page"] = json!(fields);
            }
        }
        Some(state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_found_across_lines_and_letter_cases() {
        let chars: Vec<_> = "El Total\r\nfinal, y otro total final"
            .chars()
            .map(|value| PdfTextChar { value, rect: None })
            .collect();
        assert_eq!(locate(&chars, "total final"), [(3, 14), (24, 34)]);
        assert!(locate(&chars, "nada").is_empty());
        assert!(locate(&chars, "  ").is_empty());
    }
}

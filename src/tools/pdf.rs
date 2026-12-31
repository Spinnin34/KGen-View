//! Existing PDF files: read, search, see, join, split, turn, stamp and fill.
use std::path::Path;

use super::{args::writable, *};
use crate::pdf::{
    COLOR_NAMES, FieldEdit, MarkStyle, PdfField, PdfFieldKind,
    ops::{self, OpenError, Pdf, Place, Stamp},
};

fn source() -> (&'static str, Value) {
    ("path", text("PDF file."))
}

fn password() -> (&'static str, Value) {
    ("password", text("Password of the PDF."))
}

fn some_pages(about: &str) -> (&'static str, Value) {
    (
        "pages",
        text(&format!(
            "{about} Such as \"1-3, 7, last\", \"odd\" or \"even\". All by default."
        )),
    )
}

fn result() -> (&'static str, Value) {
    (
        "output",
        text("PDF file to write. It can be the same file with 'overwrite'."),
    )
}

const POSITIONS: [&str; 9] = [
    "center",
    "top-left",
    "top",
    "top-right",
    "left",
    "right",
    "bottom-left",
    "bottom",
    "bottom-right",
];

fn place(position: &str) -> Place {
    let part = |low: &str, high: &str| {
        if position.contains(low) {
            -1
        } else {
            i8::from(position.contains(high))
        }
    };
    if position == "center" {
        Place::Center
    } else {
        Place::Edge(part("left", "right"), part("bottom", "top"))
    }
}

pub(super) const TOOLS: &[Tool] = &[
    tool(
        "pdf_info",
        Effect::Reads,
        || object(&["path"], vec![source(), password()]),
        info,
        "Pages, sizes, author data, outline and form fields of a PDF.",
    ),
    tool(
        "pdf_text",
        Effect::Reads,
        || {
            object(
                &["path"],
                vec![
                    source(),
                    some_pages("Pages to read."),
                    (
                        "max_chars",
                        integer(
                            "60000 by default. The answer says where to continue.",
                            100,
                            1_000_000,
                        ),
                    ),
                    password(),
                ],
            )
        },
        read_text,
        "Text of a PDF by pages. Scanned pages have no text: read them with image_ocr.",
    ),
    tool(
        "pdf_search",
        Effect::Reads,
        || {
            object(
                &["path", "query"],
                vec![
                    source(),
                    (
                        "query",
                        text("Text to find, without difference of case or accents."),
                    ),
                    some_pages("Pages to search."),
                    ("limit", integer("100 by default.", 1, 5000)),
                    password(),
                ],
            )
        },
        search,
        "Find a text in a PDF, with its page and the words around it.",
    ),
    tool(
        "pdf_render",
        Effect::Creates,
        || {
            object(
                &["path"],
                vec![
                    source(),
                    some_pages("Pages to see. The first 4 are shown."),
                    (
                        "output_folder",
                        text(
                            "Folder for PNG files of every page. Without it the pages are only shown.",
                        ),
                    ),
                    (
                        "dpi",
                        integer("Resolution of the files. 200 by default.", 36, 600),
                    ),
                    password(),
                    overwrite(),
                ],
            )
        },
        render,
        "Look at the pages of a PDF, or export them as PNG pictures.",
    ),
    tool(
        "pdf_merge",
        Effect::Creates,
        || {
            object(
                &["parts", "output"],
                vec![
                    (
                        "parts",
                        list(
                            "Documents, in order.",
                            object(
                                &["path"],
                                vec![source(), some_pages("Pages to take."), password()],
                            ),
                        ),
                    ),
                    result(),
                    overwrite(),
                ],
            )
        },
        merge,
        "Join several PDF files, or pages of them, in the given order.",
    ),
    tool(
        "pdf_split",
        Effect::Creates,
        || {
            object(
                &["path", "output_folder"],
                vec![
                    source(),
                    ("output_folder", text("Folder of the results.")),
                    (
                        "every",
                        integer("Pages of each file. 1 by default.", 1, 100_000),
                    ),
                    (
                        "ranges",
                        list(
                            "Pages of each file, instead of 'every': [\"1-3\", \"4-last\"].",
                            text("Pages."),
                        ),
                    ),
                    password(),
                    overwrite(),
                ],
            )
        },
        split,
        "Divide a PDF in several files: page by page, in groups or by ranges.",
    ),
    tool(
        "pdf_pages",
        Effect::Creates,
        || {
            object(
                &["path", "output"],
                vec![
                    source(),
                    (
                        "pages",
                        text(
                            "Pages of the result and their order, such as \"3, 1-2, 5-last\". Repeats are allowed.",
                        ),
                    ),
                    ("remove", text("Pages to take out, instead of 'pages'.")),
                    (
                        "rotate",
                        list(
                            "Turns, with the page numbers of the original.",
                            object(
                                &["degrees"],
                                vec![
                                    some_pages("Pages to turn."),
                                    (
                                        "degrees",
                                        json!({"type": "integer", "enum": [90, 180, 270], "description": "To the right."}),
                                    ),
                                ],
                            ),
                        ),
                    ),
                    result(),
                    password(),
                    overwrite(),
                ],
            )
        },
        organize,
        "Reorder, extract, remove and turn pages of a PDF.",
    ),
    tool(
        "pdf_stamp",
        Effect::Creates,
        || {
            object(
                &["path", "output", "text"],
                vec![
                    source(),
                    (
                        "text",
                        text(
                            "Text over the pages. {page} and {pages} are replaced. Letters of western languages.",
                        ),
                    ),
                    some_pages("Pages with the text."),
                    ("position", one_of("center by default.", &POSITIONS)),
                    (
                        "size",
                        number(
                            "Points. 60 in the center and 10 in the edges by default.",
                            4.0,
                            400.0,
                        ),
                    ),
                    (
                        "color",
                        text("#rrggbb or a name such as red. Gray by default."),
                    ),
                    (
                        "opacity",
                        number(
                            "From 0 to 1. 0.25 in the center and 1 in the edges by default.",
                            0.02,
                            1.0,
                        ),
                    ),
                    (
                        "angle",
                        number("Degrees. 45 in the center by default.", -180.0, 180.0),
                    ),
                    (
                        "margin",
                        number("Points to the edge. 28 by default.", 0.0, 400.0),
                    ),
                    (
                        "first_number",
                        integer(
                            "Number of the first page for {page}. 1 by default.",
                            0,
                            1_000_000,
                        ),
                    ),
                    result(),
                    password(),
                    overwrite(),
                ],
            )
        },
        stamp,
        "Write a watermark, page numbers or any line over the pages of a PDF.",
    ),
    tool(
        "pdf_fill",
        Effect::Creates,
        || {
            object(
                &["path", "output", "fields"],
                vec![
                    source(),
                    (
                        "fields",
                        json!({
                            "type": "object",
                            "description": "Values by the name of the field in 'pdf_info': text, true or false for boxes, and the text of the option for lists and round buttons.",
                        }),
                    ),
                    result(),
                    password(),
                    overwrite(),
                ],
            )
        },
        fill,
        "Fill the form of a PDF and save it in a new file.",
    ),
    tool(
        "pdf_highlight",
        Effect::Creates,
        || {
            object(
                &["path", "output", "texts"],
                vec![
                    source(),
                    (
                        "texts",
                        list("Texts to mark wherever they appear.", text("Text.")),
                    ),
                    (
                        "style",
                        one_of(
                            "highlight by default. text changes the color of the letters.",
                            &MarkStyle::NAMES,
                        ),
                    ),
                    (
                        "color",
                        text(
                            "yellow (default), green, blue, pink, red or purple, in a tone that suits the style. Also #rrggbb and more names; use light ones to highlight.",
                        ),
                    ),
                    some_pages("Pages."),
                    result(),
                    password(),
                    overwrite(),
                ],
            )
        },
        highlight,
        "Highlight, underline or strike through texts of a PDF, or change the color of their letters. Every reader shows and can remove the marks.",
    ),
    tool(
        "pdf_color",
        Effect::Creates,
        || {
            object(
                &["path", "output", "color"],
                vec![
                    source(),
                    (
                        "color",
                        text("New color of the letters: #rrggbb or a name such as red."),
                    ),
                    (
                        "texts",
                        list(
                            "Only these texts, wherever they appear. All the text by default, except the light letters over dark backgrounds.",
                            text("Text."),
                        ),
                    ),
                    (
                        "from",
                        text(
                            "Only the letters that have this color now, such as #000000, or #ffffff for the light ones. Not with 'texts'.",
                        ),
                    ),
                    some_pages("Pages."),
                    result(),
                    password(),
                    overwrite(),
                ],
            )
        },
        recolor,
        "Change the color of the letters of a PDF: all of them, the ones with a color, or some words.",
    ),
    tool(
        "pdf_add_image",
        Effect::Creates,
        || {
            object(
                &["path", "output", "image"],
                vec![
                    source(),
                    (
                        "image",
                        text("Picture to put over the pages. PNG keeps its transparency."),
                    ),
                    some_pages("Pages with the picture."),
                    ("position", one_of("bottom-right by default.", &POSITIONS)),
                    (
                        "x",
                        number(
                            "Points from the left edge of the page, with 'y' and instead of 'position'.",
                            0.0,
                            15_000.0,
                        ),
                    ),
                    (
                        "y",
                        number("Points from the top edge of the page.", 0.0, 15_000.0),
                    ),
                    (
                        "width",
                        number(
                            "Width in points; the height follows. 120 by default.",
                            4.0,
                            5000.0,
                        ),
                    ),
                    (
                        "margin",
                        number("Points to the edge. 28 by default.", 0.0, 400.0),
                    ),
                    result(),
                    password(),
                    overwrite(),
                ],
            )
        },
        add_image,
        "Put a logo, a stamp or the picture of a signature over the pages of a PDF.",
    ),
    tool(
        "pdf_images",
        Effect::Creates,
        || {
            object(
                &["path", "output_folder"],
                vec![
                    source(),
                    some_pages("Pages."),
                    ("output_folder", text("Folder of the results.")),
                    (
                        "min_side",
                        integer(
                            "Leave out the pictures smaller than this. 32 by default.",
                            1,
                            10_000,
                        ),
                    ),
                    password(),
                    overwrite(),
                ],
            )
        },
        extract_images,
        "Take out the pictures inside a PDF as PNG files, with their original size.",
    ),
];

pub(super) fn open(path: &Path, password: Option<&str>) -> Result<Pdf, String> {
    Pdf::open(path, password).map_err(|error| match error {
        OpenError::Password => format!(
            "{} needs a password{}.",
            path.display(),
            if password.is_some() {
                ": this one is wrong"
            } else {
                ""
            }
        ),
        OpenError::Other(error) => format!("{}: {error}", path.display()),
    })
}

fn opened(args: &Args) -> Result<Pdf, String> {
    open(&args.file("path")?, args.text("password"))
}

fn target(args: &Args) -> Result<std::path::PathBuf, String> {
    let path = args.path("output")?.ok_or("Missing argument: output.")?;
    let path = if path.extension().is_none() {
        path.with_extension("pdf")
    } else {
        path
    };
    writable(&path, args.flag("overwrite"))?;
    Ok(path)
}

fn saved(path: &Path, extra: Value) -> Reply {
    let mut value = json!({
        "output": path,
        "bytes": std::fs::metadata(path).map_or(0, |data| data.len()),
    });
    if let (Some(value), Value::Object(extra)) = (value.as_object_mut(), extra) {
        value.extend(extra);
    }
    value.into()
}

fn fields(document: &Pdf) -> Result<Vec<PdfField>, String> {
    let mut fields = Vec::new();
    for page in 0..document.page_count() {
        fields.extend(document.details(page)?.fields);
    }
    Ok(fields)
}

fn info(args: &Args, _: &Context) -> Result<Reply, String> {
    let document = opened(args)?;
    let info = &document.info;
    // Documents usually repeat the same size.
    let mut sizes: Vec<(u32, u32, usize)> = Vec::new();
    for page in &info.pages {
        let size = (page.width.round() as u32, page.height.round() as u32);
        match sizes.iter_mut().find(|known| (known.0, known.1) == size) {
            Some(known) => known.2 += 1,
            None => sizes.push((size.0, size.1, 1)),
        }
    }
    let data = &info.metadata;
    let outline: Vec<_> = info
        .bookmarks
        .iter()
        .map(|mark| {
            json!({
                "level": mark.depth + 1,
                "title": mark.title,
                "page": mark.target.map(|target| target.page + 1),
            })
        })
        .collect();
    let form: Vec<_> = fields(&document)?
        .iter()
        .map(|field| {
            let mut value = json!({
                "name": field.name,
                "page": field.page + 1,
                "kind": match field.kind {
                    PdfFieldKind::Text { multiline: true } => "long text",
                    PdfFieldKind::Text { .. } => "text",
                    PdfFieldKind::CheckBox => "check box",
                    PdfFieldKind::Radio => "round button",
                    PdfFieldKind::Choice => "list",
                },
                "value": field.value,
            });
            if !field.options.is_empty() {
                value["options"] = json!(field.options);
            }
            value
        })
        .collect();
    Ok(json!({
        "path": info.path,
        "bytes": info.file_size,
        "pages": info.pages.len(),
        "sizes": sizes.iter().map(|(width, height, count)| json!({
            "width_points": width, "height_points": height, "pages": count,
        })).collect::<Vec<_>>(),
        "title": data.title,
        "author": data.author,
        "subject": data.subject,
        "keywords": data.keywords,
        "creator": data.creator,
        "producer": data.producer,
        "created": data.created,
        "modified": data.modified,
        "outline": outline,
        "fields": form,
    })
    .into())
}

fn read_text(args: &Args, context: &Context) -> Result<Reply, String> {
    let document = opened(args)?;
    let pages = args::pages(args.text("pages"), document.page_count())?;
    let mut left = args.integer("max_chars").unwrap_or(60_000) as usize;
    let mut texts = Vec::new();
    let mut next = None;
    let mut empty = 0;
    for page in &pages {
        context.check()?;
        if left == 0 {
            next = Some(page + 1);
            break;
        }
        let mut text = document.text(*page)?.replace("\r\n", "\n");
        let length = text.chars().count();
        empty += usize::from(text.trim().is_empty());
        let mut value = json!({"page": page + 1});
        if length > left {
            text = text.chars().take(left).collect();
            value["cut"] = true.into();
        }
        left = left.saturating_sub(length);
        value["text"] = text.into();
        texts.push(value);
    }
    let mut value = json!({"total_pages": document.page_count(), "pages": texts});
    if let Some(next) = next {
        value["next_page"] = next.into();
    }
    if empty > 0 {
        value["note"] =
            format!("{empty} pages have no text. If they are scanned, use image_ocr.").into();
    }
    Ok(value.into())
}

fn search(args: &Args, context: &Context) -> Result<Reply, String> {
    let document = opened(args)?;
    let query = args.required("query")?;
    let limit = args.integer("limit").unwrap_or(100) as usize;
    let mut found = Vec::new();
    let mut total = 0;
    for page in args::pages(args.text("pages"), document.page_count())? {
        context.check()?;
        for item in document.matches(page, query)? {
            total += 1;
            if found.len() < limit {
                found.push(json!({"page": page + 1, "text": item.snippet.text}));
            }
        }
    }
    Ok(json!({"total": total, "matches": found}).into())
}

fn render(args: &Args, context: &Context) -> Result<Reply, String> {
    const SHOWN: usize = 4;
    let path = args.file("path")?;
    let document = open(&path, args.text("password"))?;
    let pages = args::pages(args.text("pages"), document.page_count())?;
    let dpi = args.integer("dpi").unwrap_or(200) as f32;
    let folder = args.path("output_folder")?;
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let digits = document.page_count().to_string().len();
    let mut files = Vec::new();
    let mut pictures = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        context.check()?;
        (context.progress)(index as f64, pages.len() as f64, "");
        if index < SHOWN {
            let look = document.render(*page, 200.0, Some(LOOK_SIDE))?;
            pictures.push(picture(look.width, look.height, &look.bgra)?);
        } else if folder.is_none() {
            break;
        }
        if let Some(folder) = &folder {
            let file = folder.join(format!("{name}-{:0digits$}.png", page + 1));
            writable(&file, args.flag("overwrite"))?;
            files.push(ops::write_page_png(
                document.render(*page, dpi, None)?,
                &file,
            )?);
        }
    }
    let shown: Vec<_> = pages.iter().take(SHOWN).map(|page| page + 1).collect();
    Ok(Reply {
        pictures,
        ..json!({"total_pages": document.page_count(), "shown_pages": shown, "files": files}).into()
    })
}

fn merge(args: &Args, context: &Context) -> Result<Reply, String> {
    let output = target(args)?;
    let mut parts = Vec::new();
    for part in args.list("parts") {
        context.check()?;
        let raw = part["path"].as_str().unwrap_or_default();
        let document = open(
            &args::existing(args.resolve(raw)?)?,
            part["password"].as_str(),
        )?;
        let pages = args::pages(part["pages"].as_str(), document.page_count())?;
        parts.push((document, pages));
    }
    let parts: Vec<_> = parts
        .iter()
        .map(|(document, pages)| (document, pages.clone()))
        .collect();
    let count = ops::assemble(&parts, &output)?;
    Ok(saved(&output, json!({"pages": count})))
}

fn split(args: &Args, context: &Context) -> Result<Reply, String> {
    let path = args.file("path")?;
    let document = open(&path, args.text("password"))?;
    let count = document.page_count();
    let folder = args
        .path("output_folder")?
        .ok_or("Missing argument: output_folder.")?;
    let ranges = args.list("ranges");
    let groups: Vec<Vec<usize>> = if ranges.is_empty() {
        let every = args.integer("every").unwrap_or(1) as usize;
        let all: Vec<_> = (0..count).collect();
        all.chunks(every).map(<[usize]>::to_vec).collect()
    } else {
        ranges
            .iter()
            .map(|range| args::pages(range.as_str(), count))
            .collect::<Result<_, _>>()?
    };
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let digits = groups.len().to_string().len();
    let files: Vec<_> = (1..=groups.len())
        .map(|index| folder.join(format!("{name}-{index:0digits$}.pdf")))
        .collect();
    // Every name is checked before writing the first file.
    for file in &files {
        writable(file, args.flag("overwrite"))?;
    }
    let mut written = Vec::new();
    for (index, (file, pages)) in files.iter().zip(&groups).enumerate() {
        context.check()?;
        (context.progress)(index as f64, files.len() as f64, "");
        let count = ops::assemble(&[(&document, pages.clone())], file)?;
        written.push(json!({"output": file, "pages": count}));
    }
    Ok(json!({"files": written}).into())
}

fn organize(args: &Args, _: &Context) -> Result<Reply, String> {
    let document = opened(args)?;
    let count = document.page_count();
    let pages = match (args.text("pages"), args.text("remove")) {
        (Some(_), Some(_)) => return Err("Use 'pages' or 'remove', not both.".into()),
        (None, Some(gone)) => {
            let gone = args::pages(Some(gone), count)?;
            (0..count).filter(|page| !gone.contains(page)).collect()
        }
        (pages, None) => args::pages(pages, count)?,
    };
    let turns = args.list("rotate");
    if document.is_whole(&pages) && turns.is_empty() {
        return Err("There is nothing to do: use 'pages', 'remove' or 'rotate'.".into());
    }
    let output = target(args)?;
    for turn in turns {
        let quarters = (turn["degrees"].as_f64().unwrap_or(0.0) / 90.0) as u16;
        for page in args::pages(turn["pages"].as_str(), count)? {
            document.rotate(page, quarters)?;
        }
    }
    let count = if document.is_whole(&pages) {
        document.save(&output)?;
        count
    } else {
        ops::assemble(&[(&document, pages)], &output)?
    };
    Ok(saved(&output, json!({"pages": count})))
}

fn stamp(args: &Args, context: &Context) -> Result<Reply, String> {
    let mut document = opened(args)?;
    let output = target(args)?;
    let position = args.text("position").unwrap_or("center");
    let place = place(position);
    let center = place == Place::Center;
    let number = |name, middle: f32, edge: f32| {
        args.number(name)
            .map_or(if center { middle } else { edge }, |value| value as f32)
    };
    let count = document.page_count();
    let first = args.integer("first_number").unwrap_or(1) as usize;
    let pattern = args.required("text")?;
    let pages = args::pages(args.text("pages"), count)?;
    for page in &pages {
        context.check()?;
        document.stamp(
            *page,
            &Stamp {
                text: pattern
                    .replace("{page}", &(page + first).to_string())
                    .replace("{pages}", &(count + first - 1).to_string()),
                size: number("size", 60.0, 10.0),
                color: parse_color(args.text("color").unwrap_or("#6b7280"))?,
                opacity: number("opacity", 0.25, 1.0),
                angle: number("angle", 45.0, 0.0),
                place,
                margin: number("margin", 28.0, 28.0),
            },
        )?;
    }
    document.save(&output)?;
    Ok(saved(&output, json!({"stamped_pages": pages.len()})))
}

fn fill(args: &Args, _: &Context) -> Result<Reply, String> {
    let mut document = opened(args)?;
    let output = target(args)?;
    let values = args
        .get("fields")
        .and_then(Value::as_object)
        .ok_or("Missing argument: fields.")?;
    let known = fields(&document)?;
    if known.is_empty() {
        return Err("The document has no form.".into());
    }
    for (name, value) in values {
        let same: Vec<_> = known.iter().filter(|field| field.name == *name).collect();
        let Some(field) = same.first() else {
            let mut names: Vec<_> = known.iter().map(|field| field.name.as_str()).collect();
            names.dedup();
            return Err(format!(
                "There is no field '{name}'. Fields: {}.",
                names.join(", ")
            ));
        };
        let words = match value {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            value => value.to_string(),
        };
        let choice = |field: &PdfField| {
            field
                .options
                .iter()
                .position(|option| option.eq_ignore_ascii_case(&words))
        };
        let missing = |options: Vec<&str>| {
            format!(
                "'{name}' has no option '{words}'. Options: {}.",
                options.join(", ")
            )
        };
        match field.kind {
            PdfFieldKind::Text { .. } => {
                document.edit_field(field.page, field.annotation, &FieldEdit::Text(words))?;
            }
            PdfFieldKind::Choice => {
                let index = choice(field)
                    .ok_or_else(|| missing(field.options.iter().map(String::as_str).collect()))?;
                document.edit_field(field.page, field.annotation, &FieldEdit::Choose(index))?;
            }
            PdfFieldKind::CheckBox => {
                let wanted = value
                    .as_bool()
                    .ok_or_else(|| format!("'{name}' is a box: use true or false."))?;
                if is_on(field) != wanted {
                    document.edit_field(field.page, field.annotation, &FieldEdit::Click)?;
                }
            }
            PdfFieldKind::Radio => {
                let button = same
                    .iter()
                    .find(|field| choice(field).is_some())
                    .or_else(|| {
                        // Without names, the position chooses: 1 is the first button.
                        let index = words.parse::<usize>().ok()?.checked_sub(1)?;
                        same.get(index)
                    })
                    .ok_or_else(|| {
                        missing(
                            same.iter()
                                .flat_map(|field| field.options.iter().map(String::as_str))
                                .collect(),
                        )
                    })?;
                if !is_on(button) {
                    document.edit_field(button.page, button.annotation, &FieldEdit::Click)?;
                }
            }
        }
    }
    document.save(&output)?;
    let now: Vec<_> = fields(&document)?
        .iter()
        .filter(|field| values.contains_key(&field.name))
        .map(|field| json!({"name": field.name, "value": field.value}))
        .collect();
    Ok(saved(&output, json!({"fields": now})))
}

fn is_on(field: &PdfField) -> bool {
    !matches!(field.value.as_str(), "" | "Off" | "false")
}

/// Marks texts and says how many times each one appears.
fn mark_texts(
    args: &Args,
    context: &Context,
    style: MarkStyle,
    [red, green, blue]: [u8; 3],
) -> Result<Reply, String> {
    let document = opened(args)?;
    let output = target(args)?;
    let color = u32::from_be_bytes([0, red, green, blue]);
    let pages = args::pages(args.text("pages"), document.page_count())?;
    let mut counts = Vec::new();
    for query in args.list("texts").iter().filter_map(Value::as_str) {
        let mut found = 0;
        for page in &pages {
            context.check()?;
            found += document.mark(*page, query, style, color)?;
        }
        counts.push(json!({"text": query, "found": found}));
    }
    if counts.iter().all(|count| count["found"] == 0) {
        return Err("None of the texts is in those pages, so nothing was written.".into());
    }
    document.save(&output)?;
    Ok(saved(&output, json!({"marks": counts})))
}

fn highlight(args: &Args, context: &Context) -> Result<Reply, String> {
    let style = args
        .text("style")
        .and_then(MarkStyle::named)
        .unwrap_or_default();
    let name = args.text("color").unwrap_or(COLOR_NAMES[0]);
    let color = match COLOR_NAMES.iter().position(|known| *known == name) {
        Some(index) => {
            let [_, red, green, blue] = style.colors()[index].to_be_bytes();
            [red, green, blue]
        }
        None => parse_color(name)?,
    };
    mark_texts(args, context, style, color)
}

fn recolor(args: &Args, context: &Context) -> Result<Reply, String> {
    let color = parse_color(args.required("color")?)?;
    let from = args.text("from").map(parse_color).transpose()?;
    if !args.list("texts").is_empty() {
        if from.is_some() {
            return Err("Use 'texts' or 'from', not both.".into());
        }
        return mark_texts(args, context, MarkStyle::Text, color);
    }
    let document = opened(args)?;
    let output = target(args)?;
    let pages = args::pages(args.text("pages"), document.page_count())?;
    let (mut changed, mut hidden) = (0, 0);
    for (index, page) in pages.iter().enumerate() {
        context.check()?;
        (context.progress)(index as f64, pages.len() as f64, "");
        let (more, out) = document.recolor(*page, from, color)?;
        changed += more;
        hidden += out;
    }
    if changed == 0 {
        return Err(if hidden > 0 {
            "The text of those pages is inside shared drawings of the file. Use 'texts' to color some words.".into()
        } else {
            "There is no text to change in those pages, so nothing was written. Scanned pages are pictures.".into()
        });
    }
    document.save(&output)?;
    let mut result = json!({"changed_pieces": changed});
    if hidden > 0 {
        result["note"] = format!(
            "{hidden} pieces of text inside shared drawings of the file keep their color. Use 'texts' for them."
        )
        .into();
    }
    Ok(saved(&output, result))
}

fn add_image(args: &Args, context: &Context) -> Result<Reply, String> {
    let document = opened(args)?;
    let output = target(args)?;
    let path = args.file("image")?;
    let failed = |error: String| format!("{}: {error}", path.display());
    let image = image::ImageReader::open(&path)
        .and_then(image::ImageReader::with_guessed_format)
        .map_err(|error| failed(error.to_string()))?
        .decode()
        .map_err(|error| failed(error.to_string()))?;
    let place = match (args.number("x"), args.number("y")) {
        (Some(x), Some(y)) => Place::At(x as f32, y as f32),
        (None, None) => place(args.text("position").unwrap_or("bottom-right")),
        _ => return Err("Use 'x' and 'y' together.".into()),
    };
    let width = args.number("width").unwrap_or(120.0) as f32;
    let margin = args.number("margin").unwrap_or(28.0) as f32;
    let pages = args::pages(args.text("pages"), document.page_count())?;
    for page in &pages {
        context.check()?;
        document.add_image(*page, &image, width, place, margin)?;
    }
    document.save(&output)?;
    Ok(saved(&output, json!({"changed_pages": pages.len()})))
}

fn extract_images(args: &Args, context: &Context) -> Result<Reply, String> {
    let path = args.file("path")?;
    let document = open(&path, args.text("password"))?;
    let folder = args
        .path("output_folder")?
        .ok_or("Missing argument: output_folder.")?;
    let least = args.integer("min_side").unwrap_or(32);
    let name = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut files = Vec::new();
    for page in args::pages(args.text("pages"), document.page_count())? {
        context.check()?;
        let images = document
            .images(page)?
            .into_iter()
            .filter(|image| image.width().min(image.height()) >= least);
        for (index, image) in images.enumerate() {
            let file = folder.join(format!("{name}-p{}-{}.png", page + 1, index + 1));
            writable(&file, args.flag("overwrite"))?;
            image
                .save(&file)
                .map_err(|error| format!("{}: {error}", file.display()))?;
            files.push(json!({
                "output": file, "page": page + 1, "width": image.width(), "height": image.height(),
            }));
        }
    }
    Ok(json!({"files": files}).into())
}

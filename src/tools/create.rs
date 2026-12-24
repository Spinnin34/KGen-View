//! Creation of documents. Only the assistant has these tools.
use super::{args::writable, *};
use crate::{compose, pdf::ops};

const SHOWN: usize = 8;

const fn assistant(tool: Tool) -> Tool {
    Tool {
        assistant_only: true,
        ..tool
    }
}

fn preview() -> (&'static str, Value) {
    (
        "preview",
        json!({
            "type": ["boolean", "string"],
            "description": "Return pictures of the pages to check the design: true for the first ones, or pages such as \"1, 4-6\". 8 at most.",
        }),
    )
}

pub(super) const TOOLS: &[Tool] = &[
    assistant(tool(
        "pdf_guide",
        Effect::Reads,
        || {
            let topics: Vec<_> = compose::topics().map(|(name, _)| name).collect();
            let about = compose::topics()
                .map(|(name, about)| format!("{name}: {about}"))
                .collect::<Vec<_>>()
                .join(". ");
            object(
                &[],
                vec![(
                    "topic",
                    one_of(&format!("overview by default. {about}."), &topics),
                )],
            )
        },
        guide,
        "How to create professional PDF documents with pdf_create. Read 'overview' and 'design' before the first one, and 'images' when there are photos.",
    )),
    assistant(tool(
        "pdf_create",
        Effect::Creates,
        || {
            object(
                &["output"],
                vec![
                    ("output", text("PDF file to write.")),
                    (
                        "document",
                        json!({
                            "type": "object",
                            "description": "Description of the document: title, theme, cover, content (list of blocks)... See pdf_guide.",
                        }),
                    ),
                    (
                        "source",
                        text(
                            "File with the description, .json or .md, instead of 'document'. Good for long documents.",
                        ),
                    ),
                    preview(),
                    overwrite(),
                ],
            )
        },
        create,
        "Create a finished, professional PDF from a description: covers, photos, galleries, text around images, tables, vector charts, formulas, code, columns, table of contents, footnotes, links and archive or accessible standards. Read pdf_guide first. Ask for a preview and look at it before giving the file to the user.",
    )),
    assistant(tool(
        "pdf_from_images",
        Effect::Creates,
        || {
            object(
                &["paths", "output"],
                vec![
                    (
                        "paths",
                        list(
                            "Pictures in order, folders or names with * and ?.",
                            text("Path."),
                        ),
                    ),
                    ("output", text("PDF file to write.")),
                    (
                        "page_size",
                        one_of(
                            "image makes each page as its picture (default).",
                            &["image", "a4", "a5", "a3", "letter"],
                        ),
                    ),
                    (
                        "margin",
                        number("Points around the picture. 0 by default.", 0.0, 200.0),
                    ),
                    ("title", text("Title of the document.")),
                    preview(),
                    overwrite(),
                ],
            )
        },
        from_images,
        "Make a PDF with one picture on each page, such as scans or a portfolio.",
    )),
];

fn guide(args: &Args, _: &Context) -> Result<Reply, String> {
    let topic = args.text("topic").unwrap_or("overview");
    let mut content = compose::guide(topic)
        .ok_or_else(|| format!("There is no topic '{topic}'."))?
        .to_owned();
    if topic == "overview" {
        content.push_str("\n## In this computer\n\nThemes: ");
        let themes: Vec<_> = compose::theme_names()
            .map(|(name, about)| format!("{name} ({about})"))
            .collect();
        content.push_str(&themes.join(", "));
        content.push_str(".\n\nFont families for `theme`: ");
        content.push_str(&compose::font_families().join(", "));
        content.push_str(".\n");
    }
    Ok(Reply {
        text: Some(content),
        ..json!({"topic": topic}).into()
    })
}

fn create(args: &Args, context: &Context) -> Result<Reply, String> {
    let output = target(args)?;
    let read;
    let mut base = output.parent().unwrap_or(&output).to_path_buf();
    let document = match (args.get("document"), args.path("source")?) {
        (Some(document), None) => document,
        (None, Some(path)) => {
            let path = args::existing(path)?;
            let content = std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            // Its pictures are next to it.
            base = path.parent().unwrap_or(&path).to_path_buf();
            read = if path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
            {
                serde_json::from_str(content.trim_start_matches('\u{feff}'))
                    .map_err(|error| format!("{}: {error}", path.display()))?
            } else {
                json!({"markdown": content})
            };
            &read
        }
        _ => return Err("Use 'document' or 'source', one of them.".into()),
    };
    finish(document, &base, &output, args, context)
}

fn target(args: &Args) -> Result<std::path::PathBuf, String> {
    let output = args.path("output")?.ok_or("Missing argument: output.")?;
    let output = match output.extension() {
        None => output.with_extension("pdf"),
        Some(extension) if extension.eq_ignore_ascii_case("pdf") => output,
        Some(_) => return Err("The extension of 'output' must be .pdf.".into()),
    };
    writable(&output, args.flag("overwrite"))?;
    Ok(output)
}

fn finish(
    document: &Value,
    base: &std::path::Path,
    output: &std::path::Path,
    args: &Args,
    context: &Context,
) -> Result<Reply, String> {
    (context.progress)(0.0, 1.0, "Composing the document");
    let made = compose::compose(document, base)?;
    context.check()?;
    let pages = match args.get("preview") {
        Some(Value::Bool(true)) => (0..made.pages.min(SHOWN)).collect(),
        Some(Value::String(pages)) => args::pages(Some(pages), made.pages)?,
        _ => Vec::new(),
    };
    ops::write_file(output, &made.bytes)?;
    let mut warnings = made.warnings;
    let mut pictures = Vec::new();
    let shown = &pages[..pages.len().min(SHOWN)];
    if !shown.is_empty() {
        // The document is already in its place: without the reader there are just no pictures.
        match ops::preview(&made.bytes, shown, 1100) {
            Ok(views) => {
                for view in views {
                    pictures.push(picture(view.width, view.height, &view.bgra)?);
                }
            }
            Err(error) => warnings.push(format!("There is no preview: {error}")),
        }
    }
    let shown: Vec<_> = shown
        .iter()
        .take(pictures.len())
        .map(|page| page + 1)
        .collect();
    let outline: Vec<_> = made
        .outline
        .iter()
        .map(|(level, title, page)| json!({"level": level, "title": title, "page": page}))
        .collect();
    Ok(Reply {
        pictures,
        ..json!({
            "output": output,
            "pages": made.pages,
            "bytes": made.bytes.len(),
            "fonts": made.fonts,
            "outline": outline,
            "warnings": warnings,
            "preview_pages": shown,
        })
        .into()
    })
}

fn from_images(args: &Args, context: &Context) -> Result<Reply, String> {
    let output = target(args)?;
    let files = args.files(images::is_picture)?;
    let margin = args.number("margin").unwrap_or(0.0);
    let paper = args.text("page_size").filter(|size| *size != "image");
    let mut sections = Vec::new();
    for path in &files {
        context.check()?;
        let (width, height) = images::size(path, context)?;
        let (width, height) = (f64::from(width), f64::from(height));
        let mut section = json!({
            "type": "section",
            "bare": true,
            "margin": margin,
            "vertical": "center",
            "blocks": [{"type": "image", "path": path, "alt": path.file_stem().unwrap_or_default().to_string_lossy()}],
        });
        match paper {
            Some(size) => {
                section["page_size"] = size.into();
                section["landscape"] = (width > height).into();
            }
            None => {
                // The longest side is the one of an A4, whatever the pixels are.
                let scale = 841.89 / width.max(height);
                let side = |pixels: f64| (pixels * scale).max(72.0) + margin * 2.0;
                section["page_size"] = json!([side(width), side(height)]);
            }
        }
        sections.push(section);
    }
    let title = args.text("title").map_or_else(
        || output.file_stem().unwrap_or_default().to_string_lossy(),
        Into::into,
    );
    let document = json!({
        "title": title,
        "show_title": false,
        "theme": "minimal",
        "content": sections,
    });
    let base = output.parent().unwrap_or(&output);
    finish(&document, base, &output, args, context)
}

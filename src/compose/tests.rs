use serde_json::{Value, json};

use super::*;

fn make(source: &Value) -> Output {
    compose(source, Path::new(".")).unwrap()
}

fn text_of(document: &Output) -> Option<Vec<String>> {
    crate::pdf::ops::test_text(&document.bytes)
}

/// A picture without files: a gradient of the given size.
fn photo(width: u32, height: u32) -> String {
    let pixels = image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([(x * 255 / width) as u8, (y * 255 / height) as u8, 120])
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    pixels
        .write_to(&mut bytes, image::ImageFormat::Jpeg)
        .unwrap();
    format!(
        "data:image/jpeg;base64,{}",
        crate::base64::encode(&bytes.into_inner())
    )
}

#[test]
fn every_block_takes_its_colors() {
    let output = make(&json!({
        "title": "Colores", "theme": {"base": "corporate", "heading_colors": ["azul", "#d92d20"]},
        "content": [
            {"type": "heading", "text": "Uno"},
            "Texto <span style=\"color:red;font-size:16pt\">grande</span> y <mark color=\"lime\">marcado</mark>.",
            {"type": "paragraph", "text": [{"text": "suelto", "color": "teal", "highlight": "#ffe0e0", "size": 14}]},
            {"type": "list", "items": ["a", {"text": "b", "items": ["c"]}], "color": "green", "marker_color": "orange"},
            {"type": "quote", "text": "Corta", "color": "purple"},
            {"type": "callout", "text": "Aviso", "color": "teal"},
            {"type": "stats", "items": [{"label": "Ventas", "value": "12", "color": "green"}]},
            {"type": "table", "columns": ["A", {"header": "B", "color": "red"}], "header_fill": "navy",
             "rows": [["uno", 2], {"cells": ["dos", 3], "color": "blue"}], "footer": ["Total", 5]},
        ],
    }));
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
    let faint =
        make(&json!({"title": "x", "content": ["<span style=\"color:#fff\">invisible</span>"]}));
    assert!(faint.warnings.iter().any(|text| text.contains("invisible")));
}

#[test]
fn a_report_has_its_contents_outline_and_text() {
    let output = make(&json!({
        "title": "Informe", "author": "Ana", "cover": true, "toc": true, "number_headings": true,
        "content": [
            {"type": "heading", "text": "Primero"}, "Un párrafo con una nota[^a].",
            {"type": "page_break"},
            {"type": "heading", "text": "Segundo", "level": 2},
            {"type": "table", "columns": ["A", "B"], "rows": [["uno", 2]]},
            {"type": "chart", "kind": "bar", "alt": "x", "data": [["a", 1], ["b", 2]]},
        ],
        "notes": {"a": "Texto de la nota"},
    }));
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
    assert_eq!(output.pages, 4);
    let outline: Vec<_> = output
        .outline
        .iter()
        .map(|(level, text, page)| (*level, text.as_str(), *page))
        .collect();
    assert_eq!(outline, [(1, "1 Primero", 3), (2, "1.1 Segundo", 4)]);
    let Some(pages) = text_of(&output) else {
        return;
    };
    assert!(pages[0].contains("Informe"));
    assert!(
        pages[1].contains("Segundo") && pages[1].contains('4'),
        "{}",
        pages[1]
    );
    assert!(pages[2].contains("Texto de la nota"), "{pages:?}");
}

#[test]
fn pictures_go_everywhere() {
    let photo = photo(1600, 1000);
    let image = json!({"path": photo, "alt": "Degradado", "focus": [0.2, 0.8]});
    let wrapped = json!({
        "type": "image", "path": photo, "alt": "x", "wrap": "left", "width": 0.4,
        "caption": "Al lado"
    });
    let text = "Texto que rodea la imagen con varias palabras. ".repeat(40);
    for theme in super::theme_names().map(|(name, _)| name) {
        let output = make(&json!({
            "title": "Fotos", "theme": theme, "cover": {"image": image}, "content": [
                {"type": "hero", "image": image, "title": "Encima", "text": "de la foto"},
                wrapped, text,
                {"type": "paragraph", "text": text, "drop_cap": true},
                {"type": "feature", "image": image, "title": "Lado", "text": "derecho", "bleed": true},
                {"type": "gallery", "images": [image, image, image, image]},
                {"type": "gallery", "layout": "mosaic", "images": [image, image, image]},
                {"type": "card", "image": image, "title": "Tarjeta"},
                {"type": "table", "rows": [[{"image": image, "text": "celda"}, "b"]]},
                {"type": "image", "path": photo, "alt": "x", "bleed": "page"},
                {"type": "section", "image": image, "blocks": ["Fondo"]},
            ]
        }));
        let serious: Vec<_> = output
            .warnings
            .iter()
            .filter(|warning| !warning.contains("dpi"))
            .collect();
        assert!(serious.is_empty(), "{theme}: {serious:?}");
        if let Some(pages) = text_of(&output) {
            let all = pages.join(" ");
            for word in ["Encima", "Al lado", "Lado", "Tarjeta", "celda", "Fondo"] {
                assert!(all.contains(word), "{theme}: {word}");
            }
        }
    }
}

#[test]
fn every_cover_accepts_a_document_with_and_without_photo() {
    let photo = photo(900, 1200);
    for style in ["type", "photo", "full", "split", "inset", "minimal"] {
        for image in [Value::Null, photo.clone().into()] {
            for size in ["a4", "slide"] {
                let output = make(&json!({
                    "title": "Un título bastante largo para que ocupe varias líneas",
                    "subtitle": "Y un subtítulo", "author": "Ana", "page": {"size": size},
                    "cover": {"style": style, "image": image, "label": "Etiqueta"},
                }));
                assert_eq!(output.pages, 1, "{style}");
            }
        }
    }
}

#[test]
fn large_photos_are_reduced() {
    let output = make(&json!({
        "title": "x", "image_dpi": 100,
        "content": [{"type": "image", "path": photo(4000, 3000), "alt": "x"}],
    }));
    let small = make(&json!({
        "title": "x",
        "content": [{"type": "image", "path": photo(400, 300), "alt": "x", "width": 0.3}],
    }));
    assert!(output.bytes.len() < small.bytes.len() + 200_000);
}

#[test]
fn archive_and_accessible_documents_are_valid() {
    for standard in [
        "pdf/a-2b",
        "pdf/a-2a",
        "pdf/a-3b",
        "pdf/ua-1",
        "pdf/a-2a+ua-1",
    ] {
        let output = compose(
            &json!({
                "title": "Norma", "standard": standard, "lang": "es", "toc": true,
                "content": [
                    {"type": "heading", "text": "Uno"},
                    "Texto con [enlace](https://example.com) y $x^2$.\n\n- a\n- b",
                    {"type": "table", "columns": ["A"], "rows": [["1"]], "caption": "Tabla"},
                    {"type": "chart", "kind": "line", "alt": "Línea", "data": [["a", 1], ["b", 2]]},
                    {"type": "image", "path": photo(300, 200), "alt": "Foto", "width": 0.3},
                ],
            }),
            Path::new("."),
        );
        assert!(output.is_ok(), "{standard}: {:?}", output.err());
    }
}

#[test]
fn mistakes_say_where_they_are() {
    let error = |source: Value| compose(&source, Path::new(".")).err().unwrap();
    assert!(error(json!({})).contains("empty"));
    let text =
        error(json!({"title": "x", "content": [{"type": "card", "blocks": [{"type": "nada"}]}]}));
    assert!(
        text.contains("content[0]") && text.contains("blocks[0]"),
        "{text}"
    );
    let text =
        error(json!({"title": "x", "content": [{"type": "image", "path": "https://a/b.png"}]}));
    assert!(text.contains("Download"), "{text}");
    let output =
        make(&json!({"title": "x", "content": [{"type": "paragraph", "text": "a", "colour": 1}]}));
    assert!(output.warnings[0].contains("colour"));
}

/// The examples of the guide are what the assistant copies.
#[test]
fn the_guide_is_true() {
    let picture = photo(1500, 1000);
    let known = guide::guide("blocks").unwrap().to_owned() + guide::guide("images").unwrap();
    for kind in blocks::KINDS {
        assert!(
            known.contains(&format!("`{kind}`")),
            "{kind} is not explained"
        );
    }
    let mut count = 0;
    for (topic, _) in topics() {
        let text = guide(topic).unwrap();
        for example in text.split("```json\n").skip(1) {
            let example = example.split("```").next().unwrap();
            let mut value: Value = serde_json::from_str(example)
                .unwrap_or_else(|error| panic!("{topic}: {error}\n{example}"));
            replace_photos(&mut value, &picture);
            if value.get("type").is_some() {
                value = json!({"title": "x", "content": [value]});
            }
            let output = make(&value);
            let serious: Vec<_> = output
                .warnings
                .iter()
                .filter(|warning| !warning.contains("alt") && !warning.contains("dpi"))
                .collect();
            assert!(serious.is_empty(), "{topic}: {serious:?}\n{example}");
            count += 1;
        }
    }
    assert!(count >= 10, "{count}");
}

fn replace_photos(value: &mut Value, picture: &str) {
    match value {
        Value::String(text) if text.ends_with(".jpg") => picture.clone_into(text),
        Value::Array(list) => list
            .iter_mut()
            .for_each(|value| replace_photos(value, picture)),
        Value::Object(map) => map
            .values_mut()
            .for_each(|value| replace_photos(value, picture)),
        _ => {}
    }
}

#[test]
#[ignore = "writes the files of KGEN_COMPOSE as PDF, to look at them"]
fn compose_files() {
    let folder = std::path::PathBuf::from(std::env::var_os("KGEN_COMPOSE").unwrap());
    for entry in std::fs::read_dir(&folder).unwrap() {
        let path = entry.unwrap().path();
        let source = match path.extension().and_then(|extension| extension.to_str()) {
            Some("json") => serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap(),
            Some("md") => json!({"markdown": std::fs::read_to_string(&path).unwrap()}),
            _ => continue,
        };
        let started = std::time::Instant::now();
        match compose(&source, &folder) {
            Ok(output) => {
                println!(
                    "{}: {} pages, {} bytes, {:?}, {:?}",
                    path.display(),
                    output.pages,
                    output.bytes.len(),
                    started.elapsed(),
                    output.warnings
                );
                std::fs::write(path.with_extension("pdf"), &output.bytes).unwrap();
                let pages: Vec<_> = (0..output.pages).collect();
                let views = crate::pdf::ops::preview(&output.bytes, &pages, 1100).unwrap();
                for (index, view) in views.into_iter().enumerate() {
                    let name = path.with_extension(format!("{}.png", index + 1));
                    crate::pdf::ops::write_page_png(view, &name).unwrap();
                }
            }
            Err(error) => println!("{}: ERROR {error}", path.display()),
        }
    }
}

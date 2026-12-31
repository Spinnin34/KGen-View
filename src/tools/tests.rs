use std::path::{Path, PathBuf};

use super::*;

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("kgen-tools-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn photo(&self, name: &str, width: u32, height: u32) -> PathBuf {
        let path = self.0.join(name);
        image::RgbImage::from_fn(width, height, |x, y| {
            image::Rgb([(x * 255 / width) as u8, (y * 255 / height) as u8, 90])
        })
        .save(&path)
        .unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(name: &str, arguments: Value) -> Result<Reply, String> {
    let context = Context {
        cancelled: &|| false,
        progress: &|_, _, _| {},
    };
    find(name).unwrap().call(&arguments, None, &context)
}

fn value(name: &str, arguments: Value) -> Value {
    run(name, arguments)
        .unwrap_or_else(|error| panic!("{name}: {error}"))
        .value
}

fn size(path: &Path) -> (u32, u32) {
    image::image_dimensions(path).unwrap()
}

fn has_pdfium() -> bool {
    let made = crate::compose::compose(&json!({"markdown": "x"}), Path::new(".")).unwrap();
    crate::pdf::ops::test_text(&made.bytes).is_some()
}

#[test]
fn every_tool_is_well_described() {
    let mut names = std::collections::HashSet::new();
    for tool in all() {
        assert!(names.insert(tool.name), "{} is repeated", tool.name);
        assert!(
            tool.about.ends_with('.') && tool.about.len() > 30,
            "{}",
            tool.name
        );
        let schema = (tool.schema)();
        assert_eq!(schema["type"], "object");
        let fields = schema["properties"].as_object().unwrap();
        for required in schema["required"].as_array().unwrap() {
            assert!(
                fields.contains_key(required.as_str().unwrap()),
                "{}",
                tool.name
            );
        }
        for (field, schema) in fields {
            assert!(schema["description"].is_string(), "{}: {field}", tool.name);
        }
    }
}

#[test]
fn pictures_are_converted_and_nothing_is_replaced_by_surprise() {
    let folder = Folder::new("convert");
    let photo = folder.photo("a.png", 400, 200);
    folder.photo("b.png", 100, 300);
    let result = value(
        "image_convert",
        json!({"paths": [folder.0], "format": "jpg", "max_side": 200, "quality": 60, "output_folder": folder.0.join("out")}),
    );
    assert_eq!(result["done"], 2);
    assert_eq!(size(&folder.0.join("out/a.jpg")), (200, 100));
    assert_eq!(size(&folder.0.join("out/b.jpg")), (67, 200));
    let again = run(
        "image_convert",
        json!({"paths": [photo], "format": "jpg", "output": folder.0.join("out/a.jpg")}),
    );
    assert!(again.err().unwrap().contains("already exists"));
    // The original has the same name when nothing else is said.
    let same = run("image_convert", json!({"paths": [photo], "format": "png"}));
    assert!(same.err().unwrap().contains("already exists"));
    assert!(
        run(
            "image_convert",
            json!({"paths": ["a.png"], "format": "png"})
        )
        .is_err()
    );
}

#[test]
fn quality_changes_the_size_of_the_file() {
    let folder = Folder::new("quality");
    let photo = folder.photo("a.png", 800, 600);
    let bytes = |quality: u32| {
        let result = value(
            "image_convert",
            json!({"paths": [photo], "format": "jpg", "quality": quality, "suffix": format!("-{quality}")}),
        );
        result["files"][0]["bytes"].as_u64().unwrap()
    };
    assert!(bytes(20) < bytes(95));
}

#[test]
fn edits_are_applied_in_order() {
    let folder = Folder::new("edit");
    let photo = folder.photo("a.png", 400, 200);
    let result = value(
        "image_edit",
        json!({"paths": [photo], "operations": [
            {"op": "rotate", "degrees": 90},
            {"op": "crop", "ratio": "1:1", "anchor": "top"},
            {"op": "resize", "width": 100},
            {"op": "canvas", "width": 120, "height": 110, "color": "#ff0000"},
            {"op": "adjust", "saturation": -100},
        ]}),
    );
    let output = folder.0.join("a-edited.png");
    assert_eq!(result["files"][0]["output"], json!(output));
    let edited = image::open(&output).unwrap().to_rgb8();
    assert_eq!(edited.dimensions(), (120, 110));
    let [red, green, blue] = edited.get_pixel(1, 1).0;
    assert!(red.abs_diff(green) <= 1 && green.abs_diff(blue) <= 1);
    assert_eq!(size(&photo), (400, 200));
    let wrong = run(
        "image_edit",
        json!({"paths": [photo], "operations": [{"op": "crop", "left": 300, "width": 200, "height": 10}]}),
    );
    assert!(wrong.err().unwrap().contains("400 × 200"));
}

#[test]
fn pictures_are_seen_measured_and_compared() {
    let folder = Folder::new("look");
    let first = folder.photo("a.png", 3000, 1500);
    let mut changed = image::open(&first).unwrap().to_rgb8();
    for x in 100..110 {
        changed.put_pixel(x, 50, image::Rgb([0, 255, 0]));
    }
    let second = folder.0.join("b.png");
    changed.save(&second).unwrap();
    let reply = run("image_view", json!({"path": first})).unwrap();
    assert_eq!(reply.value["shown"], json!([1400, 700]));
    assert_eq!(reply.pictures[0].mime, "image/jpeg");
    let info = value("image_info", json!({"path": first, "analyze": true}));
    assert_eq!(info["width"], 3000);
    assert!(
        !info["analysis"]["main_colors"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let result = value(
        "image_compare",
        json!({"first": first, "second": second, "preview": true}),
    );
    assert_eq!(result["changed_pixels"], 10);
    assert_eq!(
        result["changed_area"],
        json!({"left": 100, "top": 50, "width": 10, "height": 1})
    );
    let sheet = run("image_sheet", json!({"paths": [folder.0]})).unwrap();
    assert_eq!(sheet.value["total"], 2);
    assert_eq!(sheet.pictures.len(), 1);
}

#[test]
fn tags_are_written_and_read() {
    let folder = Folder::new("tags");
    let photo = folder.photo("a.jpg", 60, 40);
    value(
        "tags_write",
        json!({"paths": [photo], "stars": 4, "keywords": ["mar", "sol"]}),
    );
    value(
        "tags_write",
        json!({"paths": [photo], "add": ["Playa"], "remove": ["SOL"]}),
    );
    let result = value("tags_read", json!({"paths": [photo]}));
    assert_eq!(result["files"][0]["stars"], 4);
    assert_eq!(result["files"][0]["keywords"], json!(["mar", "Playa"]));
}

#[test]
fn archives_never_write_outside_their_folder() {
    use std::io::Write;
    let folder = Folder::new("zip");
    let make = |name: &str, member: &str| {
        let path = folder.0.join(name);
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file(member, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"text").unwrap();
        zip.finish().unwrap();
        path
    };
    let good = make("good.zip", "in/a.txt");
    assert_eq!(
        value("archive_list", json!({"path": good}))["files"][0]["name"],
        "in/a.txt"
    );
    let output = folder.0.join("out");
    value(
        "archive_extract",
        json!({"path": good, "output_folder": output}),
    );
    assert_eq!(std::fs::read(output.join("in/a.txt")).unwrap(), b"text");
    let bad = make("bad.zip", "../../evil.txt");
    assert!(
        run(
            "archive_extract",
            json!({"path": bad, "output_folder": output})
        )
        .is_err()
    );
    assert!(!folder.0.join("evil.txt").exists());
}

#[test]
fn documents_are_created_from_a_description_a_file_and_pictures() {
    let folder = Folder::new("create");
    folder.photo("photo.png", 300, 200);
    let output = folder.0.join("a.pdf");
    let result = value(
        "pdf_create",
        json!({"output": output, "document": {"title": "Hola", "content": [
            {"type": "heading", "text": "Uno"}, {"type": "image", "path": "photo.png", "alt": "x", "width": 0.2},
        ]}}),
    );
    assert_eq!(
        (&result["pages"], &result["warnings"]),
        (&json!(1), &json!([]))
    );
    assert!(std::fs::read(&output).unwrap().starts_with(b"%PDF"));
    let again = run(
        "pdf_create",
        json!({"output": output, "document": {"title": "x"}}),
    );
    assert!(again.err().unwrap().contains("already exists"));
    std::fs::write(folder.0.join("b.md"), "# Título\n\n![Foto](photo.png)").unwrap();
    value(
        "pdf_create",
        json!({"output": folder.0.join("b.pdf"), "source": folder.0.join("b.md")}),
    );
    folder.photo("tall.png", 200, 600);
    for size in ["image", "a4"] {
        let result = value(
            "pdf_from_images",
            json!({"paths": [folder.0], "output": folder.0.join(format!("{size}.pdf")), "page_size": size}),
        );
        assert_eq!(result["pages"], 2, "{size}");
    }
    assert!(
        run("pdf_guide", json!({}))
            .unwrap()
            .text
            .unwrap()
            .contains("Font families")
    );
}

#[test]
fn documents_are_joined_divided_and_stamped() {
    if !has_pdfium() {
        return;
    }
    let folder = Folder::new("pdf");
    let path = |name: &str| folder.0.join(name);
    for name in ["a", "b"] {
        let content: Vec<_> = (1..=3)
            .flat_map(|page| {
                [
                    json!(format!("Hoja {name}{page}")),
                    json!({"type": "page_break"}),
                ]
            })
            .take(5)
            .collect();
        value(
            "pdf_create",
            json!({"output": path(&format!("{name}.pdf")), "document": {"title": name, "show_title": false, "content": content}}),
        );
    }
    let text = |name: &str| {
        let result = value("pdf_text", json!({"path": path(name)}));
        let pages = result["pages"].as_array().unwrap().iter();
        pages
            .map(|page| page["text"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    value(
        "pdf_merge",
        json!({"parts": [{"path": path("b.pdf"), "pages": "3,1"}, {"path": path("a.pdf")}], "output": path("m.pdf")}),
    );
    let pages = text("m.pdf");
    assert_eq!(pages.len(), 5);
    assert!(pages[0].contains("b3") && pages[1].contains("b1") && pages[4].contains("a3"));
    value(
        "pdf_pages",
        json!({"path": path("m.pdf"), "remove": "1-2", "rotate": [{"pages": "3", "degrees": 90}], "output": path("r.pdf")}),
    );
    let sizes = value("pdf_info", json!({"path": path("r.pdf")}));
    assert_eq!(
        (&sizes["pages"], sizes["sizes"].as_array().unwrap().len()),
        (&json!(3), 2)
    );
    let files = value(
        "pdf_split",
        json!({"path": path("m.pdf"), "every": 2, "output_folder": path("s")}),
    );
    assert_eq!(files["files"].as_array().unwrap().len(), 3);
    value(
        "pdf_stamp",
        json!({"path": path("a.pdf"), "text": "Page {page} of {pages}", "position": "bottom", "output": path("n.pdf")}),
    );
    assert!(text("n.pdf")[1].contains("Page 2 of 3"));
    let found = value(
        "pdf_search",
        json!({"path": path("m.pdf"), "query": "HOJA a"}),
    );
    assert_eq!(found["total"], 3);
    value(
        "pdf_highlight",
        json!({"path": path("a.pdf"), "texts": ["Hoja"], "output": path("h.pdf")}),
    );
    let seen = run("pdf_render", json!({"path": path("h.pdf"), "pages": "1"})).unwrap();
    assert_eq!(seen.pictures.len(), 1);
    let reds = |name: &str| {
        let folder = path("png");
        let shown = value(
            "pdf_render",
            json!({"path": path(name), "pages": "1", "output_folder": folder, "overwrite": true}),
        );
        let file = shown["files"][0].as_str().unwrap();
        let pixels = image::open(file).unwrap().into_rgb8();
        let red = |p: &&image::Rgb<u8>| p.0[0] > 200 && p.0[1] < 70 && p.0[2] < 60;
        pixels.pixels().filter(red).count()
    };
    assert_eq!(reds("a.pdf"), 0);
    for (name, extra) in [
        ("c1.pdf", json!({})),
        ("c2.pdf", json!({"texts": ["hoja"]})),
        ("c3.pdf", json!({"from": "#23272f"})),
    ] {
        let mut args = json!({"path": path("a.pdf"), "color": "rojo", "output": path(name)});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        value("pdf_color", args);
        assert!(reds(name) > 100, "{name}");
        assert_eq!(text(name), text("a.pdf"));
    }
    let nothing =
        json!({"path": path("a.pdf"), "color": "red", "from": "#00ff00", "output": path("c4.pdf")});
    assert!(run("pdf_color", nothing).is_err());
    assert!(!path("c4.pdf").exists());
    image::RgbImage::from_pixel(40, 20, image::Rgb([230, 10, 10]))
        .save(path("logo.png"))
        .unwrap();
    value(
        "pdf_add_image",
        json!({"path": path("a.pdf"), "image": path("logo.png"), "width": 72, "x": 100, "y": 50, "output": path("i.pdf")}),
    );
    // 72 by 36 points at 200 dots per inch.
    assert!(reds("i.pdf").abs_diff(200 * 100) < 700, "{}", reds("i.pdf"));
}

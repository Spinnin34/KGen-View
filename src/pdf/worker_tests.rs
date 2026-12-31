//! These tests need PDFium (`scripts/prepare-pdf-runtime.ps1`) and do nothing without it.
use super::*;
use crate::pdf::MarkStyle;

const YES: &str = "<< /Type /XObject /Subtype /Form /BBox [0 0 20 20] /Length 24 >>\nstream\n0 0 0 rg 4 4 12 12 re f \nendstream";
const OFF: &str =
    "<< /Type /XObject /Subtype /Form /BBox [0 0 20 20] /Length 0 >>\nstream\n\nendstream";

/// Three pages: a plain one with a form and links, one turned with a crop box, and a wide one.
fn sample() -> Vec<u8> {
    let stream = |text: &str| format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len());
    let font = "/Resources << /Font << /F 5 0 R >> >>";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R /Outlines 12 0 R /AcroForm << /Fields [9 0 R 10 0 R 17 0 R] /DA (/F 12 Tf 0 g) /DR << /Font << /F 5 0 R >> >> >> >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R 4 0 R 6 0 R] /Count 3 >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 400 600] {font} /Contents 7 0 R /Annots [9 0 R 10 0 R 11 0 R 17 0 R] >>"),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 500 700] /CropBox [50 100 450 650] /Rotate 90 {font} /Contents 8 0 R >>"),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_owned(),
        format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 800 300] {font} /Contents 8 0 R >>"),
        stream("BT /F 20 Tf 50 500 Td (Hola mundo) Tj 0 -30 Td (Edici\\363n de prueba) Tj 0 -30 Td (https://example.com/a.) Tj ET"),
        stream("BT /F 20 Tf 100 200 Td (Segunda edicion) Tj ET"),
        "<< /Type /Annot /Subtype /Widget /FT /Tx /T (nombre) /V (Ana) /Rect [50 300 250 325] /P 3 0 R /F 4 /DA (/F 12 Tf 0 g) >>".to_owned(),
        "<< /Type /Annot /Subtype /Widget /FT /Btn /T (acepto) /V /Off /AS /Off /Rect [50 250 70 270] /P 3 0 R /F 4 /AP << /N << /On 14 0 R /Off 15 0 R >> >> >>".to_owned(),
        "<< /Type /Annot /Subtype /Link /Rect [50 100 150 120] /Border [0 0 0] /Dest [4 0 R /XYZ 100 200 0] >>".to_owned(),
        "<< /Type /Outlines /First 13 0 R /Last 13 0 R /Count 1 >>".to_owned(),
        "<< /Title (Uno) /Parent 12 0 R /Dest [3 0 R /Fit] /First 16 0 R /Last 16 0 R /Count 1 >>".to_owned(),
        YES.to_owned(),
        OFF.to_owned(),
        "<< /Title (Dos) /Parent 13 0 R /Dest [6 0 R /XYZ 0 250 0] >>".to_owned(),
        "<< /Type /Annot /Subtype /Widget /FT /Ch /Ff 131072 /T (color) /Opt [(Rojo) (Verde)] /V (Rojo) /Rect [50 200 250 225] /P 3 0 R /F 4 /DA (/F 12 Tf 0 g) >>".to_owned(),
    ];
    assemble(&objects)
}

fn assemble(objects: &[String]) -> Vec<u8> {
    let mut bytes = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(bytes.len());
        bytes.extend(format!("{} 0 obj\n{object}\nendobj\n", index + 1).bytes());
    }
    let table = bytes.len();
    bytes.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        bytes.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    bytes.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    bytes
}

struct Sample(PathBuf);

impl Sample {
    fn new(name: &str) -> Option<Self> {
        if let Err(error) = engine() {
            eprintln!("skipped: {error}");
            return None;
        }
        let path = std::env::temp_dir().join(format!("kgen-pdf-{name}-{}.pdf", std::process::id()));
        fs::write(&path, sample()).unwrap();
        Some(Self(path))
    }

    fn open(&self) -> (Document, PdfOpenInfo) {
        open_document(&self.0, None).map_err(|e| e.0).unwrap()
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn shared() -> Shared {
    Shared {
        latest_generation: Default::default(),
        wanted: Default::default(),
        results: Default::default(),
        hwnd: Default::default(),
    }
}

fn worker(shared: &Shared, document: Document) -> Worker<'_> {
    Worker {
        shared,
        document: Some(document),
        password: None,
        search: None,
        places: None,
        prints: VecDeque::new(),
        nights: HashMap::new(),
    }
}

fn request(page: usize, size: (u32, u32)) -> RasterRequest {
    RasterRequest {
        page,
        thumbnail: false,
        size,
        region: None,
        quarters: 0,
        colors: PageColors::Original,
        revision: 0,
    }
}

fn pixel(pixels: &Pixels, x: f32, y: f32) -> [u8; 3] {
    let at = (y as usize * pixels.width as usize + x as usize) * 4;
    [pixels.bgra[at + 2], pixels.bgra[at + 1], pixels.bgra[at]]
}

/// Whether there is ink inside the rectangle, in points.
fn has_ink(pixels: &Pixels, rect: &PageRect, scale: f32) -> bool {
    let range = |a: f32, b: f32| (a * scale) as usize..(b * scale) as usize;
    range(rect.top, rect.bottom).any(|y| {
        range(rect.left, rect.right).any(|x| {
            x < pixels.width as usize
                && y < pixels.height as usize
                && pixel(pixels, x as f32, y as f32)[0] < 100
        })
    })
}

#[test]
fn the_outline_keeps_its_levels_and_places() {
    let Some(sample) = Sample::new("outline") else {
        return;
    };
    let (_document, info) = sample.open();
    assert_eq!(info.pages.len(), 3);
    // The rotation and the crop box of the page are applied.
    assert_eq!((info.pages[1].width, info.pages[1].height), (550.0, 400.0));
    let list: Vec<_> = info
        .bookmarks
        .iter()
        .map(|item| (item.title.as_str(), item.depth, item.target))
        .collect();
    let place = |page, y| Some(PdfTarget { page, y });
    assert_eq!(
        list,
        [("Uno", 0, place(0, None)), ("Dos", 1, place(2, Some(50.0)))]
    );
}

#[test]
fn the_height_of_the_bookmarks_arrives_after_the_document() {
    let Some(sample) = Sample::new("places") else {
        return;
    };
    let shared = shared();
    let mut worker = worker(&shared, sample.open().0);
    let path = sample.0.clone();
    worker.handle(
        0,
        PdfCommand::Open {
            path,
            password: None,
        },
    );
    while worker.places.is_some() {
        worker.places_step();
    }
    let mut events = super::super::lock(&shared.results);
    let (
        _,
        PdfEvent::Opened {
            result: Ok(info), ..
        },
    ) = events.remove(0)
    else {
        panic!("the document did not open");
    };
    let targets: Vec<_> = info.bookmarks.iter().map(|item| item.target).collect();
    let page = |page| Some(PdfTarget { page, y: None });
    assert_eq!(targets, [page(0), page(2)]);
    let (_, PdfEvent::BookmarkPlaces(places)) = events.remove(0) else {
        panic!("the places did not arrive");
    };
    assert_eq!(places, [None, Some(50.0)]);
}

#[test]
fn text_boxes_are_over_the_ink_also_in_turned_and_cropped_pages() {
    let Some(sample) = Sample::new("boxes") else {
        return;
    };
    let (document, info) = sample.open();
    for (index, size) in info.pages.iter().enumerate() {
        let details = page_details(&document, index).unwrap();
        for quarters in 0..4 {
            let points = (size.width, size.height);
            let shown = if quarters % 2 == 1 {
                (points.1, points.0)
            } else {
                points
            };
            let mut request = request(index, ((shown.0 * 2.0) as u32, (shown.1 * 2.0) as u32));
            request.quarters = quarters;
            let pixels = render_page(&document, &request, &mut HashMap::new()).unwrap();
            for char in details.chars.iter().filter(|c| c.value.is_alphabetic()) {
                let rect = char.rect.unwrap().rotated(points, quarters);
                assert!(
                    has_ink(&pixels, &rect, 2.0),
                    "page {index}, {quarters} quarters: {char:?}"
                );
            }
        }
    }
}

#[test]
fn a_detail_matches_the_whole_page() {
    let Some(sample) = Sample::new("detail") else {
        return;
    };
    let (document, _) = sample.open();
    for quarters in [0, 1] {
        let mut whole = request(
            0,
            if quarters == 0 {
                (800, 1200)
            } else {
                (1200, 800)
            },
        );
        whole.quarters = quarters;
        let full = render_page(&document, &whole, &mut HashMap::new()).unwrap();
        whole.region = Some((90, 150, 300, 200));
        let part = render_page(&document, &whole, &mut HashMap::new()).unwrap();
        for (x, y) in [(0, 0), (40, 60), (150, 100), (299, 199)] {
            let a = pixel(&full, x as f32 + 90.0, y as f32 + 150.0);
            let b = pixel(&part, x as f32, y as f32);
            assert!(
                a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 40),
                "{a:?} {b:?}"
            );
        }
    }
}

#[test]
fn links_lead_to_pages_and_written_addresses() {
    let Some(sample) = Sample::new("links") else {
        return;
    };
    let (document, _) = sample.open();
    let links = page_details(&document, 0).unwrap().links;
    assert_eq!(links.len(), 2, "{links:?}");
    assert_eq!(links[0].rect, PageRect::new(50.0, 480.0, 150.0, 500.0));
    let LinkTarget::Place(place) = &links[0].target else {
        panic!("{links:?}");
    };
    // x = 100 in a page whose box starts at 50, turned to the right.
    assert_eq!((place.page, place.y), (1, Some(50.0)));
    assert_eq!(
        links[1].target,
        LinkTarget::Web("https://example.com/a".into())
    );
}

#[test]
fn search_ignores_accents_and_finds_every_page() {
    let Some(sample) = Sample::new("search") else {
        return;
    };
    let shared = shared();
    let mut worker = worker(&shared, sample.open().0);
    worker.handle(
        0,
        PdfCommand::Search {
            search: 7,
            query: "EDICION".into(),
            start_page: 1,
        },
    );
    while worker.search.is_some() {
        worker.search_step();
    }
    let mut pages = Vec::new();
    let mut finished = false;
    for (_, event) in super::super::lock(&shared.results).drain(..) {
        if let PdfEvent::Found { matches, done, .. } = event {
            assert!(
                matches.iter().all(|found| found.rects.len() == 1),
                "{matches:?}"
            );
            pages.extend(matches.iter().map(|found| found.page));
            finished |= done;
        }
    }
    assert_eq!(pages, [1, 2, 0]);
    assert!(finished);
}

#[test]
fn copied_text_can_cross_pages() {
    let Some(sample) = Sample::new("text") else {
        return;
    };
    let (document, _) = sample.open();
    let text = document_text(&document, (0, 5), (1, 6), || true).unwrap();
    assert!(text.starts_with("mundo\r\nEdición de prueba"), "{text:?}");
    assert!(text.ends_with("\r\nSegunda"), "{text:?}");
    let all = document_text(&document, (0, 0), (2, usize::MAX), || true).unwrap();
    assert_eq!(all.matches("Segunda edicion").count(), 2);
}

#[test]
fn saving_over_the_open_file_keeps_the_document_and_the_edits() {
    let Some(sample) = Sample::new("save") else {
        return;
    };
    let shared = shared();
    let mut worker = worker(&shared, sample.open().0);
    let field = |document: &Document, index: usize| {
        page_details(document, 0).unwrap().fields[index]
            .value
            .clone()
    };
    let fields = page_details(worker.document.as_ref().unwrap(), 0)
        .unwrap()
        .fields;
    assert_eq!(fields[2].options, ["Rojo", "Verde"]);
    let ink = |document: &Document, index: usize| {
        let pixels = render_page(document, &request(0, (800, 1200)), &mut HashMap::new()).unwrap();
        let rect: PageRect = fields[index].rect;
        (0..pixels.bgra.len() / 4)
            .filter(|at| {
                let (x, y) = (at % 800, at / 800);
                rect.contains(x as f32 / 2.0, y as f32 / 2.0) && pixels.bgra[at * 4 + 1] < 100
            })
            .count()
    };
    let before = ink(worker.document.as_ref().unwrap(), 0);
    let value = FieldEdit::Text("Año nuevo y feliz".into());
    worker.edit_field(0, fields[0].annotation, &value).unwrap();
    worker
        .edit_field(0, fields[1].annotation, &FieldEdit::Click)
        .unwrap();
    worker
        .edit_field(0, fields[2].annotation, &FieldEdit::Choose(1))
        .unwrap();
    // Twice: the second time the open file has already been replaced.
    for _ in 0..2 {
        assert!(worker.save(&sample.0).unwrap() > 0);
        let (saved, info) = sample.open();
        assert_eq!(info.pages.len(), 3);
        assert_eq!(field(&saved, 0), "Año nuevo y feliz");
        assert_eq!(field(&saved, 2), "Verde");
        assert_eq!(field(&saved, 1), "on");
        // The page shows the new text and the mark of the box.
        assert!(ink(&saved, 0) > before * 2, "{before} {}", ink(&saved, 0));
        assert!(ink(&saved, 1) > 300);
    }
    worker
        .edit_field(0, fields[1].annotation, &FieldEdit::Click)
        .unwrap();
    let document = worker.document.as_ref().unwrap();
    assert!(ink(document, 1) < 100);
    assert!(render_page(document, &request(2, (400, 150)), &mut HashMap::new()).is_ok());
}

#[test]
fn highlights_are_visible_saved_and_removable() {
    let Some(sample) = Sample::new("highlight") else {
        return;
    };
    let shared = shared();
    let mut worker = worker(&shared, sample.open().0);
    for page in 0..2 {
        let document = worker.document.as_ref().unwrap();
        let fields = page_details(document, page).unwrap().fields.len();
        marks::mark(
            document,
            (page, 0),
            (page, 3),
            Some(MarkStyle::Highlight),
            Some(MARK_COLORS[0]),
        )
        .unwrap();
        worker.save(&sample.0).unwrap();
        let (saved, info) = sample.open();
        for document in [&saved, worker.document.as_ref().unwrap()] {
            let details = page_details(document, page).unwrap();
            assert_eq!(details.marks.len(), 1);
            assert_eq!(details.fields.len(), fields);
            let mark = details.marks[0].rects[0];
            let char = details.chars[1].rect.unwrap();
            assert!(mark.overlaps(&char), "{mark:?} {char:?}");
            let size = info.pages[page];
            let request = request(page, (size.width as u32 * 2, size.height as u32 * 2));
            let pixels = render_page(document, &request, &mut HashMap::new()).unwrap();
            let yellow = pixels
                .bgra
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[2] > 200 && p[1] > 150 && p[0] < 140)
                .count();
            assert!(yellow > 200, "page {page}: {yellow}");
        }
        let document = worker.document.as_ref().unwrap();
        // Another color takes the place of the first one.
        marks::mark(
            document,
            (page, 0),
            (page, 3),
            Some(MarkStyle::Highlight),
            Some(MARK_COLORS[2]),
        )
        .unwrap();
        // The color can also be read after the page has been drawn.
        let size = request(page, (400, 500));
        render_page(document, &size, &mut HashMap::new()).unwrap();
        let marks = page_details(document, page).unwrap().marks;
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].color, Some(2));
        marks::mark(document, (page, 1), (page, 1), None, None).unwrap();
        assert!(page_details(document, page).unwrap().marks.is_empty());
    }
}

/// How many pixels of a part of a page are close to a color.
fn count_color(document: &Document, page: usize, area: &PageRect, color: u32) -> usize {
    let info = get_page(document, page).unwrap();
    let (width, height) = (info.width().value, info.height().value);
    let request = request(page, (width as u32 * 3, height as u32 * 3));
    let pixels = render_page(document, &request, &mut HashMap::new()).unwrap();
    let [_, red, green, blue] = color.to_be_bytes();
    let (left, right) = ((area.left * 3.0) as usize, (area.right * 3.0) as usize);
    let (top, bottom) = ((area.top * 3.0) as usize, (area.bottom * 3.0) as usize);
    (top..bottom)
        .flat_map(|y| (left..right).map(move |x| (y * pixels.width as usize + x) * 4))
        .filter(|at| {
            let near = |channel: usize, value: u8| pixels.bgra[at + channel].abs_diff(value) < 12;
            near(0, blue) && near(1, green) && near(2, red)
        })
        .count()
}

#[test]
fn letters_change_their_color_and_get_it_back() {
    let Some(sample) = Sample::new("letters") else {
        return;
    };
    let shared = shared();
    let mut worker = worker(&shared, sample.open().0);
    let style = Some(MarkStyle::Text);
    for page in 0..2 {
        let document = worker.document.as_ref().unwrap();
        let chars = page_details(document, page).unwrap().chars;
        let area = |range: std::ops::RangeInclusive<usize>| {
            chars[range]
                .iter()
                .filter_map(|char| char.rect)
                .reduce(|a, b| a.union(&b))
                .unwrap()
        };
        let (word, rest) = (area(0..=2), area(5..=7));
        let black = count_color(document, page, &word, 0);
        assert!(black > 50);
        // Black to red, and red to blue: neither can be done with one mix.
        for (index, color) in [(4, 0xd92d20), (2, 0x1d5fd1)] {
            let document = worker.document.as_ref().unwrap();
            marks::mark(document, (page, 0), (page, 3), style, Some(color)).unwrap();
            worker.save(&sample.0).unwrap();
            let (saved, _) = sample.open();
            for document in [&saved, worker.document.as_ref().unwrap()] {
                assert!(count_color(document, page, &word, color) > black * 9 / 10);
                assert_eq!(count_color(document, page, &word, 0), 0);
                // The paper and the other words are the same.
                assert!(count_color(document, page, &word, 0xffffff) > black);
                assert!(count_color(document, page, &rest, 0) > 50);
                let marks = page_details(document, page).unwrap().marks;
                assert_eq!(marks.len(), 1);
                assert_eq!(
                    (marks[0].style, marks[0].color),
                    (MarkStyle::Text, Some(index))
                );
            }
        }
        let document = worker.document.as_ref().unwrap();
        // Part of the letters takes a third color over the second one.
        marks::mark(document, (page, 0), (page, 0), style, Some(0xd92d20)).unwrap();
        assert!(count_color(document, page, &area(0..=0), 0xd92d20) > 10);
        assert_eq!(count_color(document, page, &area(0..=0), 0x1d5fd1), 0);
        marks::mark(document, (page, 0), (page, 3), None, None).unwrap();
        assert!(page_details(document, page).unwrap().marks.is_empty());
        assert_eq!(count_color(document, page, &word, 0), black);
    }
}

#[test]
fn lines_live_together_with_highlights() {
    let Some(sample) = Sample::new("lines") else {
        return;
    };
    let (document, _) = sample.open();
    let mark = |style, color| marks::mark(&document, (0, 0), (0, 3), style, color).unwrap();
    for style in [
        MarkStyle::Highlight,
        MarkStyle::Underline,
        MarkStyle::Strike,
    ] {
        mark(Some(style), Some(style.colors()[1]));
        mark(Some(style), Some(style.colors()[4]));
    }
    let details = page_details(&document, 0).unwrap();
    let seen: Vec<_> = details.marks.iter().map(|m| (m.style, m.color)).collect();
    assert_eq!(
        seen,
        [
            (MarkStyle::Highlight, Some(4)),
            (MarkStyle::Underline, Some(4)),
            (MarkStyle::Strike, Some(4))
        ]
    );
    let area = details.marks[0].rects[0];
    let red = MarkStyle::Strike.colors()[4];
    assert!(count_color(&document, 0, &area, red) > 40);
    mark(Some(MarkStyle::Underline), None);
    assert_eq!(page_details(&document, 0).unwrap().marks.len(), 2);
    mark(None, None);
    assert!(page_details(&document, 0).unwrap().marks.is_empty());
}

#[test]
fn pages_can_be_extracted_and_exported() {
    let Some(sample) = Sample::new("extract") else {
        return;
    };
    let (document, _) = sample.open();
    let part = sample.0.with_extension("part.pdf");
    let extracted = extract_pages(&document, 1, 2).unwrap();
    write_safely(&part, |file| save_to(&extracted, file)).unwrap();
    let (_, info) = open_document(&part, None).map_err(|e| e.0).unwrap();
    assert_eq!(info.pages.len(), 2);
    assert_eq!(info.pages[0].width, 550.0);
    let picture = sample.0.with_extension("png");
    write_png(render_export(&document, 0, 0).unwrap(), &picture).unwrap();
    let image = image::open(&picture).unwrap();
    assert_eq!(image.width(), 1111);
    fs::remove_file(part).unwrap();
    fs::remove_file(picture).unwrap();
}

#[test]
fn printing_turns_wide_pages_to_use_the_paper() {
    let Some(sample) = Sample::new("print") else {
        return;
    };
    let (document, _) = sample.open();
    let paper = (1200.0, 1700.0);
    let tall = render_print_page(&document, 0, paper).unwrap();
    assert!(tall.height > tall.width);
    let wide = render_print_page(&document, 2, paper).unwrap();
    assert!(wide.height > wide.width);
}

#[test]
fn string_limits_stop_at_a_utf8_boundary() {
    assert_eq!(limit_string("aéz".into(), 2), "a");
    assert_eq!(limit_string("aéz".into(), 3), "aé");
}

#[test]
fn boxes_with_the_same_name_have_their_own_state() {
    if engine().is_err() {
        return;
    }
    let widget = |x: u32, state: &str, name: &str| {
        format!(
            "<< /Type /Annot /Subtype /Widget /Parent 4 0 R /AS /{state} /Rect [{x} 50 {} 70] /P 3 0 R /F 4 /AP << /N << /{name} 7 0 R /Off 8 0 R >> >> >>",
            x + 20
        )
    };
    let bytes = assemble(&[
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 100] /Annots [5 0 R 6 0 R] >>".to_owned(),
        "<< /FT /Btn /T (sexo) /V /M /Kids [5 0 R 6 0 R] >>".to_owned(),
        widget(20, "Off", "H"),
        widget(80, "M", "M"),
        YES.to_owned(),
        OFF.to_owned(),
    ]);
    let document = engine()
        .unwrap()
        .load_pdf_from_byte_vec(bytes, None)
        .unwrap();
    let fields = page_details(&document, 0).unwrap().fields;
    let values: Vec<_> = fields.iter().map(|field| field.value.as_str()).collect();
    assert_eq!(values, ["", "on"]);
}

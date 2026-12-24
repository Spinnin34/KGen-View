//! Pictures: look at them, convert, edit, enlarge, read and compare.
use std::path::{Path, PathBuf};

use super::{args::writable, *};
use crate::{
    imaging::{
        CanvasPaint, ColorAdjust, DecodeRequest, EditOperation, ExifBlock, ExportBackend,
        ExportFormat, ImageDocument, ResampleFilter, ResizeOptions,
        upscale::{self, Engine},
    },
    platform::tags,
};

pub(super) const TOOLS: &[Tool] = &[
    tool(
        "image_info",
        Effect::Reads,
        || {
            object(
                &["path"],
                vec![
                    ("path", text("Picture file.")),
                    (
                        "analyze",
                        flag("Also measure colors, light, sharpness and the main colors."),
                    ),
                ],
            )
        },
        info,
        "Size, format, pages, resolution, camera data, place, stars and keywords of a picture. With 'analyze', also exposure, sharpness and main colors.",
    ),
    tool(
        "image_view",
        Effect::Reads,
        || {
            object(
                &["path"],
                vec![
                    ("path", text("Picture file.")),
                    ("page", integer("Page or frame, from 1.", 1, 10_000)),
                    (
                        "region",
                        list(
                            "Part to see: [left, top, width, height] in pixels.",
                            integer("Pixels.", 0, 100_000),
                        ),
                    ),
                    (
                        "max_side",
                        integer("Longest side of the result. 1400 by default.", 16, 4096),
                    ),
                ],
            )
        },
        view,
        "Look at a picture of any format that KGen View opens, whole or a part at full detail.",
    ),
    tool(
        "image_sheet",
        Effect::Reads,
        || {
            object(
                &["paths"],
                vec![
                    (
                        "paths",
                        list("Pictures, folders or names with * and ?.", text("Path.")),
                    ),
                    ("columns", integer("Columns. 5 by default.", 1, 12)),
                    (
                        "first",
                        integer(
                            "Position of the first picture, to see the next sheet.",
                            1,
                            1_000_000,
                        ),
                    ),
                ],
            )
        },
        sheet,
        "Look at up to 40 pictures at once in one contact sheet. The list of names follows the order of the sheet, by rows. Good to choose photos of a folder.",
    ),
    tool(
        "image_convert",
        Effect::Creates,
        || {
            object(
                &["paths", "format"],
                output_fields(vec![
                    ("paths", inputs()),
                    (
                        "format",
                        text(
                            "Extension of the result: jpg, png, webp, tiff, gif, bmp, heic, avif, jxr, tga, qoi, exr, ico... The list depends on the codecs of Windows.",
                        ),
                    ),
                    ("quality", quality()),
                    (
                        "max_side",
                        integer(
                            "Reduce the pictures whose longest side is larger.",
                            1,
                            100_000,
                        ),
                    ),
                    ("strip_metadata", strip()),
                ]),
            )
        },
        convert,
        "Convert one picture, many or a whole folder to another format, also reducing or compressing them.",
    ),
    tool(
        "image_edit",
        Effect::Creates,
        || {
            object(
                &["paths"],
                output_fields(vec![
                    ("paths", inputs()),
                    ("operations", operations()),
                    ("author", text("Author written in the file.")),
                    ("description", text("Description written in the file.")),
                    (
                        "format",
                        text("Extension of the result. By default, the one of the input."),
                    ),
                    ("quality", quality()),
                    ("strip_metadata", strip()),
                ]),
            )
        },
        edit,
        "Edit pictures in one step and save copies: rotate, flip, crop, resize, canvas, colors, AI enlargement and author data. The operations are applied in order.",
    ),
    tool(
        "image_upscale",
        Effect::Creates,
        || {
            object(
                &["paths"],
                output_fields(vec![
                    ("paths", inputs()),
                    (
                        "model",
                        text("Model of 'ai_models'. KGen-Photo_x4 by default."),
                    ),
                    (
                        "scale",
                        number(
                            "How much larger, from 1.1 to 4. By default, 4 or the one of the model.",
                            1.1,
                            4.0,
                        ),
                    ),
                    ("tile", tile()),
                    ("format", text("Extension of the result. png by default.")),
                    ("quality", quality()),
                ]),
            )
        },
        enlarge,
        "Enlarge pictures with the AI models of KGen View, in the graphics card of this computer. The first use of a model downloads it (42-75 MB) and checks it. The result has at most 32 megapixels.",
    ),
    tool(
        "image_ocr",
        Effect::Reads,
        || {
            object(
                &["path"],
                vec![
                    ("path", text("Picture or PDF file.")),
                    (
                        "pages",
                        text("Pages of a PDF, such as \"1-3\". All by default, 50 at most."),
                    ),
                    ("password", text("Password of the PDF.")),
                    (
                        "region",
                        list(
                            "Part to read: [left, top, width, height] in pixels.",
                            integer("Pixels.", 0, 100_000),
                        ),
                    ),
                ],
            )
        },
        ocr,
        "Read the text of a picture or of a scanned PDF with the recognition of Windows, without Internet.",
    ),
    tool(
        "image_compare",
        Effect::Reads,
        || {
            object(
                &["first", "second"],
                vec![
                    ("first", text("Picture file.")),
                    ("second", text("Picture file.")),
                    (
                        "preview",
                        flag("Show a picture with the differences in red."),
                    ),
                ],
            )
        },
        compare,
        "Measure how different two pictures are: changed pixels, average error, PSNR and the area of the changes.",
    ),
];

fn inputs() -> Value {
    list(
        "Pictures, folders or names with * and ?, such as C:/photos/*.png.",
        text("Path."),
    )
}

fn quality() -> Value {
    integer("Quality of JPEG, from 1 to 100.", 1, 100)
}

fn strip() -> Value {
    flag("Leave out camera data and location.")
}

fn tile() -> Value {
    one_of(
        "Size of the blocks. Smaller ones need less graphics memory. auto by default.",
        &["auto", "64", "128", "256"],
    )
}

pub(crate) fn operations() -> Value {
    let size = |about: &str| integer(about, 1, 32_768);
    list(
        "Steps, in order.",
        object(
            &["op"],
            vec![
                (
                    "op",
                    one_of(
                        "Kind of step.",
                        &[
                            "rotate", "flip", "crop", "resize", "canvas", "adjust", "upscale",
                        ],
                    ),
                ),
                (
                    "degrees",
                    json!({"type": "integer", "enum": [90, 180, 270, -90], "description": "rotate: to the right."}),
                ),
                (
                    "axis",
                    one_of("flip: horizontal is a mirror.", &["horizontal", "vertical"]),
                ),
                ("left", integer("crop: pixels.", 0, 100_000)),
                ("top", integer("crop: pixels.", 0, 100_000)),
                ("width", size("crop, resize, canvas: pixels.")),
                ("height", size("crop, resize, canvas: pixels.")),
                (
                    "ratio",
                    text(
                        "crop: largest part with this shape, such as \"16:9\" or \"1:1\", instead of pixels.",
                    ),
                ),
                (
                    "anchor",
                    one_of(
                        "crop with ratio, resize with cover, canvas: part that stays. center by default.",
                        &[
                            "center",
                            "top",
                            "bottom",
                            "left",
                            "right",
                            "top-left",
                            "top-right",
                            "bottom-left",
                            "bottom-right",
                        ],
                    ),
                ),
                (
                    "percent",
                    number("resize: 50 is half the size.", 0.1, 1600.0),
                ),
                (
                    "fit",
                    one_of(
                        "resize with width and height: inside keeps the shape (default), cover fills and crops, stretch deforms.",
                        &["inside", "cover", "stretch"],
                    ),
                ),
                (
                    "filter",
                    one_of(
                        "resize: lanczos by default; nearest for pixel art.",
                        &["nearest", "linear", "cubic", "area", "lanczos", "gaussian"],
                    ),
                ),
                ("sharpen", flag("resize: light sharpening after it.")),
                ("color", text("canvas: #rrggbb or transparent (default).")),
                (
                    "brightness",
                    number("adjust: from -100 to 100.", -100.0, 100.0),
                ),
                (
                    "contrast",
                    number("adjust: from -100 to 100.", -100.0, 100.0),
                ),
                (
                    "saturation",
                    number("adjust: from -100, gray, to 100.", -100.0, 100.0),
                ),
                ("gamma", number("adjust: 1 leaves it as it is.", 0.1, 5.0)),
                ("model", text("upscale: model of 'ai_models'.")),
                ("scale", number("upscale: from 1.1 to 4.", 1.1, 4.0)),
                ("tile", tile()),
            ],
        ),
    )
}

pub(super) fn is_picture(path: &Path) -> bool {
    crate::catalog::is_supported(path)
}

/// Opens only the header and a small copy. Edits are applied later over the original.
fn open(path: &Path, context: &Context) -> Result<ImageDocument, String> {
    if crate::catalog::is_pdf(path) {
        return Err(format!("{} is a PDF: use the pdf tools.", path.display()));
    }
    ImageDocument::decode_request(
        path,
        &|| (context.cancelled)(),
        None,
        &DecodeRequest::preview((64, 64)),
    )
    .map_err(|error| format!("{}: {error}", path.display()))
}

/// All the pixels of a file of the toolbox itself.
fn whole(path: &Path) -> Result<ImageDocument, String> {
    ImageDocument::decode_request(path, &|| false, None, &DecodeRequest::original(0))
        .map_err(|error| error.to_string())
}

pub(super) fn size(path: &Path, context: &Context) -> Result<(u32, u32), String> {
    open(path, context).map(|document| document.view_dimensions())
}

fn pixels(
    document: &ImageDocument,
    request: DecodeRequest,
    context: &Context,
) -> Result<crate::imaging::Frame, String> {
    Ok(document
        .render_view(request, &|| (context.cancelled)(), None)
        .map_err(|error| error.to_string())?
        .current_frame()
        .clone())
}

fn region(args: &Args) -> Result<Option<(u32, u32, u32, u32)>, String> {
    let values: Vec<u32> = args
        .list("region")
        .iter()
        .filter_map(|value| value.as_f64().map(|value| value as u32))
        .collect();
    match values[..] {
        [] => Ok(None),
        [left, top, width, height] if width > 0 && height > 0 => {
            Ok(Some((left, top, left + width, top + height)))
        }
        _ => Err("'region' must be [left, top, width, height] and not empty.".into()),
    }
}

fn info(args: &Args, context: &Context) -> Result<Reply, String> {
    let path = args.file("path")?;
    let document = open(&path, context)?;
    let (width, height) = document.view_dimensions();
    let tags = tags::read(&path);
    let mut value = json!({
        "path": path,
        "format": document.format_name,
        "width": width,
        "height": height,
        "megapixels": (f64::from(width) * f64::from(height) / 10_000.0).round() / 100.0,
        "pages": document.frame_count(),
        "dpi": [document.resolution_dpi.0, document.resolution_dpi.1],
        "bytes": document.file_size,
        "stars": tags.stars,
        "keywords": tags.keywords,
    });
    for (label, name) in [("Autor", "author"), ("Descripción", "description")] {
        if let Some((_, text)) = document.metadata.iter().find(|(known, _)| known == label) {
            value[name] = text.as_str().into();
        }
    }
    if let Some(summary) = ExifBlock::read(&path).map(|block| block.summary())
        && !summary.is_empty()
    {
        let mut camera = json!({});
        for (name, text) in [
            ("camera", summary.camera),
            ("lens", summary.lens),
            ("iso", summary.iso),
            ("exposure", summary.exposure),
            ("aperture", summary.aperture),
            ("focal_length", summary.focal_length),
            ("exposure_bias", summary.bias),
            ("captured", summary.captured),
            ("software", summary.software),
            ("altitude", summary.altitude),
        ] {
            if !text.is_empty() {
                camera[name] = text.into();
            }
        }
        if let Some(flash) = summary.flash {
            camera["flash"] = flash.into();
        }
        if let Some((latitude, longitude)) = summary.position {
            camera["position"] = json!({"latitude": latitude, "longitude": longitude});
        }
        value["exif"] = camera;
    }
    if args.flag("analyze") {
        value["analysis"] = analyze(&document, context)?;
    }
    Ok(value.into())
}

fn analyze(document: &ImageDocument, context: &Context) -> Result<Value, String> {
    let mut request = DecodeRequest::preview((1024, 1024));
    request.page = document.frame_index;
    let frame = pixels(document, request, context)?;
    let (width, height) = (frame.width as usize, frame.height as usize);
    let mut light = Vec::with_capacity(width * height);
    let mut histogram = [0u64; 256];
    let mut sum = [0u64; 3];
    let mut clear = 0u64;
    // Similar colors share a box of the palette: count and sum.
    let mut boxes = vec![(0u64, [0u64; 3]); 4096];
    for &[blue, green, red, alpha] in frame.pixels.as_chunks::<4>().0 {
        let value =
            (u32::from(red) * 2126 + u32::from(green) * 7152 + u32::from(blue) * 722) / 10_000;
        light.push(value as i32);
        if alpha < 128 {
            clear += 1;
            continue;
        }
        histogram[value as usize] += 1;
        let color = [red, green, blue];
        let at = color
            .iter()
            .fold(0, |at, value| at << 4 | usize::from(value >> 4));
        boxes[at].0 += 1;
        for channel in 0..3 {
            sum[channel] += u64::from(color[channel]);
            boxes[at].1[channel] += u64::from(color[channel]);
        }
    }
    let total = histogram.iter().sum::<u64>().max(1);
    let share = |count: u64| (count as f64 / total as f64 * 1000.0).round() / 1000.0;
    let percentile = |part: f64| {
        let mut left = (total as f64 * part) as u64;
        histogram.iter().position(|count| {
            let found = *count > left;
            left = left.saturating_sub(*count);
            found
        })
    };
    // Variance of the Laplacian: a blurred picture has few edges.
    let mut edges = (0f64, 0f64, 0f64);
    for y in 1..height.saturating_sub(1) {
        for x in 1..width.saturating_sub(1) {
            let at = y * width + x;
            let value = f64::from(
                light[at - 1] + light[at + 1] + light[at - width] + light[at + width]
                    - 4 * light[at],
            );
            edges = (edges.0 + 1.0, edges.1 + value, edges.2 + value * value);
        }
    }
    let count = edges.0.max(1.0);
    let sharpness = edges.2 / count - (edges.1 / count).powi(2);
    Ok(json!({
        "average_color": hex(sum.map(|sum| (sum / total) as u8)),
        "main_colors": palette(boxes, total),
        "light": {
            "darkest_5_percent": percentile(0.05),
            "median": percentile(0.5),
            "brightest_5_percent": percentile(0.95),
            "crushed_shadows": share(histogram[..4].iter().sum()),
            "burnt_highlights": share(histogram[252..].iter().sum()),
        },
        "transparent": (clear as f64 / light.len().max(1) as f64 * 1000.0).round() / 1000.0,
        "sharpness": sharpness.round(),
        "sharpness_note": "Measured at 1024 pixels: under 50 is usually blurred or flat.",
    }))
}

/// Most common colors that are different enough from each other.
fn palette(mut boxes: Vec<(u64, [u64; 3])>, total: u64) -> Vec<Value> {
    boxes.retain(|(count, _)| *count > 0);
    boxes.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
    let mut colors: Vec<([i32; 3], u64)> = Vec::new();
    for (count, sum) in boxes {
        let color = sum.map(|sum| (sum / count) as i32);
        let near = colors.iter_mut().find(|(known, _)| {
            known
                .iter()
                .zip(color)
                .map(|(a, b)| (a - b).pow(2))
                .sum::<i32>()
                < 48 * 48
        });
        match near {
            Some((_, known)) => *known += count,
            None => colors.push((color, count)),
        }
    }
    colors.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    colors
        .into_iter()
        .take(6)
        .map(|(color, count)| {
            json!({
                "color": hex(color.map(|value| value as u8)),
                "share": (count as f64 / total as f64 * 1000.0).round() / 1000.0,
            })
        })
        .collect()
}

fn view(args: &Args, context: &Context) -> Result<Reply, String> {
    let path = args.file("path")?;
    let document = open(&path, context)?;
    let side = args.integer("max_side").unwrap_or(LOOK_SIDE);
    let mut request = DecodeRequest::preview((side, side));
    let page = args.integer("page").unwrap_or(1) as usize;
    if page > document.frame_count() {
        return Err(format!("The picture has {} pages.", document.frame_count()));
    }
    request.page = page - 1;
    request.region = region(args)?;
    let (width, height) = document.view_dimensions();
    if let Some((left, top, ..)) = request.region
        && (left >= width || top >= height)
    {
        return Err(format!(
            "The region is outside: the picture is {width} × {height}."
        ));
    }
    let frame = pixels(&document, request, context)?;
    Ok(Reply {
        pictures: vec![picture(frame.width, frame.height, &frame.pixels)?],
        ..json!({
            "path": path,
            "width": width,
            "height": height,
            "shown": [frame.width, frame.height],
        })
        .into()
    })
}

fn sheet(args: &Args, context: &Context) -> Result<Reply, String> {
    const MOST: usize = 40;
    let files = args.files(is_picture)?;
    let first = args.integer("first").unwrap_or(1) as usize - 1;
    let shown: Vec<_> = files.iter().skip(first).take(MOST).collect();
    if shown.is_empty() {
        return Err(format!("There are only {} pictures.", files.len()));
    }
    let columns = (args.integer("columns").unwrap_or(5) as usize).min(shown.len());
    let gap = 8;
    let cell = (LOOK_SIDE as usize - gap) / columns - gap;
    let cell = cell.min(420);
    let rows = shown.len().div_ceil(columns);
    let width = columns * (cell + gap) + gap;
    let height = rows * (cell + gap) + gap;
    let mut canvas = vec![40u8; width * height * 4];
    for pixel in canvas.as_chunks_mut::<4>().0 {
        pixel[3] = 255;
    }
    let mut list = Vec::new();
    for (index, path) in shown.iter().enumerate() {
        context.check()?;
        (context.progress)(index as f64, shown.len() as f64, "");
        let mut entry = json!({"position": first + index + 1, "path": path});
        let loaded = ImageDocument::decode_request(
            path,
            &|| (context.cancelled)(),
            None,
            &DecodeRequest::preview((cell as u32, cell as u32)),
        );
        match loaded {
            Ok(document) => {
                let frame = document.current_frame();
                let (wide, high) = (frame.width as usize, frame.height as usize);
                let left = gap + index % columns * (cell + gap) + (cell - wide.min(cell)) / 2;
                let top = gap + index / columns * (cell + gap) + (cell - high.min(cell)) / 2;
                for y in 0..high.min(cell) {
                    for x in 0..wide.min(cell) {
                        let from = (y * wide + x) * 4;
                        let to = ((top + y) * width + left + x) * 4;
                        let under = 255 - u32::from(frame.pixels[from + 3]);
                        for channel in 0..3 {
                            let back = u32::from(canvas[to + channel]) * under / 255;
                            canvas[to + channel] =
                                (u32::from(frame.pixels[from + channel]) + back).min(255) as u8;
                        }
                    }
                }
                let size = document.view_dimensions();
                entry["size"] = json!([size.0, size.1]);
            }
            Err(error) => entry["error"] = error.to_string().into(),
        }
        list.push(entry);
    }
    Ok(Reply {
        pictures: vec![picture(width as u32, height as u32, &canvas)?],
        ..json!({"total": files.len(), "columns": columns, "pictures": list}).into()
    })
}

/// How the results are written.
struct Output<'a> {
    file: Option<PathBuf>,
    folder: Option<PathBuf>,
    suffix: &'a str,
    format: Option<String>,
    quality: Option<u8>,
    overwrite: bool,
    strip: bool,
    author: Option<&'a str>,
    description: Option<&'a str>,
    formats: Vec<ExportFormat>,
}

impl<'a> Output<'a> {
    fn new(args: &Args<'a>, count: usize, suffix: &'a str) -> Result<Self, String> {
        let file = args.path("output")?;
        if file.is_some() && count > 1 {
            return Err(
                "There are several inputs: use 'output_folder' instead of 'output'.".into(),
            );
        }
        let folder = args.path("output_folder")?;
        if file.is_some() && folder.is_some() {
            return Err("Use 'output' or 'output_folder', not both.".into());
        }
        Ok(Self {
            suffix: args
                .text("suffix")
                .unwrap_or(if folder.is_some() { "" } else { suffix }),
            file,
            folder,
            format: args
                .text("format")
                .map(|format| format.trim_start_matches('.').to_lowercase()),
            quality: args.integer("quality").map(|value| value as u8),
            overwrite: args.flag("overwrite"),
            strip: args.flag("strip_metadata"),
            author: args.text("author"),
            description: args.text("description"),
            formats: ImageDocument::available_export_formats()
                .map_err(|error| error.to_string())?,
        })
    }

    fn format(&self, extension: &str) -> Option<&ExportFormat> {
        self.formats
            .iter()
            .find(|format| format.accepts_extension(extension))
    }

    /// Path and format of the result.
    fn target(&self, source: &Path) -> Result<(PathBuf, ExportFormat), String> {
        let extension = |path: &Path| {
            path.extension()
                .map(|extension| extension.to_string_lossy().to_lowercase())
        };
        let wanted = self
            .format
            .clone()
            .or_else(|| self.file.as_deref().and_then(extension))
            .or_else(|| extension(source).filter(|name| self.format(name).is_some()))
            .unwrap_or_else(|| "png".into());
        let mut format = self
            .format(&wanted)
            .ok_or_else(|| {
                let known: Vec<_> = self.formats.iter().map(ExportFormat::extension).collect();
                format!(
                    "This computer cannot write '{wanted}'. Formats: {}.",
                    known.join(", ")
                )
            })?
            .clone();
        if let Some(quality) = self.quality {
            if !format.accepts_extension("jpg") {
                return Err("'quality' only works with jpg.".into());
            }
            format.backend = ExportBackend::Jpeg(quality);
        }
        let path = match &self.file {
            Some(file) => match extension(file) {
                None => file.with_extension(&wanted),
                Some(name) if format.accepts_extension(&name) => file.clone(),
                Some(name) => {
                    return Err(format!("The extension .{name} does not match {wanted}."));
                }
            },
            None => {
                let folder = self
                    .folder
                    .as_deref()
                    .or_else(|| source.parent())
                    .ok_or("The input has no folder.")?;
                let name = source.file_stem().unwrap_or_default().to_string_lossy();
                folder.join(format!("{name}{}.{wanted}", self.suffix))
            }
        };
        writable(&path, self.overwrite)?;
        Ok((path, format))
    }

    fn save(&self, mut document: ImageDocument, source: &Path) -> Result<Value, String> {
        let (path, format) = self.target(source)?;
        let size = document.view_dimensions();
        if !format.supports_dimensions(size) {
            return Err(format!(
                "{} does not admit {} × {} pixels.",
                format.name, size.0, size.1
            ));
        }
        document.keep_exif = !self.strip;
        let mut write_details = false;
        for (label, value) in [("Autor", self.author), ("Descripción", self.description)] {
            let Some(value) = value else { continue };
            write_details = true;
            document.metadata.retain(|(known, _)| known != label);
            if !value.is_empty() {
                document.metadata.push((label.into(), value.into()));
            }
        }
        let result = if write_details {
            document.metadata_dirty = true;
            document.save_as_format(&path, &format)
        } else if self.overwrite {
            document.export_copy_as(&path, &format)
        } else {
            document.export_copy_as_new(&path, &format)
        };
        result.map_err(|error| error.to_string())?;
        Ok(json!({
            "output": path,
            "width": size.0,
            "height": size.1,
            "bytes": std::fs::metadata(&path).map_or(0, |data| data.len()),
        }))
    }
}

/// Runs the same work over each file. One that fails does not stop the others.
fn batch(
    files: &[PathBuf],
    context: &Context,
    mut work: impl FnMut(&Path) -> Result<Value, String>,
) -> Result<Reply, String> {
    let mut results = Vec::new();
    let mut failed = 0;
    for (index, path) in files.iter().enumerate() {
        context.check()?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        (context.progress)(index as f64, files.len() as f64, &name);
        let mut entry = match work(path) {
            Ok(value) => value,
            Err(error) => {
                context.check()?;
                if files.len() == 1 {
                    return Err(error);
                }
                failed += 1;
                json!({"error": error})
            }
        };
        entry["input"] = json!(path);
        results.push(entry);
    }
    if failed == files.len() {
        let first = results[0]["error"].as_str().unwrap_or_default();
        return Err(format!(
            "None of the {failed} files worked. The first one: {first}"
        ));
    }
    Ok(json!({"done": files.len() - failed, "failed": failed, "files": results}).into())
}

fn resize(size: (u32, u32)) -> EditOperation {
    EditOperation::Resize {
        size,
        options: ResizeOptions {
            ai: None,
            filter: ResampleFilter::Lanczos,
            linear_light: false,
            sharpen: false,
            dpi: None,
        },
    }
}

fn scaled((width, height): (u32, u32), scale: f64) -> (u32, u32) {
    let one = |value: u32| ((f64::from(value) * scale).round() as u32).max(1);
    (one(width), one(height))
}

fn convert(args: &Args, context: &Context) -> Result<Reply, String> {
    let files = args.files(is_picture)?;
    let output = Output::new(args, files.len(), "")?;
    batch(&files, context, |path| {
        let mut document = open(path, context)?;
        let size = document.view_dimensions();
        let longest = size.0.max(size.1);
        if let Some(most) = args.integer("max_side").filter(|most| *most < longest) {
            document.apply_edit(resize(scaled(size, f64::from(most) / f64::from(longest))));
        }
        output.save(document, path)
    })
}

fn edit(args: &Args, context: &Context) -> Result<Reply, String> {
    let files = args.files(is_picture)?;
    let output = Output::new(args, files.len(), "-edited")?;
    let steps = args.list("operations");
    if steps.is_empty() && output.author.is_none() && output.description.is_none() {
        return Err("There is nothing to do: use 'operations', 'author' or 'description'.".into());
    }
    batch(&files, context, |path| {
        let mut document = open(path, context)?;
        for (index, step) in steps.iter().enumerate() {
            apply(&mut document, &Args::new(step, None))
                .map_err(|error| format!("operations[{index}]: {error}"))?;
        }
        output.save(document, path)
    })
}

/// Horizontal and vertical part that an anchor keeps, from 0 to 1.
fn anchor(args: &Args) -> (f64, f64) {
    let name = args.text("anchor").unwrap_or("center");
    let part = |first: &str, last: &str| {
        if name.contains(first) {
            0.0
        } else if name.contains(last) {
            1.0
        } else {
            0.5
        }
    };
    (part("left", "right"), part("top", "bottom"))
}

/// Crops the largest part with a shape.
fn crop_to(document: &mut ImageDocument, ratio: f64, args: &Args) {
    let (width, height) = document.view_dimensions();
    let (full_width, full_height) = (f64::from(width), f64::from(height));
    let (wide, high) = if full_width / full_height > ratio {
        (full_height * ratio, full_height)
    } else {
        (full_width, full_width / ratio)
    };
    let (wide, high) = (
        (wide.round() as u32).clamp(1, width),
        (high.round() as u32).clamp(1, height),
    );
    let (across, down) = anchor(args);
    let left = (f64::from(width - wide) * across).round() as u32;
    let top = (f64::from(height - high) * down).round() as u32;
    if (wide, high) != (width, height) {
        document.crop(left, top, left + wide, top + high);
    }
}

fn parse_ratio(text: &str) -> Result<f64, String> {
    let ratio = match text.split_once([':', '/']) {
        Some((width, height)) => width
            .trim()
            .parse::<f64>()
            .ok()
            .zip(height.trim().parse::<f64>().ok())
            .map(|(width, height)| width / height),
        None => text.trim().parse().ok(),
    };
    ratio
        .filter(|ratio| (0.01..=100.0).contains(ratio))
        .ok_or_else(|| format!("'{text}' is not a shape. Use something like \"16:9\"."))
}

fn apply(document: &mut ImageDocument, step: &Args) -> Result<(), String> {
    let size = document.view_dimensions();
    let (width, height) = (step.integer("width"), step.integer("height"));
    match step.required("op")? {
        "rotate" => match step.number("degrees") {
            Some(180.0) => {
                document.rotate_right();
                document.rotate_right();
            }
            Some(90.0) => document.rotate_right(),
            Some(_) => document.rotate_left(),
            None => return Err("'rotate' needs 'degrees'.".into()),
        },
        "flip" => match step.text("axis") {
            Some("vertical") => document.flip_vertical(),
            Some(_) => document.flip_horizontal(),
            None => return Err("'flip' needs 'axis'.".into()),
        },
        "crop" => {
            if let Some(ratio) = step.text("ratio") {
                crop_to(document, parse_ratio(ratio)?, step);
                return Ok(());
            }
            let (Some(width), Some(height)) = (width, height) else {
                return Err("'crop' needs 'ratio' or 'left', 'top', 'width' and 'height'.".into());
            };
            let left = step.integer("left").unwrap_or(0);
            let top = step.integer("top").unwrap_or(0);
            if left + width > size.0 || top + height > size.1 {
                return Err(format!(
                    "The part is outside: the picture is {} × {} here.",
                    size.0, size.1
                ));
            }
            document.crop(left, top, left + width, top + height);
        }
        "resize" => {
            let across = |width: u32| f64::from(width) / f64::from(size.0);
            let down = |height: u32| f64::from(height) / f64::from(size.1);
            let target = match (step.number("percent"), width, height) {
                (Some(percent), None, None) => scaled(size, percent / 100.0),
                (None, Some(width), None) => scaled(size, across(width)),
                (None, None, Some(height)) => scaled(size, down(height)),
                (None, Some(width), Some(height)) => match step.text("fit").unwrap_or("inside") {
                    "stretch" => (width, height),
                    "cover" => {
                        crop_to(document, f64::from(width) / f64::from(height), step);
                        (width, height)
                    }
                    _ => scaled(size, across(width).min(down(height))),
                },
                _ => return Err("'resize' needs 'percent', or 'width' and/or 'height'.".into()),
            };
            if !crate::imaging::editable_size(target) {
                return Err(format!("{} × {} is too large.", target.0, target.1));
            }
            let filter = match step.text("filter").unwrap_or("lanczos") {
                "nearest" => ResampleFilter::Nearest,
                "linear" => ResampleFilter::Linear,
                "cubic" => ResampleFilter::Cubic,
                "area" => ResampleFilter::Area,
                "gaussian" => ResampleFilter::Gaussian,
                _ => ResampleFilter::Lanczos,
            };
            document.apply_edit(EditOperation::Resize {
                size: target,
                options: ResizeOptions {
                    ai: None,
                    filter,
                    linear_light: false,
                    sharpen: step.flag("sharpen"),
                    dpi: None,
                },
            });
        }
        "canvas" => {
            let target = (width.unwrap_or(size.0), height.unwrap_or(size.1));
            if !crate::imaging::editable_size(target) {
                return Err(format!("{} × {} is too large.", target.0, target.1));
            }
            let color = match step.text("color").unwrap_or("transparent") {
                "transparent" => [0; 4],
                color => {
                    let [red, green, blue] = parse_color(color)?;
                    [blue, green, red, 255]
                }
            };
            let (across, down) = anchor(step);
            let place = |room: u32, size: u32, part: f64| {
                ((f64::from(room) - f64::from(size)) * part).round() as i32
            };
            document.apply_edit(EditOperation::Canvas {
                size: target,
                offset: (
                    place(target.0, size.0, across),
                    place(target.1, size.1, down),
                ),
                inset: [0; 4],
                paint: CanvasPaint::solid(color),
            });
        }
        "adjust" => {
            let value = |name| step.number(name).unwrap_or(0.0).round() as i16;
            let adjust = ColorAdjust {
                brightness: value("brightness"),
                contrast: value("contrast"),
                saturation: value("saturation"),
                gamma: (step.number("gamma").unwrap_or(1.0) * 100.0).round() as u16,
            };
            if adjust.is_identity() {
                return Err("'adjust' needs brightness, contrast, saturation or gamma.".into());
            }
            document.apply_edit(EditOperation::Adjust(adjust));
        }
        _ => ai(document, step)?,
    }
    Ok(())
}

/// One step of `image_edit`, for the picture of the viewer.
pub(crate) fn edit_step(document: &mut ImageDocument, step: &Value) -> Result<(), String> {
    apply(document, &Args::new(step, None))
}

/// Path and format of 'output', 'format' and 'quality'.
pub(crate) fn export_target(args: &Args, source: &Path) -> Result<(PathBuf, ExportFormat), String> {
    Output::new(args, 1, "")?.target(source)
}

/// Adds the enlargement with a model.
fn ai(document: &mut ImageDocument, args: &Args) -> Result<(), String> {
    let name = args.text("model").unwrap_or("KGen-Photo_x4");
    let model = models::known(name)?;
    let native = if model.contains("x2") { 2 } else { 4 };
    let wanted = args.number("scale").unwrap_or(f64::from(native));
    let engine = Engine {
        model,
        scale: if wanted <= 2.0 { 2 } else { native },
        tile: match args.text("tile") {
            Some("64") => 64,
            Some("128") => 128,
            Some("256") => 256,
            _ => 0,
        },
        tta: false,
    };
    let size = document.view_dimensions();
    if engine.dimensions(size).is_none() {
        let most = 32.0 / f64::from(engine.scale * engine.scale);
        return Err(format!(
            "The result would have more than 32 megapixels. With this scale the picture can have {most} megapixels: use a smaller scale, crop it or reduce it first."
        ));
    }
    document.apply_edit(EditOperation::Resize {
        size: scaled(size, wanted),
        options: ResizeOptions {
            ai: Some(engine),
            filter: ResampleFilter::Lanczos,
            linear_light: false,
            sharpen: false,
            dpi: None,
        },
    });
    Ok(())
}

fn enlarge(args: &Args, context: &Context) -> Result<Reply, String> {
    let files = args.files(is_picture)?;
    let model = models::known(args.text("model").unwrap_or("KGen-Photo_x4"))?;
    let mut output = Output::new(args, files.len(), "-enlarged")?;
    output.format.get_or_insert_with(|| {
        output
            .file
            .as_deref()
            .and_then(Path::extension)
            .map_or_else(
                || "png".into(),
                |name| name.to_string_lossy().to_lowercase(),
            )
    });
    let mut first = true;
    batch(&files, context, |path| {
        let mut document = open(path, context)?;
        ai(&mut document, args)?;
        // Without the name of the result there is no point in working for minutes.
        output.target(path)?;
        if std::mem::take(&mut first) && upscale::install_status(model) != 2 {
            (context.progress)(0.0, files.len() as f64, "Downloading the model");
        }
        // The export cannot be cancelled, so the work is done before it.
        let rendered = document
            .render_view(
                DecodeRequest::original(document.frame_index),
                &|| (context.cancelled)(),
                None,
            )
            .map_err(|error| error.to_string())?;
        let mut value = output.save_pixels(rendered, path)?;
        value["model"] = model.trim_end_matches(".onnx").into();
        Ok(value)
    })
}

impl Output<'_> {
    /// Saves pixels that are already final.
    fn save_pixels(&self, rendered: ImageDocument, source: &Path) -> Result<Value, String> {
        let (path, format) = self.target(source)?;
        let frame = rendered.current_frame();
        let folder = Scratch::new()?;
        let file = folder.0.join("result.png");
        image::save_buffer(
            &file,
            &straight_rgba(&frame.pixels),
            frame.width,
            frame.height,
            image::ColorType::Rgba8,
        )
        .map_err(|error| error.to_string())?;
        let document = whole(&file)?;
        document
            .export_copy_as(&path, &format)
            .map_err(|error| error.to_string())?;
        Ok(json!({
            "output": path,
            "width": frame.width,
            "height": frame.height,
            "bytes": std::fs::metadata(&path).map_or(0, |data| data.len()),
        }))
    }
}

/// A folder of its own that disappears at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Result<Self, String> {
        let id = windows::core::GUID::new().map_err(|error| error.to_string())?;
        let path = std::env::temp_dir().join(format!("kgen-tool-{:x}", id.to_u128()));
        std::fs::create_dir(&path).map_err(|error| error.to_string())?;
        Ok(Self(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn ocr(args: &Args, context: &Context) -> Result<Reply, String> {
    let path = args.file("path")?;
    let read = |document: ImageDocument, region| {
        crate::platform::ocr::read(document, region, || (context.cancelled)())
    };
    if !crate::catalog::is_pdf(&path) {
        let text = read(open(&path, context)?, region(args)?)?;
        return Ok(json!({"path": path, "text": text}).into());
    }
    const MOST: usize = 50;
    let document = pdf::open(&path, args.text("password"))?;
    let pages = args::pages(args.text("pages"), document.page_count())?;
    if pages.len() > MOST {
        return Err(format!("At most {MOST} pages at once: use 'pages'."));
    }
    let folder = Scratch::new()?;
    let mut texts = Vec::new();
    for (index, page) in pages.iter().enumerate() {
        context.check()?;
        (context.progress)(index as f64, pages.len() as f64, "");
        let file = folder.0.join("page.png");
        crate::pdf::ops::write_page_png(document.render(*page, 200.0, Some(4000))?, &file)?;
        let picture = whole(&file)?;
        texts.push(json!({"page": page + 1, "text": read(picture, region(args)?)?}));
    }
    Ok(json!({"path": path, "pages": texts}).into())
}

fn compare(args: &Args, context: &Context) -> Result<Reply, String> {
    let (first, second) = (args.file("first")?, args.file("second")?);
    let (first, second) = (open(&first, context)?, open(&second, context)?);
    let size = first.view_dimensions();
    if size != second.view_dimensions() {
        let other = second.view_dimensions();
        return Ok(json!({
            "same_size": false,
            "first": [size.0, size.1],
            "second": [other.0, other.1],
            "note": "Pictures of different size are not compared pixel by pixel.",
        })
        .into());
    }
    let load = |document: &ImageDocument| {
        pixels(
            document,
            DecodeRequest::original(document.frame_index),
            context,
        )
    };
    let (first, second) = (load(&first)?, load(&second)?);
    context.check()?;
    let width = size.0 as usize;
    let (mut changed, mut noticeable, mut total) = (0u64, 0u64, 0f64);
    let mut most = 0u8;
    let mut area: Option<[usize; 4]> = None;
    let mut map = args.flag("preview").then(|| first.pixels.to_vec());
    let pairs = first.pixels.as_chunks::<4>().0.iter();
    for (at, (a, b)) in pairs.zip(second.pixels.as_chunks::<4>().0).enumerate() {
        let differences: [u8; 4] = std::array::from_fn(|channel| a[channel].abs_diff(b[channel]));
        let largest = differences.into_iter().max().unwrap_or(0);
        total += differences
            .iter()
            .map(|value| f64::from(*value).powi(2))
            .sum::<f64>()
            / 4.0;
        most = most.max(largest);
        changed += u64::from(largest > 0);
        let clear = largest > 12;
        if clear {
            noticeable += 1;
            let (x, y) = (at % width, at / width);
            let area = area.get_or_insert([x, y, x, y]);
            *area = [
                area[0].min(x),
                area[1].min(y),
                area[2].max(x),
                area[3].max(y),
            ];
        }
        if let Some(map) = &mut map {
            let pixel = &mut map[at * 4..at * 4 + 4];
            if clear {
                pixel.copy_from_slice(&[40, 30, 230, 255]);
            } else {
                for value in &mut pixel[..3] {
                    *value = 190 + *value / 4;
                }
                pixel[3] = 255;
            }
        }
    }
    let count = f64::from(size.0) * f64::from(size.1);
    let error = total / count;
    let mut reply = Reply::from(json!({
        "same_size": true,
        "identical": changed == 0,
        "changed_pixels": changed,
        "changed_share": changed as f64 / count,
        "noticeable_share": noticeable as f64 / count,
        "largest_difference": most,
        "psnr_db": (error > 0.0).then(|| (10.0 * (255.0f64.powi(2) / error).log10() * 100.0).round() / 100.0),
        "changed_area": area.map(|[left, top, right, bottom]| json!({
            "left": left, "top": top, "width": right - left + 1, "height": bottom - top + 1,
        })),
    }));
    if let Some(map) = map {
        reply.pictures.push(reduced(size.0, size.1, map)?);
    }
    Ok(reply)
}

/// A picture to look at from pixels of any size.
pub(crate) fn reduced(width: u32, height: u32, mut bgra: Vec<u8>) -> Result<Picture, String> {
    let longest = width.max(height);
    if longest <= LOOK_SIDE {
        return picture(width, height, &bgra);
    }
    let size = scaled((width, height), f64::from(LOOK_SIDE) / f64::from(longest));
    let source = image::RgbaImage::from_raw(width, height, std::mem::take(&mut bgra))
        .ok_or("The picture is incomplete.")?;
    let small = image::imageops::thumbnail(&source, size.0, size.1);
    picture(size.0, size.1, &small)
}

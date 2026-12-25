use super::*;
use resvg::usvg::{self, fontdb::Database};
use std::{borrow::Cow, path::Component, sync::OnceLock};

/// Reads a drawing. The ones that refer to themselves are an error, because
/// converting them would overflow the stack and close the program.
pub(crate) fn svg_tree(data: &[u8], options: &usvg::Options) -> Result<usvg::Tree, String> {
    let data = if data.starts_with(&[0x1f, 0x8b]) {
        Cow::Owned(usvg::decompress_svgz(data).map_err(|error| error.to_string())?)
    } else {
        Cow::Borrowed(data)
    };
    let text = svg_text(&data);
    if svg_guard::is_circular(&text) {
        return Err("El dibujo SVG contiene referencias circulares.".into());
    }
    usvg::Tree::from_str(&text, options).map_err(|error| error.to_string())
}

/// Images inside a drawing. Another drawing gets the same check.
pub(crate) fn svg_data_resolver() -> usvg::ImageHrefDataResolverFn<'static> {
    let resolve = usvg::ImageHrefResolver::default_data_resolver();
    Box::new(move |mime, data, options| {
        let safe = !data.starts_with(&[0x1f, 0x8b]) && !svg_guard::is_circular(&svg_text(&data));
        if safe {
            resolve(mime, data, options)
        } else {
            None
        }
    })
}

/// Old programs write drawings in UTF-16 or in the Western Windows encoding.
fn svg_text(data: &[u8]) -> Cow<'_, str> {
    let wide = |unit: fn([u8; 2]) -> u16| {
        let units: Vec<_> = data[2..]
            .as_chunks()
            .0
            .iter()
            .map(|bytes| unit(*bytes))
            .collect();
        Cow::Owned(String::from_utf16_lossy(&units))
    };
    if data.starts_with(&[0xff, 0xfe]) {
        return wide(u16::from_le_bytes);
    }
    if data.starts_with(&[0xfe, 0xff]) {
        return wide(u16::from_be_bytes);
    }
    std::str::from_utf8(data).map_or_else(
        |_| Cow::Owned(data.iter().copied().map(char::from).collect()),
        Cow::Borrowed,
    )
}

/// The fonts of Windows. Reading them takes a moment, so only drawings with
/// text do it.
fn system_fonts() -> Arc<Database> {
    static FONTS: OnceLock<Arc<Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut fonts = Database::new();
            fonts.load_system_fonts();
            fonts.set_sans_serif_family("Segoe UI");
            fonts.set_serif_family("Cambria");
            fonts.set_monospace_family("Consolas");
            Arc::new(fonts)
        })
        .clone()
}

/// Opens the pictures that a drawing keeps beside it. Any other path is left
/// out: a drawing from the Internet must not reach other disks or computers.
fn linked_picture(folder: &Path, link: &str) -> Option<PathBuf> {
    let link = Path::new(link);
    let inside = link
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    let raster = link
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|value| {
            ["png", "jpg", "jpeg", "gif", "webp"]
                .iter()
                .any(|known| value.eq_ignore_ascii_case(known))
        });
    let path = folder.join(link);
    (inside && raster && fs::metadata(&path).is_ok_and(|data| data.len() <= MAX_SVG_BYTES))
        .then_some(path)
}

pub(super) fn decode_svg(
    path: &Path,
    should_cancel: &impl Fn() -> bool,
    request: &DecodeRequest,
) -> ImageResult<ImageDocument> {
    if should_cancel() {
        return Err(ImageError("Carga cancelada.".into()));
    }
    let mut file = fs::File::open(path)?;
    let file_size = file.metadata()?.len();
    if file_size > MAX_SVG_BYTES {
        return Err(ImageError(
            "El archivo SVG supera el límite de 64 MiB.".into(),
        ));
    }
    let _input_memory = crate::resources::cpu_budget().reserve(file_size as usize)?;
    let mut data = Vec::with_capacity(file_size as usize);
    let mut chunk = [0u8; 64 * 1024];
    loop {
        if should_cancel() {
            return Err(ImageError("Carga cancelada.".into()));
        }
        let read = file.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        if data.len().saturating_add(read) as u64 > MAX_SVG_BYTES {
            return Err(ImageError(
                "El archivo SVG supera el límite de 64 MiB.".into(),
            ));
        }
        data.extend_from_slice(&chunk[..read]);
    }
    if should_cancel() {
        return Err(ImageError("Carga cancelada.".into()));
    }
    let mut options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: svg_data_resolver(),
            resolve_string: Box::new({
                let folder = path.parent().map(Path::to_path_buf);
                let resolve = usvg::ImageHrefResolver::default_string_resolver();
                move |link, options| {
                    let picture = linked_picture(folder.as_deref()?, link)?;
                    resolve(picture.to_str()?, options)
                }
            }),
        },
        ..usvg::Options::default()
    };
    if has_text(&data) {
        options.font_family = "Segoe UI".into();
        options.fontdb = system_fonts();
    }
    let tree = svg_tree(&data, &options)
        .map_err(|error| ImageError(format!("No se pudo leer el SVG: {error}")))?;
    if should_cancel() {
        return Err(ImageError("Carga cancelada.".into()));
    }
    let size = tree.size();
    let width = (size.width().ceil() as u32).max(1);
    let height = (size.height().ceil() as u32).max(1);
    validate_dimensions(width, height)?;
    let original = (width, height);
    let layout = request.layout(original);
    let (width, height) = layout.size;
    let pixel_memory =
        crate::resources::cpu_budget().reserve(width as usize * height as usize * 4)?;
    if should_cancel() {
        return Err(ImageError("Carga cancelada.".into()));
    }
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| ImageError("No se pudo crear mapa de píxeles para SVG.".into()))?;
    if should_cancel() {
        return Err(ImageError("Carga cancelada.".into()));
    }
    resvg::render(
        &tree,
        svg_view_transform(original, request),
        &mut pixmap.as_mut(),
    );

    for chunk in pixmap.data_mut().chunks_mut(MAX_COPY_CHUNK_BYTES) {
        if should_cancel() {
            return Err(ImageError("Carga cancelada.".into()));
        }
        for pixel in chunk.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
    }
    let pixels = pixmap.take();

    let pixels = PixelBuffer::with_reservation(pixels, pixel_memory)?;
    let frame = Frame {
        width,
        height,
        pixels,
        delay_ms: 100,
    };
    Ok(raster_document(path, frame, original, 1, 0, "SVG", request))
}

/// Whether a drawing may need fonts. Compressed ones are not looked into.
fn has_text(data: &[u8]) -> bool {
    data.starts_with(&[0x1f, 0x8b])
        || data.starts_with(&[0xff, 0xfe])
        || data.starts_with(&[0xfe, 0xff])
        || [b"<text".as_slice(), b":text", b"data:image/svg"]
            .iter()
            .any(|name| data.windows(name.len()).any(|part| part == *name))
}

fn svg_view_transform(
    original: (u32, u32),
    request: &DecodeRequest,
) -> resvg::tiny_skia::Transform {
    let transform = ViewTransform::from_operations(original, &request.operations);
    let [xx, xy, yx, yy, ox, oy] = transform.inverse_matrix();
    let layout = request.layout(original);
    let (l, t, r, b) = layout.region;
    let sx = layout.size.0 as f32 / (r - l) as f32;
    let sy = layout.size.1 as f32 / (b - t) as f32;
    resvg::tiny_skia::Transform::from_row(
        xx * sx,
        xy * sy,
        yx * sx,
        yy * sy,
        (ox - l as f32) * sx,
        (oy - t as f32) * sy,
    )
}

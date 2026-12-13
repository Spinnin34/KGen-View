use std::{
    fs::{self, File},
    io::BufReader,
    path::{Path, PathBuf},
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
};

use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgba, RgbaImage,
    codecs::gif::GifDecoder,
};

use super::archive::ExtractedMember;
use crate::resources::Reservation;

const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_IMAGE_DIMENSION: u32 = 100_000;
const MAX_PREVIEW_DIMENSION: u32 = 2_048;
const MAX_SVG_BYTES: usize = 64 * 1024 * 1024;
const MAX_GIF_FRAMES: usize = 512;
const MAX_GIF_PREVIEW_BYTES: usize = 32 * crate::resources::MIB;
const SUPPORTED_EXTENSIONS: &[&str] = &[
    "avif", "bmp", "dds", "dib", "exr", "ff", "gif", "hdr", "ico", "jpe", "jpeg", "jpg", "jxl",
    "pbm", "pam", "pgm", "png", "pnm", "ppm", "qoi", "svg", "tga", "tif", "tiff", "webp",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CanvasAnchor {
    Start,
    Center,
    End,
}

impl CanvasAnchor {
    fn offset(self, source: u32, target: u32) -> i64 {
        let difference = i64::from(target) - i64::from(source);
        match self {
            Self::Start => 0,
            Self::Center => difference.div_euclid(2),
            Self::End => difference,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Edit {
    RotateRight,
    RotateLeft,
    FlipHorizontal,
    FlipVertical,
    Resize {
        size: (u32, u32),
    },
    Canvas {
        size: (u32, u32),
        horizontal: CanvasAnchor,
        vertical: CanvasAnchor,
        fill: [u8; 4],
    },
    Crop {
        bounds: (u32, u32, u32, u32),
        source_size: (u32, u32),
    },
}

pub(crate) struct Document {
    pub path: PathBuf,
    pub display_path: PathBuf,
    pub member_name: Option<String>,
    pub size: (u32, u32),
    pub file_size: u64,
    pub modified: Option<std::time::SystemTime>,
    pub format: String,
    pub base_preview: RgbaImage,
    pub preview: RgbaImage,
    pub animation_frames: Vec<AnimationFrame>,
    pub frame_index: usize,
    pub edits: Vec<Edit>,
    pub undo: Vec<Vec<Edit>>,
    pub redo: Vec<Vec<Edit>>,
    pub changed: bool,
    _preview_memory: Reservation,
    _archive_source: Option<Arc<ExtractedMember>>,
}

pub(crate) struct AnimationFrame {
    pub preview: RgbaImage,
    pub delay: std::time::Duration,
    _memory: Reservation,
}

impl Document {
    pub fn load(path: &Path) -> Result<Self, String> {
        let metadata = fs::metadata(path).map_err(|error| error.to_string())?;
        if metadata.len() > MAX_FILE_BYTES {
            return Err("El archivo supera el límite de 512 MiB.".into());
        }

        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let (source, size, format, animation_frames) = match extension.as_str() {
            "gif" => {
                let (frames, size) = decode_gif_frames(path)?;
                let first = frames
                    .first()
                    .ok_or_else(|| "El GIF no contiene fotogramas decodificables.".to_owned())?
                    .preview
                    .clone();
                (first, size, "GIF".to_owned(), frames)
            }
            "svg" => {
                let (source, size) = decode_svg(path, true)?;
                (source, size, "SVG".to_owned(), Vec::new())
            }
            "jxl" => {
                let source = decode_jxl(path)?;
                let size = source.dimensions();
                (source, size, "JPEG XL".to_owned(), Vec::new())
            }
            _ => {
                let (source, format) = decode_raster(path)?;
                let size = source.dimensions();
                (source, size, format, Vec::new())
            }
        };
        let (preview, preview_memory) = make_preview_bounded(source)?;

        Ok(Self {
            path: path.to_path_buf(),
            display_path: path.to_path_buf(),
            member_name: None,
            size,
            file_size: metadata.len(),
            modified: metadata.modified().ok(),
            format,
            base_preview: preview.clone(),
            preview,
            animation_frames,
            frame_index: 0,
            edits: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            changed: false,
            _preview_memory: preview_memory,
            _archive_source: None,
        })
    }

    pub fn load_archive_member(source: ExtractedMember) -> Result<Self, String> {
        let mut document = Self::load(&source.path)?;
        document.display_path = source.archive_path.clone();
        document.member_name = Some(source.name.clone());
        document._archive_source = Some(Arc::new(source));
        Ok(document)
    }

    pub fn source_lease(&self) -> Option<Arc<ExtractedMember>> {
        self._archive_source.clone()
    }

    pub fn set_frame(&mut self, index: usize) -> bool {
        if index >= self.animation_frames.len() || index == self.frame_index {
            return false;
        }
        self.frame_index = index;
        self.base_preview = self.animation_frames[index].preview.clone();
        self.rebuild_preview();
        true
    }

    pub fn step_frame(&mut self, offset: isize) -> bool {
        if self.animation_frames.len() < 2 {
            return false;
        }
        let next = (self.frame_index as isize + offset)
            .rem_euclid(self.animation_frames.len() as isize) as usize;
        self.set_frame(next)
    }

    pub fn frame_delay(&self) -> std::time::Duration {
        self.animation_frames
            .get(self.frame_index)
            .map(|frame| frame.delay)
            .unwrap_or_default()
    }

    pub fn view_size(&self) -> (u32, u32) {
        self.edits
            .iter()
            .fold(self.size, |(width, height), edit| match *edit {
                Edit::RotateRight | Edit::RotateLeft => (height, width),
                Edit::Resize { size } | Edit::Canvas { size, .. } => size,
                Edit::Crop { bounds, .. } => (bounds.2 - bounds.0, bounds.3 - bounds.1),
                Edit::FlipHorizontal | Edit::FlipVertical => (width, height),
            })
    }

    pub fn apply(&mut self, edit: Edit) {
        if let Edit::Resize { size } | Edit::Canvas { size, .. } = edit
            && validate_dimensions(size).is_err()
        {
            return;
        }
        self.undo.push(self.edits.clone());
        self.edits.push(edit);
        self.redo.clear();
        self.rebuild_preview();
        self.changed = true;
    }

    pub fn undo(&mut self) -> bool {
        let Some(previous) = self.undo.pop() else {
            return false;
        };
        self.redo.push(std::mem::replace(&mut self.edits, previous));
        self.rebuild_preview();
        self.changed = !self.edits.is_empty();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else {
            return false;
        };
        self.undo.push(std::mem::replace(&mut self.edits, next));
        self.rebuild_preview();
        self.changed = true;
        true
    }

    fn rebuild_preview(&mut self) {
        let mut preview = self.base_preview.clone();
        let mut logical_size = self.size;
        for edit in &self.edits {
            preview = apply_edit_to_preview(preview, logical_size, *edit);
            logical_size = edit.output_size(logical_size);
        }
        self.preview = preview;
    }
}

impl Edit {
    fn output_size(self, source: (u32, u32)) -> (u32, u32) {
        match self {
            Self::RotateRight | Self::RotateLeft => (source.1, source.0),
            Self::Resize { size } | Self::Canvas { size, .. } => size,
            Self::Crop { bounds, .. } => (bounds.2 - bounds.0, bounds.3 - bounds.1),
            Self::FlipHorizontal | Self::FlipVertical => source,
        }
    }
}

pub(crate) fn supported_extensions() -> Vec<String> {
    SUPPORTED_EXTENSIONS
        .iter()
        .map(|value| (*value).to_owned())
        .collect()
}

pub(crate) fn writable_extensions() -> Vec<String> {
    SUPPORTED_EXTENSIONS
        .iter()
        .filter(|extension| {
            ImageFormat::from_extension(**extension)
                .is_some_and(|format| format.can_write() && format.writing_enabled())
        })
        .map(|extension| (*extension).to_owned())
        .collect()
}

pub(crate) fn save(
    source: &Path,
    expected_size: u64,
    expected_modified: Option<std::time::SystemTime>,
    edits: &[Edit],
    destination: &Path,
) -> Result<(), String> {
    let metadata = fs::metadata(source).map_err(|error| error.to_string())?;
    if metadata.len() != expected_size || metadata.modified().ok() != expected_modified {
        return Err("El archivo de origen cambió. Vuelve a abrirlo antes de guardar.".into());
    }

    let image = decode_full(source)?;
    let (image, image_memory) = apply_edits_bounded(image, edits)?;
    let format = format_for_path(destination)?;
    write_image_atomic(destination, image, image_memory, format)
}

fn decode_raster(path: &Path) -> Result<(RgbaImage, String), String> {
    let reader = ImageReader::open(path)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(|error| error.to_string())?;
    let format = reader
        .format()
        .ok_or_else(|| "No se reconoce el formato de imagen.".to_owned())?;
    let mut decoder = reader.into_decoder().map_err(|error| error.to_string())?;
    let dimensions = decoder.dimensions();
    validate_dimensions(dimensions)?;
    let orientation = decoder.orientation().map_err(|error| error.to_string())?;
    let decoder_bytes = estimate_decode_bytes(dimensions, format)?;
    let estimated = decoder_bytes
        .checked_add(pixel_bytes(dimensions)?)
        .ok_or_else(|| "La imagen requiere demasiada memoria.".to_owned())?;
    let _decode_memory = crate::resources::cpu_budget()
        .reserve(estimated)
        .map_err(str::to_owned)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(decoder_bytes as u64);
    decoder
        .set_limits(limits)
        .map_err(|error| error.to_string())?;
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(|error| error.to_string())?;
    decoded.apply_orientation(orientation);
    let rgba = decoded.into_rgba8();
    Ok((
        rgba,
        path.extension()
            .and_then(|value| value.to_str())
            .unwrap_or("img")
            .to_ascii_uppercase(),
    ))
}

fn decode_gif_frames(path: &Path) -> Result<(Vec<AnimationFrame>, (u32, u32)), String> {
    let file = File::open(path).map_err(|error| error.to_string())?;
    let mut decoder = GifDecoder::new(BufReader::new(file)).map_err(|error| error.to_string())?;
    let dimensions = decoder.dimensions();
    validate_dimensions(dimensions)?;
    let decoder_bytes = estimate_decode_bytes(dimensions, ImageFormat::Gif)?;
    let _decode_memory = crate::resources::cpu_budget()
        .reserve(decoder_bytes)
        .map_err(str::to_owned)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(decoder_bytes as u64);
    decoder
        .set_limits(limits)
        .map_err(|error| error.to_string())?;

    let mut frames = Vec::new();
    let mut preview_bytes = 0usize;
    for frame in decoder.into_frames().take(MAX_GIF_FRAMES) {
        let frame = frame.map_err(|error| error.to_string())?;
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let delay_ms = (numerator / denominator.max(1)).clamp(10, 60_000);
        let (preview, memory) = match make_preview_bounded(frame.into_buffer()) {
            Ok(frame) => frame,
            Err(_) if !frames.is_empty() => break,
            Err(error) => return Err(error),
        };
        let frame_bytes = pixel_bytes(preview.dimensions())?;
        let next_bytes = preview_bytes
            .checked_add(frame_bytes)
            .ok_or_else(|| "La animación GIF requiere demasiada memoria.".to_owned())?;
        if next_bytes > MAX_GIF_PREVIEW_BYTES && !frames.is_empty() {
            break;
        }
        frames.push(AnimationFrame {
            preview,
            delay: std::time::Duration::from_millis(u64::from(delay_ms)),
            _memory: memory,
        });
        preview_bytes = next_bytes;
    }
    if frames.is_empty() {
        return Err("El GIF no contiene fotogramas decodificables.".into());
    }
    Ok((frames, dimensions))
}

fn decode_full(path: &Path) -> Result<RgbaImage, String> {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "svg" => decode_svg(path, false).map(|(image, _)| image),
        "jxl" => decode_jxl(path),
        _ => decode_raster(path).map(|(image, _)| image),
    }
}

fn decode_svg(path: &Path, preview: bool) -> Result<(RgbaImage, (u32, u32)), String> {
    let data = fs::read(path).map_err(|error| error.to_string())?;
    if data.len() > MAX_SVG_BYTES {
        return Err("El archivo SVG supera el límite de 64 MiB.".into());
    }
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default())
        .map_err(|error| format!("No se pudo interpretar el SVG: {error}"))?;
    let size = tree.size();
    let source_size = (size.width().ceil() as u32, size.height().ceil() as u32);
    validate_dimensions(source_size)?;
    let (width, height) = if preview {
        fitted_preview_size(source_size)
    } else {
        source_size
    };
    let bytes = pixel_bytes((width, height))?;
    let _pixel_memory = crate::resources::cpu_budget()
        .reserve(bytes)
        .map_err(str::to_owned)?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| "No se pudo reservar memoria para mostrar el SVG.".to_owned())?;
    let scale = resvg::tiny_skia::Transform::from_scale(
        width as f32 / source_size.0 as f32,
        height as f32 / source_size.1 as f32,
    );
    resvg::render(&tree, scale, &mut pixmap.as_mut());
    let mut pixels = pixmap.take();
    unpremultiply_rgba(&mut pixels);
    let image = RgbaImage::from_raw(width, height, pixels)
        .ok_or_else(|| "El renderizador SVG devolvió datos incompletos.".to_owned())?;
    Ok((image, source_size))
}

fn decode_jxl(path: &Path) -> Result<RgbaImage, String> {
    let file_size = fs::metadata(path).map_err(|error| error.to_string())?.len();
    if file_size > MAX_FILE_BYTES {
        return Err("El archivo JPEG XL supera el límite de 512 MiB.".into());
    }
    let tracker_bytes = 256 * crate::resources::MIB;
    let _decoder_memory = crate::resources::cpu_budget()
        .reserve(tracker_bytes)
        .map_err(str::to_owned)?;
    let tracker = jxl_oxide::AllocTracker::with_limit(tracker_bytes);
    let mut decoder = jxl_oxide::JxlImage::builder()
        .alloc_tracker(tracker)
        .open(path)
        .map_err(|error| format!("No se pudo decodificar JPEG XL: {error}"))?;
    let dimensions = (decoder.width(), decoder.height());
    validate_dimensions(dimensions)?;
    let byte_len = pixel_bytes(dimensions)?;
    decoder.set_cms(jxl_oxide::Moxcms);
    decoder.request_color_encoding(jxl_oxide::EnumColourEncoding::srgb(
        jxl_oxide::RenderingIntent::Relative,
    ));
    let rendered = decoder
        .render_frame(0)
        .map_err(|error| format!("No se pudo renderizar JPEG XL: {error}"))?;
    let mut stream = rendered.stream();
    let channels = stream.channels() as usize;
    if !(3..=4).contains(&channels) {
        return Err("JPEG XL produjo un formato de píxel no compatible.".into());
    }
    let samples = (dimensions.0 as usize)
        .checked_mul(dimensions.1 as usize)
        .and_then(|pixels| pixels.checked_mul(channels))
        .ok_or_else(|| "Las dimensiones JPEG XL no son válidas.".to_owned())?;
    let _raw_memory = crate::resources::cpu_budget()
        .reserve(samples)
        .map_err(str::to_owned)?;
    let _pixels_memory = crate::resources::cpu_budget()
        .reserve(byte_len)
        .map_err(str::to_owned)?;
    let mut raw = Vec::new();
    raw.try_reserve_exact(samples)
        .map_err(|error| format!("No se pudo reservar JPEG XL: {error}"))?;
    raw.resize(samples, 0);
    if stream.write_to_buffer(&mut raw) != samples {
        return Err("No se pudieron leer todos los píxeles JPEG XL.".into());
    }
    let rgba_len = byte_len;
    let mut rgba = Vec::new();
    rgba.try_reserve_exact(rgba_len)
        .map_err(|error| format!("No se pudo reservar la imagen JPEG XL: {error}"))?;
    for pixel in raw.chunks_exact(channels) {
        if channels == 3 {
            rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        } else {
            rgba.extend_from_slice(&pixel[..4]);
        }
    }
    RgbaImage::from_raw(dimensions.0, dimensions.1, rgba)
        .ok_or_else(|| "El decodificador JPEG XL devolvió datos incompletos.".to_owned())
}

fn make_preview(image: RgbaImage) -> RgbaImage {
    let (width, height) = image.dimensions();
    let (preview_width, preview_height) = fitted_preview_size((width, height));
    if (preview_width, preview_height) == (width, height) {
        image
    } else {
        DynamicImage::ImageRgba8(image)
            .resize(
                preview_width,
                preview_height,
                image::imageops::FilterType::Lanczos3,
            )
            .into_rgba8()
    }
}

fn make_preview_bounded(image: RgbaImage) -> Result<(RgbaImage, Reservation), String> {
    let source_memory = crate::resources::cpu_budget()
        .reserve(pixel_bytes(image.dimensions())?)
        .map_err(str::to_owned)?;
    let preview_size = fitted_preview_size(image.dimensions());
    let preview_memory_bytes = pixel_bytes(preview_size)?
        .checked_mul(2)
        .ok_or_else(|| "La previsualización requiere demasiada memoria.".to_owned())?;
    let preview_memory = crate::resources::cpu_budget()
        .reserve(preview_memory_bytes)
        .map_err(str::to_owned)?;
    let preview = make_preview(image);
    drop(source_memory);
    Ok((preview, preview_memory))
}

fn fitted_preview_size((width, height): (u32, u32)) -> (u32, u32) {
    let scale = (MAX_PREVIEW_DIMENSION as f64 / f64::from(width.max(height))).min(1.0);
    (
        (f64::from(width) * scale).round().max(1.0) as u32,
        (f64::from(height) * scale).round().max(1.0) as u32,
    )
}

fn estimate_decode_bytes(
    (width, height): (u32, u32),
    format: ImageFormat,
) -> Result<usize, String> {
    let pixels = u64::from(width)
        .checked_mul(u64::from(height))
        .ok_or_else(|| "Las dimensiones de la imagen no son válidas.".to_owned())?;
    let bytes_per_pixel = match format {
        ImageFormat::OpenExr | ImageFormat::Tiff => 16,
        // A partial frame can need a source frame, a compositing canvas, and the previous frame.
        ImageFormat::Gif => 12,
        ImageFormat::Hdr => 12,
        ImageFormat::Farbfeld | ImageFormat::Pnm | ImageFormat::Png => 8,
        _ => 4,
    };
    usize::try_from(
        pixels
            .checked_mul(bytes_per_pixel)
            .ok_or_else(|| "La imagen requiere demasiada memoria.".to_owned())?,
    )
    .map_err(|error| format!("La imagen requiere demasiada memoria: {error}"))
}

fn pixel_bytes((width, height): (u32, u32)) -> Result<usize, String> {
    usize::try_from(
        u64::from(width)
            .checked_mul(u64::from(height))
            .and_then(|pixels| pixels.checked_mul(4))
            .ok_or_else(|| "Las dimensiones de la imagen no son válidas.".to_owned())?,
    )
    .map_err(|error| format!("La imagen requiere demasiada memoria: {error}"))
}

fn validate_dimensions((width, height): (u32, u32)) -> Result<(), String> {
    if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION {
        return Err(format!(
            "Dimensiones de imagen no válidas: {width} × {height}."
        ));
    }
    Ok(())
}

fn apply_edit_to_preview(image: RgbaImage, logical_size: (u32, u32), edit: Edit) -> RgbaImage {
    match edit {
        Edit::RotateRight => image::imageops::rotate90(&image),
        Edit::RotateLeft => image::imageops::rotate270(&image),
        Edit::FlipHorizontal => image::imageops::flip_horizontal(&image),
        Edit::FlipVertical => image::imageops::flip_vertical(&image),
        Edit::Resize { size } => {
            let preview_size = preview_size(logical_size, size, image.dimensions());
            image::imageops::resize(
                &image,
                preview_size.0,
                preview_size.1,
                image::imageops::FilterType::Lanczos3,
            )
        }
        Edit::Canvas {
            size,
            horizontal,
            vertical,
            fill,
        } => apply_canvas_to_preview(image, logical_size, size, horizontal, vertical, fill),
        Edit::Crop { bounds, .. } => {
            let (left, top, right, bottom) = scale_bounds(bounds, logical_size, image.dimensions());
            image::imageops::crop_imm(&image, left, top, right - left, bottom - top).to_image()
        }
    }
}

fn scale_bounds(
    (left, top, right, bottom): (u32, u32, u32, u32),
    logical: (u32, u32),
    preview: (u32, u32),
) -> (u32, u32, u32, u32) {
    let l = (u64::from(left) * u64::from(preview.0) / u64::from(logical.0)) as u32;
    let t = (u64::from(top) * u64::from(preview.1) / u64::from(logical.1)) as u32;
    let r = (u64::from(right) * u64::from(preview.0))
        .div_ceil(u64::from(logical.0))
        .max(u64::from(l + 1))
        .min(u64::from(preview.0)) as u32;
    let b = (u64::from(bottom) * u64::from(preview.1))
        .div_ceil(u64::from(logical.1))
        .max(u64::from(t + 1))
        .min(u64::from(preview.1)) as u32;
    (l, t, r, b)
}

fn apply_edits_bounded(
    mut image: RgbaImage,
    edits: &[Edit],
) -> Result<(RgbaImage, Reservation), String> {
    let mut image_memory = crate::resources::cpu_budget()
        .reserve(pixel_bytes(image.dimensions())?)
        .map_err(str::to_owned)?;
    let mut logical_size = image.dimensions();
    for edit in edits {
        let output_size = edit.output_size(logical_size);
        if matches!(edit, Edit::Resize { .. } | Edit::Canvas { .. }) {
            validate_dimensions(output_size)?;
        }
        let next_memory = crate::resources::cpu_budget()
            .reserve(pixel_bytes(output_size)?)
            .map_err(str::to_owned)?;
        let next_image = match *edit {
            Edit::RotateRight => image::imageops::rotate90(&image),
            Edit::RotateLeft => image::imageops::rotate270(&image),
            Edit::FlipHorizontal => image::imageops::flip_horizontal(&image),
            Edit::FlipVertical => image::imageops::flip_vertical(&image),
            Edit::Resize { size } => image::imageops::resize(
                &image,
                size.0,
                size.1,
                image::imageops::FilterType::Lanczos3,
            ),
            Edit::Canvas {
                size,
                horizontal,
                vertical,
                fill,
            } => apply_canvas_to_image(image, size, horizontal, vertical, fill),
            Edit::Crop {
                bounds,
                source_size,
            } => {
                if source_size != logical_size {
                    return Err("La selección de recorte no coincide con la imagen.".into());
                }
                let (left, top, right, bottom) = bounds;
                if right > logical_size.0
                    || bottom > logical_size.1
                    || right <= left
                    || bottom <= top
                {
                    return Err("Los límites de recorte no son válidos.".into());
                }
                image::imageops::crop_imm(&image, left, top, right - left, bottom - top).to_image()
            }
        };
        image = next_image;
        drop(image_memory);
        image_memory = next_memory;
        logical_size = output_size;
    }
    Ok((image, image_memory))
}

fn apply_canvas_to_image(
    image: RgbaImage,
    output_size: (u32, u32),
    horizontal: CanvasAnchor,
    vertical: CanvasAnchor,
    fill: [u8; 4],
) -> RgbaImage {
    let (source_width, source_height) = image.dimensions();
    if output_size == (source_width, source_height) {
        return image;
    }

    let mut output = RgbaImage::from_pixel(output_size.0, output_size.1, Rgba(fill));
    image::imageops::replace(
        &mut output,
        &image,
        horizontal.offset(source_width, output_size.0),
        vertical.offset(source_height, output_size.1),
    );
    output
}

fn apply_canvas_to_preview(
    image: RgbaImage,
    logical_source_size: (u32, u32),
    output_size: (u32, u32),
    horizontal: CanvasAnchor,
    vertical: CanvasAnchor,
    fill: [u8; 4],
) -> RgbaImage {
    let (preview_width, preview_height) = image.dimensions();
    let source_scale = (f64::from(preview_width) / f64::from(logical_source_size.0))
        .min(f64::from(preview_height) / f64::from(logical_source_size.1));
    let output_scale =
        f64::from(MAX_PREVIEW_DIMENSION) / f64::from(output_size.0.max(output_size.1));
    let scale = source_scale.min(output_scale);
    let output_preview_size = scaled_preview_size(output_size, scale);
    let content_preview_size = scaled_preview_size(logical_source_size, scale);
    let content = image::imageops::resize(
        &image,
        content_preview_size.0,
        content_preview_size.1,
        image::imageops::FilterType::Lanczos3,
    );
    apply_canvas_to_image(content, output_preview_size, horizontal, vertical, fill)
}

fn scaled_preview_size(size: (u32, u32), scale: f64) -> (u32, u32) {
    (
        (f64::from(size.0) * scale)
            .round()
            .clamp(1.0, f64::from(MAX_PREVIEW_DIMENSION)) as u32,
        (f64::from(size.1) * scale)
            .round()
            .clamp(1.0, f64::from(MAX_PREVIEW_DIMENSION)) as u32,
    )
}

fn preview_size(
    source_size: (u32, u32),
    output_size: (u32, u32),
    source_preview_size: (u32, u32),
) -> (u32, u32) {
    let width =
        f64::from(source_preview_size.0) * f64::from(output_size.0) / f64::from(source_size.0);
    let height =
        f64::from(source_preview_size.1) * f64::from(output_size.1) / f64::from(source_size.1);
    let scale = (MAX_PREVIEW_DIMENSION as f64 / width)
        .min(MAX_PREVIEW_DIMENSION as f64 / height)
        .min(1.0);
    (
        (width * scale)
            .round()
            .clamp(1.0, f64::from(MAX_PREVIEW_DIMENSION)) as u32,
        (height * scale)
            .round()
            .clamp(1.0, f64::from(MAX_PREVIEW_DIMENSION)) as u32,
    )
}

fn format_for_path(path: &Path) -> Result<ImageFormat, String> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .ok_or_else(|| "El nombre de destino necesita una extensión de imagen.".to_owned())?;
    let format = ImageFormat::from_extension(extension)
        .ok_or_else(|| format!("El formato .{extension} no está disponible."))?;
    if !format.can_write() || !format.writing_enabled() {
        return Err(format!("No hay codificador disponible para .{extension}."));
    }
    Ok(format)
}

fn write_image_atomic(
    destination: &Path,
    image: RgbaImage,
    image_memory: Reservation,
    format: ImageFormat,
) -> Result<(), String> {
    static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(0);

    let (dynamic, output_memory) = if format == ImageFormat::Jpeg {
        let rgb_bytes = pixel_bytes(image.dimensions())?
            .checked_mul(3)
            .map(|bytes| bytes / 4)
            .ok_or_else(|| "La imagen requiere demasiada memoria.".to_owned())?;
        let rgb_memory = crate::resources::cpu_budget()
            .reserve(rgb_bytes)
            .map_err(str::to_owned)?;
        let mut rgb = image::RgbImage::new(image.width(), image.height());
        for (x, y, pixel) in image.enumerate_pixels() {
            let [red, green, blue, alpha] = pixel.0;
            let blend = |color: u8| {
                ((u16::from(color) * u16::from(alpha) + 255 * u16::from(255 - alpha) + 127) / 255)
                    as u8
            };
            rgb.put_pixel(x, y, image::Rgb([blend(red), blend(green), blend(blue)]));
        }
        drop(image);
        drop(image_memory);
        (DynamicImage::ImageRgb8(rgb), rgb_memory)
    } else {
        (DynamicImage::ImageRgba8(image), image_memory)
    };

    let parent = destination.parent().unwrap_or_else(|| Path::new("."));
    let file_name = destination
        .file_name()
        .ok_or_else(|| "La ruta de destino no contiene un nombre de archivo.".to_owned())?;
    let mut temporary = None;
    for _ in 0..8 {
        let sequence = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
        let mut candidate = file_name.to_os_string();
        candidate.push(format!(".kgen-{}-{sequence}.tmp", std::process::id()));
        let path = parent.join(candidate);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => {
                temporary = Some((path, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("No se pudo crear el archivo temporal: {error}")),
        }
    }
    let (temporary, mut file) =
        temporary.ok_or_else(|| "No se pudo crear un archivo temporal único.".to_owned())?;
    let result = dynamic
        .write_to(&mut file, format)
        .map_err(|error| error.to_string())
        .and_then(|()| file.sync_all().map_err(|error| error.to_string()));
    drop(file);
    drop(dynamic);
    drop(output_memory);
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(format!("No se pudo guardar la imagen: {error}"));
    }
    if let Err(error) = fs::rename(&temporary, destination) {
        let _ = fs::remove_file(&temporary);
        return Err(format!("No se pudo reemplazar el destino: {error}"));
    }
    Ok(())
}

fn unpremultiply_rgba(bytes: &mut [u8]) {
    for pixel in bytes.as_chunks_mut::<4>().0.iter_mut() {
        let alpha = pixel[3];
        if alpha == 0 {
            pixel[..3].fill(0);
        } else if alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = (u16::from(*channel) * 255 / u16::from(alpha)).min(255) as u8;
            }
        }
    }
}

pub(crate) fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| {
            SUPPORTED_EXTENSIONS
                .iter()
                .any(|candidate| extension.eq_ignore_ascii_case(candidate))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_directory() -> PathBuf {
        static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(0);
        let sequence = NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "kgen-linux-image-{}-{sequence}",
            std::process::id()
        ))
    }

    #[test]
    fn animated_gif_frames_play_and_step_independently() {
        let directory = test_directory();
        fs::create_dir(&directory).expect("create temporary GIF directory");
        let path = directory.join("motion.gif");
        let mut encoder =
            image::codecs::gif::GifEncoder::new(File::create(&path).expect("create test GIF"));
        let frames = [
            image::Frame::from_parts(
                RgbaImage::from_pixel(2, 1, image::Rgba([255, 0, 0, 255])),
                0,
                0,
                image::Delay::from_numer_denom_ms(100, 1),
            ),
            image::Frame::from_parts(
                RgbaImage::from_pixel(2, 1, image::Rgba([0, 0, 255, 255])),
                0,
                0,
                image::Delay::from_numer_denom_ms(200, 1),
            ),
        ];
        encoder.encode_frames(frames).expect("encode animated GIF");
        drop(encoder);

        let mut document = Document::load(&path).expect("load animated GIF");
        assert_eq!(document.animation_frames.len(), 2);
        assert_eq!(
            document.frame_delay(),
            std::time::Duration::from_millis(100)
        );
        assert!(document.step_frame(1));
        assert_eq!(
            document.frame_delay(),
            std::time::Duration::from_millis(200)
        );
        assert_eq!(
            document.preview.get_pixel(0, 0),
            &image::Rgba([0, 0, 255, 255])
        );
        assert!(document.step_frame(1));
        assert_eq!(document.frame_index, 0);

        drop(document);
        fs::remove_dir_all(directory).expect("remove temporary GIF directory");
    }

    #[test]
    fn crop_bounds_scale_outward_to_preview_pixels() {
        assert_eq!(scale_bounds((1, 1, 4, 3), (4, 4), (2, 2)), (0, 0, 2, 2));
        assert_eq!(scale_bounds((2, 2, 8, 8), (8, 8), (4, 4)), (1, 1, 4, 4));
    }

    #[test]
    fn gif_decode_budget_includes_partial_frame_compositing() {
        assert_eq!(estimate_decode_bytes((2, 1), ImageFormat::Gif), Ok(24));
    }

    #[test]
    fn edit_history_rebuilds_preview_and_reports_rotated_crop_size() {
        let directory = test_directory();
        fs::create_dir(&directory).expect("create temporary image directory");
        let source = directory.join("source.png");
        RgbaImage::from_pixel(8, 4, image::Rgba([32, 96, 160, 255]))
            .save(&source)
            .expect("write source image");

        let mut document = Document::load(&source).expect("load source image");
        document.apply(Edit::RotateRight);
        assert_eq!(document.view_size(), (4, 8));
        document.apply(Edit::Crop {
            bounds: (1, 2, 4, 7),
            source_size: (4, 8),
        });
        assert_eq!(document.view_size(), (3, 5));
        assert_eq!(document.preview.dimensions(), (3, 5));
        assert!(document.undo());
        assert_eq!(document.view_size(), (4, 8));
        assert!(document.redo());
        assert_eq!(document.view_size(), (3, 5));

        drop(document);
        fs::remove_dir_all(directory).expect("remove temporary image directory");
    }

    #[test]
    fn resize_is_undoable_and_saved_at_the_requested_resolution() {
        let directory = test_directory();
        fs::create_dir(&directory).expect("create temporary image directory");
        let source = directory.join("source.png");
        let destination = directory.join("resized.png");
        RgbaImage::from_pixel(3, 2, image::Rgba([32, 96, 160, 255]))
            .save(&source)
            .expect("write source image");

        let mut document = Document::load(&source).expect("load source image");
        document.apply(Edit::Resize { size: (6, 4) });
        assert_eq!(document.view_size(), (6, 4));
        assert_eq!(document.preview.dimensions(), (6, 4));
        assert!(document.undo());
        assert_eq!(document.view_size(), (3, 2));
        assert!(document.redo());

        save(
            &document.path,
            document.file_size,
            document.modified,
            &document.edits,
            &destination,
        )
        .expect("save resized image");
        assert_eq!(
            image::image_dimensions(&destination).expect("read saved image"),
            (6, 4)
        );

        drop(document);
        fs::remove_dir_all(directory).expect("remove temporary image directory");
    }

    #[test]
    fn canvas_alignment_expands_or_crops_without_scaling_pixels() {
        let mut source = RgbaImage::from_pixel(3, 2, Rgba([0, 0, 0, 0]));
        source.put_pixel(1, 1, Rgba([10, 20, 30, 255]));
        source.put_pixel(2, 1, Rgba([40, 50, 60, 255]));

        let expanded = apply_canvas_to_image(
            source.clone(),
            (5, 4),
            CanvasAnchor::Center,
            CanvasAnchor::Center,
            [90, 80, 70, 60],
        );
        assert_eq!(expanded.dimensions(), (5, 4));
        assert_eq!(expanded.get_pixel(0, 0), &Rgba([90, 80, 70, 60]));
        assert_eq!(expanded.get_pixel(1, 1), &Rgba([0; 4]));
        assert_eq!(expanded.get_pixel(2, 2), &Rgba([10, 20, 30, 255]));
        assert_eq!(expanded.get_pixel(3, 2), &Rgba([40, 50, 60, 255]));

        let cropped = apply_canvas_to_image(
            source,
            (2, 1),
            CanvasAnchor::End,
            CanvasAnchor::End,
            [0, 0, 0, 0],
        );
        assert_eq!(cropped.dimensions(), (2, 1));
        assert_eq!(cropped.get_pixel(0, 0), &Rgba([10, 20, 30, 255]));
        assert_eq!(cropped.get_pixel(1, 0), &Rgba([40, 50, 60, 255]));
    }

    #[test]
    fn canvas_size_is_undoable_and_saved_at_full_resolution() {
        let directory = test_directory();
        fs::create_dir(&directory).expect("create temporary image directory");
        let source = directory.join("source.png");
        let destination = directory.join("canvas.png");
        let mut pixels = RgbaImage::from_pixel(3, 2, Rgba([0, 0, 0, 0]));
        pixels.put_pixel(0, 0, Rgba([255, 0, 0, 255]));
        pixels.put_pixel(2, 1, Rgba([0, 0, 255, 255]));
        pixels.save(&source).expect("write source image");

        let mut document = Document::load(&source).expect("load source image");
        document.apply(Edit::Canvas {
            size: (5, 4),
            horizontal: CanvasAnchor::Center,
            vertical: CanvasAnchor::Center,
            fill: [0, 0, 0, 0],
        });
        assert_eq!(document.view_size(), (5, 4));
        assert_eq!(document.preview.dimensions(), (5, 4));
        assert_eq!(document.preview.get_pixel(1, 1), &Rgba([255, 0, 0, 255]));
        assert_eq!(document.preview.get_pixel(3, 2), &Rgba([0, 0, 255, 255]));
        assert_eq!(document.preview.get_pixel(0, 0), &Rgba([0, 0, 0, 0]));

        assert!(document.undo());
        assert_eq!(document.view_size(), (3, 2));
        assert!(document.redo());
        save(
            &document.path,
            document.file_size,
            document.modified,
            &document.edits,
            &destination,
        )
        .expect("save canvas image");

        let saved = image::open(&destination)
            .expect("read saved image")
            .into_rgba8();
        assert_eq!(saved.dimensions(), (5, 4));
        assert_eq!(saved.get_pixel(1, 1), &Rgba([255, 0, 0, 255]));
        assert_eq!(saved.get_pixel(3, 2), &Rgba([0, 0, 255, 255]));
        assert_eq!(saved.get_pixel(0, 0), &Rgba([0, 0, 0, 0]));

        drop(document);
        fs::remove_dir_all(directory).expect("remove temporary image directory");
    }

    #[test]
    fn saving_rotation_writes_the_full_resolution_image_atomically() {
        let directory = test_directory();
        fs::create_dir(&directory).expect("create temporary image directory");
        let source = directory.join("source.png");
        let destination = directory.join("rotated.png");
        let mut pixels = RgbaImage::new(3, 2);
        pixels.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        pixels.put_pixel(2, 1, image::Rgba([0, 0, 255, 255]));
        pixels.save(&source).expect("write source image");

        let mut document = Document::load(&source).expect("load source image");
        document.apply(Edit::RotateRight);
        save(
            &document.path,
            document.file_size,
            document.modified,
            &document.edits,
            &destination,
        )
        .expect("save rotated image");

        let saved = image::open(&destination)
            .expect("read saved image")
            .into_rgba8();
        assert_eq!(saved.dimensions(), (2, 3));
        assert_eq!(saved.get_pixel(1, 0), &image::Rgba([255, 0, 0, 255]));
        assert_eq!(saved.get_pixel(0, 2), &image::Rgba([0, 0, 255, 255]));

        drop(document);
        fs::remove_dir_all(directory).expect("remove temporary image directory");
    }
}

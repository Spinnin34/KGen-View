use std::{
    fmt, fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
};

use windows::{
    Win32::{
        Foundation::{GENERIC_READ, GENERIC_WRITE},
        Graphics::Imaging::{
            CLSID_WICImagingFactory2, GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR,
            GUID_WICPixelFormat32bppPBGRA, IWICBitmapEncoderInfo, IWICBitmapFrameDecode,
            IWICBitmapSource, IWICImagingFactory, IWICMetadataQueryReader, IWICMetadataQueryWriter,
            WICBitmapDitherTypeNone, WICBitmapEncoderNoCache, WICBitmapPaletteTypeCustom,
            WICDecodeMetadataCacheOnDemand, WICEncoder, WICRect,
        },
        System::{
            Com::StructuredStorage::{PROPVARIANT, PropVariantClear},
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
            Variant::{VT_BSTR, VT_I2, VT_LPSTR, VT_LPWSTR, VT_UI2, VT_UI4},
        },
    },
    core::{Interface, PCWSTR, w},
};

use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

const MAX_DECODE_BYTES: u64 = crate::resources::CPU_LIMIT as u64;
const MAX_FRAMES: u32 = 512;
pub(crate) const MAX_PREFETCH_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_JXL_PREFETCH_FILE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PREFETCH_DECODE_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PREFETCH_SVG_BYTES: u64 = 512 * 1024;
const MAX_COPY_CHUNK_BYTES: usize = 4 * 1024 * 1024;
const MAX_WIC_COPY_CHUNK_BYTES: usize = 16 * 1024 * 1024;
const MAX_SVG_BYTES: u64 = 64 * 1024 * 1024;

pub(crate) fn prefetch_source_supported(path: &Path, size: u64) -> bool {
    let Some(extension) = path.extension().and_then(|value| value.to_str()) else {
        return false;
    };
    let extension = extension.to_ascii_lowercase();
    extension != "gif"
        && size <= MAX_PREFETCH_FILE_BYTES
        && (extension != "jxl" || size <= MAX_JXL_PREFETCH_FILE_BYTES)
        && (extension != "svg" || size <= MAX_PREFETCH_SVG_BYTES)
}
mod adjust;
mod builtin_codec;
mod camera_raw;
mod decoding;
mod encoding;
mod exif;
mod jxl;
mod metadata;
mod metafile;
mod other_formats;
mod photoshop;
mod raster;
mod raster_edits;
mod svg;
mod svg_guard;
use decoding::color_managed_source;
use encoding::{convert_encoder_source, valid_resolution};
use jxl::decode_jxl;
use metadata::{
    read_metadata_string, read_metadata_u32, source_orientation, write_editable_metadata,
};
use raster::{
    clear_rect_cancellable, raster_document, render_raster_region, render_raster_view,
    source_region,
};
use svg::decode_svg;
pub(crate) use svg::{svg_data_resolver, svg_tree};
mod export;
#[cfg(test)]
mod format_tests;
mod gif_source;
#[cfg(test)]
mod regression_tests;
mod request;
pub mod upscale;
mod view;
mod wic_view;
use crate::resources::PixelBuffer;
pub use adjust::ColorAdjust;
pub use camera_raw::is_camera_raw;
pub use exif::{ExifBlock, ExifSummary};
use gif_source::decode_gif;
pub use raster_edits::{Histogram, editable_size};
pub use request::DecodeRequest;
pub use view::{CanvasPaint, EditOperation, ResampleFilter, ResizeOptions, fitted_size};
use view::{EditHistory, ViewTransform};
use wic_view::{native_thumbnail_source, prepare_wic_view};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DocumentId(u64);
impl DocumentId {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Clone, Debug)]
pub struct ImageSource {
    path: PathBuf,
    bytes: u64,
    modified: Option<std::time::SystemTime>,
}
impl ImageSource {
    fn open(path: &Path) -> ImageResult<Self> {
        let metadata = fs::metadata(path)?;
        Ok(Self {
            path: path.to_path_buf(),
            bytes: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }
    pub(crate) fn verify(&self) -> ImageResult<()> {
        let metadata = fs::metadata(&self.path)?;
        if metadata.len() != self.bytes || metadata.modified().ok() != self.modified {
            return Err(ImageError("El archivo cambió. Recárgalo antes de continuar. / The file changed. Reload it before continuing.".into()));
        }
        Ok(())
    }
}

pub trait SourceLease: std::fmt::Debug + Send + Sync {}
impl<T: std::fmt::Debug + Send + Sync> SourceLease for T {}
static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct ImageError(pub String);

impl fmt::Display for ImageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ImageError {}
impl From<&'static str> for ImageError {
    fn from(value: &'static str) -> Self {
        Self(value.into())
    }
}

impl From<windows::core::Error> for ImageError {
    fn from(value: windows::core::Error) -> Self {
        Self(value.to_string())
    }
}

impl From<std::io::Error> for ImageError {
    fn from(value: std::io::Error) -> Self {
        Self(value.to_string())
    }
}

pub type ImageResult<T> = Result<T, ImageError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportBackend {
    Wic(windows::core::GUID),
    Builtin(image::ImageFormat),
    /// With a quality from 1 to 100, instead of the one of Windows.
    Jpeg(u8),
}

#[derive(Clone, Debug)]
pub struct ExportFormat {
    pub backend: ExportBackend,
    pub name: String,
    pub extensions: Vec<String>,
}

impl ExportFormat {
    pub fn supports_dimensions(&self, (width, height): (u32, u32)) -> bool {
        let longest = width.max(height);
        if width == 0 || height == 0 {
            return false;
        }
        match self.extension() {
            "heic" | "heif" | "avif" => width.min(height) >= 8,
            "ico" => longest <= 256,
            "jpg" | "jpeg" | "jpe" | "jfif" => longest <= 65500,
            "gif" | "tga" => longest <= 65535,
            "webp" => longest <= 16383,
            _ => true,
        }
    }

    pub fn extension(&self) -> &str {
        self.extensions.first().map(String::as_str).unwrap_or("png")
    }

    pub fn filter_pattern(&self) -> String {
        self.extensions
            .iter()
            .map(|extension| format!("*.{extension}"))
            .collect::<Vec<_>>()
            .join(";")
    }

    pub fn filter_label(&self) -> String {
        format!("{} ({})", self.name, self.filter_pattern())
    }

    /// A short name for lists: "JPEG (.jpg)" instead of the codec's full name.
    pub fn short_label(&self) -> String {
        let name = self.name.trim();
        let name = ["Encoder", "encoder", "Codec", "codec"]
            .iter()
            .find_map(|word| name.strip_suffix(word))
            .unwrap_or(name)
            .trim_end();
        format!("{name} (.{})", self.extension())
    }

    pub fn accepts_extension(&self, extension: &str) -> bool {
        self.extensions
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(extension))
    }
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: PixelBuffer,
    pub delay_ms: u32,
}

impl Frame {
    pub fn byte_len(&self) -> usize {
        self.pixels.len()
    }
}

/// A small, temporary image used only while the normal document preview loads.
#[derive(Clone, Debug)]
pub(crate) struct FastPreview {
    pub width: u32,
    pub height: u32,
    pub pixels: PixelBuffer,
}

#[derive(Clone, Debug)]
pub struct ImageDocument {
    pub id: DocumentId,
    pub revision: u64,
    pub path: PathBuf,
    pub frames: Vec<Frame>,
    pub frame_index: usize,
    pub original_size: (u32, u32),
    pub resolution_dpi: (f64, f64),
    pub file_size: u64,
    pub format_name: String,
    pub metadata: Vec<(String, String)>,
    pub metadata_dirty: bool,
    pub dirty: bool,
    pub is_preview: bool,
    pub rendered_region: (u32, u32, u32, u32),
    pub source_frame_count: usize,
    pub gif_repeat: Option<u16>,
    pub source_lease: Option<Arc<dyn SourceLease>>,
    pub source: Option<ImageSource>,
    /// Exports copy the camera data and location of the source.
    pub keep_exif: bool,
    edits: EditHistory,
    raster_cache: Option<raster_edits::RasterCache>,
}

impl ImageDocument {
    pub fn current_frame(&self) -> &Frame {
        &self.frames[0]
    }

    pub fn frame_count(&self) -> usize {
        self.source_frame_count
    }

    pub fn view_dimensions(&self) -> (u32, u32) {
        let view = ViewTransform::from_operations(self.original_size, &self.edits.operations);
        (view.width, view.height)
    }

    pub fn view_resolution(&self) -> (f64, f64) {
        self.edits
            .operations
            .iter()
            .fold(self.resolution_dpi, |dpi, op| match op {
                EditOperation::RotateLeft | EditOperation::RotateRight => (dpi.1, dpi.0),
                EditOperation::Resize {
                    options:
                        ResizeOptions {
                            dpi: Some((x, y)), ..
                        },
                    ..
                } => (f64::from(*x) / 100.0, f64::from(*y) / 100.0),
                _ => dpi,
            })
    }

    pub fn edit_count(&self) -> usize {
        self.edits.operations.len()
    }

    /// Removes the edits that came after the first `count` ones.
    pub fn take_edits_after(&mut self, count: usize) -> Vec<EditOperation> {
        self.edits.operations.split_off(count)
    }

    pub fn apply_edit(&mut self, operation: EditOperation) {
        self.edits.push(operation);
        self.revision = self.revision.wrapping_add(1);
        self.dirty = true;
    }

    pub fn undo(&mut self) -> bool {
        let changed = self.edits.undo();
        if changed {
            self.revision = self.revision.wrapping_add(1);
            self.dirty = true;
        }
        changed
    }

    pub fn redo(&mut self) -> bool {
        let changed = self.edits.redo();
        if changed {
            self.revision = self.revision.wrapping_add(1);
            self.dirty = true;
        }
        changed
    }

    pub fn rotate_right(&mut self) {
        self.apply_edit(EditOperation::RotateRight);
    }
    pub fn rotate_left(&mut self) {
        self.apply_edit(EditOperation::RotateLeft);
    }
    pub fn flip_horizontal(&mut self) {
        self.apply_edit(EditOperation::FlipHorizontal);
    }
    pub fn flip_vertical(&mut self) {
        self.apply_edit(EditOperation::FlipVertical);
    }
    pub fn crop(&mut self, l: u32, t: u32, r: u32, b: u32) -> bool {
        let (w, h) = self.view_dimensions();
        if r.min(w) <= l.min(w) || b.min(h) <= t.min(h) {
            return false;
        }
        self.apply_edit(EditOperation::Crop(l, t, r, b));
        true
    }

    pub fn render_view(
        &self,
        mut request: DecodeRequest,
        cancel: &impl Fn() -> bool,
        factory: Option<&IWICImagingFactory>,
    ) -> ImageResult<Self> {
        if let Some(source) = &self.source {
            source.verify()?;
        }
        request.operations = self.edits.operations.clone();
        let mut rendered = if request.operations.iter().any(EditOperation::is_raster) {
            self.render_raster_edits(&request, cancel, factory)?
        } else {
            let mut rendered = Self::decode_request(&self.path, cancel, factory, &request)?;
            for frame in &mut rendered.frames {
                adjust::apply_all(frame, &request.operations, cancel)?;
            }
            rendered
        };
        rendered.id = self.id;
        rendered.revision = self.revision;
        rendered.metadata = self.metadata.clone();
        rendered.metadata_dirty = self.metadata_dirty;
        rendered.dirty = self.dirty;
        rendered.edits = self.edits.clone();
        rendered.keep_exif = self.keep_exif;
        rendered.source_lease = self.source_lease.clone();
        Ok(rendered)
    }

    #[cfg(test)]
    pub fn save_as(&mut self, path: &Path) -> ImageResult<()> {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let backend = match extension.as_str() {
            "jpg" | "jpeg" | "jpe" | "jfif" => ExportBackend::Wic(GUID_ContainerFormatJpeg),
            "png" => ExportBackend::Wic(windows::Win32::Graphics::Imaging::GUID_ContainerFormatPng),
            "bmp" | "dib" => {
                ExportBackend::Wic(windows::Win32::Graphics::Imaging::GUID_ContainerFormatBmp)
            }
            "tif" | "tiff" => {
                ExportBackend::Wic(windows::Win32::Graphics::Imaging::GUID_ContainerFormatTiff)
            }
            "gif" => ExportBackend::Wic(windows::Win32::Graphics::Imaging::GUID_ContainerFormatGif),
            "wdp" | "jxr" | "hdp" => {
                ExportBackend::Wic(windows::Win32::Graphics::Imaging::GUID_ContainerFormatWmp)
            }
            "tga" => ExportBackend::Builtin(image::ImageFormat::Tga),
            "exr" => ExportBackend::Builtin(image::ImageFormat::OpenExr),
            "hdr" => ExportBackend::Builtin(image::ImageFormat::Hdr),
            "qoi" => ExportBackend::Builtin(image::ImageFormat::Qoi),
            "ff" => ExportBackend::Builtin(image::ImageFormat::Farbfeld),
            "pbm" | "pam" | "ppm" | "pgm" | "pnm" => {
                ExportBackend::Builtin(image::ImageFormat::Pnm)
            }
            _ => {
                return Err(ImageError(
                    "Windows no tiene un codificador disponible para el formato elegido.".into(),
                ));
            }
        };
        self.save_as_backend(path, backend, &extension)
    }

    pub fn save_as_format(&mut self, path: &Path, format: &ExportFormat) -> ImageResult<()> {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or(format.extension())
            .to_ascii_lowercase();
        self.save_as_backend(path, format.backend, &extension)
    }

    fn save_as_backend(
        &mut self,
        path: &Path,
        backend: ExportBackend,
        extension: &str,
    ) -> ImageResult<()> {
        self.write_container(path, backend, extension, self.metadata_dirty, true)?;
        self.path = path.to_path_buf();
        self.original_size = self.view_dimensions();
        let output_page_count = self.source_frame_count;
        let preserves_pages = matches!(extension, "gif" | "tif" | "tiff");
        self.source_frame_count = if preserves_pages {
            output_page_count
        } else {
            1
        };
        if extension != "gif" {
            self.gif_repeat = None;
        }
        if !preserves_pages {
            self.frame_index = 0;
        }
        self.source_lease = None;
        self.source = Some(ImageSource::open(path)?);
        self.resolution_dpi = self.view_resolution();
        self.file_size = fs::metadata(path).map(|value| value.len()).unwrap_or(0);
        self.format_name = extension.to_ascii_uppercase();
        self.metadata_dirty = false;
        if !matches!(
            extension,
            "png" | "jpg" | "jpeg" | "jpe" | "jfif" | "tif" | "tiff"
        ) {
            self.metadata
                .retain(|(label, _)| label != "Autor" && label != "Descripción");
        }
        self.dirty = false;
        self.edits = EditHistory::default();
        self.raster_cache = None;
        Ok(())
    }

    pub fn export_copy_as(&self, path: &Path, format: &ExportFormat) -> ImageResult<()> {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or(format.extension())
            .to_ascii_lowercase();
        self.write_container(path, format.backend, &extension, false, true)
    }

    pub fn export_copy_as_new(&self, path: &Path, format: &ExportFormat) -> ImageResult<()> {
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or(format.extension())
            .to_ascii_lowercase();
        self.write_container(path, format.backend, &extension, false, false)
    }

    /// Accepts the current file after a change that keeps its pixels.
    pub fn refresh_source(&mut self) {
        if let Ok(source) = ImageSource::open(&self.path) {
            self.file_size = source.bytes;
            self.source = Some(source);
        }
    }

    pub fn relocate_source(&mut self, path: PathBuf) {
        if let Some(source) = &mut self.source {
            source.path = path.clone();
        }
        self.path = path;
    }

    pub fn export_snapshot(&self) -> Self {
        self.clone()
    }
}

fn validate_dimensions(width: u32, height: u32) -> ImageResult<()> {
    if width == 0 || height == 0 || width > 100_000 || height > 100_000 {
        Err(ImageError(format!(
            "Dimensiones no válidas: {width} × {height}."
        )))
    } else {
        Ok(())
    }
}

pub fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}

#[cfg(test)]
mod tests;

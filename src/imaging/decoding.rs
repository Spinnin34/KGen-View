use super::other_formats::OtherFormat;
use super::*;
use windows::Win32::Graphics::Imaging::IWICBitmapDecoder;

fn builtin_export_formats(mut formats: Vec<ExportFormat>) -> Vec<ExportFormat> {
    for codec in builtin_codec::export_formats() {
        let extensions: Vec<String> = codec
            .extensions_str()
            .iter()
            .filter(|extension| {
                !formats
                    .iter()
                    .any(|format| format.accepts_extension(extension))
            })
            .map(|extension| (*extension).to_owned())
            .collect();
        if codec == image::ImageFormat::Pnm {
            for extension in extensions {
                formats.push(ExportFormat {
                    backend: ExportBackend::Builtin(codec),
                    name: extension.to_ascii_uppercase(),
                    extensions: vec![extension],
                });
            }
        } else if !extensions.is_empty() {
            formats.push(ExportFormat {
                backend: ExportBackend::Builtin(codec),
                name: builtin_codec::display_name(codec).into(),
                extensions,
            });
        }
    }
    formats
}

impl ImageDocument {
    pub fn create_wic_factory() -> ImageResult<IWICImagingFactory> {
        unsafe {
            CoCreateInstance::<_, IWICImagingFactory>(
                &CLSID_WICImagingFactory2,
                None,
                CLSCTX_INPROC_SERVER,
            )
        }
        .map_err(ImageError::from)
    }

    pub fn available_export_formats() -> ImageResult<Vec<ExportFormat>> {
        let mut formats = Vec::new();
        let factory: IWICImagingFactory = match unsafe {
            CoCreateInstance(&CLSID_WICImagingFactory2, None, CLSCTX_INPROC_SERVER)
        } {
            Ok(factory) => factory,
            Err(_) => return Ok(builtin_export_formats(formats)),
        };
        let encoders = match unsafe { factory.CreateComponentEnumerator(WICEncoder.0 as u32, 0) } {
            Ok(encoders) => encoders,
            Err(_) => return Ok(builtin_export_formats(formats)),
        };

        loop {
            let mut entries = [None];
            let mut fetched = 0u32;
            let result = unsafe { encoders.Next(&mut entries, Some(&mut fetched)) };
            if result.is_err() || fetched == 0 {
                break;
            }
            let Some(entry) = entries[0].take() else {
                continue;
            };
            let Ok(info) = entry.cast::<IWICBitmapEncoderInfo>() else {
                continue;
            };

            let mut extension_buffer = [0u16; 512];
            let mut extension_length = 0u32;
            if unsafe { info.GetFileExtensions(&mut extension_buffer, &mut extension_length) }
                .is_err()
            {
                continue;
            }
            let extension_text = String::from_utf16_lossy(
                &extension_buffer[..(extension_length as usize).min(extension_buffer.len())],
            );
            let extension_text = extension_text.trim_end_matches('\0');
            let mut extensions: Vec<String> = extension_text
                .split([',', ';'])
                .filter_map(|value| {
                    let extension = value
                        .trim()
                        .trim_start_matches("*.")
                        .trim_start_matches('.')
                        .to_ascii_lowercase();
                    (!extension.is_empty()).then_some(extension)
                })
                .collect();
            extensions.sort_by_key(|extension| match extension.as_str() {
                "jpg" | "bmp" | "png" | "tif" | "gif" | "jxr" => 0,
                "jpeg" | "dib" | "tiff" | "wdp" => 1,
                "jpe" | "hdp" => 2,
                _ => 10,
            });
            extensions.dedup();
            if extensions.is_empty() {
                continue;
            }

            let mut name_buffer = [0u16; 128];
            let mut name_length = 0u32;
            let name =
                if unsafe { info.GetFriendlyName(&mut name_buffer, &mut name_length) }.is_ok() {
                    String::from_utf16_lossy(
                        &name_buffer[..(name_length as usize).min(name_buffer.len())],
                    )
                    .trim_end_matches('\0')
                    .trim()
                    .to_string()
                } else {
                    extensions[0].to_ascii_uppercase()
                };
            let container = match unsafe { info.GetContainerFormat() } {
                Ok(value) => value,
                Err(_) => continue,
            };
            // Optional Windows codecs can register even if their encoder cannot initialize.
            if extensions.iter().any(|ext| {
                matches!(
                    ext.as_str(),
                    "heic" | "heif" | "jxl" | "avif" | "webp" | "dds"
                )
            }) && probe_rgb_encoder(&factory, container).is_err()
            {
                continue;
            }
            if formats
                .iter()
                .any(|format: &ExportFormat| format.backend == ExportBackend::Wic(container))
            {
                continue;
            }
            formats.push(ExportFormat {
                backend: ExportBackend::Wic(container),
                name,
                extensions,
            });
        }

        formats = builtin_export_formats(formats);
        formats.sort_by_key(|format| {
            let extension = format.extension();
            let rank = match extension {
                "png" => 0,
                "jpg" | "jpeg" => 1,
                "bmp" => 2,
                "tif" | "tiff" => 3,
                "gif" => 4,
                "jxr" | "wdp" | "hdp" => 5,
                _ => 10,
            };
            (rank, extension.to_string())
        });
        Ok(formats)
    }

    pub fn decode_prefetch_cancellable(
        path: &Path,
        size: (u32, u32),
        should_cancel: &impl Fn() -> bool,
        factory: Option<&IWICImagingFactory>,
    ) -> Option<ImageResult<Self>> {
        if should_cancel() {
            return None;
        }
        let file_size = fs::metadata(path).ok()?.len();
        if !prefetch_source_supported(path, file_size) {
            return None;
        }
        let mut request = DecodeRequest::prefetch_preview(size);
        request.max_bytes = MAX_PREFETCH_DECODE_BYTES as usize;
        Some(Self::decode_request(path, should_cancel, factory, &request))
    }

    /// Decode a bounded, temporary preview only when WIC exposes a cheap source.
    /// Unsupported or unavailable fast paths are reported as `None` so callers
    /// can continue with the normal decode without opening other codecs twice.
    pub(crate) fn decode_fast_preview(
        path: &Path,
        should_cancel: &impl Fn() -> bool,
        wic_factory: Option<&IWICImagingFactory>,
    ) -> ImageResult<Option<FastPreview>> {
        const MAX_FAST_PREVIEW_BYTES: usize = 512 * 512 * 4;
        const MAX_EMBEDDED_THUMBNAIL_PIXELS: u64 = 4 * 1024 * 1024;
        const MIN_FAST_PREVIEW_FILE_BYTES: u64 = 4 * 1024 * 1024;

        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(
            extension.as_str(),
            "jpg" | "jpeg" | "jpe" | "jfif" | "tif" | "tiff" | "wdp" | "jxr" | "hdp"
        ) {
            return Ok(None);
        }
        if fs::metadata(path)
            .map(|metadata| metadata.len() < MIN_FAST_PREVIEW_FILE_BYTES)
            .unwrap_or(true)
        {
            return Ok(None);
        }
        if should_cancel() {
            return Err(ImageError("Carga cancelada.".into()));
        }

        let _span = crate::diagnostics::Span::new("fast_preview_decode");
        let factory = match wic_factory {
            Some(factory) => factory.clone(),
            None => Self::create_wic_factory()?,
        };
        let wide = wide_path(path);
        let decoder = unsafe {
            factory.CreateDecoderFromFilename(
                PCWSTR(wide.as_ptr()),
                None,
                GENERIC_READ,
                WICDecodeMetadataCacheOnDemand,
            )?
        };
        let frame = unsafe { decoder.GetFrame(0)? };
        let mut width = 0;
        let mut height = 0;
        unsafe { frame.GetSize(&mut width, &mut height)? };
        validate_dimensions(width, height)?;

        let metadata_reader = unsafe { frame.GetMetadataQueryReader().ok() };
        let orientation = metadata_reader
            .as_ref()
            .and_then(|reader| read_metadata_u32(reader, w!("/app1/ifd/{ushort=274}")))
            .or_else(|| {
                metadata_reader
                    .as_ref()
                    .and_then(|reader| read_metadata_u32(reader, w!("/ifd/{ushort=274}")))
            })
            .unwrap_or(1);
        let original_size = if matches!(orientation, 5..=8) {
            (height, width)
        } else {
            (width, height)
        };

        let mut request = DecodeRequest::preview((512, 512));
        request.max_bytes = MAX_FAST_PREVIEW_BYTES;

        // Prefer embedded data. The JPEG source-transform pass was measured
        // near the full preview decode on large files, so only JPEG-XR keeps
        // the native-reduction fallback here.
        let embedded = unsafe { decoder.GetThumbnail() }
            .or_else(|_| unsafe { frame.GetThumbnail() })
            .ok()
            .filter(|source| {
                let mut thumbnail_width = 0;
                let mut thumbnail_height = 0;
                let can_read_size = unsafe {
                    source
                        .GetSize(&mut thumbnail_width, &mut thumbnail_height)
                        .is_ok()
                };
                can_read_size
                    && thumbnail_width > 0
                    && thumbnail_height > 0
                    && u64::from(thumbnail_width) * u64::from(thumbnail_height)
                        <= MAX_EMBEDDED_THUMBNAIL_PIXELS
            });
        let source = match embedded {
            Some(source) => Some(source),
            None if matches!(extension.as_str(), "wdp" | "jxr" | "hdp") => native_thumbnail_source(
                &factory,
                &frame,
                original_size,
                orientation,
                &request,
                should_cancel,
            )?,
            None => None,
        };
        let Some(source) = source else {
            return Ok(None);
        };
        if should_cancel() {
            return Err(ImageError("Carga cancelada.".into()));
        }

        let source = color_managed_source_from(&factory, &frame, source)?;
        let source = prepare_wic_view(&factory, source, orientation, original_size, &request)?;
        let (width, height) = request.layout(original_size).size;
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| ImageError("Dimensiones no válidas.".into()))?;
        let bytes = (stride as usize)
            .checked_mul(height as usize)
            .filter(|&bytes| bytes <= MAX_FAST_PREVIEW_BYTES)
            .ok_or_else(|| ImageError("La miniatura supera el límite permitido.".into()))?;
        let mut pixels = PixelBuffer::zeroed(bytes)?;
        copy_pixels_cancellable(
            &source,
            width,
            height,
            stride,
            pixels.try_make_mut()?,
            should_cancel,
        )?;

        Ok(Some(FastPreview {
            width,
            height,
            pixels,
        }))
    }

    #[cfg(test)]
    pub fn decode(path: &Path) -> ImageResult<Self> {
        Self::decode_cancellable(path, &|| false)
    }

    #[cfg(test)]
    pub fn decode_cancellable(path: &Path, should_cancel: &impl Fn() -> bool) -> ImageResult<Self> {
        Self::decode_cancellable_with_limit(path, should_cancel, MAX_DECODE_BYTES, None)
    }

    #[cfg(test)]
    fn decode_cancellable_with_limit(
        path: &Path,
        should_cancel: &impl Fn() -> bool,
        max_decode_bytes: u64,
        wic_factory: Option<&IWICImagingFactory>,
    ) -> ImageResult<Self> {
        let mut request = DecodeRequest::original(0);
        request.max_bytes = max_decode_bytes as usize;
        Self::decode_request(path, should_cancel, wic_factory, &request)
    }

    pub fn decode_request(
        path: &Path,
        should_cancel: &impl Fn() -> bool,
        wic_factory: Option<&IWICImagingFactory>,
        request: &DecodeRequest,
    ) -> ImageResult<Self> {
        let _span = crate::diagnostics::Span::new("decode");
        let max_decode_bytes = request.max_bytes as u64;
        if should_cancel() {
            return Err(ImageError("Carga cancelada.".into()));
        }
        let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let image_source = ImageSource::open(&path)?;
        // Files are often renamed or downloaded with the wrong extension.
        let start = file_start(&path)?;
        if start.starts_with(b"GIF8") {
            return decode_gif(&path, should_cancel, request);
        }
        gif_source::clear();
        if path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| {
                value.eq_ignore_ascii_case("svg") || value.eq_ignore_ascii_case("svgz")
            })
        {
            if should_cancel() {
                return Err(ImageError("Carga cancelada.".into()));
            }
            return decode_svg(&path, should_cancel, request);
        }
        if is_jxl(&start) {
            if should_cancel() {
                return Err(ImageError("Carga cancelada.".into()));
            }
            return decode_jxl(&path, should_cancel, request);
        }
        if let Some(format) = OtherFormat::of(&path, &start) {
            match other_formats::decode(&path, format, should_cancel, request) {
                // Windows reads some textures that the library does not.
                Err(_) if format == OtherFormat::Texture && !should_cancel() => {}
                result => return result,
            }
        }
        let builtin_format = builtin_codec::format_for_path(&path);
        if let Some(format) =
            builtin_format.filter(|format| builtin_codec::should_decode_before_wic(*format))
        {
            return builtin_codec::decode(&path, format, should_cancel, request);
        }
        let factory = match wic_factory {
            Some(factory) => factory.clone(),
            None => match Self::create_wic_factory() {
                Ok(factory) => factory,
                Err(error) => {
                    if let Some(format) = builtin_format {
                        return builtin_codec::decode(&path, format, should_cancel, request);
                    }
                    return Err(error);
                }
            },
        };
        // Declared before the decoder, which reads from its bytes.
        let raw = (camera_raw::is_camera_raw(&path) && !start.starts_with(&[0xff, 0xd8]))
            .then(|| CameraPhoto::open(&factory, &path))
            .transpose()?;
        let decoder = match &raw {
            Some(photo) => Ok(photo.decoder.clone()),
            None => decoder_from_file(&factory, &path),
        };
        let decoder = match decoder {
            Ok(decoder) => decoder,
            Err(error) => {
                if let Some(format) = builtin_format {
                    return builtin_codec::decode(&path, format, should_cancel, request);
                }
                return Err(error.into());
            }
        };
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let has_jpeg_app1_metadata = raw.is_some()
            || matches!(
                extension.as_str(),
                "jpg" | "jpeg" | "jpe" | "jfif" | "jif" | "jfi" | "pjpeg" | "pjp" | "jps" | "mpo"
            );
        let has_exif_metadata = has_jpeg_app1_metadata
            || matches!(
                extension.as_str(),
                "heics"
                    | "heifs"
                    | "hif"
                    | "png"
                    | "tif"
                    | "tiff"
                    | "webp"
                    | "heic"
                    | "heif"
                    | "wdp"
                    | "jxr"
                    | "hdp"
            );
        let mut frame_count = unsafe { decoder.GetFrameCount()? }.min(MAX_FRAMES);
        if raw.is_some() {
            // The rest are smaller copies of the same photo.
            frame_count = frame_count.min(1);
        }
        if frame_count == 0 {
            return Err(ImageError("El archivo no contiene imágenes.".into()));
        }

        let mut frames = Vec::with_capacity(1);
        let mut original_size = (0, 0);
        let mut rendered_region = (0, 0, 0, 0);
        let mut metadata = Vec::new();
        let mut resolution_dpi = (96.0, 96.0);
        for index in [request.page.min(frame_count as usize - 1) as u32] {
            if should_cancel() {
                return Err(ImageError("Carga cancelada.".into()));
            }
            let source_frame = unsafe { decoder.GetFrame(index)? };
            let mut width = 0;
            let mut height = 0;
            unsafe { source_frame.GetSize(&mut width, &mut height)? };
            validate_dimensions(width, height)?;
            // Reuse the frame's metadata reader for its fields instead of
            // creating a new COM reader for every individual property.
            let metadata_reader = if has_exif_metadata {
                unsafe { source_frame.GetMetadataQueryReader().ok() }
            } else {
                None
            };
            {
                let mut dpi_x = 96.0;
                let mut dpi_y = 96.0;
                if unsafe { source_frame.GetResolution(&mut dpi_x, &mut dpi_y) }.is_ok()
                    && dpi_x.is_finite()
                    && dpi_y.is_finite()
                    && dpi_x > 0.0
                    && dpi_y > 0.0
                {
                    resolution_dpi = (dpi_x, dpi_y);
                }
            }
            if let Some(reader) = metadata_reader.as_ref() {
                if has_jpeg_app1_metadata {
                    for (label, query) in [
                        ("Fabricante", w!("/app1/ifd/{ushort=271}")),
                        ("Cámara", w!("/app1/ifd/{ushort=272}")),
                        ("Software", w!("/app1/ifd/{ushort=305}")),
                        ("Fecha original", w!("/app1/ifd/exif/{ushort=36867}")),
                        ("Autor", w!("/app1/ifd/{ushort=315}")),
                        ("Descripción", w!("/app1/ifd/{ushort=270}")),
                    ] {
                        if let Some(value) = read_metadata_string(reader, query) {
                            metadata.push((label.into(), value));
                        }
                    }
                }
                for (label, query) in [
                    ("Fabricante", w!("/ifd/{ushort=271}")),
                    ("Cámara", w!("/ifd/{ushort=272}")),
                    ("Software", w!("/ifd/{ushort=305}")),
                    ("Fecha original", w!("/ifd/exif/{ushort=36867}")),
                    ("Autor", w!("/ifd/{ushort=315}")),
                    ("Descripción", w!("/ifd/{ushort=270}")),
                ] {
                    if !metadata.iter().any(|(current, _)| current == label)
                        && let Some(value) = read_metadata_string(reader, query)
                    {
                        metadata.push((label.into(), value));
                    }
                }
                if extension == "png" {
                    for (label, query) in [
                        ("Autor", w!("/tEXt/{str=Author}")),
                        ("Descripción", w!("/tEXt/{str=Description}")),
                    ] {
                        if !metadata.iter().any(|(current, _)| current == label)
                            && let Some(value) = read_metadata_string(reader, query)
                        {
                            metadata.push((label.into(), value));
                        }
                    }
                }
            }
            let orientation = raw
                .as_ref()
                .and_then(|photo| photo.orientation)
                .unwrap_or_else(|| source_orientation(metadata_reader.as_ref(), &path));
            original_size = if matches!(orientation, 5..=8) {
                (height, width)
            } else {
                (width, height)
            };
            if matches!(orientation, 5..=8) {
                resolution_dpi = (resolution_dpi.1, resolution_dpi.0);
            }
            let layout = request.layout(original_size);
            rendered_region = layout.region;
            let decoded_source = wic_view::native_thumbnail_source(
                &factory,
                &source_frame,
                original_size,
                orientation,
                request,
                should_cancel,
            )?
            .unwrap_or(source_frame.cast()?);
            let source = color_managed_source_from(&factory, &source_frame, decoded_source)?;
            let source = prepare_wic_view(&factory, source, orientation, original_size, request)?;
            let (width, height) = layout.size;
            let stride = width
                .checked_mul(4)
                .ok_or_else(|| ImageError("Dimensiones no válidas.".into()))?;
            let len = u64::from(stride) * u64::from(height);
            if len > max_decode_bytes {
                return Err(ImageError("Imagen demasiado grande.".into()));
            }
            let mut pixels = PixelBuffer::zeroed(len as usize)?;
            copy_pixels_cancellable(
                &source,
                width,
                height,
                stride,
                pixels.try_make_mut()?,
                should_cancel,
            )?;
            frames.push(Frame {
                width,
                height,
                pixels,
                delay_ms: 100,
            });
        }

        let file_size = fs::metadata(&path).map(|value| value.len()).unwrap_or(0);
        let format_name = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("?")
            .to_ascii_uppercase();
        Ok(Self {
            path,
            frames,
            frame_index: request.page.min(frame_count as usize - 1),
            original_size,
            resolution_dpi,
            file_size,
            format_name,
            metadata,
            metadata_dirty: false,
            dirty: false,
            id: DocumentId::new(),
            revision: 0,
            is_preview: request.layout(original_size).size != original_size
                || !request.operations.is_empty()
                || request.region.is_some(),
            rendered_region,
            source_frame_count: frame_count as usize,
            gif_repeat: None,
            source_lease: None,
            source: Some(image_source),
            keep_exif: false,
            edits: EditHistory::from_operations(request.operations.clone()),
            raster_cache: None,
        })
    }
}

/// The picture chosen to show a camera file. The decoder goes first, so it is
/// released before the bytes that it reads.
struct CameraPhoto {
    decoder: IWICBitmapDecoder,
    /// Position of the camera. Without it, the JPEG may have its own.
    orientation: Option<u32>,
    _jpeg: Option<(Vec<u8>, crate::resources::Reservation)>,
}

impl CameraPhoto {
    fn open(factory: &IWICImagingFactory, path: &Path) -> ImageResult<Self> {
        let photo = camera_raw::Photo::read(path)
            .ok_or_else(|| ImageError("La foto RAW está incompleta o dañada.".into()))?;
        let orientation = photo.orientation;
        if !photo.is_detailed() {
            // Without its own codec, Windows takes these files for a TIFF and
            // finds only a thumbnail.
            let smallest = photo.jpeg.as_ref().map_or(1024, |(_, longest)| longest + 1);
            if let Ok(decoder) = decoder_from_file(factory, path)
                && let Ok(frame) = unsafe { decoder.GetFrame(0) }
            {
                let (mut width, mut height) = (0, 0);
                unsafe { frame.GetSize(&mut width, &mut height)? };
                if width.max(height) >= smallest {
                    return Ok(Self {
                        decoder,
                        // The codec leaves the photo as the sensor saw it.
                        orientation,
                        _jpeg: None,
                    });
                }
            }
        }
        let (jpeg, _) = photo.jpeg.ok_or_else(|| {
            ImageError("Esta foto RAW no incluye una vista previa y Windows no tiene un códec para ella. Instala la extensión de imagen sin procesar de Microsoft Store.".into())
        })?;
        let memory = crate::resources::cpu_budget().reserve(jpeg.len())?;
        let decoder = unsafe {
            let stream = factory.CreateStream()?;
            stream.InitializeFromMemory(&jpeg)?;
            factory.CreateDecoderFromStream(
                &stream,
                std::ptr::null(),
                WICDecodeMetadataCacheOnDemand,
            )?
        };
        Ok(Self {
            decoder,
            orientation,
            _jpeg: Some((jpeg, memory)),
        })
    }
}

fn decoder_from_file(
    factory: &IWICImagingFactory,
    path: &Path,
) -> windows::core::Result<IWICBitmapDecoder> {
    let wide = wide_path(path);
    unsafe {
        factory.CreateDecoderFromFilename(
            PCWSTR(wide.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
    }
}

fn file_start(path: &Path) -> ImageResult<Vec<u8>> {
    let mut start = Vec::with_capacity(12);
    fs::File::open(path)?.take(12).read_to_end(&mut start)?;
    Ok(start)
}

/// A bare JPEG XL codestream, or one inside a container.
fn is_jxl(start: &[u8]) -> bool {
    start.starts_with(&[0xff, 0x0a]) || start.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
}

pub(super) fn color_managed_source(
    factory: &IWICImagingFactory,
    frame: &IWICBitmapFrameDecode,
) -> ImageResult<IWICBitmapSource> {
    color_managed_source_from(factory, frame, frame.cast()?)
}

pub(super) fn color_managed_source_from(
    factory: &IWICImagingFactory,
    frame: &IWICBitmapFrameDecode,
    source: IWICBitmapSource,
) -> ImageResult<IWICBitmapSource> {
    let mut count = 0u32;
    // The sizing call requires a null array. WIC populates initialized
    // IWICColorContext objects when called again with the requested slots.
    let _ = unsafe {
        (Interface::vtable(frame).GetColorContexts)(
            frame.as_raw(),
            0,
            std::ptr::null_mut(),
            &mut count,
        )
    };
    if (1..=16).contains(&count)
        && let Ok(mut contexts) = (0..count)
            .map(|_| unsafe { factory.CreateColorContext().map(Some) })
            .collect::<windows::core::Result<Vec<_>>>()
        && unsafe { frame.GetColorContexts(&mut contexts, &mut count) }.is_ok()
        && let Some(source_context) = contexts.into_iter().take(count as usize).flatten().next()
    {
        let destination = unsafe { factory.CreateColorContext()? };
        if unsafe { destination.InitializeFromExifColorSpace(1) }.is_ok() {
            let transform = unsafe { factory.CreateColorTransformer()? };
            if unsafe {
                transform.Initialize(
                    &source,
                    &source_context,
                    &destination,
                    &GUID_WICPixelFormat32bppPBGRA,
                )
            }
            .is_ok()
            {
                return Ok(transform.cast()?);
            }
        }
    }
    let converter = unsafe { factory.CreateFormatConverter()? };
    unsafe {
        converter.Initialize(
            &source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
    }
    Ok(converter.cast()?)
}

pub(super) fn copy_pixels_cancellable(
    source: &IWICBitmapSource,
    width: u32,
    height: u32,
    stride: u32,
    pixels: &mut [u8],
    should_cancel: &impl Fn() -> bool,
) -> ImageResult<()> {
    let _span = crate::diagnostics::Span::new("copy_pixels");
    let stride = stride as usize;
    let rows_per_chunk = (MAX_WIC_COPY_CHUNK_BYTES / stride)
        .max(1)
        .min(height as usize);
    for top in (0..height as usize).step_by(rows_per_chunk) {
        if should_cancel() {
            return Err(ImageError("Carga cancelada.".into()));
        }
        let rows = rows_per_chunk.min(height as usize - top);
        let rect = WICRect {
            X: 0,
            Y: top as i32,
            Width: width as i32,
            Height: rows as i32,
        };
        let start = top * stride;
        let end = start + rows * stride;
        if unsafe { source.CopyPixels(&rect, stride as u32, &mut pixels[start..end]) }.is_err() {
            // Some installed WIC codecs only support full-frame copies. Keep
            // those formats working and still stop before the fallback if the
            // user has already replaced this request.
            if should_cancel() {
                return Err(ImageError("Carga cancelada.".into()));
            }
            unsafe { source.CopyPixels(std::ptr::null(), stride as u32, pixels)? };
            return Ok(());
        }
    }
    Ok(())
}

fn probe_rgb_encoder(
    factory: &IWICImagingFactory,
    container: windows::core::GUID,
) -> ImageResult<()> {
    use windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal;
    let pixels = vec![255u8; 32 * 32 * 4];
    unsafe {
        let stream = CreateStreamOnHGlobal(Default::default(), true)?;
        let encoder = factory.CreateEncoder(&container, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let (mut frame, mut options) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let frame = frame.ok_or_else(|| ImageError("WIC encoder returned no frame".into()))?;
        frame.Initialize(options.as_ref())?;
        frame.SetSize(32, 32)?;
        frame.SetResolution(96., 96.)?;
        let mut format = GUID_WICPixelFormat32bppPBGRA;
        frame.SetPixelFormat(&mut format)?;
        let bitmap =
            factory.CreateBitmapFromMemory(32, 32, &GUID_WICPixelFormat32bppPBGRA, 128, &pixels)?;
        let source = convert_encoder_source(
            factory,
            &bitmap.cast()?,
            &GUID_WICPixelFormat32bppPBGRA,
            &format,
        )?;
        frame.WriteSource(&source, std::ptr::null())?;
        frame.Commit()?;
        encoder.Commit()?;
    }
    Ok(())
}

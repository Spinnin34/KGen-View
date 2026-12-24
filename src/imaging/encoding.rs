use super::*;

impl ImageDocument {
    pub(super) fn write_container(
        &self,
        path: &Path,
        backend: ExportBackend,
        extension: &str,
        metadata_dirty: bool,
        replace_existing: bool,
    ) -> ImageResult<()> {
        let _span = crate::diagnostics::Span::new("export");
        static EXPORT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _writer = EXPORT_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(source) = &self.source {
            source.verify()?;
        }
        let factory = match backend {
            ExportBackend::Wic(_) => Some(Self::create_wic_factory()?),
            ExportBackend::Builtin(_) | ExportBackend::Jpeg(_) => Self::create_wic_factory().ok(),
        };
        let temp_path = create_temp_sibling(path)?;
        let result = (|| -> ImageResult<()> {
            match backend {
                ExportBackend::Builtin(format) => {
                    if format == image::ImageFormat::Gif {
                        return self.encode_gif_pages_to_path(factory.as_ref(), &temp_path);
                    }
                    let rendered = if self.is_preview || !self.edits.operations.is_empty() {
                        self.render_view(
                            DecodeRequest::original(self.frame_index),
                            &|| false,
                            factory.as_ref(),
                        )?
                    } else {
                        self.clone()
                    };
                    super::builtin_codec::write(&rendered, &temp_path, format, extension)
                }
                ExportBackend::Jpeg(quality) => {
                    let rendered = self.render_view(
                        DecodeRequest::original(self.frame_index),
                        &|| false,
                        factory.as_ref(),
                    )?;
                    rendered.encode_jpeg(&temp_path, quality)
                }
                ExportBackend::Wic(container)
                    if container == windows::Win32::Graphics::Imaging::GUID_ContainerFormatGif =>
                {
                    self.encode_gif_pages_to_path(factory.as_ref(), &temp_path)
                }
                ExportBackend::Wic(container)
                    if container == windows::Win32::Graphics::Imaging::GUID_ContainerFormatTiff
                        && self.source_frame_count > 1 =>
                {
                    self.encode_tiff_pages_to_path(
                        factory.as_ref().expect("WIC backend has a factory"),
                        &temp_path,
                        extension,
                        metadata_dirty,
                    )
                }
                ExportBackend::Wic(container) => {
                    let factory = factory.as_ref().expect("WIC backend has a factory");
                    if self.source.is_some()
                        && export::is_wic_source(&self.path)
                        && !self
                            .edits
                            .operations
                            .iter()
                            .any(EditOperation::needs_pixels)
                    {
                        match self.encode_native_wic(
                            factory,
                            &temp_path,
                            container,
                            extension,
                            metadata_dirty,
                        ) {
                            Ok(()) => return Ok(()),
                            Err(error) if metadata_dirty => return Err(error),
                            Err(_) => {
                                // A source decoded by KGen may have no native WIC decoder.
                                fs::OpenOptions::new()
                                    .write(true)
                                    .truncate(true)
                                    .open(&temp_path)?;
                            }
                        }
                    }
                    let document = if self.is_preview || !self.edits.operations.is_empty() {
                        self.render_view(
                            DecodeRequest::original(self.frame_index),
                            &|| false,
                            Some(factory),
                        )?
                    } else {
                        self.clone()
                    };
                    document.encode_to_path(
                        factory,
                        &temp_path,
                        container,
                        extension,
                        metadata_dirty,
                    )
                }
            }
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&temp_path);
            return Err(error);
        }
        if self.keep_exif {
            let value = |name| {
                self.metadata
                    .iter()
                    .find(|(label, _)| label == name)
                    .map(|(_, value)| value.clone())
                    // An emptied field must also disappear from the copy.
                    .or_else(|| self.metadata_dirty.then(String::new))
            };
            let copied = exif::copy_metadata(
                &self.path,
                &temp_path,
                self.view_dimensions(),
                value("Autor"),
                value("Descripción"),
            );
            if let Err(error) = copied {
                let _ = fs::remove_file(&temp_path);
                return Err(error.into());
            }
        }
        let temp_wide = wide_path(&temp_path);
        let target_wide = wide_path(path);
        let move_flags = if replace_existing {
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
        } else {
            MOVEFILE_WRITE_THROUGH
        };
        if let Err(error) = unsafe {
            MoveFileExW(
                PCWSTR(temp_wide.as_ptr()),
                PCWSTR(target_wide.as_ptr()),
                move_flags,
            )
        } {
            let _ = fs::remove_file(&temp_path);
            return Err(error.into());
        }
        Ok(())
    }

    fn encode_jpeg(&self, path: &Path, quality: u8) -> ImageResult<()> {
        let frame = self.current_frame();
        let _memory = crate::resources::cpu_budget().reserve(frame.pixels.len() / 4 * 3)?;
        let mut pixels = Vec::with_capacity(frame.pixels.len() / 4 * 3);
        for &[blue, green, red, alpha] in frame.pixels.as_chunks::<4>().0 {
            pixels.extend([red, green, blue].map(|value| value.saturating_add(255 - alpha)));
        }
        let mut output = std::io::BufWriter::new(fs::File::create(path)?);
        let mut encoder =
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, quality.clamp(1, 100));
        let dpi = valid_resolution(self.view_resolution());
        let density = |value: f64| value.round().clamp(1.0, 65535.0) as u16;
        encoder.set_pixel_density(image::codecs::jpeg::PixelDensity {
            density: (density(dpi.0), density(dpi.1)),
            unit: image::codecs::jpeg::PixelDensityUnit::Inches,
        });
        encoder
            .encode(
                &pixels,
                frame.width,
                frame.height,
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|error| ImageError(format!("JPEG: {error}")))?;
        std::io::Write::flush(&mut output)?;
        Ok(())
    }

    fn encode_to_path(
        &self,
        factory: &IWICImagingFactory,
        path: &Path,
        container: windows::core::GUID,
        extension: &str,
        metadata_dirty: bool,
    ) -> ImageResult<()> {
        if container == windows::Win32::Graphics::Imaging::GUID_ContainerFormatGif {
            return self.encode_gif_pages_to_path(Some(factory), path);
        }
        let stream = unsafe { factory.CreateStream()? };
        let wide = wide_path(path);
        unsafe { stream.InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_WRITE.0)? };
        let encoder = unsafe { factory.CreateEncoder(&container, std::ptr::null())? };
        unsafe { encoder.Initialize(&stream, WICBitmapEncoderNoCache)? };
        let frame = self.current_frame();
        let mut encoded = None;
        let mut options = None;
        unsafe {
            encoder.CreateNewFrame(&mut encoded, &mut options)?;
            let encoded =
                encoded.ok_or_else(|| ImageError("No se pudo crear el codificador.".into()))?;
            encoded.Initialize(options.as_ref())?;
            encoded.SetSize(frame.width, frame.height)?;
            let (dpi_x, dpi_y) = valid_resolution(self.view_resolution());
            encoded.SetResolution(dpi_x, dpi_y)?;
            let mut pixel_format = GUID_WICPixelFormat32bppPBGRA;
            encoded.SetPixelFormat(&mut pixel_format)?;
            let source = if container == GUID_ContainerFormatJpeg {
                let stride = frame
                    .width
                    .checked_mul(3)
                    .ok_or_else(|| ImageError("Dimensiones no válidas para JPEG.".into()))?;
                let byte_len = (stride as usize)
                    .checked_mul(frame.height as usize)
                    .ok_or_else(|| ImageError("La imagen supera el limite de memoria.".into()))?;
                let _memory = crate::resources::cpu_budget()
                    .reserve(byte_len)
                    .map_err(|error| ImageError(error.into()))?;
                let mut pixels = Vec::new();
                pixels
                    .try_reserve_exact(byte_len)
                    .map_err(|_| ImageError("No se pudo reservar memoria para exportar.".into()))?;
                for bgra in frame.pixels.as_chunks::<4>().0 {
                    let alpha = u16::from(bgra[3]);
                    let background = 255u16 - alpha;
                    pixels.extend_from_slice(&[
                        (u16::from(bgra[0]) + background).min(255) as u8,
                        (u16::from(bgra[1]) + background).min(255) as u8,
                        (u16::from(bgra[2]) + background).min(255) as u8,
                    ]);
                }
                let bitmap = factory.CreateBitmapFromMemory(
                    frame.width,
                    frame.height,
                    &GUID_WICPixelFormat24bppBGR,
                    stride,
                    &pixels,
                )?;
                let source: IWICBitmapSource = bitmap.cast()?;
                convert_encoder_source(
                    factory,
                    &source,
                    &GUID_WICPixelFormat24bppBGR,
                    &pixel_format,
                )?
            } else {
                let bitmap = factory.CreateBitmapFromMemory(
                    frame.width,
                    frame.height,
                    &GUID_WICPixelFormat32bppPBGRA,
                    frame.width * 4,
                    &frame.pixels,
                )?;
                let source: IWICBitmapSource = bitmap.cast()?;
                convert_encoder_source(
                    factory,
                    &source,
                    &GUID_WICPixelFormat32bppPBGRA,
                    &pixel_format,
                )?
            };
            encoded.WriteSource(&source, std::ptr::null())?;
            write_editable_metadata(
                &encoded.GetMetadataQueryWriter(),
                extension,
                &self.metadata,
                metadata_dirty,
            )?;
            encoded.Commit()?;
            encoder.Commit()?;
        }
        Ok(())
    }

    fn render_export_page(
        &self,
        page: usize,
        factory: Option<&IWICImagingFactory>,
    ) -> ImageResult<Self> {
        if self.source.is_none() && page == self.frame_index {
            return Ok(self.clone());
        }
        self.render_view(DecodeRequest::original(page), &|| false, factory)
    }

    fn encode_tiff_pages_to_path(
        &self,
        factory: &IWICImagingFactory,
        path: &Path,
        extension: &str,
        metadata_dirty: bool,
    ) -> ImageResult<()> {
        let container = windows::Win32::Graphics::Imaging::GUID_ContainerFormatTiff;
        let stream = unsafe { factory.CreateStream()? };
        let wide = wide_path(path);
        unsafe { stream.InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_WRITE.0)? };
        let encoder = unsafe { factory.CreateEncoder(&container, std::ptr::null())? };
        unsafe { encoder.Initialize(&stream, WICBitmapEncoderNoCache)? };

        for page in 0..self.frame_count().max(1) {
            let document = self.render_export_page(page, Some(factory))?;
            let frame = document.current_frame();
            let mut encoded = None;
            let mut options = None;
            unsafe {
                encoder.CreateNewFrame(&mut encoded, &mut options)?;
                let encoded =
                    encoded.ok_or_else(|| ImageError("No se pudo crear el codificador.".into()))?;
                encoded.Initialize(options.as_ref())?;
                encoded.SetSize(frame.width, frame.height)?;
                let (dpi_x, dpi_y) = valid_resolution(document.view_resolution());
                encoded.SetResolution(dpi_x, dpi_y)?;
                let mut pixel_format = GUID_WICPixelFormat32bppPBGRA;
                encoded.SetPixelFormat(&mut pixel_format)?;
                let bitmap = factory.CreateBitmapFromMemory(
                    frame.width,
                    frame.height,
                    &GUID_WICPixelFormat32bppPBGRA,
                    frame.width * 4,
                    &frame.pixels,
                )?;
                let source: IWICBitmapSource = bitmap.cast()?;
                let source = convert_encoder_source(
                    factory,
                    &source,
                    &GUID_WICPixelFormat32bppPBGRA,
                    &pixel_format,
                )?;
                encoded.WriteSource(&source, std::ptr::null())?;
                write_editable_metadata(
                    &encoded.GetMetadataQueryWriter(),
                    extension,
                    &document.metadata,
                    metadata_dirty,
                )?;
                encoded.Commit()?;
            }
        }
        unsafe { encoder.Commit()? };
        Ok(())
    }

    fn encode_gif_pages_to_path(
        &self,
        factory: Option<&IWICImagingFactory>,
        path: &Path,
    ) -> ImageResult<()> {
        let first = self.render_export_page(0, factory)?;
        let width = u16::try_from(first.current_frame().width)
            .map_err(|_| ImageError("El ancho supera el limite del formato GIF.".into()))?;
        let height = u16::try_from(first.current_frame().height)
            .map_err(|_| ImageError("El alto supera el limite del formato GIF.".into()))?;
        let output = fs::File::create(path)?;
        let mut encoder = gif::Encoder::new(output, width, height, &[])
            .map_err(|error| ImageError(format!("No se pudo crear el archivo GIF: {error}")))?;
        if let Some(repeat) = first.gif_repeat {
            let repeat = if repeat == 0 {
                gif::Repeat::Infinite
            } else {
                gif::Repeat::Finite(repeat)
            };
            encoder.set_repeat(repeat).map_err(|error| {
                ImageError(format!("No se pudo configurar la repeticion GIF: {error}"))
            })?;
        }

        for page in 0..self.frame_count().max(1) {
            let document = if page == 0 {
                first.clone()
            } else {
                self.render_export_page(page, factory)?
            };
            let frame = document.current_frame();
            if frame.width != u32::from(width) || frame.height != u32::from(height) {
                return Err(ImageError(
                    "Los fotogramas tienen dimensiones distintas y no se pueden guardar en un GIF."
                        .into(),
                ));
            }
            let _memory = crate::resources::cpu_budget()
                .reserve(frame.pixels.len())
                .map_err(|error| ImageError(error.into()))?;
            let mut rgba = Vec::new();
            rgba.try_reserve_exact(frame.pixels.len())
                .map_err(|_| ImageError("No se pudo reservar memoria para exportar.".into()))?;
            for bgra in frame.pixels.as_chunks::<4>().0 {
                let alpha = u16::from(bgra[3]);
                let unpremultiply = |channel: u8| {
                    (u16::from(channel) * 255 + alpha / 2)
                        .checked_div(alpha)
                        .unwrap_or(0)
                        .min(255) as u8
                };
                rgba.extend_from_slice(&[
                    unpremultiply(bgra[2]),
                    unpremultiply(bgra[1]),
                    unpremultiply(bgra[0]),
                    if alpha < 128 { 0 } else { 255 },
                ]);
            }
            let mut encoded = gif::Frame::from_rgba_speed(width, height, &mut rgba, 10);
            encoded.delay = (frame.delay_ms / 10).clamp(2, u32::from(u16::MAX)) as u16;
            encoded.dispose = gif::DisposalMethod::Background;
            encoder.write_frame(&encoded).map_err(|error| {
                ImageError(format!("No se pudo codificar el fotograma GIF: {error}"))
            })?;
        }
        Ok(())
    }
}

impl ImageDocument {
    pub(super) fn encode_gif_to_path(&self, path: &Path) -> ImageResult<()> {
        self.encode_gif_pages_to_path(None, path)
    }
}

pub(super) fn convert_encoder_source(
    factory: &IWICImagingFactory,
    source: &IWICBitmapSource,
    source_format: &windows::core::GUID,
    target_format: &windows::core::GUID,
) -> ImageResult<IWICBitmapSource> {
    if source_format == target_format {
        return Ok(source.clone());
    }
    let converter = unsafe { factory.CreateFormatConverter()? };
    unsafe {
        converter.Initialize(
            source,
            target_format,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
    }
    Ok(converter.cast()?)
}

fn create_temp_sibling(path: &Path) -> ImageResult<PathBuf> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    for _ in 0..32 {
        let id = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".kgen-view-{}-{id}.tmp", std::process::id()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                drop(file);
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err(ImageError(
        "No se pudo crear un archivo temporal para guardar.".into(),
    ))
}

pub(super) fn valid_resolution((dpi_x, dpi_y): (f64, f64)) -> (f64, f64) {
    if dpi_x.is_finite() && dpi_y.is_finite() && dpi_x > 0.0 && dpi_y > 0.0 {
        (dpi_x, dpi_y)
    } else {
        (96.0, 96.0)
    }
}

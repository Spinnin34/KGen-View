use super::*;
use windows::Win32::{
    Graphics::Imaging::*,
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
};

struct Com(bool);
impl Com {
    fn new() -> Self {
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                CoUninitialize();
            }
        }
    }
}

fn path(label: &str, extension: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "kgen-regression-{}-{}-{label}.{extension}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

fn fixture(path: &Path) -> ImageDocument {
    let mut pixels = PixelBuffer::zeroed(8 * 6 * 4).unwrap();
    for (index, pixel) in pixels
        .try_make_mut()
        .unwrap()
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .enumerate()
    {
        pixel.copy_from_slice(&[(index * 3) as u8, (index * 5) as u8, (index * 2) as u8, 255]);
    }
    let frame = Frame {
        width: 8,
        height: 6,
        pixels,
        delay_ms: 100,
    };
    let mut document = raster_document(
        path,
        frame,
        (8, 6),
        1,
        0,
        "PNG",
        &DecodeRequest::original(0),
    );
    document.source = None;
    let png = ExportFormat {
        backend: ExportBackend::Wic(GUID_ContainerFormatPng),
        name: "PNG".into(),
        extensions: vec!["png".into()],
    };
    document.save_as_format(path, &png).unwrap();
    document
}

#[test]
fn progressive_export_preserves_native_pixels_after_rotation_and_crop() {
    let _com = Com::new();
    let source = path("source", "png");
    let output = path("edited", "png");
    let original = fixture(&source);
    let mut preview =
        ImageDocument::decode_request(&source, &|| false, None, &DecodeRequest::preview((2, 2)))
            .unwrap();
    assert!(preview.is_preview);
    assert!(preview.current_frame().pixels.len() <= 16);
    assert_eq!(preview.view_dimensions(), (8, 6));
    preview.rotate_right();
    preview.crop(1, 2, 5, 7);
    let png = ExportFormat {
        backend: ExportBackend::Wic(GUID_ContainerFormatPng),
        name: "PNG".into(),
        extensions: vec!["png".into()],
    };
    preview.export_copy_as(&output, &png).unwrap();
    let exported =
        ImageDocument::decode_request(&output, &|| false, None, &DecodeRequest::original(0))
            .unwrap();
    assert_eq!(exported.view_dimensions(), (4, 5));
    let mut request = DecodeRequest::original(0);
    request.operations = preview.edits.operations.clone();
    let expected =
        render_raster_view(original.current_frame(), (8, 6), &request, &|| false).unwrap();
    assert_eq!(exported.current_frame().pixels, expected.pixels);
    assert_eq!(preview.path, source.canonicalize().unwrap());
    fs::remove_file(source).unwrap();
    fs::remove_file(output).unwrap();
}

#[test]
fn visible_region_contains_native_detail_and_preserves_original_dimensions() {
    let _com = Com::new();
    let source = path("region", "png");
    let original = fixture(&source);
    let mut request = DecodeRequest::preview((4, 3));
    request.region = Some((2, 1, 6, 4));
    let region = ImageDocument::decode_request(&source, &|| false, None, &request).unwrap();
    assert_eq!(region.original_size, (8, 6));
    assert_eq!(region.rendered_region, (2, 1, 6, 4));
    assert_eq!(
        (region.current_frame().width, region.current_frame().height),
        (4, 3)
    );
    assert_eq!(
        &region.current_frame().pixels[..4],
        &original.current_frame().pixels[(8 + 2) * 4..(8 + 2) * 4 + 4]
    );
    fs::remove_file(source).unwrap();
}

#[test]
fn canvas_margin_and_crop_survive_preview_history_and_png_export() {
    let _com = Com::new();
    let source = path("canvas", "png");
    let output = path("canvas-result", "png");
    let mut document = fixture(&source);
    let second_source_pixel = document.current_frame().pixels[4..8].to_vec();
    document.apply_edit(EditOperation::Canvas {
        size: (10, 8),
        offset: (-1, 1),
        inset: [0; 4],
        paint: CanvasPaint::solid([0; 4]),
    });
    document.rotate_right();
    let mut view = DecodeRequest::preview((3, 3));
    view.region = Some((5, 0, 7, 2));
    document = document.render_view(view, &|| false, None).unwrap();
    assert_eq!(document.view_dimensions(), (8, 10));
    assert_eq!(document.rendered_region, (5, 0, 7, 2));
    assert_eq!(&document.current_frame().pixels[4..8], second_source_pixel);
    assert!(document.undo());
    assert!(document.undo());
    assert_eq!(document.view_dimensions(), (8, 6));
    assert!(document.redo());
    assert!(document.redo());
    document.save_as(&output).unwrap();
    let exported = document
        .render_view(DecodeRequest::original(0), &|| false, None)
        .unwrap();
    assert_eq!(exported.view_dimensions(), (8, 10));
    assert_eq!(
        &exported.current_frame().pixels[6 * 4..7 * 4],
        second_source_pixel
    );
    assert_eq!(&exported.current_frame().pixels[7 * 4..8 * 4], [0; 4]);
    fs::remove_file(source).unwrap();
    fs::remove_file(output).unwrap();
}

#[test]
fn resize_filters_materialize_and_histogram_uses_full_edited_resolution() {
    let _com = Com::new();
    let source = path("resize", "png");
    let original = fixture(&source);
    for filter in [
        ResampleFilter::Nearest,
        ResampleFilter::Linear,
        ResampleFilter::Cubic,
        ResampleFilter::Area,
        ResampleFilter::Lanczos,
        ResampleFilter::Gaussian,
    ] {
        let mut document = original.clone();
        document.crop(0, 0, 1, 1);
        document.apply_edit(EditOperation::Resize {
            size: (12, 8),
            options: ResizeOptions {
                ai: None,
                filter,
                linear_light: false,
                sharpen: false,
                dpi: None,
            },
        });
        document.apply_edit(EditOperation::Canvas {
            size: (14, 10),
            offset: (1, 1),
            inset: [0; 4],
            paint: CanvasPaint::solid([0; 4]),
        });
        let preview = document
            .render_view(DecodeRequest::preview((2, 2)), &|| false, None)
            .unwrap();
        assert_eq!(preview.view_dimensions(), (14, 10));
        assert!(preview.current_frame().width < 14);
        let histogram = preview.histogram(None, &|| false).unwrap();
        assert_eq!(histogram.pixels, 140);
        assert_eq!(histogram.visible, 96);
        assert!(histogram.channels.iter().all(|channel| channel[0] == 96));
    }
    fs::remove_file(source).unwrap();
}

#[test]
fn dpi_only_edit_is_undoable_and_persists_in_export() {
    let _com = Com::new();
    let source = path("source-dpi", "png");
    let output = path("changed-dpi", "png");
    let mut document = fixture(&source);
    let old = document.view_resolution();
    document.apply_edit(EditOperation::Resize {
        size: document.view_dimensions(),
        options: ResizeOptions {
            ai: None,
            filter: ResampleFilter::Cubic,
            linear_light: false,
            sharpen: false,
            dpi: Some((30_000, 15_000)),
        },
    });
    assert_eq!(document.view_resolution(), (300.0, 150.0));
    let histogram = document.histogram(Some((1, 1, 3, 3)), &|| false).unwrap();
    assert_eq!(histogram.pixels, 4);
    assert!(document.undo());
    assert_eq!(document.view_resolution(), old);
    assert!(document.redo());
    document.rotate_right();
    assert_eq!(document.view_resolution(), (150.0, 300.0));
    document.save_as(&output).unwrap();
    let reopened =
        ImageDocument::decode_request(&output, &|| false, None, &DecodeRequest::original(0))
            .unwrap();
    let (x, y) = reopened.view_resolution();
    assert!((x - 150.0).abs() < 0.1 && (y - 300.0).abs() < 0.1);
    fs::remove_file(source).unwrap();
    fs::remove_file(output).unwrap();
}

#[test]
fn original_decode_fails_instead_of_silently_reducing_resolution() {
    let _com = Com::new();
    let source = path("limit", "png");
    fixture(&source);
    let mut request = DecodeRequest::original(0);
    request.max_bytes = 4;
    assert!(ImageDocument::decode_request(&source, &|| false, None, &request).is_err());
    fs::remove_file(source).unwrap();
}

#[test]
fn externally_changed_sources_do_not_receive_old_edits() {
    let _com = Com::new();
    let source = path("changed", "png");
    fixture(&source);
    let document =
        ImageDocument::decode_request(&source, &|| false, None, &DecodeRequest::preview((2, 2)))
            .unwrap();
    fs::write(&source, b"changed").unwrap();
    assert!(
        document
            .render_view(DecodeRequest::original(0), &|| false, None)
            .is_err()
    );
    fs::remove_file(source).unwrap();
}

#[test]
fn tiff_pages_are_decoded_individually() {
    let _com = Com::new();
    let output = path("pages", "tif");
    let factory = ImageDocument::create_wic_factory().unwrap();
    let stream = unsafe { factory.CreateStream().unwrap() };
    let wide = wide_path(&output);
    unsafe {
        stream
            .InitializeFromFilename(PCWSTR(wide.as_ptr()), GENERIC_WRITE.0)
            .unwrap();
    }
    let encoder = unsafe {
        factory
            .CreateEncoder(&GUID_ContainerFormatTiff, std::ptr::null())
            .unwrap()
    };
    unsafe {
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .unwrap();
    }
    for (width, height, color) in [(2, 1, [0u8, 0, 255, 255]), (1, 3, [0, 255, 0, 255])] {
        let (mut frame, mut options) = (None, None);
        unsafe {
            encoder.CreateNewFrame(&mut frame, &mut options).unwrap();
        }
        let frame = frame.unwrap();
        let mut format = GUID_WICPixelFormat32bppPBGRA;
        unsafe {
            frame.Initialize(options.as_ref()).unwrap();
            frame.SetSize(width, height).unwrap();
            frame.SetPixelFormat(&mut format).unwrap();
        }
        let data = color.repeat(width as usize * height as usize);
        let bitmap = unsafe {
            factory
                .CreateBitmapFromMemory(
                    width,
                    height,
                    &GUID_WICPixelFormat32bppPBGRA,
                    width * 4,
                    &data,
                )
                .unwrap()
        };
        let bitmap: IWICBitmapSource = bitmap.cast().unwrap();
        let bitmap =
            convert_encoder_source(&factory, &bitmap, &GUID_WICPixelFormat32bppPBGRA, &format)
                .unwrap();
        unsafe {
            frame.WriteSource(&bitmap, std::ptr::null()).unwrap();
            frame.Commit().unwrap();
        }
    }
    unsafe {
        encoder.Commit().unwrap();
    }
    drop(encoder);
    drop(stream);
    let first =
        ImageDocument::decode_request(&output, &|| false, None, &DecodeRequest::original(0))
            .unwrap();
    let second = first
        .render_view(DecodeRequest::original(1), &|| false, None)
        .unwrap();
    assert_eq!(first.frame_count(), 2);
    assert_eq!(first.frames.len(), 1);
    assert_eq!(second.frames.len(), 1);
    assert_eq!(first.view_dimensions(), (2, 1));
    assert_eq!(second.view_dimensions(), (1, 3));
    assert_eq!(&second.current_frame().pixels[..4], &[0, 255, 0, 255]);
    fs::remove_file(output).unwrap();
}

#[test]
fn svg_region_rotation_and_crop_match_raster_geometry() {
    let _com = Com::new();
    let source = path("vector", "svg");
    fs::write(&source,r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="6"><rect width="4" height="6" fill="red"/><rect x="4" width="4" height="6" fill="blue"/></svg>"#).unwrap();
    let original =
        ImageDocument::decode_request(&source, &|| false, None, &DecodeRequest::original(0))
            .unwrap();
    let mut request = DecodeRequest::original(0);
    request.operations = vec![EditOperation::RotateRight, EditOperation::Crop(1, 2, 5, 7)];
    let edited = ImageDocument::decode_request(&source, &|| false, None, &request).unwrap();
    let expected = render_raster_view(
        original.current_frame(),
        original.original_size,
        &request,
        &|| false,
    )
    .unwrap();
    assert_eq!(edited.current_frame().pixels, expected.pixels);
    fs::remove_file(source).unwrap();
}

#[test]
fn streamed_jpeg_export_flattens_transparency_on_white() {
    let _com = Com::new();
    let source = path("transparent", "png");
    let output = path("white", "jpg");
    let frame = Frame {
        width: 8,
        height: 6,
        pixels: PixelBuffer::zeroed(8 * 6 * 4).unwrap(),
        delay_ms: 100,
    };
    let mut document = raster_document(
        &source,
        frame,
        (8, 6),
        1,
        0,
        "PNG",
        &DecodeRequest::original(0),
    );
    document.source = None;
    let png = ExportFormat {
        backend: ExportBackend::Wic(GUID_ContainerFormatPng),
        name: "PNG".into(),
        extensions: vec!["png".into()],
    };
    document.save_as_format(&source, &png).unwrap();
    let preview =
        ImageDocument::decode_request(&source, &|| false, None, &DecodeRequest::preview((2, 2)))
            .unwrap();
    let jpeg = ExportFormat {
        backend: ExportBackend::Wic(GUID_ContainerFormatJpeg),
        name: "JPEG".into(),
        extensions: vec!["jpg".into()],
    };
    preview.export_copy_as(&output, &jpeg).unwrap();
    let exported =
        ImageDocument::decode_request(&output, &|| false, None, &DecodeRequest::original(0))
            .unwrap();
    assert_eq!(exported.view_dimensions(), (8, 6));
    assert!(exported.current_frame().pixels.iter().all(|&v| v >= 250));
    fs::remove_file(source).unwrap();
    fs::remove_file(output).unwrap();
}

#[test]
fn jpeg_xl_lossless_alpha_and_edited_regions_match_png() {
    let _com = Com::new();
    let png = path("jxl-reference", "png");
    let jxl = path("jxl-source", "jxl");
    fs::write(&png, include_bytes!("fixtures/lossless-rgba.png")).unwrap();
    fs::write(&jxl, include_bytes!("fixtures/lossless-rgba.jxl")).unwrap();
    let original =
        ImageDocument::decode_request(&png, &|| false, None, &DecodeRequest::original(0)).unwrap();
    let decoded =
        ImageDocument::decode_request(&jxl, &|| false, None, &DecodeRequest::original(0)).unwrap();
    assert_eq!(decoded.original_size, (17, 9));
    assert_eq!(
        decoded.current_frame().pixels,
        original.current_frame().pixels
    );
    let prefetched =
        ImageDocument::decode_prefetch_cancellable(&jxl, (1920, 1080), &|| false, None)
            .expect("small JPEG XL can be prefetched")
            .unwrap();
    assert_eq!(prefetched.original_size, decoded.original_size);
    assert_eq!(
        prefetched.current_frame().pixels,
        decoded.current_frame().pixels
    );

    let mut bounded_prefetch = DecodeRequest::prefetch_preview((1920, 1080));
    bounded_prefetch.max_bytes = 1;
    assert!(ImageDocument::decode_request(&jxl, &|| false, None, &bounded_prefetch).is_err());

    let mut request = DecodeRequest::original(0);
    request.operations = vec![EditOperation::RotateRight, EditOperation::Crop(2, 3, 7, 14)];
    request.region = Some((1, 2, 4, 7));
    let region = ImageDocument::decode_request(&jxl, &|| false, None, &request).unwrap();
    let expected = render_raster_view(
        original.current_frame(),
        original.original_size,
        &request,
        &|| false,
    )
    .unwrap();
    assert_eq!(region.current_frame().pixels, expected.pixels);
    fs::remove_file(png).unwrap();
    fs::remove_file(jxl).unwrap();
}

#[test]
fn conversion_roundtrip() {
    let _com = Com::new();
    let source = path("conversion", "png");
    image::RgbaImage::from_fn(32, 32, |x, y| {
        image::Rgba([(x * 7) as u8, (y * 7) as u8, 120, 255])
    })
    .save(&source)
    .unwrap();
    let doc = ImageDocument::decode(&source).unwrap();
    let mut errors = vec![];
    let formats = ImageDocument::available_export_formats().unwrap();
    for format in &formats {
        assert!(format.supports_dimensions((32, 32)));
        if format.accepts_extension("heic") {
            assert!(!format.supports_dimensions((8, 6)));
        }
        if format.extension() == "ico" {
            assert!(!format.supports_dimensions((257, 128)));
        }

        let output = path("converted", format.extension());
        let result = doc
            .export_snapshot()
            .export_copy_as(&output, format)
            .and_then(|_| {
                ImageDocument::decode_request(&output, &|| false, None, &DecodeRequest::original(0))
            });
        match result {
            Ok(decoded) => {
                assert_eq!(decoded.view_dimensions(), (32, 32));
                for target in &formats {
                    if target.accepts_extension(format.extension()) {
                        continue;
                    }
                    let dest = path("pair", target.extension());
                    if let Err(e) = decoded.export_copy_as(&dest, target).and_then(|_| {
                        ImageDocument::decode_request(
                            &dest,
                            &|| false,
                            None,
                            &DecodeRequest::original(0),
                        )
                    }) {
                        errors.push(format!(
                            "{} -> {}: {}",
                            format.extension(),
                            target.extension(),
                            e
                        ));
                    }
                    let _ = fs::remove_file(dest);
                }
            }
            Err(e) => errors.push(format!("{}: {}", format.extension(), e)),
        }
        let _ = fs::remove_file(output);
    }
    let _ = fs::remove_file(source);
    assert!(errors.is_empty(), "{errors:?}");
}

fn animated_gif(frames: &[(u16, u16, u16, u16)]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut encoder = gif::Encoder::new(&mut data, 8, 6, &[0, 0, 0, 255, 0, 0]).unwrap();
    for &(left, top, width, height) in frames {
        let pixels = vec![1; usize::from(width) * usize::from(height)];
        let mut frame = gif::Frame::from_indexed_pixels(width, height, pixels, None);
        (frame.left, frame.top) = (left, top);
        frame.dispose = gif::DisposalMethod::Background;
        encoder.write_frame(&frame).unwrap();
    }
    drop(encoder);
    data
}

#[test]
fn incomplete_gif_keeps_the_frames_that_arrived() {
    let source = path("incomplete", "gif");
    let data = animated_gif(&[(0, 0, 8, 6); 3]);
    fs::write(&source, &data[..data.len() - 12]).unwrap();
    let document = ImageDocument::decode(&source).unwrap();
    assert_eq!(document.frame_count(), 2);
    assert_eq!(&document.current_frame().pixels[..4], &[0, 0, 255, 255]);
    fs::remove_file(source).unwrap();
}

#[test]
fn gif_frames_outside_the_canvas_are_cut() {
    let source = path("outside", "gif");
    fs::write(&source, animated_gif(&[(6, 4, 8, 6), (20, 20, 4, 4)])).unwrap();
    let document = ImageDocument::decode(&source).unwrap();
    assert_eq!(document.original_size, (8, 6));
    let pixels = &document.current_frame().pixels;
    assert_eq!(pixels[(8 * 6 - 1) * 4 + 2], 255);
    assert_eq!(pixels[3], 0);
    let last = ImageDocument::decode_request(&source, &|| false, None, &DecodeRequest::original(1))
        .unwrap();
    assert!(last.current_frame().pixels.iter().all(|value| *value == 0));
    fs::remove_file(source).unwrap();
}

#[test]
fn images_with_the_wrong_extension_open_by_their_content() {
    let _com = Com::new();
    let png = include_bytes!("fixtures/lossless-rgba.png");
    let jxl = include_bytes!("fixtures/lossless-rgba.jxl");
    let size = image::load_from_memory(png).unwrap();
    let gif = animated_gif(&[(0, 0, 8, 6); 2]);
    for (data, extension, size, frames) in [
        (&png[..], "gif", (size.width(), size.height()), 1),
        (&png[..], "jxl", (size.width(), size.height()), 1),
        (&png[..], "tga", (size.width(), size.height()), 1),
        (&jxl[..], "png", (size.width(), size.height()), 1),
        (&gif[..], "png", (8, 6), 2),
    ] {
        let source = path("renamed", extension);
        fs::write(&source, data).unwrap();
        let document =
            ImageDocument::decode(&source).unwrap_or_else(|error| panic!("{extension}: {error}"));
        assert_eq!(document.original_size, size, "{extension}");
        assert_eq!(document.frame_count(), frames, "{extension}");
        fs::remove_file(source).unwrap();
    }
}

#[test]
fn damaged_images_are_errors() {
    let _com = Com::new();
    let png = include_bytes!("fixtures/lossless-rgba.png");
    for extension in crate::formats::IMAGE_EXTENSIONS {
        for data in [&[][..], &[0][..], &[0xff; 64], &png[..20]] {
            let source = path("damaged", extension);
            fs::write(&source, data).unwrap();
            assert!(ImageDocument::decode(&source).is_err(), "{extension}");
            fs::remove_file(source).unwrap();
        }
    }
}

#[test]
fn circular_svg_is_an_error_instead_of_closing_the_program() {
    let source = path("circular", "svg");
    let pattern = r#"<pattern id="p" width="4" height="4" patternUnits="userSpaceOnUse"><circle r="2"/></pattern>"#;
    let drawing = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="8" height="6" fill="url(#p)">{pattern}<rect width="8" height="6"/></svg>"##
    );
    fs::write(&source, &drawing).unwrap();
    let error = ImageDocument::decode(&source).unwrap_err().to_string();
    assert!(error.contains("circulares"), "{error}");
    // The same drawing inside another one is left out.
    let inner = crate::base64::encode(drawing.as_bytes());
    fs::write(&source, format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="8" height="6"><image width="8" height="6" xlink:href="data:image/svg+xml;base64,{inner}"/></svg>"#)).unwrap();
    assert!(ImageDocument::decode(&source).is_ok());
    fs::remove_file(source).unwrap();
}

#[test]
fn svg_in_other_encodings_and_with_pictures_beside_it_opens() {
    let picture = path("beside", "png");
    image::RgbImage::from_pixel(2, 2, image::Rgb([255, 0, 0]))
        .save(&picture)
        .unwrap();
    let name = picture.file_name().unwrap().to_str().unwrap();
    let drawing = |link: &str| {
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="8" height="6"><title>Año</title><image width="8" height="6" preserveAspectRatio="none" xlink:href="{link}"/></svg>"#
        )
    };
    let utf16: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain(drawing(name).encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let western: Vec<u8> = drawing(name).chars().map(|value| value as u8).collect();
    let source = path("encoding", "svg");
    for data in [utf16, western] {
        fs::write(&source, data).unwrap();
        let document = ImageDocument::decode(&source).unwrap();
        assert_eq!(document.original_size, (8, 6));
        assert_eq!(&document.current_frame().pixels[..4], &[0, 0, 255, 255]);
    }
    // Only the files beside the drawing are read.
    fs::write(&source, drawing(picture.to_str().unwrap())).unwrap();
    let document = ImageDocument::decode(&source).unwrap();
    assert_eq!(document.current_frame().pixels[3], 0);
    fs::remove_file(source).unwrap();
    fs::remove_file(picture).unwrap();
}

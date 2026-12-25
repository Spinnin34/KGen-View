//! Every sample shows blue on its left half and red on its right half.
use super::*;
use std::io::Write;
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

const BLUE: [u8; 3] = [20, 60, 220];
const RED: [u8; 3] = [200, 40, 20];
const SIDE: (u32, u32) = (16, 12);

struct Sample(PathBuf);

impl Sample {
    fn new(extension: &str, data: &[u8]) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // Balanced by the end of the test thread.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let path = std::env::temp_dir().join(format!(
            "kgen-format-{}-{}.{extension}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&path, data).unwrap();
        Self(path)
    }

    fn open(&self) -> ImageResult<ImageDocument> {
        ImageDocument::decode_request(&self.0, &|| false, None, &DecodeRequest::original(0))
    }

    /// Color without premultiplying, at a fraction of the size.
    fn assert_colors(&self, size: (u32, u32), tolerance: u8) {
        let document = self
            .open()
            .unwrap_or_else(|error| panic!("{:?}: {error}", self.0));
        assert_eq!(document.view_dimensions(), size, "{:?}", self.0);
        for (x, expected) in [(size.0 / 4, BLUE), (size.0 * 3 / 4, RED)] {
            let [red, green, blue, alpha] = pixel(&document, x, size.1 / 2);
            assert_eq!(alpha, 255);
            for (found, wanted) in [red, green, blue].into_iter().zip(expected) {
                assert!(
                    found.abs_diff(wanted) <= tolerance,
                    "{:?}: {red},{green},{blue} instead of {expected:?}",
                    self.0
                );
            }
        }
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn pixel(document: &ImageDocument, x: u32, y: u32) -> [u8; 4] {
    let frame = document.current_frame();
    let at = (y * frame.width + x) as usize * 4;
    let [blue, green, red, alpha] = frame.pixels[at..at + 4].try_into().unwrap();
    [red, green, blue, alpha]
}

fn picture((width, height): (u32, u32)) -> image::RgbImage {
    image::RgbImage::from_fn(width, height, |x, _| {
        image::Rgb(if x < width / 2 { BLUE } else { RED })
    })
}

fn encoded(size: (u32, u32), format: image::ImageFormat) -> Vec<u8> {
    let mut data = std::io::Cursor::new(Vec::new());
    picture(size).write_to(&mut data, format).unwrap();
    data.into_inner()
}

/// A little-endian TIFF directory with fields that fit in their entries.
fn directory(fields: &[(u16, u16, u32)], next: u32) -> Vec<u8> {
    let mut data = (fields.len() as u16).to_le_bytes().to_vec();
    for (tag, kind, value) in fields {
        data.extend(tag.to_le_bytes());
        data.extend(kind.to_le_bytes());
        data.extend(1u32.to_le_bytes());
        data.extend(value.to_le_bytes());
    }
    data.extend(next.to_le_bytes());
    data
}

/// A camera file with a thumbnail, the full picture and lossless sensor data.
fn raw_tiff(signature: &[u8; 4], size: (u32, u32), orientation: u32) -> Vec<u8> {
    let small = encoded((32, 24), image::ImageFormat::Jpeg);
    let full = encoded(size, image::ImageFormat::Jpeg);
    let mut sensor = vec![
        0xff, 0xd8, 0xff, 0xc3, 0, 11, 14, 0xff, 0xff, 0xff, 0xff, 1, 0, 0, 0,
    ];
    sensor.resize(64, 0);
    let second = 8 + 2 + 5 * 12 + 4;
    let third = second + 2 + 3 * 12 + 4;
    let pixels = third + 2 + 5 * 12 + 4;
    let (small_at, full_at) = (pixels, pixels + small.len() as u32);
    let sensor_at = full_at + full.len() as u32;
    let mut data = signature.to_vec();
    data.extend(8u32.to_le_bytes());
    data.extend(directory(
        &[
            (0x0100, 4, size.0),
            (0x0101, 4, size.1),
            (0x0112, 3, orientation),
            (0x014a, 4, third),
            (0x0201, 4, small_at),
        ],
        second,
    ));
    data.extend(directory(
        &[
            (0x0103, 3, 6),
            (0x0201, 4, full_at),
            (0x0202, 4, full.len() as u32),
        ],
        0,
    ));
    data.extend(directory(
        &[
            (0x0100, 4, size.0),
            (0x0101, 4, size.1),
            (0x0103, 3, 7),
            (0x0111, 4, sensor_at),
            (0x0117, 4, sensor.len() as u32),
        ],
        0,
    ));
    for part in [small, full, sensor] {
        data.extend(part);
    }
    data
}

#[test]
fn camera_files_open_with_their_full_size_jpeg() {
    for extension in crate::formats::RAW_EXTENSIONS {
        assert!(crate::formats::IMAGE_EXTENSIONS.contains(extension));
    }
    let tiff = raw_tiff(b"II*\0", (640, 480), 1);
    Sample::new("nef", &tiff).assert_colors((640, 480), 12);
    let olympus = raw_tiff(b"IIRO", (640, 480), 1);
    Sample::new("ORF", &olympus).assert_colors((640, 480), 12);

    let jpeg = encoded((1200, 800), image::ImageFormat::Jpeg);
    let mut fuji = b"FUJIFILMCCD-RAW ".to_vec();
    fuji.resize(84, 0);
    fuji.extend(100u32.to_be_bytes());
    fuji.extend((jpeg.len() as u32).to_be_bytes());
    fuji.resize(100, 0);
    fuji.extend(&jpeg);
    fuji.extend([0; 500]);
    Sample::new("raf", &fuji).assert_colors((1200, 800), 12);

    let mut unknown = b"FOVb".to_vec();
    unknown.resize(3000, 7);
    unknown.extend(encoded((32, 24), image::ImageFormat::Jpeg));
    unknown.extend(&jpeg);
    Sample::new("x3f", &unknown).assert_colors((1200, 800), 12);
}

#[test]
fn canon_index_locates_the_picture_and_its_position() {
    let jpeg = encoded((1200, 800), image::ImageFormat::Jpeg);
    let boxed = |name: &[u8], content: &[u8]| {
        [&(content.len() as u32 + 8).to_be_bytes(), name, content].concat()
    };
    let start = boxed(b"ftyp", b"crx \0\0\0\x01");
    let build = |at: u64| {
        let mut tiff = b"II*\0\x08\0\0\0".to_vec();
        tiff.extend(directory(&[(0x0112, 3, 6)], 0));
        let sizes = [
            &[0; 4][..],
            &(jpeg.len() as u32).to_be_bytes(),
            &[0, 0, 0, 1],
        ]
        .concat();
        let places = [&[0, 0, 0, 0, 0, 0, 0, 1][..], &at.to_be_bytes()].concat();
        let index = [
            boxed(b"CMT1", &tiff),
            boxed(b"stsz", &sizes),
            boxed(b"co64", &places),
        ];
        [start.clone(), boxed(b"moov", &index.concat())].concat()
    };
    let at = build(0).len() as u64 + 8;
    let file = [build(at), boxed(b"mdat", &jpeg)].concat();
    let document = Sample::new("cr3", &file).open().unwrap();
    assert_eq!(document.view_dimensions(), (800, 1200));
}

#[test]
fn camera_files_are_turned_like_the_camera_and_never_changed() {
    let data = raw_tiff(b"II*\0", (640, 480), 6);
    let sample = Sample::new("cr2", &data);
    let mut document = sample.open().unwrap();
    assert_eq!(document.view_dimensions(), (480, 640));
    // A quarter turn to the right leaves the left half on top.
    assert!(pixel(&document, 240, 100)[2] > 180);
    assert!(pixel(&document, 240, 540)[0] > 160);

    let output = sample.0.with_extension("bmp");
    document.rotate_left();
    document.save_as(&output).unwrap();
    let saved = ImageDocument::decode(&output).unwrap();
    assert_eq!(saved.view_dimensions(), (640, 480));
    fs::remove_file(output).unwrap();
    assert!(document.save_as(&sample.0).is_err());

    let tags = crate::platform::tags::Tags {
        stars: 4,
        keywords: vec!["playa".into()],
    };
    crate::platform::tags::write(&sample.0, &tags).unwrap();
    assert_eq!(crate::platform::tags::read(&sample.0), tags);
    let companion = crate::platform::tags::sidecar(&sample.0);
    assert!(companion.is_file());
    fs::remove_file(companion).unwrap();
    assert_eq!(fs::read(&sample.0).unwrap(), data);
}

#[test]
fn damaged_camera_files_are_errors() {
    let data = raw_tiff(b"II*\0", (640, 480), 1);
    for length in [0, 7, 9, 60, 150, 300] {
        assert!(Sample::new("arw", &data[..length]).open().is_err());
    }
    // A directory that points to itself.
    let mut endless = b"II*\0\x08\0\0\0".to_vec();
    endless.extend(directory(&[(0x014a, 4, 8), (0x8769, 4, 8)], 8));
    assert!(Sample::new("dng", &endless).open().is_err());
}

struct Photoshop {
    large: bool,
    packed: bool,
    depth: u16,
    mode: u16,
    transparent: bool,
    without_picture: bool,
}

const PLAIN: Photoshop = Photoshop {
    large: false,
    packed: false,
    depth: 8,
    mode: 3,
    transparent: false,
    without_picture: false,
};

impl Photoshop {
    fn build(&self, planes: &[[u8; 2]]) -> Vec<u8> {
        let length = |value: u64| {
            if self.large {
                value.to_be_bytes().to_vec()
            } else {
                (value as u32).to_be_bytes().to_vec()
            }
        };
        let mut data = b"8BPS".to_vec();
        data.extend((1 + u16::from(self.large)).to_be_bytes());
        data.extend([0; 6]);
        data.extend((planes.len() as u16).to_be_bytes());
        data.extend(SIDE.1.to_be_bytes());
        data.extend(SIDE.0.to_be_bytes());
        data.extend(self.depth.to_be_bytes());
        data.extend(self.mode.to_be_bytes());
        data.extend(0u32.to_be_bytes());
        let mut resources = b"8BIM\x04\x21\0\0".to_vec();
        resources.extend(6u32.to_be_bytes());
        resources.extend([0, 0, 0, 1, u8::from(!self.without_picture), 0]);
        data.extend((resources.len() as u32).to_be_bytes());
        data.extend(resources);
        let mut layers = length(2);
        layers.extend((if self.transparent { -1i16 } else { 1 }).to_be_bytes());
        data.extend(length(layers.len() as u64));
        data.extend(layers);
        data.extend(u16::from(self.packed).to_be_bytes());
        let rows = planes.len() * SIDE.1 as usize;
        if self.packed {
            for _ in 0..rows {
                if self.large {
                    data.extend(4u32.to_be_bytes());
                } else {
                    data.extend(4u16.to_be_bytes());
                }
            }
        }
        for [left, right] in planes {
            for _ in 0..SIDE.1 {
                if self.packed {
                    data.extend([249, *left, 249, *right]);
                } else {
                    for value in [left, right] {
                        for _ in 0..8 {
                            data.extend(vec![*value; usize::from(self.depth / 8)]);
                        }
                    }
                }
            }
        }
        data
    }
}

fn channels() -> [[u8; 2]; 3] {
    std::array::from_fn(|channel| [BLUE[channel], RED[channel]])
}

#[test]
fn photoshop_documents_show_their_finished_picture() {
    for (large, packed, depth) in [
        (false, false, 8),
        (false, true, 8),
        (true, true, 8),
        (true, false, 16),
    ] {
        let data = Photoshop {
            large,
            packed,
            depth,
            ..PLAIN
        }
        .build(&channels());
        Sample::new(if large { "psb" } else { "psd" }, &data).assert_colors(SIDE, 1);
        assert!(Sample::new("psd", &data[..data.len() - 5]).open().is_err());
        assert!(Sample::new("psd", &data[..40]).open().is_err());
    }
    // Inks are stored inverted: no black, and the complement of each color.
    let [red, green, blue] = channels();
    let inks = Photoshop { mode: 4, ..PLAIN }.build(&[red, green, blue, [255, 255]]);
    Sample::new("psd", &inks).assert_colors(SIDE, 1);

    let mut planes = channels().to_vec();
    planes.push([255, 0]);
    let document = Sample::new(
        "psd",
        &Photoshop {
            transparent: true,
            ..PLAIN
        }
        .build(&planes),
    )
    .open()
    .unwrap();
    assert_eq!(pixel(&document, 2, 2), [20, 60, 220, 255]);
    assert_eq!(pixel(&document, 14, 2), [0; 4]);
    // The same channel is a saved selection when nothing is transparent.
    Sample::new("psd", &PLAIN.build(&planes)).assert_colors(SIDE, 1);

    let empty = Photoshop {
        without_picture: true,
        ..PLAIN
    }
    .build(&channels());
    let error = Sample::new("psd", &empty).open().unwrap_err();
    assert!(error.0.contains("Maximizar compatibilidad"));
}

#[test]
fn added_library_formats_keep_their_colors() {
    for (extension, data, size) in [
        ("jp2", &include_bytes!("fixtures/two-colors.jp2")[..], SIDE),
        ("jpx", include_bytes!("fixtures/two-colors.jp2"), SIDE),
        ("j2k", include_bytes!("fixtures/two-colors.j2k"), SIDE),
        ("pcx", include_bytes!("fixtures/two-colors.pcx"), SIDE),
        ("sgi", include_bytes!("fixtures/two-colors.sgi"), SIDE),
        ("rgb", include_bytes!("fixtures/two-colors.sgi"), SIDE),
    ] {
        Sample::new(extension, data).assert_colors(size, 2);
        assert!(Sample::new(extension, &data[..20]).open().is_err());
    }
    let icon = Sample::new("icns", include_bytes!("fixtures/two-colors.icns"));
    let size = icon.open().unwrap().view_dimensions();
    assert!(size.0 >= 128);
    icon.assert_colors(size, 2);

    let pixmap = format!(
        "/* XPM */\nstatic char *a[] = {{\n\"16 12 2 1\",\n\"b c #143CDC\",\n\"r c #C82814\",\n{}}};\n",
        "\"bbbbbbbbrrrrrrrr\",\n".repeat(12)
    );
    Sample::new("xpm", pixmap.as_bytes()).assert_colors(SIDE, 1);
    let windows_lines = pixmap.replace('\n', "\r\n");
    Sample::new("xpm", windows_lines.as_bytes()).assert_colors(SIDE, 1);

    let bits = b"#define a_width 8\r\n#define a_height 1\r\nstatic char a_bits[] = { 0x0f };\n";
    for (extension, data) in [("xbm", &bits[..]), ("wbmp", &[0, 0, 8, 1, 0x0f])] {
        let document = Sample::new(extension, data).open().unwrap();
        assert_eq!(document.view_dimensions(), (8, 1), "{extension}");
        assert_eq!(pixel(&document, 0, 0)[0], 0, "{extension}");
        assert_eq!(pixel(&document, 7, 0)[0], 255, "{extension}");
    }
}

#[test]
fn textures_open_without_a_windows_codec() {
    // One BC7 block of a single color, which old codecs do not read.
    let mut data = b"DDS ".to_vec();
    let mut header = [0u32; 31];
    header[0] = 124;
    header[1] = 0x0008_1007;
    header[2] = 4;
    header[3] = 4;
    header[4] = 16;
    header[18] = 32;
    header[19] = 4;
    header[20] = u32::from_le_bytes(*b"DX10");
    header[26] = 0x1000;
    header[..]
        .iter()
        .for_each(|value| data.extend(value.to_le_bytes()));
    for value in [98u32, 3, 0, 1, 0] {
        data.extend(value.to_le_bytes());
    }
    // Mode 5: seven bits for each color and eight for the transparency.
    let mut block = 1u128 << 5;
    let mut at = 8;
    for (value, bits) in [(100u128, 7), (100, 7), (30, 7), (30, 7), (10, 7), (10, 7)] {
        block |= value << at;
        at += bits;
    }
    block |= 0xffffu128 << at;
    data.extend(block.to_le_bytes());
    let document = Sample::new("dds", &data).open().unwrap();
    assert_eq!(document.view_dimensions(), (4, 4));
    let [red, green, blue, alpha] = pixel(&document, 1, 1);
    assert_eq!(alpha, 255);
    assert!(red.abs_diff(201) < 3 && green.abs_diff(60) < 3 && blue.abs_diff(20) < 3);
}

#[test]
fn layered_drawings_show_their_merged_picture() {
    let archive = |name: &str| {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("mimetype", options).unwrap();
        writer.write_all(b"image/openraster").unwrap();
        writer.start_file(name, options).unwrap();
        writer
            .write_all(&encoded(SIDE, image::ImageFormat::Png))
            .unwrap();
        writer.finish().unwrap().into_inner()
    };
    for extension in ["kra", "ora"] {
        Sample::new(extension, &archive("mergedimage.png")).assert_colors(SIDE, 0);
        assert!(
            Sample::new(extension, &archive("other.png"))
                .open()
                .is_err()
        );
    }
}

#[test]
fn cursors_open_like_icons() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(picture((32, 32)))
        .into_rgba8()
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let png = png.into_inner();
    // The pointer sits at 300, which is not a valid number of colors.
    let mut data = vec![0, 0, 2, 0, 1, 0, 32, 32, 0, 0, 44, 1, 44, 1];
    data.extend((png.len() as u32).to_le_bytes());
    data.extend(22u32.to_le_bytes());
    data.extend(png);
    let sample = Sample::new("cur", &data);
    sample.assert_colors((32, 32), 0);
    assert!(Sample::new("cur", &data[..5]).open().is_err());
}

#[test]
fn drawings_only_for_gdi_plus_are_not_shown_empty() {
    let mut data = vec![0; 160];
    data[0] = 1;
    data[4] = 108;
    data[40..44].copy_from_slice(b" EMF");
    data[108] = 70;
    data[120..124].copy_from_slice(b"EMF+");
    data[124..126].copy_from_slice(&[1, 0x40]);
    let error = Sample::new("emf", &data).open().unwrap_err();
    assert!(error.0.contains("GDI+"));
}

#[test]
fn windows_drawings_fill_the_picture() {
    // A placeable WMF of 100 by 50 units with two filled rectangles.
    let mut words: Vec<u16> = Vec::new();
    let record = |words: &mut Vec<u16>, function: u16, values: &[u16]| {
        words.extend([values.len() as u16 + 3, 0, function]);
        words.extend(values);
    };
    record(&mut words, 0x020b, &[0, 0]);
    record(&mut words, 0x020c, &[50, 100]);
    let color = |[red, green, blue]: [u8; 3]| [u16::from_le_bytes([red, green]), u16::from(blue)];
    for (index, (rgb, left, right)) in [(BLUE, 0, 50), (RED, 50, 100)].into_iter().enumerate() {
        let [low, high] = color(rgb);
        record(&mut words, 0x02fc, &[0, low, high, 0]);
        record(&mut words, 0x012d, &[index as u16]);
        // PATCOPY, height, width, top, left.
        record(
            &mut words,
            0x061d,
            &[0x0021, 0x00f0, 50, right - left, 0, left],
        );
    }
    record(&mut words, 0, &[]);
    let total = words.len() as u32 + 9;
    let mut data = 0x9ac6_cdd7u32.to_le_bytes().to_vec();
    for value in [0u16, 0, 0, 100, 50, 96, 0, 0] {
        data.extend(value.to_le_bytes());
    }
    let checksum = data
        .as_chunks::<2>()
        .0
        .iter()
        .fold(0, |sum, word| sum ^ u16::from_le_bytes(*word));
    data.extend(checksum.to_le_bytes());
    for value in [
        1u16,
        9,
        0x0300,
        total as u16,
        (total >> 16) as u16,
        2,
        9,
        0,
        0,
    ] {
        data.extend(value.to_le_bytes());
    }
    for word in words {
        data.extend(word.to_le_bytes());
    }
    let sample = Sample::new("wmf", &data);
    let size = sample.open().unwrap().view_dimensions();
    assert_eq!(size.0, 1024);
    assert!(size.1.abs_diff(512) <= 24, "{size:?}");
    sample.assert_colors(size, 0);
    assert!(Sample::new("wmf", &data[..30]).open().is_err());
    assert!(Sample::new("emf", &[0; 200]).open().is_err());
}

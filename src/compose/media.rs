//! Pictures and drawings of the document: they are cropped, turned and filtered for the place they
//! take, and never weigh more than what a printer can show.
use std::{collections::HashMap, io::Cursor, path::PathBuf, rc::Rc, sync::Arc};

use image::{DynamicImage, RgbaImage, codecs::jpeg::JpegEncoder, imageops};
use krilla::{Data, image::Image};
use resvg::usvg;
use serde_json::Value;

use super::{
    Color, Composer,
    draw::{Item, Kind, NodeId},
    fonts,
    json::Fields,
};
use crate::imaging::{DecodeRequest, ExifBlock, ImageDocument};

/// Limit for the files that a document may include.
const MAX_FILE: u64 = 200 * 1024 * 1024;

/// How the raster pictures are written.
#[derive(Clone, Copy)]
pub(super) struct Quality {
    pub dpi: f32,
    pub jpeg: u8,
}

impl Default for Quality {
    fn default() -> Self {
        Self {
            dpi: 300.0,
            jpeg: 90,
        }
    }
}

#[derive(Default)]
pub(super) struct Cache {
    pub quality: Quality,
    pictures: HashMap<String, Picture>,
    /// Pictures already treated for their place. The passes of a document ask for them again.
    treated: HashMap<String, Image>,
    pixels: HashMap<String, Rc<RgbaImage>>,
    svg: Option<Arc<usvg::fontdb::Database>>,
}

#[derive(Clone)]
pub(super) struct Picture {
    pub width: f32,
    pub height: f32,
    kind: PictureKind,
}

#[derive(Clone)]
enum PictureKind {
    Raster {
        image: Image,
        source: Rc<Source>,
        lossless: bool,
    },
    Drawing(Rc<usvg::Tree>),
}

/// Where the pixels come from when they have to be changed.
enum Source {
    File(PathBuf),
    Bytes(Vec<u8>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fit {
    /// Fills the box and crops what is left over.
    Cover,
    /// Shows it whole.
    Contain,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Filter {
    None,
    Mono,
    Sepia,
    /// From the shadows to the lights.
    Duotone(Color, Color),
}

/// What changes in a picture before it is placed.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Treatment {
    pub fit: Fit,
    /// The part that is never cropped, from 0 to 1.
    pub focus: (f32, f32),
    /// Left, top, right and bottom that are removed, from 0 to 1.
    crop: [f32; 4],
    filter: Filter,
    quarters: u8,
    mirror: bool,
}

impl Default for Treatment {
    fn default() -> Self {
        Self {
            fit: Fit::Cover,
            focus: (0.5, 0.5),
            crop: [0.0; 4],
            filter: Filter::None,
            quarters: 0,
            mirror: false,
        }
    }
}

const PLACES: [(&str, (f32, f32)); 9] = [
    ("center", (0.5, 0.5)),
    ("top", (0.5, 0.0)),
    ("bottom", (0.5, 1.0)),
    ("left", (0.0, 0.5)),
    ("right", (1.0, 0.5)),
    ("top-left", (0.0, 0.0)),
    ("top-right", (1.0, 0.0)),
    ("bottom-left", (0.0, 1.0)),
    ("bottom-right", (1.0, 1.0)),
];

fn fractions<const N: usize>(value: &Value, path: &str) -> Result<[f32; N], String> {
    value
        .as_array()
        .filter(|list| list.len() == N)
        .and_then(|list| {
            list.iter()
                .map(|value| value.as_f64().map(|value| value as f32))
                .map(|value| value.filter(|value| (0.0..=1.0).contains(value)))
                .collect::<Option<Vec<_>>>()
        })
        .and_then(|list| list.try_into().ok())
        .ok_or_else(|| format!("{path} must be {N} numbers from 0 to 1."))
}

impl Treatment {
    pub fn read(fields: &mut Fields<'_>, dark: Color, light: Color) -> Result<Self, String> {
        let mut treatment = Self {
            fit: fields
                .choice("fit", &[("cover", Fit::Cover), ("contain", Fit::Contain)])?
                .unwrap_or(Fit::Cover),
            ..Self::default()
        };
        let path = fields.at("focus");
        match fields.take("focus") {
            None => {}
            Some(Value::String(name)) => {
                treatment.focus = PLACES
                    .iter()
                    .find(|(known, _)| known.eq_ignore_ascii_case(name))
                    .map(|(_, place)| *place)
                    .ok_or_else(|| {
                        let names = PLACES.map(|(name, _)| name).join(", ");
                        format!("{path} must be one of {names}, or [x, y] from 0 to 1.")
                    })?;
            }
            Some(value) => {
                let [x, y] = fractions(value, &path)?;
                treatment.focus = (x, y);
            }
        }
        let path = fields.at("crop");
        if let Some(value) = fields.take("crop") {
            treatment.crop = fractions(value, &path)?;
            let [left, top, right, bottom] = treatment.crop;
            if left + right > 0.95 || top + bottom > 0.95 {
                return Err(format!("{path} removes the whole picture."));
            }
        }
        let path = fields.at("filter");
        match fields.take("filter") {
            None => {}
            Some(Value::String(name)) => {
                treatment.filter = match name.as_str() {
                    "none" => Filter::None,
                    "mono" => Filter::Mono,
                    "sepia" => Filter::Sepia,
                    "duotone" => Filter::Duotone(dark, light),
                    _ => {
                        return Err(format!(
                            "{path} must be none, mono, sepia, duotone or [dark color, light color]."
                        ));
                    }
                };
            }
            Some(value) => {
                let color = |index: usize| {
                    value
                        .get(index)
                        .and_then(Value::as_str)
                        .and_then(Color::parse)
                };
                let (Some(dark), Some(light)) = (color(0), color(1)) else {
                    return Err(format!(
                        "{path} must be a name or [dark color, light color]."
                    ));
                };
                treatment.filter = Filter::Duotone(dark, light);
            }
        }
        if let Some(turn) = fields.number("rotate", 0.0..=270.0)? {
            if turn % 90.0 != 0.0 {
                return Err(format!(
                    "{} must be 0, 90, 180 or 270.",
                    fields.at("rotate")
                ));
            }
            treatment.quarters = (turn / 90.0) as u8;
        }
        treatment.mirror = fields.flag("flip")?.unwrap_or(false);
        Ok(treatment)
    }

    fn changes_pixels(&self) -> bool {
        self.crop != [0.0; 4] || self.filter != Filter::None || self.quarters != 0 || self.mirror
    }
}

impl Picture {
    pub fn is_raster(&self) -> bool {
        matches!(self.kind, PictureKind::Raster { .. })
    }

    /// The size it has after its treatment.
    pub fn size(&self, treatment: &Treatment) -> (f32, f32) {
        if !self.is_raster() {
            return (self.width, self.height);
        }
        let (width, height) = if treatment.quarters % 2 == 1 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        };
        let [left, top, right, bottom] = treatment.crop;
        (
            (width * (1.0 - left - right)).max(1.0),
            (height * (1.0 - top - bottom)).max(1.0),
        )
    }

    /// Without changes and centered.
    pub fn item(
        &self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        node: Option<NodeId>,
    ) -> Item {
        let kind = match &self.kind {
            PictureKind::Raster { image, .. } => Kind::Image {
                width,
                height,
                radius: [radius; 4],
                frame: frame(
                    (self.width, self.height),
                    (width, height),
                    Fit::Cover,
                    (0.5, 0.5),
                ),
                image: image.clone(),
            },
            PictureKind::Drawing(tree) => Kind::Svg {
                width,
                height,
                tree: tree.clone(),
            },
        };
        Item::new(x, y, node, kind)
    }
}

/// Where a picture goes so it fills a box or fits inside it.
fn frame(size: (f32, f32), room: (f32, f32), fit: Fit, focus: (f32, f32)) -> [f32; 4] {
    let (across, down) = (room.0 / size.0, room.1 / size.1);
    let scale = match fit {
        Fit::Cover => across.max(down),
        Fit::Contain => across.min(down),
    };
    let (width, height) = (size.0 * scale, size.1 * scale);
    let focus = if fit == Fit::Contain {
        (0.5, 0.5)
    } else {
        focus
    };
    [
        (room.0 - width) * focus.0,
        (room.1 - height) * focus.1,
        width,
        height,
    ]
}

impl Composer {
    /// `source` is a path or the content in Base64.
    pub fn picture(&mut self, source: &str) -> Result<Picture, String> {
        if let Some(picture) = self.media.pictures.get(source) {
            return Ok(picture.clone());
        }
        let picture = if source.starts_with("data:") {
            let data =
                crate::base64::decode(source).ok_or("An image in 'data:' is not valid Base64.")?;
            if source.starts_with("data:image/svg") {
                self.drawing(&data)?
            } else {
                raster(data, None)?
            }
        } else if source.contains("://") {
            return Err(format!(
                "'{source}' is an address: images must be files of this computer. Download it first."
            ));
        } else {
            let path = self.base.join(source);
            let size = std::fs::metadata(&path)
                .map_err(|error| format!("Could not open the image {}: {error}", path.display()))?
                .len();
            if size > MAX_FILE {
                return Err(format!("The image {} is too large.", path.display()));
            }
            let data = std::fs::read(&path)
                .map_err(|error| format!("Could not read the image {}: {error}", path.display()))?;
            let extension = path
                .extension()
                .and_then(|extension| extension.to_str())
                .unwrap_or_default();
            if extension.eq_ignore_ascii_case("svg") {
                self.drawing(&data)?
            } else {
                raster(data, Some(path))?
            }
        };
        self.media
            .pictures
            .insert(source.to_owned(), picture.clone());
        Ok(picture)
    }

    /// Places a picture in a box with its treatment.
    pub fn placed(
        &mut self,
        source: &str,
        treatment: &Treatment,
        [x, y, width, height]: [f32; 4],
        radius: [f32; 4],
        node: Option<NodeId>,
    ) -> Result<Item, String> {
        let picture = self.picture(source)?;
        let size = picture.size(treatment);
        let (image, origin, lossless) = match &picture.kind {
            PictureKind::Drawing(tree) => {
                let [left, top, across, down] =
                    frame(size, (width, height), Fit::Contain, treatment.focus);
                return Ok(Item::new(
                    x + left,
                    y + top,
                    node,
                    Kind::Svg {
                        width: across,
                        height: down,
                        tree: tree.clone(),
                    },
                ));
            }
            PictureKind::Raster {
                image,
                source,
                lossless,
            } => (image, source.clone(), *lossless),
        };
        let place = frame(size, (width, height), treatment.fit, treatment.focus);
        let quality = self.media.quality;
        let dpi = size.0 / place[2].max(0.1) * 72.0;
        // A little more resolution than needed is not worth another compression.
        let shrinks = dpi > quality.dpi * 1.3;
        let image = if treatment.changes_pixels() || shrinks {
            let target = if shrinks {
                (size.0 * quality.dpi / dpi).round().max(1.0) as u32
            } else {
                size.0.round() as u32
            };
            let key = format!(
                "{source}\n{target} {:?} {:?} {} {}",
                treatment.crop, treatment.filter, treatment.quarters, treatment.mirror
            );
            if let Some(image) = self.media.treated.get(&key) {
                image.clone()
            } else {
                let pixels = if let Some(pixels) = self.media.pixels.get(source) {
                    pixels.clone()
                } else {
                    let pixels = Rc::new(decode(&origin)?);
                    // Only the last ones stay: a photo in memory is large.
                    if self.media.pixels.len() >= 3 {
                        self.media.pixels.clear();
                    }
                    self.media.pixels.insert(source.to_owned(), pixels.clone());
                    pixels
                };
                let image = treat(&pixels, treatment, target, quality.jpeg, lossless)?;
                self.media.treated.insert(key, image.clone());
                image
            }
        } else {
            image.clone()
        };
        Ok(Item::new(
            x,
            y,
            node,
            Kind::Image {
                width,
                height,
                radius,
                frame: place,
                image,
            },
        ))
    }

    pub fn drawing(&mut self, data: &[u8]) -> Result<Picture, String> {
        let database = self
            .media
            .svg
            .get_or_insert_with(|| {
                let mut database = fonts::database();
                database.set_sans_serif_family("Segoe UI");
                database.set_serif_family("Cambria");
                database.set_monospace_family("Consolas");
                Arc::new(database)
            })
            .clone();
        let options = usvg::Options {
            fontdb: database,
            font_family: "Segoe UI".into(),
            // Drawings are data: they cannot read other files.
            image_href_resolver: usvg::ImageHrefResolver {
                resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
                resolve_string: Box::new(|_, _| None),
            },
            ..usvg::Options::default()
        };
        let tree = usvg::Tree::from_data(data, &options)
            .map_err(|error| format!("The SVG drawing is not valid: {error}"))?;
        Ok(Picture {
            width: tree.size().width(),
            height: tree.size().height(),
            kind: PictureKind::Drawing(Rc::new(tree)),
        })
    }
}

fn raster(data: Vec<u8>, path: Option<PathBuf>) -> Result<Picture, String> {
    let upright = path
        .as_deref()
        .and_then(ExifBlock::read)
        .and_then(|block| block.orientation())
        .is_none_or(|orientation| orientation <= 1);
    let lossless = data.starts_with(b"\x89PNG") || data.starts_with(b"GIF8");
    let mut image = None;
    if upright {
        let bytes = Data::from(data.clone());
        image = if data.starts_with(b"\x89PNG") {
            Image::from_png(bytes, false).ok()
        } else if data.starts_with(&[0xff, 0xd8]) {
            Image::from_jpeg(bytes, false).ok()
        } else if data.starts_with(b"RIFF") {
            Image::from_webp(bytes, false).ok()
        } else {
            None
        };
    }
    let source = Rc::new(match path {
        Some(path) => Source::File(path),
        None => Source::Bytes(data),
    });
    // Any other format goes through the decoders of the viewer, which also turn the photo.
    let image = match image {
        Some(image) => image,
        None => {
            let pixels = decode(&source)?;
            let (width, height) = pixels.dimensions();
            encode(pixels, width, height, 92, lossless)?
        }
    };
    let (width, height) = image.size();
    Ok(Picture {
        width: width.max(1) as f32,
        height: height.max(1) as f32,
        kind: PictureKind::Raster {
            image,
            source,
            lossless,
        },
    })
}

fn decode(source: &Source) -> Result<RgbaImage, String> {
    let path = match source {
        Source::Bytes(data) => {
            return image::load_from_memory(data)
                .map(DynamicImage::into_rgba8)
                .map_err(|_| "An image in 'data:' must be PNG, JPEG, WebP or SVG.".into());
        }
        Source::File(path) => path,
    };
    let document =
        ImageDocument::decode_request(path, &|| false, None, &DecodeRequest::original(0))
            .map_err(|error| format!("Could not decode {}: {}", path.display(), error.0))?;
    let frame = document.current_frame();
    let mut pixels = frame.pixels.to_vec();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        let alpha = u32::from(pixel[3]);
        if alpha > 0 && alpha < 255 {
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 / alpha).min(255) as u8;
            }
        }
    }
    RgbaImage::from_raw(frame.width, frame.height, pixels)
        .ok_or_else(|| format!("Could not decode {}.", path.display()))
}

fn encode(
    pixels: RgbaImage,
    width: u32,
    height: u32,
    quality: u8,
    lossless: bool,
) -> Result<Image, String> {
    let opaque = pixels.pixels().all(|pixel| pixel[3] == 255);
    if lossless || !opaque {
        return Ok(Image::from_rgba8(pixels.into_raw(), width, height));
    }
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(pixels)
        .into_rgb8()
        .write_with_encoder(JpegEncoder::new_with_quality(&mut bytes, quality))
        .map_err(|error| format!("Could not compress an image: {error}"))?;
    Image::from_jpeg(Data::from(bytes.into_inner()), true)
        .map_err(|error| format!("Could not include an image: {error}"))
}

/// Turns, crops, resizes and colors, in this order.
fn treat(
    source: &RgbaImage,
    treatment: &Treatment,
    target: u32,
    quality: u8,
    lossless: bool,
) -> Result<Image, String> {
    let mut pixels = match treatment.quarters {
        1 => imageops::rotate90(source),
        2 => imageops::rotate180(source),
        3 => imageops::rotate270(source),
        _ => source.clone(),
    };
    if treatment.mirror {
        imageops::flip_horizontal_in_place(&mut pixels);
    }
    let (width, height) = pixels.dimensions();
    let [left, top, right, bottom] = treatment.crop;
    if treatment.crop != [0.0; 4] {
        // The pixels that are cropped do not travel hidden in the file.
        let x = (width as f32 * left) as u32;
        let y = (height as f32 * top) as u32;
        let across = ((width as f32 * (1.0 - left - right)).round() as u32).clamp(1, width - x);
        let down = ((height as f32 * (1.0 - top - bottom)).round() as u32).clamp(1, height - y);
        pixels = imageops::crop_imm(&pixels, x, y, across, down).to_image();
    }
    let (width, height) = pixels.dimensions();
    if target < width {
        let down = (u64::from(height) * u64::from(target) / u64::from(width)).max(1) as u32;
        pixels = imageops::resize(&pixels, target, down, imageops::FilterType::Lanczos3);
    }
    if treatment.filter != Filter::None {
        for pixel in pixels.pixels_mut() {
            let [red, green, blue, alpha] = pixel.0;
            let light =
                (f32::from(red) * 0.2126 + f32::from(green) * 0.7152 + f32::from(blue) * 0.0722)
                    / 255.0;
            let color = match treatment.filter {
                Filter::Duotone(dark, bright) => dark.mix(bright, light),
                Filter::Sepia => Color::hex(0x2b1d0e).mix(Color::hex(0xfff4de), light),
                _ => Color::hex(0).mix(Color::WHITE, light),
            };
            let [red, green, blue] = color.0;
            pixel.0 = [red, green, blue, alpha];
        }
    }
    let (width, height) = pixels.dimensions();
    encode(pixels, width, height, quality, lossless)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_is_filled_around_the_focus() {
        // A landscape photo in a square box: the sides are cropped.
        let place = |fit, focus| frame((200.0, 100.0), (50.0, 50.0), fit, focus);
        assert_eq!(place(Fit::Cover, (0.5, 0.5)), [-25.0, 0.0, 100.0, 50.0]);
        assert_eq!(place(Fit::Cover, (0.0, 0.5)), [0.0, 0.0, 100.0, 50.0]);
        assert_eq!(place(Fit::Contain, (0.0, 0.0)), [0.0, 12.5, 50.0, 25.0]);
    }

    #[test]
    fn cropped_and_resized_pictures_lose_their_pixels() {
        let source = RgbaImage::from_fn(400, 200, |x, _| image::Rgba([(x / 2) as u8, 90, 10, 255]));
        let treatment = Treatment {
            crop: [0.5, 0.0, 0.0, 0.0],
            ..Treatment::default()
        };
        let image = treat(&source, &treatment, 100, 90, false).unwrap();
        assert_eq!(image.size(), (100, 100));
        let turned = Treatment {
            quarters: 1,
            ..Treatment::default()
        };
        let image = treat(&source, &turned, 200, 90, true).unwrap();
        assert_eq!(image.size(), (200, 400));
    }
}

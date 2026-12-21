//! Brightness, contrast, saturation and gamma, applied per pixel.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColorAdjust {
    /// From -100 to 100, like contrast and saturation.
    pub brightness: i16,
    pub contrast: i16,
    pub saturation: i16,
    /// Hundredths: 100 leaves the image as it is.
    pub gamma: u16,
}

impl Default for ColorAdjust {
    fn default() -> Self {
        Self {
            brightness: 0,
            contrast: 0,
            saturation: 0,
            gamma: 100,
        }
    }
}

impl ColorAdjust {
    pub fn is_identity(&self) -> bool {
        *self == Self::default()
    }

    fn table(&self) -> [u8; 256] {
        let contrast = (1.0 + f32::from(self.contrast) / 100.0).max(0.0).powi(2);
        let brightness = f32::from(self.brightness) / 200.0;
        let gamma = 100.0 / f32::from(self.gamma.max(1));
        std::array::from_fn(|value| {
            let value = (value as f32 / 255.0 - 0.5) * contrast + 0.5 + brightness;
            (value.clamp(0.0, 1.0).powf(gamma) * 255.0).round() as u8
        })
    }

    /// Changes premultiplied BGRA pixels in place.
    pub fn apply(&self, pixels: &mut [u8], cancel: &impl Fn() -> bool) -> ImageResult<()> {
        if self.is_identity() {
            return Ok(());
        }
        let table = self.table();
        let saturation = (100 + i32::from(self.saturation)).max(0) * 256 / 100;
        for (block, pixels) in pixels.chunks_mut(64 * 1024).enumerate() {
            if block % 16 == 0 && cancel() {
                return Err(ImageError("Carga cancelada.".into()));
            }
            for pixel in pixels.as_chunks_mut::<4>().0 {
                let alpha = i32::from(pixel[3]);
                if alpha == 0 {
                    continue;
                }
                let mut color = [pixel[0], pixel[1], pixel[2]].map(|channel| {
                    let channel = i32::from(channel);
                    let straight = if alpha == 255 {
                        channel
                    } else {
                        ((channel * 255 + alpha / 2) / alpha).min(255)
                    };
                    i32::from(table[straight as usize])
                });
                if saturation != 256 {
                    let gray = (color[0] * 19 + color[1] * 183 + color[2] * 54) >> 8;
                    color = color.map(|channel| {
                        (gray + (((channel - gray) * saturation) >> 8)).clamp(0, 255)
                    });
                }
                for (target, channel) in pixel.iter_mut().zip(color) {
                    *target = if alpha == 255 {
                        channel as u8
                    } else {
                        ((channel * alpha + 127) / 255) as u8
                    };
                }
            }
        }
        Ok(())
    }
}

/// Geometry and color do not affect each other, so the color changes of a
/// group of operations can go after all its geometry.
pub(super) fn apply_all(
    frame: &mut Frame,
    operations: &[EditOperation],
    cancel: &impl Fn() -> bool,
) -> ImageResult<()> {
    for operation in operations {
        if let EditOperation::Adjust(adjust) = operation {
            adjust.apply(frame.pixels.try_make_mut()?, cancel)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adjusted(adjust: ColorAdjust, mut pixel: [u8; 4]) -> [u8; 4] {
        adjust.apply(&mut pixel, &|| false).unwrap();
        pixel
    }

    #[test]
    fn neutral_values_keep_every_pixel() {
        assert_eq!(ColorAdjust::default().table()[37], 37);
        let pixel = [3, 90, 200, 255];
        assert_eq!(adjusted(ColorAdjust::default(), pixel), pixel);
    }

    #[test]
    fn each_control_moves_colors_in_its_direction() {
        let neutral = ColorAdjust::default();
        let pixel = [40, 120, 200, 255];
        let brighter = adjusted(
            ColorAdjust {
                brightness: 40,
                ..neutral
            },
            pixel,
        );
        assert!(brighter[0] > 40 && brighter[1] > 120 && brighter[2] > 200);
        let contrast = adjusted(
            ColorAdjust {
                contrast: 50,
                ..neutral
            },
            pixel,
        );
        assert!(contrast[0] < 40 && contrast[2] > 200);
        let gray = adjusted(
            ColorAdjust {
                saturation: -100,
                ..neutral
            },
            pixel,
        );
        assert!(gray[0] == gray[1] && gray[1] == gray[2]);
        let gamma = adjusted(
            ColorAdjust {
                gamma: 200,
                ..neutral
            },
            pixel,
        );
        assert!(gamma[1] > 120 && gamma[3] == 255);
    }

    #[test]
    fn transparent_pixels_stay_premultiplied() {
        let bright = ColorAdjust {
            brightness: 100,
            contrast: 100,
            ..ColorAdjust::default()
        };
        assert_eq!(adjusted(bright, [0; 4]), [0; 4]);
        let [b, g, r, a] = adjusted(bright, [64, 100, 120, 128]);
        assert_eq!(a, 128);
        assert!(b <= a && g <= a && r <= a);
    }

    #[test]
    fn exports_and_raster_edits_keep_the_adjustment_order() {
        let _ = unsafe {
            windows::Win32::System::Com::CoInitializeEx(
                None,
                windows::Win32::System::Com::COINIT_MULTITHREADED,
            )
        };
        let folder = std::env::temp_dir();
        let id = std::process::id();
        let source = folder.join(format!("kgen-adjust-{id}.png"));
        let output = folder.join(format!("kgen-adjust-{id}-out.png"));
        image::RgbImage::from_fn(6, 4, |x, _| image::Rgb([30 + x as u8 * 30, 90, 160]))
            .save(&source)
            .unwrap();
        let mut document =
            ImageDocument::decode_request(&source, &|| false, None, &DecodeRequest::original(0))
                .unwrap();
        let gray = ColorAdjust {
            saturation: -100,
            ..ColorAdjust::default()
        };
        document.apply_edit(EditOperation::Adjust(gray));
        document.apply_edit(EditOperation::RotateRight);
        // The border comes later and keeps its own color.
        document.apply_edit(EditOperation::Canvas {
            size: (6, 8),
            offset: (1, 1),
            inset: [0; 4],
            paint: CanvasPaint::solid([0, 0, 255, 255]),
        });
        document.save_as(&output).unwrap();
        assert_eq!(document.original_size, (6, 8));
        let saved = image::open(&output).unwrap().to_rgb8();
        assert_eq!(saved.get_pixel(0, 0).0, [255, 0, 0]);
        let [r, g, b] = saved.get_pixel(2, 3).0;
        assert!(r == g && g == b);
        for path in [source, output] {
            std::fs::remove_file(path).unwrap();
        }
    }
}

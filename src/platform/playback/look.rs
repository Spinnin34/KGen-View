//! How the picture and the subtitles look.
use std::ffi::CString;

/// Appearance of plain text subtitles. The ones with a design of their own keep it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubtitleStyle {
    pub size_percent: u32,
    /// Index of `COLORS`.
    pub color: u32,
    /// Index of `BACKGROUNDS`.
    pub background: u32,
    /// Steps above the usual place.
    pub raise: u32,
}

impl Default for SubtitleStyle {
    fn default() -> Self {
        Self {
            size_percent: 100,
            color: 0,
            background: 0,
            raise: 0,
        }
    }
}

impl SubtitleStyle {
    pub const SIZES: [u32; 7] = [50, 75, 100, 125, 150, 175, 200];
    /// White, yellow, green and cyan.
    pub const COLORS: [u32; 4] = [0xffffff, 0xffe14d, 0x7dff8a, 0x7de8ff];
    /// None, soft and solid.
    pub const BACKGROUNDS: [u32; 3] = [0, 128, 255];
    pub const MAX_RAISE: u32 = 5;
    const RAISE_PIXELS: u32 = 40;

    /// Replaces the values that do not exist.
    pub fn checked(self) -> Self {
        let default = Self::default();
        Self {
            size_percent: if Self::SIZES.contains(&self.size_percent) {
                self.size_percent
            } else {
                default.size_percent
            },
            color: if (self.color as usize) < Self::COLORS.len() {
                self.color
            } else {
                default.color
            },
            background: if (self.background as usize) < Self::BACKGROUNDS.len() {
                self.background
            } else {
                default.background
            },
            raise: self.raise.min(Self::MAX_RAISE),
        }
    }
}

/// What LibVLC only reads when its instance is created.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Look {
    pub subtitles: SubtitleStyle,
    /// Quarter turns clockwise, from 0 to 3, after mirroring.
    turns: u8,
    mirrored: bool,
}

impl Look {
    pub fn with_subtitles(self, subtitles: SubtitleStyle) -> Self {
        Self { subtitles, ..self }
    }

    pub fn rotated(self) -> Self {
        Self {
            turns: (self.turns + 1) % 4,
            ..self
        }
    }

    /// Mirrors what is on screen from left to right.
    pub fn flipped_horizontally(self) -> Self {
        Self {
            turns: (4 - self.turns) % 4,
            mirrored: !self.mirrored,
            ..self
        }
    }

    /// Mirrors what is on screen from top to bottom.
    pub fn flipped_vertically(self) -> Self {
        Self {
            turns: (6 - self.turns) % 4,
            mirrored: !self.mirrored,
            ..self
        }
    }

    pub fn upright(self) -> Self {
        Self {
            subtitles: self.subtitles,
            ..Self::default()
        }
    }

    pub fn is_upright(self) -> bool {
        self.transform().is_none()
    }

    pub fn swaps_sides(self) -> bool {
        self.turns % 2 == 1
    }

    /// Name of the turn in the transform filter of LibVLC.
    fn transform(self) -> Option<&'static str> {
        match (self.mirrored, self.turns) {
            (false, 1) => Some("90"),
            (false, 2) => Some("180"),
            (false, 3) => Some("270"),
            (true, 0) => Some("hflip"),
            (true, 1) => Some("antitranspose"),
            (true, 2) => Some("vflip"),
            (true, 3) => Some("transpose"),
            _ => None,
        }
    }

    pub(super) fn options(self) -> Vec<CString> {
        let style = self.subtitles.checked();
        let mut options = vec![
            format!("--sub-text-scale={}", style.size_percent),
            format!(
                "--freetype-color={}",
                SubtitleStyle::COLORS[style.color as usize]
            ),
            format!(
                "--freetype-background-opacity={}",
                SubtitleStyle::BACKGROUNDS[style.background as usize]
            ),
            format!("--sub-margin={}", style.raise * SubtitleStyle::RAISE_PIXELS),
        ];
        if let Some(transform) = self.transform() {
            options.push("--video-filter=transform".into());
            options.push(format!("--transform-type={transform}"));
            // The filter works with pictures in main memory.
            options.push("--avcodec-hw=none".into());
        } else {
            options.push("--avcodec-hw=any".into());
        }
        options
            .into_iter()
            .filter_map(|option| CString::new(option).ok())
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Aspect {
    #[default]
    Original,
    /// Covers the window. What does not fit is cut.
    Fill,
    Wide,
    Classic,
    Cinema,
}

impl Aspect {
    pub const ALL: [Self; 5] = [
        Self::Original,
        Self::Fill,
        Self::Wide,
        Self::Classic,
        Self::Cinema,
    ];

    fn forced(self) -> Option<f64> {
        match self {
            Self::Original | Self::Fill => None,
            Self::Wide => Some(16.0 / 9.0),
            Self::Classic => Some(4.0 / 3.0),
            Self::Cinema => Some(64.0 / 27.0),
        }
    }
}

/// The part of the picture that the window shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Framing {
    pub aspect: Aspect,
    pub zoom_percent: u32,
    pub window: (i32, i32),
}

impl Default for Framing {
    fn default() -> Self {
        Self {
            aspect: Aspect::Original,
            zoom_percent: 100,
            window: (0, 0),
        }
    }
}

/// Crop in pixels of the picture and proportions of what is left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Crop {
    pub size: (u32, u32),
    pub origin: (u32, u32),
    pub ratio: f64,
}

impl Framing {
    pub const ZOOMS: [u32; 7] = [100, 110, 125, 150, 200, 250, 300];

    pub fn is_default(self) -> bool {
        self.aspect == Aspect::Original && self.zoom_percent == 100
    }

    /// `pixels` is the stored picture and `shown` its size with square pixels.
    pub(super) fn crop(self, pixels: (u32, u32), shown: (u32, u32)) -> Option<Crop> {
        if self.is_default()
            || [pixels.0, pixels.1, shown.0, shown.1].contains(&0)
            || self.window.0 <= 0
            || self.window.1 <= 0
        {
            return None;
        }
        let picture = self
            .aspect
            .forced()
            .unwrap_or(f64::from(shown.0) / f64::from(shown.1));
        let window = f64::from(self.window.0) / f64::from(self.window.1);
        // Size of the whole picture next to the window, which measures 1 by 1.
        let mut width = (picture / window).min(1.0);
        let mut height = (window / picture).min(1.0);
        let mut scale = f64::from(self.zoom_percent.clamp(100, 1000)) / 100.0;
        if self.aspect == Aspect::Fill {
            scale /= width.min(height);
        }
        width *= scale;
        height *= scale;
        let part = |length: u32, visible: f64| {
            // Even values keep the color planes aligned.
            let size = ((f64::from(length) * visible.min(1.0) / 2.0).round() as u32 * 2)
                .clamp(2, length.max(2));
            (size, (length.saturating_sub(size)) / 4 * 2)
        };
        let (crop_width, left) = part(pixels.0, 1.0 / width);
        let (crop_height, top) = part(pixels.1, 1.0 / height);
        Some(Crop {
            size: (crop_width, crop_height),
            origin: (left, top),
            ratio: picture * (f64::from(crop_width) / f64::from(pixels.0))
                / (f64::from(crop_height) / f64::from(pixels.1)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turns_and_flips_follow_what_is_on_screen() {
        let look = Look::default();
        assert!(look.is_upright());
        assert_eq!(look.rotated().transform(), Some("90"));
        assert!(look.rotated().swaps_sides());
        assert!(look.rotated().rotated().rotated().rotated().is_upright());
        assert_eq!(look.flipped_horizontally().transform(), Some("hflip"));
        assert_eq!(look.flipped_vertically().transform(), Some("vflip"));
        // Both flips are half a turn, in any position.
        for look in [look, look.rotated(), look.rotated().flipped_vertically()] {
            assert_eq!(
                look.flipped_horizontally().flipped_vertically(),
                look.rotated().rotated()
            );
            assert_eq!(look.flipped_horizontally().flipped_horizontally(), look);
        }
    }

    #[test]
    fn filling_cuts_only_the_side_that_does_not_fit() {
        let framing = Framing {
            aspect: Aspect::Fill,
            zoom_percent: 100,
            window: (1600, 900),
        };
        let crop = framing.crop((1920, 800), (1920, 800)).unwrap();
        assert_eq!(crop.size, (1422, 800));
        assert!((crop.ratio - 16.0 / 9.0).abs() < 0.01);
        let tall = framing.crop((1080, 1920), (1080, 1920)).unwrap();
        assert_eq!(tall.size.0, 1080);
        assert!((tall.ratio - 16.0 / 9.0).abs() < 0.01);
    }

    #[test]
    fn zoom_uses_the_black_bars_before_cutting() {
        let framing = Framing {
            zoom_percent: 125,
            window: (1600, 900),
            ..Framing::default()
        };
        // A square picture has free space at its sides.
        let crop = framing.crop((1000, 1000), (1000, 1000)).unwrap();
        assert_eq!(crop.size, (1000, 800));
        assert_eq!(crop.origin, (0, 100));
        assert_eq!(Framing::default().crop((10, 10), (10, 10)), None);
        assert_eq!(framing.crop((0, 10), (10, 10)), None);
    }

    #[test]
    fn unknown_subtitle_values_return_to_the_usual_ones() {
        let style = SubtitleStyle {
            size_percent: 7,
            color: 99,
            background: 99,
            raise: 99,
        };
        assert_eq!(
            style.checked(),
            SubtitleStyle {
                raise: SubtitleStyle::MAX_RAISE,
                ..SubtitleStyle::default()
            }
        );
    }
}

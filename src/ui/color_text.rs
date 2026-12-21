//! How a picked color is written.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColorFormat {
    #[default]
    Hex,
    Rgb,
    Hsl,
}

impl ColorFormat {
    pub const ALL: [Self; 3] = [Self::Hex, Self::Rgb, Self::Hsl];

    pub fn name(self) -> &'static str {
        match self {
            Self::Hex => "HEX",
            Self::Rgb => "RGB",
            Self::Hsl => "HSL",
        }
    }

    pub fn text(self, [red, green, blue]: [u8; 3]) -> String {
        match self {
            Self::Hex => format!("#{red:02X}{green:02X}{blue:02X}"),
            Self::Rgb => format!("rgb({red}, {green}, {blue})"),
            Self::Hsl => {
                let (hue, saturation, lightness) = hsl([red, green, blue]);
                format!("hsl({hue}, {saturation}%, {lightness}%)")
            }
        }
    }
}

/// Degrees and percentages, rounded like in CSS.
fn hsl(color: [u8; 3]) -> (u32, u32, u32) {
    let [red, green, blue] = color.map(|value| f64::from(value) / 255.0);
    let (high, low) = (red.max(green).max(blue), red.min(green).min(blue));
    let (range, lightness) = (high - low, (high + low) / 2.0);
    if range == 0.0 {
        return (0, 0, (lightness * 100.0).round() as u32);
    }
    let sector = if high == red {
        ((green - blue) / range).rem_euclid(6.0)
    } else if high == green {
        (blue - red) / range + 2.0
    } else {
        (red - green) / range + 4.0
    };
    let saturation = range / (1.0 - (2.0 * lightness - 1.0).abs());
    (
        (sector * 60.0).round() as u32 % 360,
        (saturation * 100.0).round() as u32,
        (lightness * 100.0).round() as u32,
    )
}

#[test]
fn colors_are_written_like_in_css() {
    let texts = |color| ColorFormat::ALL.map(|format| format.text(color));
    assert_eq!(
        texts([255, 87, 51]),
        ["#FF5733", "rgb(255, 87, 51)", "hsl(11, 100%, 60%)"]
    );
    assert_eq!(texts([128, 128, 128])[2], "hsl(0, 0%, 50%)");
    assert_eq!(texts([255, 0, 1])[2], "hsl(0, 100%, 50%)");
    assert_eq!(texts([0, 64, 128])[2], "hsl(210, 100%, 25%)");
}

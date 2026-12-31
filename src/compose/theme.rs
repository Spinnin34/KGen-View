//! Looks of a document: fonts, colors and the style of its parts.
use super::json::Fields;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Color(pub [u8; 3]);

/// Names of the colors. Most of them are dark enough for text over white paper.
const COLORS: [(&[&str], u32); 28] = [
    (&["black", "negro"], 0x000000),
    (&["white", "blanco"], 0xffffff),
    (&["gray", "grey", "gris"], 0x6b7280),
    (&["silver", "plata"], 0xa8adb5),
    (&["red", "rojo"], 0xd92d20),
    (&["crimson", "carmesí", "carmesi"], 0xb5122f),
    (&["maroon", "burgundy", "granate"], 0x8c1c2b),
    (&["coral"], 0xe05a3f),
    (&["orange", "naranja"], 0xd0590a),
    (&["amber", "ámbar", "ambar"], 0xb86e00),
    (&["gold", "dorado"], 0xa67c1a),
    (&["yellow", "amarillo"], 0xf2c200),
    (&["olive", "oliva"], 0x69701a),
    (&["lime", "lima"], 0x4d8f0e),
    (&["green", "verde"], 0x15803d),
    (&["teal", "verde azulado"], 0x0f766e),
    (&["turquoise", "turquesa"], 0x0a8f9c),
    (&["cyan", "cian"], 0x0884a8),
    (&["sky", "celeste"], 0x0b7fd0),
    (&["blue", "azul"], 0x1d5fd1),
    (&["navy", "azul marino"], 0x14294a),
    (&["indigo", "índigo", "añil"], 0x4338ca),
    (&["purple", "morado"], 0x7c3aed),
    (&["violet", "violeta"], 0x8b3fd9),
    (&["magenta"], 0xc026a3),
    (&["pink", "rosa"], 0xd6246e),
    (&["brown", "marrón", "marron"], 0x7b4a21),
    (&["beige"], 0xf1e7d3),
];

impl Color {
    pub const WHITE: Self = Self([255; 3]);

    pub const fn hex(value: u32) -> Self {
        let [_, red, green, blue] = value.to_be_bytes();
        Self([red, green, blue])
    }

    /// "#rrggbb", "#rgb", "rgb(200, 30, 30)" or a name in English or Spanish.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim().to_lowercase();
        if let Some((_, color)) = COLORS.iter().find(|(names, _)| names.contains(&&*text)) {
            return Some(Self::hex(*color));
        }
        if let Some(parts) = text
            .strip_prefix("rgb(")
            .and_then(|text| text.strip_suffix(')'))
        {
            let parts: Vec<u8> = parts
                .split([',', ' '])
                .filter(|part| !part.is_empty())
                .map(|part| part.parse().ok())
                .collect::<Option<_>>()?;
            return parts.try_into().ok().map(Self);
        }
        let digits = text.trim_start_matches('#');
        if !digits.is_ascii() {
            return None;
        }
        let digits = match digits.len() {
            3 => digits.chars().flat_map(|digit| [digit; 2]).collect(),
            6 => digits.to_owned(),
            _ => return None,
        };
        u32::from_str_radix(&digits, 16).ok().map(Self::hex)
    }

    /// `amount` goes from this color, 0, to the other one, 1.
    pub fn mix(self, other: Self, amount: f32) -> Self {
        Self(std::array::from_fn(|channel| {
            let (from, to) = (f32::from(self.0[channel]), f32::from(other.0[channel]));
            (from + (to - from) * amount).round() as u8
        }))
    }

    pub fn luminance(self) -> f32 {
        let linear = self.0.map(|channel| {
            let value = f32::from(channel) / 255.0;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        });
        linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722
    }

    pub fn contrast(self, other: Self) -> f32 {
        let (a, b) = (self.luminance() + 0.05, other.luminance() + 0.05);
        a.max(b) / a.min(b)
    }

    /// Ink that reads well over this color.
    pub fn ink(self) -> Self {
        let dark = Self::hex(0x16181d);
        if self.contrast(Self::WHITE) >= 3.6 || self.contrast(Self::WHITE) >= self.contrast(dark) {
            Self::WHITE
        } else {
            dark
        }
    }

    /// The same hue, dark enough to be text over `paper`.
    pub fn readable_on(self, paper: Self) -> Self {
        let end = if paper.luminance() > 0.4 {
            Self::hex(0)
        } else {
            Self::WHITE
        };
        (0..=10)
            .map(|step| self.mix(end, step as f32 / 10.0))
            .find(|color| color.contrast(paper) >= 4.5)
            .unwrap_or(end)
    }
}

impl std::fmt::Display for Color {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [red, green, blue] = self.0;
        write!(formatter, "#{red:02x}{green:02x}{blue:02x}")
    }
}

/// Colors for series in this order. Neighbours are told apart with any color vision, and their
/// order never changes.
pub(super) const SERIES: [Color; 8] = [
    Color::hex(0x257de0),
    Color::hex(0xf47230),
    Color::hex(0x00b894),
    Color::hex(0xf2a600),
    Color::hex(0xee7fac),
    Color::hex(0x008a17),
    Color::hex(0x6a4ce2),
    Color::hex(0xec4647),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HeadingStyle {
    Plain,
    /// A thin line over the main headings.
    Rule,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TableStyle {
    /// Soft header, and soft bands in long tables.
    Striped,
    /// Only horizontal lines, like in books.
    Lines,
    Grid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CoverStyle {
    /// Only letters over a color or over paper.
    Type,
    /// A photo over the title.
    Photo,
    /// A photo in the whole page with the title over it.
    Full,
    /// A photo in one half and the title in the other.
    Split,
    /// A photo with margins, as in a gallery catalogue.
    Inset,
    /// Centered and quiet.
    Minimal,
}

#[derive(Clone, Debug)]
pub(super) struct Theme {
    pub heading_fonts: Vec<String>,
    pub body_fonts: Vec<String>,
    pub code_fonts: Vec<String>,
    pub heading_weight: u16,
    /// Titles, table headers and covers.
    pub primary: Color,
    /// Links, marks and details.
    pub accent: Color,
    pub text: Color,
    pub muted: Color,
    pub line: Color,
    /// Soft background of tables, cards and code.
    pub surface: Color,
    pub paper: Color,
    pub size: f32,
    pub leading: f32,
    pub radius: f32,
    pub headings: HeadingStyle,
    pub tables: TableStyle,
    /// Cover without a photo, and with it.
    pub cover: CoverStyle,
    pub photo_cover: CoverStyle,
    /// The cover takes the main color.
    pub deep_cover: bool,
    /// Centered titles and captions, and dots in the contents.
    pub classic: bool,
    pub justify: bool,
    pub number_headings: bool,
    /// Colors of the headings of each level. The last one is for the rest.
    pub heading_colors: Vec<Color>,
}

pub(super) const NAMES: [(&str, &str); 8] = [
    (
        "corporate",
        "Navy over white, Segoe UI Variable. Business reports, proposals and invoices.",
    ),
    (
        "modern",
        "Black, white and vermilion with Bahnschrift titles on a grid. Product, studios and brands.",
    ),
    (
        "elegant",
        "Palatino with quiet bronze details. Certificates, menus, weddings and premium proposals.",
    ),
    (
        "minimal",
        "Black and white, only typography. Letters, resumes, contracts and portfolios.",
    ),
    (
        "academic",
        "Cambria, justified text, numbered headings and book tables. Papers and theses.",
    ),
    (
        "editorial",
        "Sitka with its display cut and burgundy details. Magazines, essays and photo stories.",
    ),
    (
        "tech",
        "Graphite and green, compact, with grid tables. Technical documentation and manuals.",
    ),
    (
        "nature",
        "Forest green over warm paper with Constantia titles. Food, travel, health and education.",
    ),
];

impl Default for Theme {
    /// The corporate theme.
    fn default() -> Self {
        let fonts = |list: &[&str]| list.iter().map(|name| (*name).to_owned()).collect();
        Self {
            heading_fonts: fonts(&["Segoe UI Variable", "Segoe UI", "Calibri", "Arial"]),
            body_fonts: fonts(&["Segoe UI Variable", "Segoe UI", "Calibri", "Arial"]),
            code_fonts: fonts(&["Cascadia Mono", "Consolas", "Courier New"]),
            heading_weight: 600,
            primary: Color::hex(0x14294a),
            accent: Color::hex(0x1f5fbf),
            text: Color::hex(0x23272f),
            muted: Color::hex(0x5d6675),
            line: Color::hex(0xd5dbe4),
            surface: Color::hex(0xf2f4f7),
            paper: Color::WHITE,
            size: 10.0,
            leading: 1.5,
            radius: 0.0,
            headings: HeadingStyle::Plain,
            tables: TableStyle::Lines,
            cover: CoverStyle::Type,
            photo_cover: CoverStyle::Photo,
            deep_cover: true,
            classic: false,
            justify: false,
            number_headings: false,
            heading_colors: Vec::new(),
        }
    }
}

impl Theme {
    pub fn named(name: &str) -> Option<Self> {
        let fonts = |list: &[&str]| list.iter().map(|name| (*name).to_owned()).collect();
        let corporate = Self::default();
        Some(match name {
            "corporate" => corporate,
            "modern" => Self {
                heading_fonts: fonts(&["Bahnschrift", "Segoe UI", "Arial"]),
                primary: Color::hex(0x141414),
                accent: Color::hex(0xd13a1a),
                text: Color::hex(0x222222),
                muted: Color::hex(0x646464),
                line: Color::hex(0xd6d6d4),
                surface: Color::hex(0xf3f3f1),
                headings: HeadingStyle::Rule,
                photo_cover: CoverStyle::Split,
                ..corporate
            },
            "elegant" => Self {
                heading_fonts: fonts(&["Palatino Linotype", "Book Antiqua", "Georgia"]),
                body_fonts: fonts(&["Palatino Linotype", "Book Antiqua", "Georgia"]),
                heading_weight: 400,
                primary: Color::hex(0x2a2620),
                accent: Color::hex(0x8a6a38),
                text: Color::hex(0x2d2a26),
                muted: Color::hex(0x6d665c),
                line: Color::hex(0xd9d1c3),
                surface: Color::hex(0xf8f5ef),
                size: 10.5,
                cover: CoverStyle::Minimal,
                photo_cover: CoverStyle::Inset,
                deep_cover: false,
                ..corporate
            },
            "minimal" => Self {
                primary: Color::hex(0x111111),
                accent: Color::hex(0x3a3a3a),
                text: Color::hex(0x222222),
                muted: Color::hex(0x666666),
                line: Color::hex(0xdadada),
                surface: Color::hex(0xf5f5f5),
                heading_weight: 500,
                photo_cover: CoverStyle::Inset,
                deep_cover: false,
                ..corporate
            },
            "academic" => Self {
                heading_fonts: fonts(&["Cambria", "Times New Roman"]),
                body_fonts: fonts(&["Cambria", "Times New Roman"]),
                heading_weight: 700,
                primary: Color::hex(0x111111),
                accent: Color::hex(0x1d4e89),
                text: Color::hex(0x1b1b1b),
                muted: Color::hex(0x555555),
                line: Color::hex(0xc4c4c4),
                surface: Color::hex(0xf6f6f4),
                size: 10.5,
                leading: 1.4,
                cover: CoverStyle::Minimal,
                photo_cover: CoverStyle::Inset,
                deep_cover: false,
                classic: true,
                justify: true,
                number_headings: true,
                ..corporate
            },
            "editorial" => Self {
                heading_fonts: fonts(&["Sitka", "Sitka Display", "Georgia"]),
                body_fonts: fonts(&["Sitka", "Sitka Text", "Georgia"]),
                heading_weight: 500,
                primary: Color::hex(0x1a1a1a),
                accent: Color::hex(0x8c1c2b),
                text: Color::hex(0x262422),
                muted: Color::hex(0x6b6560),
                line: Color::hex(0xd6d0c9),
                surface: Color::hex(0xf7f4ef),
                leading: 1.55,
                photo_cover: CoverStyle::Full,
                deep_cover: false,
                justify: true,
                ..corporate
            },
            "tech" => Self {
                primary: Color::hex(0x1b1f27),
                accent: Color::hex(0x1a7a4c),
                surface: Color::hex(0xf3f4f5),
                line: Color::hex(0xd5d8dc),
                size: 9.5,
                radius: 3.0,
                headings: HeadingStyle::Rule,
                tables: TableStyle::Grid,
                ..corporate
            },
            "nature" => Self {
                heading_fonts: fonts(&["Constantia", "Georgia"]),
                heading_weight: 400,
                primary: Color::hex(0x21402f),
                accent: Color::hex(0x9a5b1c),
                text: Color::hex(0x29302b),
                muted: Color::hex(0x5f675f),
                line: Color::hex(0xd8d6c9),
                surface: Color::hex(0xf5f3ea),
                radius: 3.0,
                photo_cover: CoverStyle::Full,
                ..corporate
            },
            _ => return None,
        })
    }

    /// `theme` is a name, or an object with a base and what changes in it.
    pub fn read(root: &mut Fields<'_>) -> Result<Self, String> {
        let unknown = |name: &str| {
            let names: Vec<_> = NAMES.iter().map(|(name, _)| *name).collect();
            format!("Unknown theme '{name}'. Use one of: {}.", names.join(", "))
        };
        let Some(value) = root.take("theme") else {
            return Ok(Self::default());
        };
        if let Some(name) = value.as_str() {
            return Self::named(name).ok_or_else(|| unknown(name));
        }
        let mut fields = root.child("theme", value)?;
        let name = fields.text("base")?.unwrap_or("corporate");
        let mut theme = Self::named(name).ok_or_else(|| unknown(name))?;
        for (key, slot) in [
            ("primary", &mut theme.primary),
            ("accent", &mut theme.accent),
            ("text", &mut theme.text),
            ("muted", &mut theme.muted),
            ("line", &mut theme.line),
            ("surface", &mut theme.surface),
            ("paper", &mut theme.paper),
        ] {
            if let Some(color) = fields.color(key)? {
                *slot = color;
            }
        }
        for (key, slot) in [
            ("heading_font", &mut theme.heading_fonts),
            ("body_font", &mut theme.body_fonts),
            ("code_font", &mut theme.code_fonts),
        ] {
            if let Some(name) = fields.text(key)? {
                if !super::fonts::is_installed(name) {
                    fields.warn(format!(
                        "The font '{name}' is not installed; '{}' is used instead.",
                        slot.first().map_or("Segoe UI", String::as_str)
                    ));
                } else {
                    slot.insert(0, name.to_owned());
                }
            }
        }
        if let Some(list) = fields.list("heading_colors")? {
            theme.heading_colors = list
                .iter()
                .map(|value| value.as_str().and_then(Color::parse))
                .collect::<Option<_>>()
                .ok_or("theme.heading_colors must be a list of colors.")?;
        }
        if let Some(value) = fields.number("font_size", 6.0..=24.0)? {
            theme.size = value;
        }
        if let Some(value) = fields.number("line_height", 1.0..=2.5)? {
            theme.leading = value;
        }
        if let Some(value) = fields.number("radius", 0.0..=30.0)? {
            theme.radius = value;
        }
        if let Some(value) = fields.number("heading_weight", 100.0..=900.0)? {
            theme.heading_weight = value as u16;
        }
        if let Some(value) = fields.flag("justify")? {
            theme.justify = value;
        }
        if let Some(value) = fields.choice(
            "headings",
            &[("plain", HeadingStyle::Plain), ("rule", HeadingStyle::Rule)],
        )? {
            theme.headings = value;
        }
        if let Some(value) = fields.choice("tables", &TABLES)? {
            theme.tables = value;
        }
        fields.finish();
        Ok(theme)
    }
}

pub(super) const TABLES: [(&str, TableStyle); 3] = [
    ("striped", TableStyle::Striped),
    ("lines", TableStyle::Lines),
    ("grid", TableStyle::Grid),
];

pub(super) const COVERS: [(&str, CoverStyle); 6] = [
    ("type", CoverStyle::Type),
    ("photo", CoverStyle::Photo),
    ("full", CoverStyle::Full),
    ("split", CoverStyle::Split),
    ("inset", CoverStyle::Inset),
    ("minimal", CoverStyle::Minimal),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_has_readable_text() {
        for (name, _) in NAMES {
            let theme = Theme::named(name).unwrap();
            for ink in [theme.text, theme.muted, theme.primary] {
                assert!(ink.contrast(theme.paper) >= 4.5, "{name}");
                assert!(ink.contrast(theme.surface) >= 4.5, "{name}");
            }
            assert!(theme.primary.contrast(theme.primary.ink()) >= 4.5, "{name}");
            let link = theme.accent.readable_on(theme.paper);
            assert!(link.contrast(theme.paper) >= 4.5, "{name}");
        }
    }

    #[test]
    fn colors_accept_short_and_long_notation() {
        assert_eq!(Color::parse("#0af"), Some(Color([0, 170, 255])));
        assert_eq!(Color::parse("112233"), Some(Color([0x11, 0x22, 0x33])));
        assert_eq!(Color::parse("rgb(17, 34 51)"), Some(Color::hex(0x112233)));
        assert_eq!(Color::parse(" Rojo"), Color::parse("red"));
        for bad in ["", "reddish", "rgb(1,2)", "rgb(1,2,300)", "#12345"] {
            assert_eq!(Color::parse(bad), None, "{bad}");
        }
        assert_eq!(Color::parse("ñññ"), None);
    }
}

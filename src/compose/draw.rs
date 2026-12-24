//! What a page contains once it is laid out. Lengths are points and `y` grows downwards.
use std::rc::Rc;

use krilla::{image::Image, text::KrillaGlyph};
use resvg::usvg::Tree;

use super::{fonts::Face, theme::Color};

/// Index in the structure of the document. Content without one is decoration.
pub(super) type NodeId = usize;

#[derive(Clone)]
pub(super) struct Item {
    pub x: f32,
    pub y: f32,
    pub node: Option<NodeId>,
    pub kind: Kind,
}

#[derive(Clone)]
pub(super) enum Kind {
    /// `y` is the baseline.
    Text(Rc<TextRun>),
    Rect {
        width: f32,
        height: f32,
        /// Top left, top right, bottom right and bottom left.
        radius: [f32; 4],
        look: Look,
    },
    Path {
        segments: Rc<Vec<Segment>>,
        look: Look,
    },
    /// The box shows the part of the picture that falls inside it.
    Image {
        width: f32,
        height: f32,
        radius: [f32; 4],
        /// Left, top, width and height of the whole picture.
        frame: [f32; 4],
        image: Image,
    },
    /// A color that appears little by little downwards, for text over photos.
    Fade {
        width: f32,
        height: f32,
        color: Color,
        /// Position and opacity, both from 0 to 1.
        stops: Vec<(f32, f32)>,
    },
    Svg {
        width: f32,
        height: f32,
        tree: Rc<Tree>,
    },
    Link {
        width: f32,
        height: f32,
        target: Rc<str>,
    },
    Anchor(Rc<str>),
}

pub(super) struct TextRun {
    pub face: &'static Face,
    pub text: String,
    pub glyphs: Vec<KrillaGlyph>,
    pub size: f32,
    pub color: Color,
}

#[derive(Clone, Copy)]
pub(super) enum Segment {
    Move(f32, f32),
    Line(f32, f32),
    Curve(f32, f32, f32, f32, f32, f32),
    Close,
}

#[derive(Clone, Copy)]
pub(super) struct Line {
    pub color: Color,
    pub width: f32,
    pub dash: Dash,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Dash {
    Solid,
    Dashed,
    Dotted,
}

#[derive(Clone, Copy)]
pub(super) struct Look {
    pub fill: Option<Color>,
    pub line: Option<Line>,
    pub opacity: f32,
}

impl Look {
    pub const fn fill(color: Color) -> Self {
        Self {
            fill: Some(color),
            line: None,
            opacity: 1.0,
        }
    }

    pub const fn line(color: Color, width: f32) -> Self {
        Self {
            fill: None,
            line: Some(Line {
                color,
                width,
                dash: Dash::Solid,
            }),
            opacity: 1.0,
        }
    }

    pub const fn faded(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }
}

impl Item {
    pub fn new(x: f32, y: f32, node: Option<NodeId>, kind: Kind) -> Self {
        Self { x, y, node, kind }
    }

    pub fn rect(x: f32, y: f32, width: f32, height: f32, radius: f32, look: Look) -> Self {
        Self::new(
            x,
            y,
            None,
            Kind::Rect {
                width,
                height,
                radius: [radius; 4],
                look,
            },
        )
    }

    /// A horizontal line centered in `y`.
    pub fn rule(x: f32, y: f32, width: f32, thickness: f32, color: Color) -> Self {
        Self::rect(
            x,
            y - thickness / 2.0,
            width,
            thickness,
            0.0,
            Look::fill(color),
        )
    }

    pub fn path(x: f32, y: f32, segments: Vec<Segment>, look: Look) -> Self {
        Self::new(
            x,
            y,
            None,
            Kind::Path {
                segments: Rc::new(segments),
                look,
            },
        )
    }

    pub fn circle(x: f32, y: f32, radius: f32, look: Look) -> Self {
        Self::rect(
            x - radius,
            y - radius,
            radius * 2.0,
            radius * 2.0,
            radius,
            look,
        )
    }

    pub fn moved(mut self, dx: f32, dy: f32) -> Self {
        self.x += dx;
        self.y += dy;
        self
    }

    pub fn tagged(mut self, node: Option<NodeId>) -> Self {
        self.node = node;
        self
    }
}

/// Control distance that turns a curve into a quarter of a circle.
pub(super) const ROUND: f32 = 0.552_285;

pub(super) fn rounded(width: f32, height: f32, radius: [f32; 4]) -> Vec<Segment> {
    use Segment::{Close, Curve, Line, Move};
    let limit = width.min(height) / 2.0;
    let [tl, tr, br, bl] = radius.map(|radius| radius.clamp(0.0, limit));
    let k = 1.0 - ROUND;
    let mut path = vec![Move(tl, 0.0), Line(width - tr, 0.0)];
    let mut corner = |radius: f32, curve: Segment, next: Segment| {
        if radius > 0.0 {
            path.push(curve);
        }
        path.push(next);
    };
    corner(
        tr,
        Curve(width - tr * k, 0.0, width, tr * k, width, tr),
        Line(width, height - br),
    );
    corner(
        br,
        Curve(
            width,
            height - br * k,
            width - br * k,
            height,
            width - br,
            height,
        ),
        Line(bl, height),
    );
    corner(
        bl,
        Curve(bl * k, height, 0.0, height - bl * k, 0.0, height - bl),
        Line(0.0, tl),
    );
    corner(tl, Curve(0.0, tl * k, tl * k, 0.0, tl, 0.0), Close);
    path
}

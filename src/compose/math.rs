//! Formulas in the most used part of LaTeX: fractions, roots, limits, matrices and symbols.
use super::{
    Composer,
    draw::{Item, Kind, Look, Segment, TextRun},
    fonts,
    text::InlineBox,
    theme::Color,
};
use std::rc::Rc;

const SYMBOLS: &[(&str, &str)] = &[
    ("alpha", "α"),
    ("beta", "β"),
    ("gamma", "γ"),
    ("delta", "δ"),
    ("epsilon", "ϵ"),
    ("varepsilon", "ε"),
    ("zeta", "ζ"),
    ("eta", "η"),
    ("theta", "θ"),
    ("vartheta", "ϑ"),
    ("iota", "ι"),
    ("kappa", "κ"),
    ("lambda", "λ"),
    ("mu", "μ"),
    ("nu", "ν"),
    ("xi", "ξ"),
    ("pi", "π"),
    ("rho", "ρ"),
    ("sigma", "σ"),
    ("tau", "τ"),
    ("upsilon", "υ"),
    ("phi", "ϕ"),
    ("varphi", "φ"),
    ("chi", "χ"),
    ("psi", "ψ"),
    ("omega", "ω"),
    ("Gamma", "Γ"),
    ("Delta", "Δ"),
    ("Theta", "Θ"),
    ("Lambda", "Λ"),
    ("Xi", "Ξ"),
    ("Pi", "Π"),
    ("Sigma", "Σ"),
    ("Phi", "Φ"),
    ("Psi", "Ψ"),
    ("Omega", "Ω"),
    ("infty", "∞"),
    ("partial", "∂"),
    ("nabla", "∇"),
    ("hbar", "ℏ"),
    ("ell", "ℓ"),
    ("Re", "ℜ"),
    ("Im", "ℑ"),
    ("forall", "∀"),
    ("exists", "∃"),
    ("emptyset", "∅"),
    ("varnothing", "∅"),
    ("angle", "∠"),
    ("degree", "°"),
    ("prime", "′"),
    ("ldots", "…"),
    ("dots", "…"),
    ("cdots", "⋯"),
    ("vdots", "⋮"),
    ("ddots", "⋱"),
    ("neg", "¬"),
    ("langle", "⟨"),
    ("rangle", "⟩"),
    ("lfloor", "⌊"),
    ("rfloor", "⌋"),
    ("lceil", "⌈"),
    ("rceil", "⌉"),
    ("|", "‖"),
    ("{", "{"),
    ("}", "}"),
    ("%", "%"),
    ("$", "$"),
    ("&", "&"),
    ("#", "#"),
    ("_", "_"),
];

/// Symbols with space on both sides.
const OPERATORS: &[(&str, &str)] = &[
    ("times", "×"),
    ("cdot", "⋅"),
    ("div", "÷"),
    ("pm", "±"),
    ("mp", "∓"),
    ("ast", "∗"),
    ("star", "⋆"),
    ("circ", "∘"),
    ("oplus", "⊕"),
    ("otimes", "⊗"),
    ("cap", "∩"),
    ("cup", "∪"),
    ("wedge", "∧"),
    ("land", "∧"),
    ("vee", "∨"),
    ("lor", "∨"),
    ("setminus", "∖"),
    ("leq", "≤"),
    ("le", "≤"),
    ("geq", "≥"),
    ("ge", "≥"),
    ("neq", "≠"),
    ("ne", "≠"),
    ("approx", "≈"),
    ("equiv", "≡"),
    ("sim", "∼"),
    ("simeq", "≃"),
    ("cong", "≅"),
    ("propto", "∝"),
    ("ll", "≪"),
    ("gg", "≫"),
    ("in", "∈"),
    ("notin", "∉"),
    ("ni", "∋"),
    ("subset", "⊂"),
    ("supset", "⊃"),
    ("subseteq", "⊆"),
    ("supseteq", "⊇"),
    ("to", "→"),
    ("rightarrow", "→"),
    ("leftarrow", "←"),
    ("leftrightarrow", "↔"),
    ("Rightarrow", "⇒"),
    ("implies", "⟹"),
    ("Leftarrow", "⇐"),
    ("Leftrightarrow", "⇔"),
    ("iff", "⟺"),
    ("mapsto", "↦"),
    ("uparrow", "↑"),
    ("downarrow", "↓"),
    ("perp", "⊥"),
    ("parallel", "∥"),
    ("mid", "∣"),
];

/// Large symbols whose limits go above and below.
const BIG: &[(&str, &str)] = &[
    ("sum", "∑"),
    ("prod", "∏"),
    ("coprod", "∐"),
    ("bigcup", "⋃"),
    ("bigcap", "⋂"),
    ("int", "∫"),
    ("iint", "∬"),
    ("iiint", "∭"),
    ("oint", "∮"),
];

const FUNCTIONS: &[&str] = &[
    "sin", "cos", "tan", "cot", "sec", "csc", "arcsin", "arccos", "arctan", "sinh", "cosh", "tanh",
    "log", "ln", "lg", "exp", "det", "dim", "ker", "deg", "gcd", "arg", "hom", "Pr", "lim",
    "limsup", "liminf", "max", "min", "sup", "inf", "argmax", "argmin",
];

/// Functions that carry their limit below.
const LIMITS: &[&str] = &[
    "lim", "limsup", "liminf", "max", "min", "sup", "inf", "argmax", "argmin",
];

#[derive(Clone, Debug, PartialEq)]
enum Term {
    /// Text, whether it is a variable and the space at its sides.
    Atom(String, bool, f32),
    Bold(String),
    Text(String),
    Big(String, bool),
    Row(Vec<Term>),
    Fraction(Box<Term>, Box<Term>, bool),
    Root(Option<Box<Term>>, Box<Term>),
    Scripts(Box<Term>, Option<Box<Term>>, Option<Box<Term>>),
    Fence(String, Box<Term>, String),
    Grid(Vec<Vec<Term>>, bool),
    Accent(Box<Term>, char),
    Space(f32),
}

struct Reader<'a> {
    rest: &'a str,
    depth: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn next(&mut self) -> Option<char> {
        let value = self.peek()?;
        self.rest = &self.rest[value.len_utf8()..];
        Some(value)
    }

    fn skip(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn command(&mut self) -> String {
        let end = self
            .rest
            .find(|value: char| !value.is_ascii_alphabetic())
            .unwrap_or(self.rest.len());
        if end == 0 {
            return self.next().map(String::from).unwrap_or_default();
        }
        let name = self.rest[..end].to_owned();
        self.rest = &self.rest[end..];
        name
    }

    /// The raw content of the next group.
    fn raw(&mut self) -> Result<String, String> {
        self.skip();
        if self.peek() != Some('{') {
            return Ok(self.next().map(String::from).unwrap_or_default());
        }
        let mut depth = 0;
        for (at, value) in self.rest.char_indices() {
            match value {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                let text = self.rest[1..at].to_owned();
                self.rest = &self.rest[at + 1..];
                return Ok(text);
            }
        }
        Err("a '{' has no matching '}'".into())
    }

    /// The next group or symbol.
    fn argument(&mut self) -> Result<Term, String> {
        self.skip();
        if self.peek() == Some('{') {
            self.next();
            let row = self.row(&['}'])?;
            self.next()
                .ok_or_else(|| "a '{' has no matching '}'".to_owned())?;
            Ok(row)
        } else {
            self.term()?
                .ok_or_else(|| "an argument is missing at the end".to_owned())
        }
    }

    fn row(&mut self, stops: &[char]) -> Result<Term, String> {
        self.depth += 1;
        if self.depth > 40 {
            return Err("it is nested too deep".into());
        }
        let mut terms: Vec<Term> = Vec::new();
        loop {
            self.skip();
            let Some(value) = self.peek() else { break };
            if stops.contains(&value)
                || self.rest.starts_with("\\right") && !self.rest.starts_with("\\rightarrow")
                || self.rest.starts_with("\\end")
                || self.rest.starts_with("\\\\")
            {
                break;
            }
            if matches!(value, '^' | '_' | '\'') {
                self.next();
                let script = if value == '\'' {
                    Term::Atom("′".into(), false, 0.0)
                } else {
                    self.argument()?
                };
                let base = terms.pop().unwrap_or(Term::Row(Vec::new()));
                let (base, mut above, mut below) = match base {
                    Term::Scripts(base, above, below) => (base, above, below),
                    base => (Box::new(base), None, None),
                };
                let slot = if value == '_' { &mut below } else { &mut above };
                *slot = Some(Box::new(match slot.take() {
                    Some(previous) => Term::Row(vec![*previous, script]),
                    None => script,
                }));
                terms.push(Term::Scripts(base, above, below));
                continue;
            }
            if let Some(term) = self.term()? {
                terms.push(term);
            }
        }
        self.depth -= 1;
        Ok(if terms.len() == 1 {
            terms.remove(0)
        } else {
            Term::Row(terms)
        })
    }

    fn term(&mut self) -> Result<Option<Term>, String> {
        self.skip();
        let Some(value) = self.next() else {
            return Ok(None);
        };
        Ok(Some(match value {
            '{' => {
                let row = self.row(&['}'])?;
                self.next()
                    .ok_or_else(|| "a '{' has no matching '}'".to_owned())?;
                row
            }
            '}' => return Err("there is a '}' without its '{'".into()),
            '\\' => return self.escaped().map(Some),
            '0'..='9' | '.' => {
                let mut number = String::from(value);
                while let Some(next) = self.peek() {
                    let decimal = matches!(next, '.' | ',')
                        && self
                            .rest
                            .chars()
                            .nth(1)
                            .is_some_and(|next| next.is_ascii_digit());
                    if next.is_ascii_digit() || decimal {
                        number.push(next);
                        self.next();
                    } else {
                        break;
                    }
                }
                Term::Atom(number, false, 0.0)
            }
            '+' => Term::Atom("+".into(), false, 0.2),
            '-' => Term::Atom("−".into(), false, 0.2),
            '*' => Term::Atom("∗".into(), false, 0.2),
            '=' | '<' | '>' | ':' | '≤' | '≥' | '≈' | '≠' | '→' | '×' | '±' => {
                Term::Atom(value.into(), false, 0.26)
            }
            ',' | ';' => Term::Row(vec![
                Term::Atom(value.into(), false, 0.0),
                Term::Space(0.17),
            ]),
            '~' => Term::Space(0.3),
            '&' => Term::Space(0.0),
            value if value.is_alphabetic() => Term::Atom(value.into(), true, 0.0),
            value => Term::Atom(value.into(), false, 0.0),
        }))
    }

    fn escaped(&mut self) -> Result<Term, String> {
        let name = self.command();
        let find = |table: &[(&str, &str)]| {
            table
                .iter()
                .find(|(known, _)| *known == name)
                .map(|(_, symbol)| (*symbol).to_owned())
        };
        if let Some(symbol) = find(SYMBOLS) {
            return Ok(Term::Atom(symbol, false, 0.0));
        }
        if let Some(symbol) = find(OPERATORS) {
            return Ok(Term::Atom(symbol, false, 0.24));
        }
        if let Some(symbol) = find(BIG) {
            let limits = !name.ends_with("int");
            return Ok(Term::Big(symbol, limits));
        }
        if FUNCTIONS.contains(&name.as_str()) {
            let limits = LIMITS.contains(&name.as_str());
            let text = Term::Text(name);
            return Ok(if limits {
                text
            } else {
                Term::Row(vec![text, Term::Space(0.12)])
            });
        }
        Ok(match name.as_str() {
            "frac" | "dfrac" | "tfrac" => {
                Term::Fraction(Box::new(self.argument()?), Box::new(self.argument()?), true)
            }
            "binom" => Term::Fence(
                "(".into(),
                Box::new(Term::Fraction(
                    Box::new(self.argument()?),
                    Box::new(self.argument()?),
                    false,
                )),
                ")".into(),
            ),
            "sqrt" => {
                self.skip();
                let degree = if self.peek() == Some('[') {
                    self.next();
                    let row = self.row(&[']'])?;
                    self.next();
                    Some(Box::new(row))
                } else {
                    None
                };
                Term::Root(degree, Box::new(self.argument()?))
            }
            "text" | "textrm" | "mathrm" | "operatorname" | "textit" | "mbox" => {
                Term::Text(self.raw()?)
            }
            "mathbf" | "textbf" | "boldsymbol" | "bm" => Term::Bold(self.raw()?),
            "mathbb" => Term::Atom(self.raw()?.chars().map(double_struck).collect(), false, 0.0),
            "mathcal" | "mathit" | "mathsf" => self.argument()?,
            "hat" | "widehat" => Term::Accent(Box::new(self.argument()?), '^'),
            "bar" | "overline" => Term::Accent(Box::new(self.argument()?), '-'),
            "vec" => Term::Accent(Box::new(self.argument()?), '>'),
            "dot" => Term::Accent(Box::new(self.argument()?), '.'),
            "tilde" => Term::Accent(Box::new(self.argument()?), '~'),
            "left" => {
                let open = self.fence();
                let inner = self.row(&[])?;
                if !self.rest.starts_with("\\right") {
                    return Err("\\left has no \\right".into());
                }
                self.rest = &self.rest["\\right".len()..];
                let close = self.fence();
                Term::Fence(open, Box::new(inner), close)
            }
            "begin" => self.grid()?,
            "," | "thinspace" => Term::Space(0.17),
            ":" | "medspace" => Term::Space(0.22),
            ";" | " " | "thickspace" => Term::Space(0.28),
            "!" => Term::Space(-0.17),
            "quad" => Term::Space(1.0),
            "qquad" => Term::Space(2.0),
            "displaystyle" | "textstyle" | "limits" | "nolimits" | "big" | "Big" | "bigl"
            | "bigr" | "Bigl" | "Bigr" => Term::Space(0.0),
            _ => return Err(format!("the command \\{name} is not supported")),
        })
    }

    fn fence(&mut self) -> String {
        self.skip();
        match self.next() {
            Some('.') | None => String::new(),
            Some('\\') => {
                let name = self.command();
                SYMBOLS
                    .iter()
                    .find(|(known, _)| *known == name)
                    .map_or(name, |(_, symbol)| (*symbol).to_owned())
            }
            Some(value) => value.into(),
        }
    }

    fn grid(&mut self) -> Result<Term, String> {
        let name = self.raw()?;
        if name == "array" {
            self.raw()?;
        }
        let mut rows = vec![Vec::new()];
        loop {
            let cell = self.row(&['&'])?;
            if let Some(row) = rows.last_mut() {
                row.push(cell);
            }
            if self.rest.starts_with("\\\\") {
                self.rest = &self.rest[2..];
                rows.push(Vec::new());
            } else if self.rest.starts_with("\\end") {
                self.rest = &self.rest["\\end".len()..];
                self.raw()?;
                break;
            } else if self.next().is_none() {
                return Err(format!("\\begin{{{name}}} has no \\end"));
            }
        }
        rows.retain(|row| row.iter().any(|cell| *cell != Term::Row(Vec::new())));
        let aligned = name.starts_with("align") || name == "aligned" || name == "split";
        let grid = Box::new(Term::Grid(rows, name == "cases" || aligned));
        let fences = match name.trim_end_matches('*') {
            "pmatrix" => ("(", ")"),
            "bmatrix" => ("[", "]"),
            "Bmatrix" => ("{", "}"),
            "vmatrix" => ("|", "|"),
            "Vmatrix" => ("‖", "‖"),
            "cases" => ("{", ""),
            "matrix" | "array" | "align" | "aligned" | "split" | "gather" | "gathered"
            | "equation" => return Ok(*grid),
            _ => return Err(format!("the environment '{name}' is not supported")),
        };
        Ok(Term::Fence(fences.0.into(), grid, fences.1.into()))
    }
}

fn double_struck(value: char) -> char {
    match value {
        'C' => 'ℂ',
        'H' => 'ℍ',
        'N' => 'ℕ',
        'P' => 'ℙ',
        'Q' => 'ℚ',
        'R' => 'ℝ',
        'Z' => 'ℤ',
        'A'..='Z' => char::from_u32(0x1d538 + (value as u32 - 'A' as u32)).unwrap_or(value),
        value => value,
    }
}

/// Slanted letters of the mathematical alphabet.
fn slanted(value: char) -> char {
    let code = match value {
        'h' => 0x210e,
        'a'..='z' => 0x1d44e + (value as u32 - 'a' as u32),
        'A'..='Z' => 0x1d434 + (value as u32 - 'A' as u32),
        _ => return value,
    };
    char::from_u32(code).unwrap_or(value)
}

fn parse(source: &str) -> Result<Term, String> {
    let mut reader = Reader {
        rest: source,
        depth: 0,
    };
    let row = reader.row(&[])?;
    if reader.rest.is_empty() {
        return Ok(row);
    }
    // Loose lines are the same as an aligned block.
    let source = format!("\\begin{{aligned}}{source}\\end{{aligned}}");
    let mut reader = Reader {
        rest: &source,
        depth: 0,
    };
    let row = reader.row(&[])?;
    if reader.rest.is_empty() {
        Ok(row)
    } else {
        Err(format!(
            "unexpected '{}'",
            reader.rest.chars().take(12).collect::<String>()
        ))
    }
}

struct Pencil<'a> {
    composer: &'a mut Composer,
    face: &'static fonts::Face,
    text: &'static fonts::Face,
    bold: &'static fonts::Face,
    color: Color,
}

fn empty() -> InlineBox {
    InlineBox {
        items: Vec::new(),
        width: 0.0,
        ascent: 0.0,
        descent: 0.0,
    }
}

impl InlineBox {
    fn put(&mut self, other: InlineBox, dx: f32, dy: f32) {
        self.items
            .extend(other.items.into_iter().map(|item| item.moved(dx, dy)));
        self.width = self.width.max(dx + other.width);
        self.ascent = self.ascent.max(other.ascent - dy);
        self.descent = self.descent.max(other.descent + dy);
    }
}

impl Pencil<'_> {
    /// Height of the axis of fractions and signs.
    const AXIS: f32 = 0.26;

    fn letters(&mut self, text: &str, face: &'static fonts::Face, size: f32) -> InlineBox {
        let shaped = self.composer.shape(text, face, 400, false);
        let mut result = empty();
        for (face, text, glyphs) in &shaped.parts {
            let (above, below) = face.extent(text);
            result.ascent = result.ascent.max(above * size);
            result.descent = result.descent.max(below * size);
            result.items.push(Item::new(
                result.width,
                0.0,
                None,
                Kind::Text(Rc::new(TextRun {
                    face,
                    text: text.clone(),
                    glyphs: glyphs.clone(),
                    size,
                    color: self.color,
                })),
            ));
            result.width += glyphs.iter().map(|glyph| glyph.x_advance).sum::<f32>() * size;
        }
        result
    }

    fn row(&mut self, terms: &[Term], size: f32, display: bool) -> InlineBox {
        let mut result = empty();
        let mut previous_binary = true;
        for term in terms {
            // A sign at the start belongs to its number.
            let part = match term {
                Term::Atom(text, false, _)
                    if previous_binary && matches!(text.as_str(), "+" | "−" | "±" | "∓") =>
                {
                    self.draw(&Term::Atom(text.clone(), false, 0.0), size, display)
                }
                term => self.draw(term, size, display),
            };
            previous_binary = matches!(term, Term::Atom(text, _, space)
                if *space > 0.0 || matches!(text.as_str(), "(" | "["));
            let x = result.width;
            result.put(part, x, 0.0);
        }
        result
    }

    fn line(&self, x: f32, y: f32, width: f32, size: f32) -> Item {
        Item::rule(x, y, width, (size * 0.05).max(0.45), self.color)
    }

    fn draw(&mut self, term: &Term, size: f32, display: bool) -> InlineBox {
        let small = (size * 0.7).max(4.5);
        match term {
            Term::Atom(text, variable, space) => {
                let text: String = if *variable {
                    text.chars().map(slanted).collect()
                } else {
                    text.clone()
                };
                let part = self.letters(&text, self.face, size);
                let pad = space * size;
                let width = part.width + pad * 2.0;
                let mut result = empty();
                result.put(part, pad, 0.0);
                result.width = width;
                result
            }
            Term::Text(text) => self.letters(text, self.text, size),
            Term::Bold(text) => self.letters(text, self.bold, size),
            Term::Big(symbol, _) => {
                let scale = if display { 1.6 } else { 1.15 };
                let part = self.letters(symbol, self.face, size * scale);
                // Centered on the axis.
                let shift = (part.ascent - part.descent) / 2.0 - Self::AXIS * size;
                let width = part.width + size * 0.1;
                let mut result = empty();
                result.put(part, 0.0, shift);
                result.width = width;
                result
            }
            Term::Space(width) => InlineBox {
                width: width * size,
                ..empty()
            },
            Term::Row(terms) => self.row(terms, size, display),
            Term::Fraction(top, bottom, ruled) => {
                let inner = if display { size } else { small };
                let top = self.draw(top, inner, false);
                let bottom = self.draw(bottom, inner, false);
                let pad = size * 0.12;
                let width = top.width.max(bottom.width) + pad * 2.0;
                let axis = -Self::AXIS * size;
                let gap = size * 0.16;
                let mut result = empty();
                let (top_x, bottom_x) = ((width - top.width) / 2.0, (width - bottom.width) / 2.0);
                let (up, down) = (axis - gap - top.descent, axis + gap + bottom.ascent);
                result.put(top, top_x, up);
                result.put(bottom, bottom_x, down);
                if *ruled {
                    result.items.push(self.line(0.0, axis, width, size));
                }
                result.width = width + size * 0.06;
                result
            }
            Term::Root(degree, inner) => {
                let inner = self.draw(inner, size, false);
                let top = inner.ascent.max(size * 0.5) + size * 0.16;
                let bottom = inner.descent.max(size * 0.05);
                let mut result = empty();
                let mut x = 0.0;
                if let Some(degree) = degree {
                    let degree = self.draw(degree, size * 0.55, false);
                    x = (degree.width - size * 0.22).max(0.0);
                    let lift = -(top * 0.5) - degree.descent;
                    result.put(degree, 0.0, lift);
                }
                let start = x + size * 0.55;
                let width = inner.width;
                let look = Look::line(self.color, (size * 0.055).max(0.5));
                result.items.push(Item::path(
                    0.0,
                    0.0,
                    vec![
                        Segment::Move(x, -size * 0.22),
                        Segment::Line(x + size * 0.12, -size * 0.3),
                        Segment::Line(x + size * 0.3, bottom),
                        Segment::Line(start - size * 0.05, -top),
                        Segment::Line(start + width + size * 0.08, -top),
                    ],
                    look,
                ));
                result.put(inner, start, 0.0);
                result.width = start + width + size * 0.12;
                result.ascent = result.ascent.max(top + size * 0.05);
                result
            }
            Term::Scripts(base, above, below) => {
                let limits = display
                    && match base.as_ref() {
                        Term::Big(_, limits) => *limits,
                        Term::Text(name) => LIMITS.contains(&name.as_str()),
                        _ => false,
                    };
                let base = self.draw(base, size, display);
                let above = above.as_ref().map(|term| self.draw(term, small, false));
                let below = below.as_ref().map(|term| self.draw(term, small, false));
                let mut result = empty();
                if limits {
                    let width = [Some(&base), above.as_ref(), below.as_ref()]
                        .into_iter()
                        .flatten()
                        .map(|part| part.width)
                        .fold(0.0, f32::max);
                    let gap = size * 0.14;
                    let (top, bottom) = (base.ascent, base.descent);
                    let x = (width - base.width) / 2.0;
                    result.put(base, x, 0.0);
                    if let Some(part) = above {
                        let (x, y) = ((width - part.width) / 2.0, -top - gap - part.descent);
                        result.put(part, x, y);
                    }
                    if let Some(part) = below {
                        let (x, y) = ((width - part.width) / 2.0, bottom + gap + part.ascent);
                        result.put(part, x, y);
                    }
                    result.width = width + size * 0.12;
                    return result;
                }
                let (top, bottom, x) = (base.ascent, base.descent, base.width + size * 0.04);
                result.put(base, 0.0, 0.0);
                let up = (top - small * 0.42).max(size * 0.36);
                let mut down = (bottom + small * 0.1).max(size * 0.17);
                if let (Some(above), Some(below)) = (&above, &below) {
                    let gap = (up - above.descent) - (below.ascent - down);
                    down += (size * 0.12 - gap).max(0.0);
                }
                if let Some(part) = above {
                    result.put(part, x, -up);
                }
                if let Some(part) = below {
                    result.put(part, x, down);
                }
                result.width += size * 0.05;
                result
            }
            Term::Fence(open, inner, close) => {
                let inner = self.draw(inner, size, display);
                let axis = Self::AXIS * size;
                let reach = (inner.ascent - axis).max(inner.descent + axis) + size * 0.08;
                let mut result = empty();
                let mut x = 0.0;
                let side = |pencil: &mut Self, symbol: &str, x: f32, result: &mut InlineBox| {
                    if symbol.is_empty() {
                        return x;
                    }
                    let (above, below) = pencil.face.extent(symbol);
                    let scale = (reach * 2.0 / (above + below).max(0.1)).max(size);
                    let part = pencil.letters(symbol, pencil.face, scale);
                    let shift = (part.ascent - part.descent) / 2.0 - axis;
                    let width = part.width;
                    result.put(part, x, shift);
                    x + width
                };
                x = side(self, open, x, &mut result);
                let width = inner.width;
                result.put(inner, x, 0.0);
                x = side(self, close, x + width, &mut result);
                result.width = x;
                result
            }
            Term::Grid(rows, left) => {
                let cells: Vec<Vec<InlineBox>> = rows
                    .iter()
                    .map(|row| {
                        row.iter()
                            .map(|cell| self.draw(cell, size, false))
                            .collect()
                    })
                    .collect();
                let columns = cells.iter().map(Vec::len).max().unwrap_or(0);
                let widths: Vec<f32> = (0..columns)
                    .map(|column| {
                        cells
                            .iter()
                            .filter_map(|row| row.get(column))
                            .map(|cell| cell.width)
                            .fold(0.0, f32::max)
                    })
                    .collect();
                let gap = size * 0.42;
                let heights: Vec<(f32, f32)> = cells
                    .iter()
                    .map(|row| {
                        row.iter()
                            .fold((size * 0.6, size * 0.15), |(up, down), cell| {
                                (up.max(cell.ascent), down.max(cell.descent))
                            })
                    })
                    .collect();
                let total: f32 = heights.iter().map(|(up, down)| up + down).sum::<f32>()
                    + gap * heights.len().saturating_sub(1) as f32;
                let mut y = -total / 2.0 - Self::AXIS * size;
                let mut result = empty();
                // Aligned equations meet at the sign; matrices leave space between columns.
                let equation = *left && is_equation(rows);
                let space = if equation { 0.0 } else { size * 0.9 };
                for (row, (up, down)) in cells.into_iter().zip(heights) {
                    let mut x = 0.0;
                    for (column, cell) in row.into_iter().enumerate() {
                        let free = widths[column] - cell.width;
                        let offset = if !*left {
                            free / 2.0
                        } else if equation && column % 2 == 0 {
                            free
                        } else {
                            0.0
                        };
                        result.put(cell, x + offset, y + up);
                        x += widths[column] + space;
                    }
                    y += up + down + gap;
                }
                result
            }
            Term::Accent(inner, mark) => {
                let mut part = self.draw(inner, size, false);
                let y = -part.ascent - size * 0.12;
                let (width, middle) = (part.width, part.width / 2.0);
                let look = Look::line(self.color, (size * 0.05).max(0.45));
                let half = (width / 2.0).min(size * 0.24);
                match mark {
                    '-' => part.items.push(self.line(0.0, y, width, size)),
                    '.' => part.items.push(Item::circle(
                        middle,
                        y - size * 0.02,
                        size * 0.055,
                        Look::fill(self.color),
                    )),
                    '^' => part.items.push(Item::path(
                        middle,
                        y,
                        vec![
                            Segment::Move(-half, size * 0.04),
                            Segment::Line(0.0, -size * 0.1),
                            Segment::Line(half, size * 0.04),
                        ],
                        look,
                    )),
                    '~' => part.items.push(Item::path(
                        middle,
                        y,
                        vec![
                            Segment::Move(-half, size * 0.03),
                            Segment::Curve(
                                -half * 0.3,
                                -size * 0.16,
                                half * 0.3,
                                size * 0.12,
                                half,
                                -size * 0.05,
                            ),
                        ],
                        look,
                    )),
                    _ => part.items.push(Item::path(
                        middle,
                        y,
                        vec![
                            Segment::Move(-half - size * 0.06, 0.0),
                            Segment::Line(half + size * 0.06, 0.0),
                            Segment::Move(half - size * 0.05, -size * 0.07),
                            Segment::Line(half + size * 0.06, 0.0),
                            Segment::Line(half - size * 0.05, size * 0.07),
                        ],
                        look,
                    )),
                }
                part.ascent += size * 0.24;
                part
            }
        }
    }
}

/// The second column starts with a relation, like `= b`.
fn is_equation(rows: &[Vec<Term>]) -> bool {
    rows.iter().any(|row| {
        let first = match row.get(1) {
            Some(Term::Row(terms)) => terms.first(),
            term => term,
        };
        matches!(first, Some(Term::Atom(_, false, space)) if *space > 0.0)
    })
}

impl Composer {
    pub fn formula(
        &mut self,
        source: &str,
        size: f32,
        color: Color,
        display: bool,
    ) -> Result<InlineBox, String> {
        let term = parse(source.trim())
            .map_err(|error| format!("The formula '{}': {error}.", source.trim()))?;
        let math = fonts::face(&["Cambria Math".to_owned()], 400, false, false)?;
        let text = fonts::face(&["Cambria".to_owned()], 400, false, false)?;
        let bold = fonts::face(&["Cambria".to_owned()], 700, false, false)?;
        let mut pencil = Pencil {
            composer: self,
            face: math,
            text,
            bold,
            color,
        };
        // Cambria looks smaller than the text around it.
        Ok(pencil.draw(&term, size * 1.06, display))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formulas_are_understood() {
        for source in [
            r"E = mc^2",
            r"\frac{-b \pm \sqrt{b^2 - 4ac}}{2a}",
            r"\sum_{i=1}^{n} x_i^2 \leq \int_0^\infty e^{-x}\,dx",
            r"\left( \frac{a}{b} \right)^{2}",
            r"A = \begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}",
            r"f(x) = \begin{cases} x & x > 0 \\ 0 & \text{si no} \end{cases}",
            r"\lim_{x \to 0} \frac{\sin x}{x} = 1",
            r"a &= b \\ c &= d",
            r"\vec{v} \cdot \hat{n}, x' \in \mathbb{R}",
        ] {
            assert!(parse(source).is_ok(), "{source}: {:?}", parse(source));
        }
        for source in [r"\frac{a", r"\left( a", r"\noexiste", "}"] {
            assert!(parse(source).is_err(), "{source}");
        }
    }
}

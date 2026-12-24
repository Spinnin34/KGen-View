//! Charts drawn as vectors: one axis, thin marks, quiet grid and direct labels where they fit.
use serde_json::Value;

use super::{
    Chunk, Color, Composer, Item, Look, Role, Scope, Style,
    draw::{Dash, Line, Segment},
    flow,
    json::Fields,
    plain,
    text::Align,
    theme::SERIES,
    words,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Form {
    Column,
    Stacked,
    Bar,
    StackedBar,
    Line,
    Area,
    Pie,
    Donut,
    Scatter,
}

const FORMS: [(&str, Form); 10] = [
    ("column", Form::Column),
    ("bar", Form::Column),
    ("stacked", Form::Stacked),
    ("hbar", Form::Bar),
    ("stacked_hbar", Form::StackedBar),
    ("line", Form::Line),
    ("area", Form::Area),
    ("pie", Form::Pie),
    ("donut", Form::Donut),
    ("scatter", Form::Scatter),
];

struct Series {
    name: String,
    values: Vec<Option<f32>>,
    points: Vec<(f32, f32)>,
    color: Color,
    /// The last value joins several parts.
    joined: bool,
}

struct Format {
    prefix: String,
    suffix: String,
    decimals: Option<usize>,
    compact: bool,
    lang: String,
}

impl Format {
    fn text(&self, value: f32) -> String {
        let value = f64::from(value);
        let size = value.abs();
        let (scaled, unit) = if self.compact && size >= 1.0e9 {
            (value / 1.0e9, " B")
        } else if self.compact && size >= 1.0e6 {
            (value / 1.0e6, " M")
        } else if self.compact && size >= 1.0e4 {
            (value / 1.0e3, "K")
        } else {
            (value, "")
        };
        let decimals = self
            .decimals
            .filter(|_| unit.is_empty())
            .unwrap_or_else(|| {
                let near = |decimals: i32| {
                    let scale = 10_f64.powi(decimals);
                    ((scaled * scale).round() / scale - scaled).abs()
                        < scaled.abs().max(1.0) * 1.0e-5
                };
                (0..3).find(|decimals| near(*decimals)).unwrap_or(2) as usize
            });
        let text = format!("{:.decimals$}", scaled.abs());
        let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
        let comma = words::decimal(&self.lang) == ',';
        let mut grouped = String::new();
        for (index, digit) in whole.chars().enumerate() {
            let left = whole.len() - index;
            if index > 0 && left % 3 == 0 {
                grouped.push(if comma { '.' } else { ',' });
            }
            grouped.push(digit);
        }
        let sign = if scaled < 0.0
            && text
                .chars()
                .any(|digit| digit.is_ascii_digit() && digit != '0')
        {
            "−"
        } else {
            ""
        };
        let part = if part.is_empty() {
            String::new()
        } else {
            format!("{}{part}", if comma { ',' } else { '.' })
        };
        format!("{sign}{}{grouped}{part}{unit}{}", self.prefix, self.suffix)
    }
}

/// Round limits and step for an axis.
fn axis(low: f32, high: f32, count: f32) -> (f32, f32, f32) {
    let (mut low, mut high) = (low, high);
    if high - low < f32::EPSILON * high.abs().max(1.0) {
        high += high.abs().max(1.0) * 0.5;
        low -= if low == 0.0 { 0.0 } else { low.abs() * 0.5 };
    }
    let raw = (high - low) / count;
    let power = 10_f32.powf(raw.log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|part| part * power)
        .find(|step| *step >= raw * 0.999)
        .unwrap_or(raw);
    (
        (low / step + 1.0e-4).floor() * step,
        (high / step - 1.0e-4).ceil() * step,
        step,
    )
}

/// Column or bar with its data end rounded.
fn bar(x: f32, y: f32, width: f32, height: f32, end: Side, color: Color) -> Item {
    let mut item = Item::rect(x, y, width, height, 0.0, Look::fill(color));
    if let super::Kind::Rect { radius, .. } = &mut item.kind {
        let r = 3.0;
        *radius = match end {
            Side::Top => [r, r, 0.0, 0.0],
            Side::Bottom => [0.0, 0.0, r, r],
            Side::Right => [0.0, r, r, 0.0],
            Side::Left => [r, 0.0, 0.0, r],
            Side::Flat => [0.0; 4],
        };
    }
    item
}

#[derive(Clone, Copy)]
enum Side {
    Top,
    Bottom,
    Left,
    Right,
    Flat,
}

fn numbers(value: &Value, path: &str) -> Result<Vec<Option<f32>>, String> {
    value
        .as_array()
        .ok_or_else(|| format!("{path} must be a list of numbers."))?
        .iter()
        .map(|value| match value {
            Value::Null => Ok(None),
            value => value
                .as_f64()
                .map(|value| Some(value as f32))
                .filter(|value| value.is_some_and(f32::is_finite))
                .ok_or_else(|| format!("{path} must contain only numbers or null.")),
        })
        .collect()
}

struct Plot {
    width: f32,
    height: f32,
    style: Style,
    line: Color,
    paper: Color,
    ink: Color,
    gap: f32,
}

impl Composer {
    /// A small line without axes.
    pub(super) fn spark(&self, values: &[f32], width: f32, height: f32, paper: Color) -> Chunk {
        let low = values.iter().copied().fold(f32::INFINITY, f32::min);
        let high = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let range = (high - low).max(f32::EPSILON);
        let inner = height - 8.0;
        let at = |index: usize, value: f32| {
            (
                2.0 + (width - 6.0) * index as f32 / (values.len() - 1) as f32,
                4.0 + inner * (1.0 - (value - low) / range),
            )
        };
        let segments = values
            .iter()
            .enumerate()
            .map(|(index, value)| {
                let (x, y) = at(index, *value);
                if index == 0 {
                    Segment::Move(x, y)
                } else {
                    Segment::Line(x, y)
                }
            })
            .collect();
        let (x, y) = at(values.len() - 1, values[values.len() - 1]);
        let color = self.theme.accent;
        Chunk {
            gap: 4.0,
            height,
            items: vec![
                Item::path(0.0, 0.0, segments, Look::line(color, 1.4)),
                Item::circle(x, y, 3.4, Look::fill(paper)),
                Item::circle(x, y, 2.2, Look::fill(color)),
            ],
            ..Chunk::default()
        }
    }

    fn series(
        &mut self,
        fields: &mut Fields<'_>,
        form: Form,
        labels: &mut Vec<String>,
    ) -> Result<Vec<Series>, String> {
        let round = matches!(form, Form::Pie | Form::Donut);
        let mut list = Vec::new();
        if let Some(data) = fields.list("data")? {
            let mut values = Vec::new();
            for (index, value) in data.iter().enumerate() {
                let path = format!("{}[{index}]", fields.at("data"));
                let (label, amount) = match value {
                    Value::Array(pair) if pair.len() == 2 => (pair[0].clone(), pair[1].as_f64()),
                    value => (
                        value.get("label").cloned().unwrap_or_default(),
                        value.get("value").and_then(Value::as_f64),
                    ),
                };
                labels.push(plain(&self.spans(&label, &path)?));
                values.push(Some(amount.ok_or_else(|| {
                    format!("{path} must be {{\"label\", \"value\"}} or [label, value].")
                })? as f32));
            }
            list.push(Series {
                name: String::new(),
                values,
                points: Vec::new(),
                color: self.theme.accent,
                joined: false,
            });
        }
        if let Some(series) = fields.list("series")? {
            for (index, value) in series.iter().enumerate() {
                let warnings = self.warnings.clone();
                let path = format!("{}[{index}]", fields.at("series"));
                let mut one = Fields::new(value, path.clone(), &warnings)?;
                let name = one.text("name")?.unwrap_or_default().to_owned();
                let mut entry = Series {
                    name,
                    values: Vec::new(),
                    points: Vec::new(),
                    color: one
                        .color("color")?
                        .unwrap_or(SERIES[index.min(SERIES.len() - 1)]),
                    joined: false,
                };
                if form == Form::Scatter {
                    for (at, point) in one.required_list("points")?.iter().enumerate() {
                        let axis = |index: usize| point.get(index).and_then(Value::as_f64);
                        let (Some(x), Some(y)) = (axis(0), axis(1)) else {
                            return Err(format!("{path}.points[{at}] must be [x, y]."));
                        };
                        entry.points.push((x as f32, y as f32));
                    }
                } else {
                    let values = one
                        .take("values")
                        .ok_or_else(|| format!("{path}.values is required."))?;
                    entry.values = numbers(values, &format!("{path}.values"))?;
                }
                one.finish();
                list.push(entry);
            }
        }
        if list.is_empty() {
            return Err(format!(
                "{} is required: [{{\"label\", \"value\"}}], or 'labels' and 'series'.",
                fields.at("data")
            ));
        }
        if form == Form::Scatter {
            if list.len() > 3 {
                fields.warn(
                    "more than 3 groups of points are hard to tell apart; use several charts."
                        .into(),
                );
            }
            return Ok(list);
        }
        let count = labels.len();
        for (index, series) in list.iter_mut().enumerate() {
            if series.values.len() != count {
                return Err(format!(
                    "{}[{index}] has {} values and there are {count} labels.",
                    fields.at("series"),
                    series.values.len()
                ));
            }
        }
        if list.len() == 1 && !round && fields.take("series").is_none() {
            list[0].color = self.theme.accent;
        }
        let other = words::get(&self.lang, "other").to_owned();
        if list.len() > SERIES.len() {
            if matches!(form, Form::Stacked | Form::StackedBar) {
                // More hues could not be told apart.
                let rest = list.split_off(SERIES.len() - 1);
                let values = (0..count)
                    .map(|at| Some(rest.iter().filter_map(|series| series.values[at]).sum()))
                    .collect();
                list.push(Series {
                    name: other,
                    values,
                    points: Vec::new(),
                    color: self.theme.muted,
                    joined: false,
                });
            } else {
                return Err(format!(
                    "a chart admits up to {} series; use several charts.",
                    SERIES.len()
                ));
            }
        } else if round && count > SERIES.len() {
            let values = &mut list[0].values;
            let rest: f32 = values
                .split_off(SERIES.len() - 1)
                .into_iter()
                .flatten()
                .sum();
            values.push(Some(rest));
            list[0].joined = true;
            labels.truncate(SERIES.len() - 1);
            labels.push(other);
            fields.warn("the smallest parts are joined: a pie admits up to 8. A bar chart would show them all.".into());
        }
        Ok(list)
    }

    pub(super) fn chart(
        &mut self,
        fields: &mut Fields<'_>,
        scope: Scope,
    ) -> Result<Vec<Chunk>, String> {
        let form = fields
            .choice("kind", &FORMS)?
            .ok_or_else(|| format!("{} is required.", fields.at("kind")))?;
        let mut labels: Vec<String> = Vec::new();
        if let Some(list) = fields.list("labels")? {
            for value in list {
                labels.push(plain(&self.spans(value, "labels")?));
            }
        }
        let series = self.series(fields, form, &mut labels)?;
        let format = Format {
            prefix: fields.text("prefix")?.unwrap_or_default().to_owned(),
            suffix: fields.text("suffix")?.unwrap_or_default().to_owned(),
            decimals: fields
                .number("decimals", 0.0..=6.0)?
                .map(|value| value as usize),
            compact: fields.flag("compact")?.unwrap_or_else(|| {
                series
                    .iter()
                    .flat_map(|series| series.values.iter().flatten())
                    .any(|value| value.abs() >= 1.0e5)
            }),
            lang: self.lang.clone(),
        };
        let theme = self.theme.clone();
        let size = scope.size * 0.84;
        let base = self
            .style(scope)
            .align(Align::Left)
            .size(size)
            .color(self.quiet(scope))
            .leading(1.3);
        let title = fields.text("title")?.map(str::to_owned);
        let subtitle = fields.text("subtitle")?.map(str::to_owned);
        let alt = match fields.text("alt")? {
            Some(alt) => alt.to_owned(),
            None => describe(title.as_deref(), &labels, &series, &format),
        };
        let mut chunks = Vec::new();
        let head = [
            (
                title,
                base.size(scope.size * 1.05).weight(600).color(scope.ink),
            ),
            (subtitle, base.size(scope.size * 0.9)),
        ];
        for (text, style) in head {
            if let Some(text) = text {
                let node = self.tree.add(scope.node, Role::Paragraph);
                let spans = super::text::parse_inline(&text);
                chunks.extend(self.paragraph(&spans, &style, scope.width, node, 1.0)?);
            }
        }
        let node = self.tree.add(scope.node, Role::Figure(alt));
        let round = matches!(form, Form::Pie | Form::Donut);
        if series.len() > 1 {
            let entries: Vec<_> = series
                .iter()
                .map(|series| (series.name.clone(), series.color))
                .collect();
            if entries.iter().any(|(name, _)| name.is_empty()) {
                fields.warn("give a 'name' to every series: the legend needs it.".into());
            }
            chunks.push(self.legend(&entries, matches!(form, Form::Line), scope.width, &base)?);
        }
        let rows = labels.len() as f32;
        let default = match form {
            Form::Bar => rows * (series.len() as f32 * 14.0 + 12.0) + 6.0,
            Form::StackedBar => rows * 28.0 + 26.0,
            Form::Pie | Form::Donut => 180.0,
            _ => 210.0,
        } * (scope.size / 10.0).max(0.8);
        let height = fields
            .number("height", 50.0..=1200.0)?
            .unwrap_or(default)
            .min(self.page_height * 0.8);
        let plot = Plot {
            width: scope.width,
            height,
            style: base,
            line: if scope.paper == theme.paper {
                theme.line
            } else {
                scope.ink.mix(scope.paper, 0.75)
            },
            paper: scope.paper,
            ink: scope.ink,
            gap: 1.6,
        };
        let shown = fields.flag("values")?;
        let target = match fields.take("target") {
            None => None,
            Some(value) if value.is_number() => {
                value.as_f64().map(|value| (value as f32, String::new()))
            }
            Some(value) => {
                let mut target = fields.child("target", value)?;
                let amount = target
                    .number("value", f32::MIN..=f32::MAX)?
                    .ok_or("target.value is required.")?;
                let label = target.text("label")?.unwrap_or_default().to_owned();
                target.finish();
                Some((amount, label))
            }
        };
        let limits = (
            fields.number("min", f32::MIN..=f32::MAX)?,
            fields.number("max", f32::MIN..=f32::MAX)?,
        );
        let items = match form {
            Form::Pie | Form::Donut => {
                if series.len() > 1 || series[0].values.iter().flatten().any(|value| *value < 0.0) {
                    return Err("a pie needs a single series without negative values.".into());
                }
                self.pie(&labels, &series[0], &format, &plot, form == Form::Donut)?
            }
            Form::Bar | Form::StackedBar => self.bars(
                &labels,
                &series,
                &format,
                &plot,
                form == Form::StackedBar,
                shown,
            )?,
            _ => self.columns_chart(
                &labels, &series, &format, &plot, form, shown, target, limits,
            )?,
        };
        if round && fields.take("target").is_some() {
            fields.warn("a pie has no target.".into());
        }
        let items = items
            .into_iter()
            .map(|item| item.tagged(Some(node)))
            .collect();
        for chunk in &mut chunks {
            for item in &mut chunk.items {
                // The legend belongs to the figure.
                if item.node.is_none() {
                    item.node = Some(node);
                }
            }
        }
        chunks.push(Chunk {
            gap: if chunks.is_empty() {
                0.0
            } else {
                scope.size * 0.7
            },
            height,
            items,
            ..Chunk::default()
        });
        let column = flow::build(&chunks, &[]);
        let chunk = Chunk {
            height: column.height,
            items: column.items,
            ..Chunk::default()
        };
        self.with_caption(chunk, fields, scope)
    }

    fn legend(
        &mut self,
        entries: &[(String, Color)],
        lines: bool,
        width: f32,
        style: &Style,
    ) -> Result<Chunk, String> {
        let mut items = Vec::new();
        let (mut x, mut y) = (0.0, 0.0);
        let row = style.size * 1.6;
        let face = self.face(style.family, 400, false)?;
        let middle = row * 0.5;
        let baseline = middle + face.cap_height * style.size / 2.0;
        for (name, color) in entries {
            let (text, size) = self.label(name, style, 0.0, 0.0, Align::Left, None)?;
            let key = if lines { 14.0 } else { 9.0 };
            let full = key + 5.0 + size + 16.0;
            if x > 0.0 && x + full - 16.0 > width {
                x = 0.0;
                y += row;
            }
            items.push(if lines {
                Item::rect(x, y + middle - 1.0, key, 2.0, 1.0, Look::fill(*color))
            } else {
                Item::rect(x, y + middle - 4.5, key, 9.0, 2.0, Look::fill(*color))
            });
            items.extend(
                text.into_iter()
                    .map(|item| item.moved(x + key + 5.0, y + baseline)),
            );
            x += full;
        }
        Ok(Chunk {
            gap: style.size * 0.7,
            height: y + row,
            items,
            ..Chunk::default()
        })
    }

    fn put(
        &mut self,
        items: &mut Vec<Item>,
        text: &str,
        style: &Style,
        x: f32,
        y: f32,
        align: Align,
    ) -> Result<f32, String> {
        let (label, width) = self.label(text, style, x, y, align, None)?;
        items.extend(label);
        Ok(width)
    }

    #[expect(clippy::too_many_arguments)]
    fn columns_chart(
        &mut self,
        labels: &[String],
        series: &[Series],
        format: &Format,
        plot: &Plot,
        form: Form,
        shown: Option<bool>,
        target: Option<(f32, String)>,
        limits: (Option<f32>, Option<f32>),
    ) -> Result<Vec<Item>, String> {
        let style = &plot.style;
        let count = labels.len();
        let face = self.face(style.family, 400, false)?;
        let half = face.cap_height * style.size / 2.0;
        let scatter = form == Form::Scatter;
        let bars = matches!(form, Form::Column | Form::Stacked);
        let mut low = f32::INFINITY;
        let mut high = f32::NEG_INFINITY;
        let mut note = |value: f32| {
            low = low.min(value);
            high = high.max(value);
        };
        if form == Form::Stacked {
            for at in 0..count {
                let part = |keep: fn(f32) -> bool| {
                    series
                        .iter()
                        .filter_map(|series| series.values[at])
                        .filter(|value| keep(*value))
                        .sum::<f32>()
                };
                note(part(|value| value > 0.0));
                note(part(|value| value < 0.0));
            }
        } else {
            series
                .iter()
                .flat_map(|series| {
                    series
                        .values
                        .iter()
                        .flatten()
                        .copied()
                        .chain(series.points.iter().map(|point| point.1))
                })
                .for_each(&mut note);
        }
        if let Some((value, _)) = &target {
            note(*value);
        }
        if !low.is_finite() {
            return Err("the chart has no values.".into());
        }
        // Lengths only mean something from zero; positions may start elsewhere.
        if bars || form == Form::Area || low > 0.0 && low < high * 0.6 {
            low = low.min(0.0);
            high = high.max(0.0);
        }
        if !bars {
            low = limits.0.unwrap_or(low);
        }
        high = limits.1.map_or(high, |limit| limit.max(high));
        let lowest = low;
        let (mut low, high, step) = axis(low, high, (plot.height / 45.0).clamp(2.0, 6.0));
        if bars && lowest < 0.0 && lowest - low < (high - low) * 0.1 {
            // Room for the values under the bars.
            low -= step;
        }
        let mut ticks = Vec::new();
        let steps = ((high - low) / step).round() as usize;
        for index in 0..=steps.min(20) {
            ticks.push(low + step * index as f32);
        }
        let mut left: f32 = 0.0;
        for tick in &ticks {
            let text = [super::Span::plain(format.text(*tick))];
            left = left.max(self.text_width(&text, style)?);
        }
        left += 8.0;
        let single_line = matches!(form, Form::Line | Form::Area) && series.len() <= 4;
        let mut right: f32 = 6.0;
        if single_line && shown != Some(false) {
            for series in series {
                if let Some(value) = series.values.iter().rev().flatten().next() {
                    let text = [super::Span::plain(format.text(*value))];
                    right = right.max(self.text_width(&text, &style.weight(600))? + 12.0);
                }
            }
        }
        let top = style.size * 1.5;
        let bottom = plot.height - style.size * 1.7;
        let span = plot.width - left - right;
        let y_of = |value: f32| bottom - (value - low) / (high - low) * (bottom - top);
        let mut items = Vec::new();
        let zero = y_of(0.0_f32.clamp(low, high));
        for tick in &ticks {
            let y = y_of(*tick);
            let strong = (y - zero).abs() < 0.1 && bars;
            items.push(Item::rule(
                left,
                y,
                span,
                if strong { 0.9 } else { 0.5 },
                if strong {
                    plot.line.mix(plot.ink, 0.45)
                } else {
                    plot.line
                },
            ));
            self.put(
                &mut items,
                &format.text(*tick),
                style,
                left - 7.0,
                y + half,
                Align::Right,
            )?;
        }
        let band = span / count.max(1) as f32;
        let x_of = |index: usize| {
            if bars || count < 2 {
                left + band * (index as f32 + 0.5)
            } else {
                left + 6.0 + (span - 12.0) * index as f32 / (count - 1) as f32
            }
        };
        if scatter {
            let xs = series
                .iter()
                .flat_map(|series| series.points.iter().map(|point| point.0));
            let (small, large) = xs.fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), x| {
                (a.min(x), b.max(x))
            });
            let small = if small > 0.0 && small < large * 0.6 {
                0.0
            } else {
                small
            };
            let (small, large, step) = axis(small, large, (span / 70.0).clamp(2.0, 8.0));
            let at = |x: f32| left + (x - small) / (large - small) * span;
            let marks = ((large - small) / step).round() as usize;
            let plain_format = Format {
                prefix: String::new(),
                suffix: String::new(),
                decimals: None,
                compact: large.abs() >= 1.0e5,
                lang: format.lang.clone(),
            };
            for index in 0..=marks.min(20) {
                let value = small + step * index as f32;
                self.put(
                    &mut items,
                    &plain_format.text(value),
                    style,
                    at(value),
                    plot.height - style.size * 0.35,
                    Align::Center,
                )?;
            }
            for series in series {
                for (x, y) in &series.points {
                    items.push(Item::circle(at(*x), y_of(*y), 4.0, Look::fill(plot.paper)));
                    items.push(Item::circle(
                        at(*x),
                        y_of(*y),
                        3.0,
                        Look::fill(series.color),
                    ));
                }
            }
        } else {
            // Labels that would touch each other are skipped at a regular pace.
            let mut widest: f32 = 0.0;
            for label in labels {
                widest = widest.max(self.text_width(&[super::Span::plain(label.clone())], style)?);
            }
            let pace = if bars || count < 2 {
                band
            } else {
                (span - 12.0) / (count - 1) as f32
            };
            let every = ((widest + 6.0) / pace).ceil().max(1.0) as usize;
            for (index, label) in labels.iter().enumerate() {
                if index % every != 0 {
                    continue;
                }
                let x = x_of(index);
                let edge = widest / 2.0;
                let (x, align) = if !bars && index == 0 && x - edge < 0.0 {
                    (0.0, Align::Left)
                } else if x + edge > plot.width {
                    (plot.width, Align::Right)
                } else {
                    (x, Align::Center)
                };
                self.put(
                    &mut items,
                    label,
                    style,
                    x,
                    plot.height - style.size * 0.35,
                    align,
                )?;
            }
        }
        if let Some((value, _)) = &target {
            let look = Look {
                fill: None,
                line: Some(Line {
                    color: style.color,
                    width: 1.1,
                    dash: Dash::Dashed,
                }),
                opacity: 1.0,
            };
            items.push(Item::path(
                0.0,
                y_of(*value),
                vec![Segment::Move(left, 0.0), Segment::Line(left + span, 0.0)],
                look,
            ));
        }
        match form {
            Form::Column => {
                let groups = series.len() as f32;
                let room = band * 0.74;
                let thick = ((room - plot.gap * (groups - 1.0)) / groups).clamp(1.0, 26.0);
                let total = thick * groups + plot.gap * (groups - 1.0);
                for (at, series) in series.iter().enumerate() {
                    for (index, value) in series.values.iter().enumerate() {
                        let Some(value) = value else { continue };
                        let x = x_of(index) - total / 2.0 + at as f32 * (thick + plot.gap);
                        let y = y_of(*value);
                        let up = *value >= 0.0;
                        items.push(bar(
                            x,
                            y.min(zero),
                            thick,
                            (zero - y).abs(),
                            if up { Side::Top } else { Side::Bottom },
                            series.color,
                        ));
                        let text = format.text(*value);
                        let wide = self
                            .text_width(&[super::Span::plain(text.clone())], &style.weight(600))?;
                        let fits = wide <= (band / groups).max(thick) - 1.0;
                        if shown.unwrap_or(series_fits(groups, count)) && fits {
                            let y = if up { y - 4.0 } else { y + half * 2.0 + 4.0 };
                            let crossed = target.as_ref().is_some_and(|(value, _)| {
                                let line = y_of(*value);
                                line < y + 2.0 && line > y - half * 2.0 - 2.0
                            });
                            if crossed {
                                items.push(Item::rect(
                                    x + (thick - wide) / 2.0 - 2.0,
                                    y - half * 2.0 - 2.0,
                                    wide + 4.0,
                                    half * 2.0 + 4.0,
                                    2.0,
                                    Look::fill(plot.paper),
                                ));
                            }
                            self.put(
                                &mut items,
                                &text,
                                &style.weight(600).color(plot.ink),
                                x + thick / 2.0,
                                y,
                                Align::Center,
                            )?;
                        }
                    }
                }
            }
            Form::Stacked => {
                let thick = (band * 0.62).min(34.0);
                for index in 0..count {
                    let (mut above, mut below) = (0.0, 0.0);
                    let last = series
                        .iter()
                        .rposition(|series| series.values[index].is_some_and(|value| value > 0.0));
                    let x = x_of(index) - thick / 2.0;
                    for (at, series) in series.iter().enumerate() {
                        let Some(value) = series.values[index].filter(|value| *value != 0.0) else {
                            continue;
                        };
                        let from = if value > 0.0 { &mut above } else { &mut below };
                        let (start, end) = (y_of(*from), y_of(*from + value));
                        *from += value;
                        let gap = if start == zero { 0.0 } else { plot.gap };
                        let tall = ((start - end).abs() - gap).max(0.4);
                        let y = if value > 0.0 { end } else { start + gap };
                        items.push(bar(
                            x,
                            y,
                            thick,
                            tall,
                            if Some(at) == last {
                                Side::Top
                            } else {
                                Side::Flat
                            },
                            series.color,
                        ));
                        let text = format.text(value);
                        let wide = self.text_width(&[super::Span::plain(text.clone())], style)?;
                        if shown == Some(true) && tall > style.size * 1.4 && wide < thick - 4.0 {
                            self.put(
                                &mut items,
                                &text,
                                &style.color(series.color.ink()),
                                x + thick / 2.0,
                                y + tall / 2.0 + half,
                                Align::Center,
                            )?;
                        }
                    }
                    if shown != Some(false) && above > 0.0 && below == 0.0 {
                        let text = format.text(above);
                        let wide = self
                            .text_width(&[super::Span::plain(text.clone())], &style.weight(600))?;
                        if wide < band {
                            self.put(
                                &mut items,
                                &text,
                                &style.weight(600).color(plot.ink),
                                x_of(index),
                                y_of(above) - 4.0,
                                Align::Center,
                            )?;
                        }
                    }
                }
            }
            Form::Line | Form::Area => {
                let mut ends: Vec<(f32, f32, String)> = Vec::new();
                for series in series {
                    let points: Vec<Option<(f32, f32)>> = series
                        .values
                        .iter()
                        .enumerate()
                        .map(|(index, value)| value.map(|value| (x_of(index), y_of(value))))
                        .collect();
                    for run in points.split(Option::is_none) {
                        let run: Vec<_> = run.iter().flatten().copied().collect();
                        let Some((first, last)) = run.first().zip(run.last()) else {
                            continue;
                        };
                        let mut path: Vec<_> = run
                            .iter()
                            .enumerate()
                            .map(|(index, (x, y))| {
                                if index == 0 {
                                    Segment::Move(*x, *y)
                                } else {
                                    Segment::Line(*x, *y)
                                }
                            })
                            .collect();
                        items.push(Item::path(
                            0.0,
                            0.0,
                            path.clone(),
                            Look::line(series.color, 1.8),
                        ));
                        if form == Form::Area && run.len() > 1 {
                            path.extend([
                                Segment::Line(last.0, zero),
                                Segment::Line(first.0, zero),
                                Segment::Close,
                            ]);
                            items.push(Item::path(
                                0.0,
                                0.0,
                                path,
                                Look::fill(series.color).faded(0.13),
                            ));
                        }
                        if run.len() == 1 {
                            items.push(Item::circle(
                                first.0,
                                first.1,
                                3.0,
                                Look::fill(series.color),
                            ));
                        }
                    }
                    let end = series
                        .values
                        .iter()
                        .zip(&points)
                        .rev()
                        .find_map(|(value, point)| value.zip(*point));
                    if let Some((value, (x, y))) = end {
                        items.push(Item::circle(x, y, 4.8, Look::fill(plot.paper)));
                        items.push(Item::circle(x, y, 3.2, Look::fill(series.color)));
                        ends.push((x, y, format.text(value)));
                    }
                }
                ends.sort_by(|a, b| a.1.total_cmp(&b.1));
                let apart = ends
                    .windows(2)
                    .all(|pair| pair[1].1 - pair[0].1 > style.size * 1.15);
                // Labels that touch would lose their line: the axis is enough then.
                if single_line && shown != Some(false) && apart {
                    for (x, y, text) in ends {
                        self.put(
                            &mut items,
                            &text,
                            &style.weight(600).color(plot.ink),
                            x + 8.0,
                            y + half,
                            Align::Left,
                        )?;
                    }
                }
            }
            _ => {}
        }
        if let Some((value, label)) = target {
            let text = if label.is_empty() {
                format.text(value)
            } else {
                format!("{label}: {}", format.text(value))
            };
            let wide = self.text_width(&[super::Span::plain(text.clone())], &style.weight(600))?;
            let y = y_of(value);
            let x = left + 4.0;
            items.push(Item::rect(
                x - 2.0,
                y - style.size * 1.35,
                wide + 4.0,
                style.size * 1.2,
                2.0,
                Look::fill(plot.paper).faded(0.88),
            ));
            self.put(
                &mut items,
                &text,
                &style.weight(600),
                x,
                y - 4.0,
                Align::Left,
            )?;
        }
        Ok(items)
    }

    fn bars(
        &mut self,
        labels: &[String],
        series: &[Series],
        format: &Format,
        plot: &Plot,
        stacked: bool,
        shown: Option<bool>,
    ) -> Result<Vec<Item>, String> {
        let style = &plot.style;
        let strong = style.weight(600).color(plot.ink);
        let face = self.face(style.family, 400, false)?;
        let half = face.cap_height * style.size / 2.0;
        let count = labels.len().max(1);
        let mut left: f32 = 0.0;
        for label in labels {
            left = left.max(self.text_width(&[super::Span::plain(label.clone())], style)?);
        }
        let left = left.min(plot.width * 0.36) + 10.0;
        let mut low: f32 = 0.0;
        let mut high: f32 = 0.0;
        for at in 0..labels.len() {
            let values = series.iter().filter_map(|series| series.values[at]);
            if stacked {
                high = high.max(values.sum());
            } else {
                for value in values {
                    low = low.min(value);
                    high = high.max(value);
                }
            }
        }
        if stacked
            && series
                .iter()
                .flat_map(|series| series.values.iter().flatten())
                .any(|value| *value < 0.0)
        {
            return Err("a stacked bar chart cannot have negative values.".into());
        }
        if high - low <= 0.0 {
            high = 1.0;
        }
        let mut number: f32 = 0.0;
        for value in [low, high] {
            let text = [super::Span::plain(format.text(value))];
            number = number.max(self.text_width(&text, &strong)?);
        }
        for series in series {
            for value in series.values.iter().flatten() {
                let text = [super::Span::plain(format.text(*value))];
                number = number.max(self.text_width(&text, &strong)?);
            }
        }
        let before = if low < 0.0 { number + 6.0 } else { 0.0 };
        let span = plot.width - left - number - 8.0 - before;
        let x_of = |value: f32| left + before + (value - low) / (high - low) * span;
        let zero = x_of(0.0);
        let row = plot.height / count as f32;
        let mut items = Vec::new();
        let groups = if stacked { 1.0 } else { series.len() as f32 };
        let thick = ((row * 0.72 - plot.gap * (groups - 1.0)) / groups).clamp(1.0, 22.0);
        let total = thick * groups + plot.gap * (groups - 1.0);
        for (index, label) in labels.iter().enumerate() {
            let middle = row * (index as f32 + 0.5);
            let lines = self.lines(
                &[super::Span::plain(label.clone())],
                &style.align(Align::Right).color(plot.ink).leading(1.15),
                left - 9.0,
                None,
            )?;
            let tall: f32 = lines.iter().map(|line| line.height).sum();
            let mut y = middle - tall / 2.0;
            for line in lines {
                items.extend(line.items.into_iter().map(|item| item.moved(0.0, y)));
                y += line.height;
            }
            if stacked {
                let mut at = 0.0;
                let last = series
                    .iter()
                    .rposition(|series| series.values[index].is_some_and(|value| value > 0.0));
                for (place, series) in series.iter().enumerate() {
                    let Some(value) = series.values[index].filter(|value| *value > 0.0) else {
                        continue;
                    };
                    let (start, end) = (x_of(at), x_of(at + value));
                    at += value;
                    let gap = if Some(place) == last { 0.0 } else { plot.gap };
                    let wide = (end - start - gap).max(0.4);
                    items.push(bar(
                        start,
                        middle - thick / 2.0,
                        wide,
                        thick,
                        if Some(place) == last {
                            Side::Right
                        } else {
                            Side::Flat
                        },
                        series.color,
                    ));
                    let text = format.text(value);
                    let size = self.text_width(&[super::Span::plain(text.clone())], style)?;
                    if shown == Some(true) && size < wide - 6.0 {
                        self.put(
                            &mut items,
                            &text,
                            &style.color(series.color.ink()),
                            start + wide / 2.0,
                            middle + half,
                            Align::Center,
                        )?;
                    }
                }
                if shown != Some(false) {
                    self.put(
                        &mut items,
                        &format.text(at),
                        &strong,
                        x_of(at) + 5.0,
                        middle + half,
                        Align::Left,
                    )?;
                }
                continue;
            }
            for (at, series) in series.iter().enumerate() {
                let Some(value) = series.values[index] else {
                    continue;
                };
                let y = middle - total / 2.0 + at as f32 * (thick + plot.gap);
                let x = x_of(value);
                items.push(bar(
                    x.min(zero),
                    y,
                    (x - zero).abs(),
                    thick,
                    if value >= 0.0 {
                        Side::Right
                    } else {
                        Side::Left
                    },
                    series.color,
                ));
                if shown != Some(false) {
                    let (x, align) = if value >= 0.0 {
                        (x + 5.0, Align::Left)
                    } else {
                        (x - 5.0, Align::Right)
                    };
                    self.put(
                        &mut items,
                        &format.text(value),
                        &strong,
                        x,
                        y + thick / 2.0 + half,
                        align,
                    )?;
                }
            }
        }
        items.push(Item::rect(
            zero - 0.45,
            0.0,
            0.9,
            plot.height,
            0.0,
            Look::fill(plot.line.mix(plot.ink, 0.3)),
        ));
        Ok(items)
    }

    fn pie(
        &mut self,
        labels: &[String],
        series: &Series,
        format: &Format,
        plot: &Plot,
        donut: bool,
    ) -> Result<Vec<Item>, String> {
        let style = &plot.style;
        let total: f32 = series.values.iter().flatten().sum();
        if total <= 0.0 {
            return Err("the parts of the pie add up to zero.".into());
        }
        // The chart and its legend, centered together.
        let mut widest: f32 = 0.0;
        for (label, value) in labels.iter().zip(&series.values) {
            let value = format.text(value.unwrap_or(0.0));
            let text = [super::Span::plain(format!("{label}   {value}   100 %"))];
            widest = widest.max(self.text_width(&text, &style.weight(600))?);
        }
        let radius = (plot.height / 2.0)
            .min((plot.width - 30.0 - widest - 24.0) / 2.0)
            .max(plot.width * 0.2)
            .min(plot.height / 2.0);
        let hole = if donut { radius * 0.62 } else { 0.0 };
        let legend = (widest + 24.0).min(plot.width - radius * 2.0 - 30.0);
        let start = ((plot.width - radius * 2.0 - 30.0 - legend) / 2.0).max(0.0);
        let (cx, cy) = (start + radius, plot.height / 2.0);
        let muted = self.theme.muted;
        let color = |index: usize| {
            if series.joined && index + 1 == labels.len() {
                muted
            } else {
                SERIES[index.min(SERIES.len() - 1)]
            }
        };
        let mut items = Vec::new();
        let mut angle = -std::f32::consts::FRAC_PI_2;
        let single = series
            .values
            .iter()
            .flatten()
            .filter(|value| **value > 0.0)
            .count()
            == 1;
        for (index, value) in series.values.iter().enumerate() {
            let value = value.unwrap_or(0.0);
            if value <= 0.0 {
                continue;
            }
            let sweep = value / total * std::f32::consts::TAU;
            // The gap between parts has the same width at every distance.
            let gap = if single { 0.0 } else { plot.gap / 2.0 };
            items.push(Item::path(
                cx,
                cy,
                slice(angle, sweep, radius, hole, gap),
                Look::fill(color(index)),
            ));
            angle += sweep;
        }
        let face = self.face(style.family, 600, false)?;
        if donut {
            let big = style.size(style.size * 1.75).weight(700).color(plot.ink);
            let text = format.text(total);
            let wide = self.text_width(&[super::Span::plain(text.clone())], &big)?;
            let big = big.size((big.size * hole * 1.6 / wide.max(1.0)).min(big.size));
            let y = cy + face.cap_height * big.size / 2.0;
            self.put(&mut items, &text, &big, cx, y, Align::Center)?;
        }
        let row = (style.size * 1.95).min(plot.height / labels.len() as f32);
        let mut y = cy - row * labels.len() as f32 / 2.0;
        let x = start + radius * 2.0 + 30.0;
        let half = face.cap_height * style.size / 2.0;
        let strong = style.weight(600).color(plot.ink);
        // The amounts go with the names when they fit and say more than the percentage.
        let room = legend - 15.0 - style.size * 4.0;
        let mut named = Vec::new();
        for (label, value) in labels.iter().zip(&series.values) {
            named.push(format!("{label}, {}", format.text(value.unwrap_or(0.0))));
        }
        let mut detailed = (total - 100.0).abs() > 0.01;
        for text in &named {
            detailed &= self.text_width(&[super::Span::plain(text.as_str())], style)? <= room;
        }
        for (index, (label, value)) in labels.iter().zip(&series.values).enumerate() {
            let value = value.unwrap_or(0.0);
            let middle = y + row / 2.0;
            items.push(Item::rect(
                x,
                middle - 4.5,
                9.0,
                9.0,
                2.0,
                Look::fill(color(index)),
            ));
            let percent = value / total * 100.0;
            let share = if percent > 0.0 && percent < 1.0 {
                "<1 %".to_owned()
            } else {
                format!("{percent:.0} %")
            };
            self.put(
                &mut items,
                &share,
                &strong,
                x + legend,
                middle + half,
                Align::Right,
            )?;
            self.put(
                &mut items,
                if detailed { &named[index] } else { label },
                style,
                x + 15.0,
                middle + half,
                Align::Left,
            )?;
            y += row;
        }
        Ok(items)
    }
}

/// Value labels by default only in simple charts.
fn series_fits(groups: f32, count: usize) -> bool {
    groups <= 2.0 && count <= 14
}

/// Ring sector around the origin.
fn slice(start: f32, sweep: f32, outer: f32, inner: f32, gap: f32) -> Vec<Segment> {
    let arc = |path: &mut Vec<Segment>, radius: f32, from: f32, to: f32, first: bool| {
        let parts = ((to - from).abs() / std::f32::consts::FRAC_PI_4)
            .ceil()
            .max(1.0);
        let step = (to - from) / parts;
        let k = 4.0 / 3.0 * (step / 4.0).tan() * radius;
        let (x, y) = (radius * from.cos(), radius * from.sin());
        path.push(if first {
            Segment::Move(x, y)
        } else {
            Segment::Line(x, y)
        });
        for index in 0..parts as usize {
            let a = from + step * index as f32;
            let b = a + step;
            path.push(Segment::Curve(
                radius * a.cos() - k * a.sin(),
                radius * a.sin() + k * a.cos(),
                radius * b.cos() + k * b.sin(),
                radius * b.sin() - k * b.cos(),
                radius * b.cos(),
                radius * b.sin(),
            ));
        }
    };
    let mut path = Vec::new();
    let trim = |radius: f32| (gap / radius.max(1.0)).min(sweep * 0.4);
    let cut = trim(outer);
    arc(&mut path, outer, start + cut, start + sweep - cut, true);
    if inner > 0.0 {
        let cut = trim(inner);
        arc(&mut path, inner, start + sweep - cut, start + cut, false);
    } else {
        let middle = start + sweep / 2.0;
        let away = if gap > 0.0 {
            (gap / (sweep / 2.0).sin().max(0.2)).min(outer * 0.3)
        } else {
            0.0
        };
        path.push(Segment::Line(away * middle.cos(), away * middle.sin()));
    }
    path.push(Segment::Close);
    path
}

/// The data in words, for people who do not see the chart.
fn describe(title: Option<&str>, labels: &[String], series: &[Series], format: &Format) -> String {
    let mut text = title.unwrap_or_default().to_owned();
    for series in series {
        if !text.is_empty() {
            text.push_str(". ");
        }
        if !series.name.is_empty() {
            text.push_str(&series.name);
            text.push_str(": ");
        }
        let values: Vec<_> = labels
            .iter()
            .zip(&series.values)
            .filter_map(|(label, value)| {
                value.map(|value| format!("{label} {}", format.text(value)))
            })
            .chain(series.points.iter().map(|(x, y)| format!("({x}, {y})")))
            .take(40)
            .collect();
        text.push_str(&values.join(", "));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(lang: &str, compact: bool) -> Format {
        Format {
            prefix: String::new(),
            suffix: " €".into(),
            decimals: None,
            compact,
            lang: lang.into(),
        }
    }

    #[test]
    fn numbers_follow_the_language() {
        assert_eq!(format("es", false).text(1234.5), "1.234,5 €");
        assert_eq!(format("es", false).text(-12345.0), "−12.345 €");
        assert_eq!(format("en", false).text(1234.5), "1,234.5 €");
        assert_eq!(format("en", true).text(1_250_000.0), "1.25 M €");
        assert_eq!(format("es", true).text(20_000.0), "20K €");
    }

    #[test]
    fn axes_have_round_steps() {
        assert_eq!(axis(0.0, 87.0, 4.0), (0.0, 100.0, 25.0));
        assert_eq!(axis(0.0, 4.0, 4.0), (0.0, 4.0, 1.0));
        let (low, high, _) = axis(5.0, 5.0, 4.0);
        assert!(low < 5.0 && high > 5.0);
    }
}

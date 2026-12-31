//! Drawing of the PDF reader, and what it needs from the worker.

use std::cell::Cell;

use super::{
    input::scrollbar,
    motion::Part,
    raster::{Layer, page_raster},
    *,
};
use crate::{
    pdf::{PdfFieldKind, PdfMatch, RasterRequest},
    ui::{
        layout::PxRect,
        line_edit::EditStyle,
        overlay::{self, color, text_width},
        status::Fonts,
        theme::{MenuPalette, rgb},
        video::text_format,
    },
};
use windows::Win32::Graphics::{
    Direct2D::{
        D2D1_ANTIALIAS_MODE_ALIASED, D2D1_DRAW_TEXT_OPTIONS_CLIP, ID2D1RenderTarget,
        ID2D1SolidColorBrush,
    },
    DirectWrite::{
        DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
        DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE,
        DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
        IDWriteTextLayout,
    },
};

/// Memory for the pages on screen and the ones before and after them.
const AHEAD_BYTES: usize = 72 * crate::resources::MIB;

/// Small pictures ready at each side of the pages on screen.
const PICTURES: usize = 12;

const NIGHT_CANVAS: u32 = 0x27272b;

/// Text that can use several lines.
fn paragraph(
    text: &str,
    format: &IDWriteTextFormat,
    width: f32,
    height: f32,
) -> Option<IDWriteTextLayout> {
    let units: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
        let layout = factory
            .CreateTextLayout(&units, format, width.max(1.0), height.max(1.0))
            .ok()?;
        layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP).ok()?;
        layout
            .SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)
            .ok()?;
        Some(layout)
    }
}

/// "D:20240131120000+01'00'" as a date to read.
fn readable_date(value: &str) -> String {
    let digits: Vec<char> = value
        .trim_start_matches("D:")
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let part = |range: std::ops::Range<usize>| digits.get(range).map(String::from_iter);
    match (part(0..4), part(4..6), part(6..8)) {
        (Some(year), Some(month), Some(day)) => {
            let time = match (part(8..10), part(10..12)) {
                (Some(hour), Some(minute)) => format!(" {hour}:{minute}"),
                _ => String::new(),
            };
            format!("{day}/{month}/{year}{time}")
        }
        _ => value.to_owned(),
    }
}

/// Everything that the drawing functions share.
struct Ink<'a> {
    target: &'a ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    fonts: &'a Fonts,
    colors: MenuPalette,
    scale: f32,
    spanish: bool,
    dark: bool,
    /// Of everything drawn from now on.
    opacity: Cell<f32>,
}

impl Ink<'_> {
    fn set(&self, value: u32, alpha: f32) {
        let alpha = alpha * self.opacity.get();
        unsafe { self.brush.SetColor(&color(value, alpha)) };
    }

    fn fill(&self, rect: PxRect, value: u32, alpha: f32) {
        self.set(value, alpha);
        unsafe { self.target.FillRectangle(&rect.as_d2d(), &self.brush) };
    }

    fn round(&self, rect: PxRect, radius: f32, value: u32, alpha: f32) {
        self.set(value, alpha);
        unsafe {
            self.target
                .FillRoundedRectangle(&rect.as_rounded(radius * self.scale), &self.brush);
        }
    }

    fn outline(&self, rect: PxRect, radius: f32, value: u32, width: f32) {
        self.set(value, 1.0);
        let rect = rect.inset(width * self.scale / 2.0);
        unsafe {
            self.target.DrawRoundedRectangle(
                &rect.as_rounded(radius * self.scale),
                &self.brush,
                width * self.scale,
                None,
            );
        }
    }

    fn text(&self, format: &IDWriteTextFormat, value: &str, rect: PxRect, ink: u32) {
        self.set(ink, 1.0);
        overlay::text(self.target, &self.brush, format, value, rect);
    }

    fn layout(&self, layout: &IDWriteTextLayout, x: f32, y: f32, ink: u32) {
        self.set(ink, 1.0);
        unsafe {
            self.target.DrawTextLayout(
                overlay::ellipse(x, y, 0.0).point,
                layout,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
    }

    fn clip(&self, rect: PxRect) {
        unsafe {
            self.target
                .PushAxisAlignedClip(&rect.as_d2d(), D2D1_ANTIALIAS_MODE_ALIASED);
        }
    }

    fn end_clip(&self) {
        unsafe { self.target.PopAxisAlignedClip() };
    }

    /// Raised surface over the page.
    fn surface(&self, rect: PxRect, radius: f32) {
        for (spread, alpha) in [(6.0, 0.04), (3.0, 0.07), (1.0, 0.10)] {
            let mut shadow = rect.inset(-spread * self.scale);
            shadow.top += spread * self.scale * 0.6;
            shadow.bottom += spread * self.scale * 0.6;
            self.round(shadow, radius + spread, 0, alpha);
        }
        self.round(rect, radius, self.colors.surface, 1.0);
        self.outline(rect, radius, self.colors.border, 1.0);
    }

    fn scrollbar(&self, rect: PxRect, active: bool) {
        let radius = (rect.right - rect.left).min(rect.bottom - rect.top) / 2.0 / self.scale;
        self.round(
            rect,
            radius,
            self.colors.muted,
            if active { 0.8 } else { 0.42 },
        );
    }
}

impl PdfView {
    fn is_active(&self, button: Button) -> bool {
        match button {
            Button::Sidebar => self.side.tab.is_some(),
            Button::Search => self.find.open,
            Button::FitWidth => self.geometry.mode() == PdfZoomMode::FitWidth,
            Button::FitPage => self.geometry.mode() == PdfZoomMode::FitPage,
            Button::Facing => self.geometry.facing(),
            Button::Highlight => self.marker,
            Button::Marker | Button::Underline | Button::Strike | Button::TextColor => {
                STYLES.get(self.mark_style as usize) == Some(&button)
            }
            Button::Yellow
            | Button::Green
            | Button::Blue
            | Button::Pink
            | Button::Red
            | Button::Purple => MARKERS.get(self.mark_color) == Some(&button),
            Button::Pages | Button::Outline | Button::Results | Button::Info => {
                self.side.tab == Some(button)
            }
            _ => false,
        }
    }

    fn is_enabled(&self, button: Button) -> bool {
        match button {
            Button::Open | Button::Update | Button::Fullscreen | Button::LeaveFullscreen => true,
            _ if !self.ready() => false,
            Button::Save => self.modified() && !self.saving,
            Button::FindPrevious | Button::FindNext => !self.find.matches.is_empty(),
            _ => true,
        }
    }

    fn page_request(&self, page: usize, size: (u32, u32), thumbnail: bool) -> RasterRequest {
        RasterRequest {
            page,
            thumbnail,
            size,
            region: None,
            quarters: self.geometry.quarters(),
            colors: self.colors,
            revision: self.revision(page),
        }
    }

    /// Everything that is missing for this frame, the most urgent first.
    fn wanted(&self, regions: &Regions) -> Vec<Wanted> {
        let mut first = Vec::new();
        let mut later = Vec::new();
        let mut bytes = 0;
        let size = |rect: PxRect| (rect.right - rect.left, rect.bottom - rect.top);
        let whole = |page| {
            let (width, height) = size(self.geometry.screen(page)?);
            let (small, complete) = page_raster(width, height);
            Some((
                self.page_request(page, small, false),
                (width.round() as u32, height.round() as u32),
                complete,
            ))
        };
        let details = |page| Wanted::Details {
            page,
            revision: self.revision(page),
        };
        let picture = |page| {
            let size = self.side.picture(page)?;
            Some(Wanted::Raster(self.page_request(page, size, true)))
        };
        let visible = self.geometry.visible(false);
        for page in visible.clone() {
            let Some((request, full, complete)) = whole(page) else {
                continue;
            };
            // A small picture arrives much sooner than the page.
            let quarters = request.quarters;
            if !self.rasters.any(Layer::Page, page, quarters)
                && !self.rasters.any(Layer::Thumbnail, page, quarters)
            {
                first.extend(picture(page));
            }
            bytes += request.size.0 as usize * request.size.1 as usize * 4;
            first.push(Wanted::Raster(request));
            if !complete
                && let Some(area) = self.geometry.screen(page)
                && let Some(detail) =
                    self.rasters
                        .detail(self.page_request(page, full, false), area, regions.canvas)
            {
                let region = detail.region.unwrap_or_default();
                bytes += region.2 as usize * region.3 as usize * 4;
                first.push(Wanted::Raster(detail));
            }
        }
        first.extend(visible.clone().map(details));
        if self.side.tab == Some(Button::Pages)
            && let Some(side) = &regions.side
        {
            for page in self.side.visible(side.body, 0, regions.scale) {
                first.extend(picture(page));
            }
        }
        for page in self.geometry.visible(true) {
            if visible.contains(&page) {
                continue;
            }
            if let Some((request, _, _)) = whole(page) {
                bytes += request.size.0 as usize * request.size.1 as usize * 4;
                if bytes <= AHEAD_BYTES {
                    later.push(Wanted::Raster(request));
                }
            }
            later.push(details(page));
        }
        first.extend(later);
        // Pages that can come soon have at least a small picture.
        let near = visible.start.saturating_sub(PICTURES)
            ..(visible.end + PICTURES).min(self.info.pages.len());
        first.extend(near.filter_map(picture));
        first.retain(|wanted| {
            !self.failed.contains(wanted)
                && match wanted {
                    Wanted::Raster(request) => !self.rasters.has(request),
                    Wanted::Details { page, revision } => self
                        .details
                        .get(page)
                        .is_none_or(|(known, _)| known != revision),
                }
        });
        first
    }

    fn draw_image(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        layer: Layer,
        page: usize,
        area: PxRect,
    ) {
        let quarters = self.geometry.quarters();
        let opacity = self.rasters.draw(target, layer, page, area, quarters);
        self.motion.moving |= opacity > 0.0 && opacity < 1.0;
    }

    fn draw_page(&mut self, target: &ID2D1HwndRenderTarget, ink: &Ink<'_>, page: usize) {
        let (Some(area), Some(end)) = (self.geometry.shown(page), self.geometry.screen(page))
        else {
            return;
        };
        let edge = ink.scale.max(1.0).round();
        if self.colors == PageColors::Night {
            // Dark paper needs a light edge to stand out.
            ink.fill(area.inset(-edge), 0x3a3a40, 1.0);
        } else {
            ink.fill(area.inset(-edge), 0x000000, 0.16);
        }
        ink.fill(area, self.colors.paper(), 1.0);
        let quarters = self.geometry.quarters();
        if self.rasters.opacity(Layer::Page, page, quarters) < 1.0 {
            self.draw_image(target, Layer::Thumbnail, page, area);
        }
        self.draw_image(target, Layer::Page, page, area);
        let whole = page_raster(end.right - end.left, end.bottom - end.top).1;
        if !whole {
            self.draw_image(target, Layer::Detail, page, area);
        }
        // Marks over the page.
        let night = self.colors == PageColors::Night;
        for index in self.find.on_page(page) {
            let current = self.find.current == Some(index);
            for rect in &self.find.matches[index].rects {
                if let Some(rect) = self.geometry.mark(page, rect) {
                    let (value, alpha) = if current {
                        (0xffb800, 0.62)
                    } else {
                        (0xffd84d, if night { 0.28 } else { 0.34 })
                    };
                    ink.round(rect.inset(-ink.scale), 2.0, value, alpha);
                }
            }
        }
        let Some((_, details)) = self.details.get(&page) else {
            return;
        };
        for (index, field) in details.fields.iter().enumerate() {
            if let Some(rect) = self.geometry.mark(page, &field.rect) {
                let hover = self.hover == Some(Hit::Field(page, index));
                ink.round(rect, 2.0, 0x3a7bff, if hover { 0.22 } else { 0.10 });
            }
        }
        if let Some(Hit::Link(at, link)) = &self.hover
            && *at == page
            && let Some(link) = details.links.get(*link)
            && let Some(rect) = self.geometry.mark(page, &link.rect)
        {
            ink.round(rect.inset(-ink.scale), 3.0, 0x3a7bff, 0.16);
        }
        let top = if whole { Layer::Page } else { Layer::Detail };
        let waiting =
            !self.pending.is_empty() || !self.rasters.is_fresh(top, page, self.revision(page));
        let marking = self.marking.filter(|_| waiting);
        // The marker already shows its color while it moves.
        let painting = self.marker && matches!(self.grab, Some(Grab::Select { .. }));
        let on_mark = self.selected_mark(None).is_some();
        let selection = self.selection.map(|selection| {
            let color = painting.then_some((self.mark_style, self.mark_color));
            (selection, color)
        });
        let marking = marking.map(|(selection, style, color)| (selection, Some((style, color))));
        for (selection, color) in marking.into_iter().chain(selection) {
            let (value, alpha) = match color {
                Some((MarkStyle::Highlight, color)) => {
                    (MARK_COLORS[color], if night { 0.30 } else { 0.42 })
                }
                Some((MarkStyle::Text, color)) => (MarkStyle::Text.colors()[color], 0.24),
                Some((style, color)) => (style.colors()[color], 1.0),
                // The color of a highlight has to be seen to choose another.
                None if on_mark => (0x2f7cf6, 0.12),
                None => (0x2f7cf6, if night { 0.45 } else { 0.30 }),
            };
            for rect in selection.boxes(page, &details.chars) {
                if let Some(mut rect) = self.geometry.mark(page, &rect) {
                    // The lines look as they will be.
                    let line = ((rect.bottom - rect.top) * 0.06).max(1.0);
                    match color {
                        Some((MarkStyle::Underline, _)) => rect.top = rect.bottom - line,
                        Some((MarkStyle::Strike, _)) => {
                            rect.top = (rect.top + rect.bottom - line) / 2.0;
                            rect.bottom = rect.top + line;
                        }
                        _ => {}
                    }
                    ink.fill(rect, value, alpha);
                }
            }
        }
    }

    /// The form field that is being written, over its place on the page.
    fn draw_field(&mut self, ink: &Ink<'_>) {
        let caret = self.caret_visible() && self.typing == Typing::Field;
        let Some(editor) = self.field_edit.as_mut() else {
            return;
        };
        let field = &editor.field;
        let Some(place) = self.geometry.mark(field.page, &field.rect) else {
            return;
        };
        let height = place.bottom - place.top;
        let multiline = field.kind == PdfFieldKind::Text { multiline: true };
        let normal = 11.0 * self.geometry.scale(field.page);
        let size = if multiline {
            normal
        } else {
            normal.min(height * 0.66)
        }
        .clamp(9.0 * ink.scale, 96.0 * ink.scale);
        let format = unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) }
            .and_then(|factory| {
                text_format(
                    &factory,
                    w!("Segoe UI"),
                    size,
                    DWRITE_TEXT_ALIGNMENT_LEADING,
                )
            });
        let Ok(format) = format else {
            return;
        };
        // Tiny fields still need a line that can be read.
        let grow = ((size * 1.5 - height) / 2.0).max(0.0);
        let mut area = place.inset(-2.0 * ink.scale);
        area.top -= grow;
        area.bottom += grow;
        ink.round(area, 3.0, 0xffffff, 1.0);
        ink.outline(area, 3.0, ink.colors.accent, 1.6);
        let mut inside = area.inset(3.0 * ink.scale);
        inside.left += 2.0 * ink.scale;
        let style = EditStyle {
            format: &format,
            text: 0x17171b,
            accent: 0x2f7cf6,
            hint: "",
            hint_color: 0x8a8a92,
            scale: ink.scale,
        };
        editor
            .edit
            .draw(ink.target, &ink.brush, inside, &style, caret);
        // The border also belongs to the field.
        editor.edit.area = inside;
    }

    fn draw_scrollbars(&self, ink: &Ink<'_>, regions: &Regions) {
        let ((width, height), (shown_width, shown_height)) = self.geometry.extent();
        let scroll = self.geometry.scroll();
        let thickness = |active| if active { 8.0 } else { 5.0 } * ink.scale;
        let end = 3.0 * ink.scale;
        let track = regions.track_y();
        let bar = (track.top, track.bottom);
        if let Some(bar) = scrollbar(bar, height, shown_height, scroll.1, ink.scale) {
            let active =
                self.hover == Some(Hit::ScrollY) || matches!(self.grab, Some(Grab::ScrollY(_)));
            let right = track.right - end;
            let rect = PxRect::new(right - thickness(active), bar.0, right, bar.1);
            ink.scrollbar(rect, active);
        }
        let track = regions.track_x();
        let bar = (track.left, track.right);
        if let Some(bar) = scrollbar(bar, width, shown_width, scroll.0, ink.scale) {
            let active =
                self.hover == Some(Hit::ScrollX) || matches!(self.grab, Some(Grab::ScrollX(_)));
            let bottom = track.bottom - end;
            let rect = PxRect::new(bar.0, bottom - thickness(active), bar.1, bottom);
            ink.scrollbar(rect, active);
        }
    }

    fn draw_bar(&mut self, ink: &Ink<'_>, bar: &Bar) {
        for x in &bar.rules {
            let middle = (bar.area.top + bar.area.bottom) / 2.0;
            let half = 9.0 * ink.scale;
            let width = ink.scale.max(1.0).round();
            let rule = PxRect::new(*x, middle - half, x + width, middle + half);
            ink.fill(rule, ink.colors.border, 1.0);
        }
        for &(button, rect) in &bar.buttons {
            let hit = if button == Button::Close && self.side_close(bar) {
                Hit::CloseSide
            } else {
                Hit::Button(button)
            };
            let enabled = self.is_enabled(button);
            let over = enabled && self.hover.as_ref() == Some(&hit);
            let pressed = over && self.pressed.as_ref() == Some(&hit);
            let focused = self.focus == Some(button) && hit != Hit::CloseSide;
            let hover = self.motion.level(Part::Hover(hit), over);
            let active = self
                .motion
                .level(Part::Active(button), self.is_active(button));
            let icon = self.icon(button);
            let tint = icon.tint(ink.dark).unwrap_or(ink.colors.text);
            let body = rect.inset(ink.scale);
            if active > 0.0 && !MARKERS.contains(&button) {
                ink.round(body, 8.0, tint, 0.17 * active);
            }
            if hover > 0.0 {
                let strength = if pressed { 0.17 } else { 0.09 };
                ink.round(body, 8.0, ink.colors.text, strength * hover);
            }
            if let Some(color) = MARKERS.iter().position(|marker| *marker == button) {
                let middle = (
                    (rect.left + rect.right) / 2.0,
                    (rect.top + rect.bottom) / 2.0,
                );
                let dot = |radius: f32| {
                    let radius = radius * ink.scale;
                    PxRect::new(
                        middle.0 - radius,
                        middle.1 - radius,
                        middle.0 + radius,
                        middle.1 + radius,
                    )
                };
                if active > 0.0 {
                    let size = 9.0 + 3.0 * active;
                    ink.round(dot(size), size, ink.colors.text, 0.85 * active);
                    ink.round(dot(size - 1.6), size - 1.6, ink.colors.surface, active);
                }
                ink.round(dot(8.0), 8.0, self.mark_style.colors()[color], 1.0);
            } else if let Some(icons) = &self.icons {
                // Without its color it is clear that it does nothing now.
                let tint = if enabled { tint } else { ink.colors.text };
                ink.set(tint, if enabled { 1.0 } else { 0.28 });
                icons.draw(ink.target, &ink.brush, icon, rect);
            }
            if focused {
                ink.outline(body, 8.0, ink.colors.accent, 1.6);
            }
        }
    }

    /// The button of the colors shows what it will do.
    fn icon(&self, button: Button) -> Button {
        if button == Button::Colors && self.colors == PageColors::Night {
            Button::Day
        } else {
            button
        }
    }

    /// The close button of the side panel is not the one of the search.
    fn side_close(&self, bar: &Bar) -> bool {
        bar.rect(Button::Pages).is_some()
    }

    fn draw_side(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        ink: &Ink<'_>,
        side: &SideRegions,
        chrome: u32,
    ) {
        ink.fill(side.area, chrome, 1.0);
        let line = ink.scale.max(1.0).round();
        let area = side.area;
        let moving = matches!(self.grab, Some(Grab::SideEdge)) || self.hover == Some(Hit::SideEdge);
        ink.fill(
            PxRect::new(
                area.right - if moving { line * 2.0 } else { line },
                area.top,
                area.right,
                area.bottom,
            ),
            if moving {
                ink.colors.accent
            } else {
                ink.colors.border
            },
            1.0,
        );
        self.draw_bar(ink, &side.tabs);
        ink.clip(side.body);
        match self.side.tab {
            Some(Button::Pages) => self.draw_thumbnails(target, ink, side),
            Some(Button::Outline) => self.draw_outline(ink, side),
            Some(Button::Results) => self.draw_results(ink, side),
            Some(Button::Info) => self.draw_info(ink, side),
            _ => {}
        }
        let track = side.track(ink.scale);
        let results = self.find.matches.len();
        if let Some(bar) = scrollbar(
            (track.top, track.bottom),
            self.side.extent(results, ink.scale),
            f64::from(side.body.bottom - side.body.top),
            self.side.scroll(),
            ink.scale,
        ) {
            let active = self.hover == Some(Hit::SideScroll)
                || matches!(self.grab, Some(Grab::SideScroll(_)));
            let right = track.right - 2.0 * ink.scale;
            let width = if active { 7.0 } else { 4.0 } * ink.scale;
            ink.scrollbar(PxRect::new(right - width, bar.0, right, bar.1), active);
        }
        ink.end_clip();
    }

    fn draw_thumbnails(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        ink: &Ink<'_>,
        side: &SideRegions,
    ) {
        let current = self.geometry.current();
        self.draw_mark(ink, side, Some(current));
        for page in self.side.visible(side.body, 0, ink.scale) {
            let Some(rect) = self.side.rect(page, side.body, ink.scale) else {
                continue;
            };
            let over = self.hover == Some(Hit::SideItem(page)) && page != current;
            let hover = self.motion.level(Part::Hover(Hit::SideItem(page)), over);
            if hover > 0.0 {
                let around = rect.inset(-3.0 * hover * ink.scale);
                ink.round(around, 4.0, ink.colors.muted, 0.55 * hover);
            }
            let edge = rect.inset(-ink.scale);
            ink.round(edge, 2.0, ink.colors.border, 1.0);
            ink.fill(rect, self.colors.paper(), 1.0);
            self.draw_image(target, Layer::Thumbnail, page, rect);
            let label = Side::thumb_label(rect, side.body, ink.scale);
            let (format, value) = if page == current {
                (&ink.fonts.label, ink.colors.selected_text)
            } else {
                (&ink.fonts.value, ink.colors.muted)
            };
            ink.text(format, &(page + 1).to_string(), label, value);
        }
    }

    /// Shows which item is the current one and follows it when it changes.
    fn draw_mark(&mut self, ink: &Ink<'_>, side: &SideRegions, item: Option<usize>) {
        let seconds = self.motion.seconds;
        let Some((rect, moving)) = self.side.mark(item, side.body, ink.scale, seconds) else {
            return;
        };
        self.motion.moving |= moving;
        if self.side.tab == Some(Button::Pages) {
            ink.round(rect.inset(-3.0 * ink.scale), 5.0, ink.colors.accent, 1.0);
        } else {
            ink.round(rect.inset(ink.scale), 6.0, ink.colors.selected, 1.0);
        }
    }

    fn empty_side(&self, ink: &Ink<'_>, side: &SideRegions, text: &str) {
        let width = side.body.right - side.body.left - 40.0 * ink.scale;
        if let Some(layout) = paragraph(text, &ink.fonts.value, width, 200.0 * ink.scale) {
            let (x, y) = (
                side.body.left + 20.0 * ink.scale,
                side.body.top + 28.0 * ink.scale,
            );
            ink.layout(&layout, x, y, ink.colors.muted);
        }
    }

    fn draw_outline(&mut self, ink: &Ink<'_>, side: &SideRegions) {
        if self.info.bookmarks.is_empty() {
            let text = if ink.spanish {
                "Este documento no tiene índice"
            } else {
                "This document has no outline"
            };
            return self.empty_side(ink, side, text);
        }
        let current = self
            .side
            .current_row(self.geometry.current(), &self.info.bookmarks);
        self.draw_mark(ink, side, current);
        for row in self.side.visible(side.body, 0, ink.scale) {
            let (Some(rect), Some(at)) = (
                self.side.rect(row, side.body, ink.scale),
                self.side.bookmark(row),
            ) else {
                continue;
            };
            let bookmark = &self.info.bookmarks[at];
            let body = rect.inset(ink.scale);
            let over = [Hit::SideItem(row), Hit::Fold(at)];
            if current != Some(row) && self.hover.as_ref().is_some_and(|hit| over.contains(hit)) {
                ink.round(body, 6.0, ink.colors.hover, 1.0);
            }
            let left = rect.left + Side::indent(bookmark.depth, ink.scale);
            if side::has_children(&self.info.bookmarks, at)
                && let Some(icons) = &self.icons
            {
                let button = if self.side.is_closed(at) {
                    Button::Arrow
                } else {
                    Button::FindNext
                };
                ink.set(ink.colors.muted, 1.0);
                let arrow = PxRect::new(left - 22.0 * ink.scale, rect.top, left, rect.bottom);
                icons.draw(ink.target, &ink.brush, button, arrow);
            }
            let mut right = rect.right - 6.0 * ink.scale;
            if let Some(target) = bookmark.target {
                let page = (target.page + 1).to_string();
                let width = text_width(&ink.fonts.outline, &page);
                let place = PxRect::new(right - width - ink.scale, rect.top, right, rect.bottom);
                ink.text(&ink.fonts.outline, &page, place, ink.colors.muted);
                right -= width + 8.0 * ink.scale;
            }
            let value = if current == Some(row) {
                ink.colors.selected_text
            } else {
                ink.colors.text
            };
            let place = PxRect::new(left, rect.top, right, rect.bottom);
            self.draw_name(ink, &bookmark.title, place, value);
        }
    }

    /// One line that ends with dots when it does not fit.
    fn draw_name(&self, ink: &Ink<'_>, name: &str, rect: PxRect, value: u32) {
        let room = rect.right - rect.left;
        // Titles can come with line breaks.
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if text_width(&ink.fonts.outline, &name) <= room {
            return ink.text(&ink.fonts.outline, &name, rect, value);
        }
        let ends: Vec<usize> = name.char_indices().map(|(at, _)| at).collect();
        let short = |count: usize| format!("{}…", name[..ends[count]].trim_end());
        let fits = |count: &usize| text_width(&ink.fonts.outline, &short(*count)) <= room;
        let (mut low, mut high) = (0, ends.len());
        while low + 1 < high {
            let middle = (low + high) / 2;
            if fits(&middle) {
                low = middle;
            } else {
                high = middle;
            }
        }
        if low > 0 {
            ink.text(&ink.fonts.outline, &short(low), rect, value);
        }
    }

    fn draw_results(&mut self, ink: &Ink<'_>, side: &SideRegions) {
        if self.find.matches.is_empty() {
            let empty = self.find.edit.line.text().trim().is_empty() || !self.find.open;
            let text = match (empty, self.find.done, ink.spanish) {
                (true, _, true) => "Busca algo para ver aquí los resultados".to_owned(),
                (true, _, false) => "Search to see the results here".to_owned(),
                (false, true, true) => "Sin resultados".to_owned(),
                (false, true, false) => "No results".to_owned(),
                (false, false, _) => format!(
                    "{} {} / {}",
                    if ink.spanish {
                        "Buscando…"
                    } else {
                        "Searching…"
                    },
                    self.find.scanned,
                    self.info.pages.len()
                ),
            };
            return self.empty_side(ink, side, &text);
        }
        self.draw_mark(ink, side, self.find.current);
        for row in self
            .side
            .visible(side.body, self.find.matches.len(), ink.scale)
        {
            if let Some(rect) = self.side.rect(row, side.body, ink.scale) {
                self.draw_result(ink, row, &self.find.matches[row], rect);
            }
        }
    }

    fn draw_result(&self, ink: &Ink<'_>, row: usize, found: &PdfMatch, rect: PxRect) {
        let scale = ink.scale;
        let current = self.find.current == Some(row);
        let body = rect.inset(scale);
        if !current && self.hover == Some(Hit::SideItem(row)) {
            ink.round(body, 6.0, ink.colors.hover, 1.0);
        }
        let page = (found.page + 1).to_string();
        let width = text_width(&ink.fonts.outline, &page);
        let right = rect.right - 8.0 * scale;
        let place = PxRect::new(
            right - width - scale,
            rect.top + 6.0 * scale,
            right,
            rect.top + 24.0 * scale,
        );
        ink.text(&ink.fonts.outline, &page, place, ink.colors.muted);
        let left = rect.left + 10.0 * scale;
        let room = right - width - 10.0 * scale - left;
        // Two lines. The rest of the text stays out.
        let height = 32.0 * scale;
        let snippet = &found.snippet;
        let Some(layout) = paragraph(&snippet.text, &ink.fonts.outline, room, height) else {
            return;
        };
        let range = DWRITE_TEXT_RANGE {
            startPosition: snippet.start,
            length: snippet.length,
        };
        let accent = unsafe {
            ink.target
                .CreateSolidColorBrush(&rgb(ink.colors.accent), None)
        };
        if let Ok(accent) = accent {
            // The text can still be read without these.
            let _ = unsafe { layout.SetFontWeight(DWRITE_FONT_WEIGHT_SEMI_BOLD, range) };
            let _ = unsafe { layout.SetDrawingEffect(&accent, range) };
        }
        ink.layout(&layout, left, rect.top + 7.0 * scale, ink.colors.text);
    }

    fn info_rows(&self, spanish: bool) -> Vec<(&'static str, String)> {
        let pick = |a: &'static str, b: &'static str| if spanish { a } else { b };
        let info = &self.info;
        let metadata = &info.metadata;
        let page = info.pages[self.geometry.current()];
        let name = info.path.file_name().unwrap_or_default();
        let folder = info.path.parent().unwrap_or(&info.path);
        let rows = [
            (pick("Archivo", "File"), name.to_string_lossy().into_owned()),
            (pick("Carpeta", "Folder"), display_path(folder)),
            (
                pick("Tamaño", "Size"),
                crate::platform::text::format_bytes_decimal(info.file_size),
            ),
            (pick("Páginas", "Pages"), info.pages.len().to_string()),
            (
                pick("Tamaño de esta página", "Size of this page"),
                paper_size(page.width, page.height),
            ),
            (pick("Título", "Title"), metadata.title.clone()),
            (pick("Autor", "Author"), metadata.author.clone()),
            (pick("Asunto", "Subject"), metadata.subject.clone()),
            (
                pick("Palabras clave", "Keywords"),
                metadata.keywords.clone(),
            ),
            (pick("Creado", "Created"), readable_date(&metadata.created)),
            (
                pick("Modificado", "Modified"),
                readable_date(&metadata.modified),
            ),
            (pick("Aplicación", "Application"), metadata.creator.clone()),
            (
                pick("Generador del PDF", "PDF producer"),
                metadata.producer.clone(),
            ),
        ];
        rows.into_iter()
            .filter(|(_, value)| !value.trim().is_empty())
            .collect()
    }

    fn draw_info(&mut self, ink: &Ink<'_>, side: &SideRegions) {
        let scale = ink.scale;
        let left = side.body.left + 16.0 * scale;
        let width = side.body.right - 18.0 * scale - left;
        let start = side.body.top + 14.0 * scale - self.side.scroll() as f32;
        let mut y = start;
        for (name, value) in self.info_rows(ink.spanish) {
            let label = PxRect::new(left, y, left + width, y + 18.0 * scale);
            ink.text(&ink.fonts.outline, name, label, ink.colors.muted);
            y += 19.0 * scale;
            let Some(layout) = paragraph(&value, &ink.fonts.outline, width, 4000.0 * scale) else {
                continue;
            };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            let measured = unsafe { layout.GetMetrics(&mut metrics) }.is_ok();
            ink.layout(&layout, left, y, ink.colors.text);
            y += if measured {
                metrics.height
            } else {
                18.0 * scale
            } + 13.0 * scale;
        }
        self.side.info_height = f64::from(y - start + 20.0 * scale);
    }

    fn draw_find(&mut self, ink: &Ink<'_>, bar: &Bar, text: PxRect) {
        ink.surface(bar.area, 9.0);
        self.draw_bar(ink, bar);
        let mut area = text;
        let label = self.find.count_label();
        if !label.is_empty() {
            let width = text_width(&ink.fonts.outline, &label);
            let place = PxRect::new(
                area.right - width - ink.scale,
                area.top,
                area.right,
                area.bottom,
            );
            let none = self.find.matches.is_empty();
            let value = if none { 0xe5626b } else { ink.colors.muted };
            ink.text(&ink.fonts.outline, &label, place, value);
            area.right -= width + 8.0 * ink.scale;
        }
        let caret = self.typing == Typing::Find && self.caret_visible();
        let style = EditStyle {
            format: &ink.fonts.outline,
            text: ink.colors.text,
            accent: ink.colors.accent,
            hint: if ink.spanish {
                "Buscar en el documento"
            } else {
                "Find in the document"
            },
            hint_color: ink.colors.muted,
            scale: ink.scale,
        };
        // The text has its own colors, so it waits until the bar is almost there.
        if ink.opacity.get() > 0.5 {
            self.find
                .edit
                .draw(ink.target, &ink.brush, area, &style, caret);
        }
    }

    /// The search comes from behind the toolbar and goes back there.
    fn draw_find_bar(&mut self, ink: &Ink<'_>, regions: &Regions) {
        let level = self.motion.level(Part::Find, regions.find.is_some());
        let find = regions.find.clone().or_else(|| {
            (level > 0.0)
                .then(|| Bar::find(regions.canvas, ink.scale))
                .flatten()
        });
        if let Some((bar, text)) = find {
            let dy = (level - 1.0) * 24.0 * ink.scale;
            ink.opacity.set(level);
            self.draw_find(ink, &bar.moved(0.0, dy), text.moved(0.0, dy));
            ink.opacity.set(1.0);
        }
    }

    /// Name and shortcut of the button under the mouse.
    fn draw_hint(&self, ink: &Ink<'_>, regions: &Regions, window: PxRect) {
        let button = match self.hover {
            Some(Hit::Button(button)) => button,
            Some(Hit::CloseSide) => Button::Close,
            _ => return,
        };
        let bars = [
            regions.floating.as_ref(),
            regions.find.as_ref().map(|(bar, _)| bar),
            regions.selection.as_ref(),
            regions.marker.as_ref(),
            Some(&regions.toolbar),
            regions.side.as_ref().map(|side| &side.tabs),
        ];
        let point = self.pointer;
        let Some(rect) = bars
            .into_iter()
            .flatten()
            .filter_map(|bar| bar.rect(button))
            .find(|rect| rect.contains(point))
        else {
            return;
        };
        let scale = ink.scale;
        let (name, shortcut) = if self.hover == Some(Hit::CloseSide) {
            (Button::Close.label(ink.spanish).0, "Ctrl+B")
        } else {
            self.icon(button).label(ink.spanish)
        };
        let format = &ink.fonts.outline;
        let name_width = text_width(format, name);
        let gap = if shortcut.is_empty() { 0.0 } else { 10.0 } * scale;
        let width = name_width + gap + text_width(format, shortcut) + 20.0 * scale;
        let height = 28.0 * scale;
        let mut top = rect.bottom + 7.0 * scale;
        if top + height > window.bottom {
            top = rect.top - 7.0 * scale - height;
        }
        let left = ((rect.left + rect.right - width) / 2.0)
            .min(window.right - width - 6.0 * scale)
            .max(6.0 * scale)
            .round();
        let area = PxRect::new(left, top.round(), left + width, top.round() + height);
        ink.surface(area, 7.0);
        let start = left + 10.0 * scale;
        let place = PxRect::new(start, area.top, area.right, area.bottom);
        ink.text(format, name, place, ink.colors.text);
        let place = PxRect::new(start + name_width + gap, area.top, area.right, area.bottom);
        ink.text(format, shortcut, place, ink.colors.muted);
    }
}

/// The reader keeps the orange of the application for its own icon.
fn reader_palette(dark: bool) -> MenuPalette {
    let colors = MenuPalette::for_dark(dark);
    let (accent, selected) = if dark {
        (0x5bb2ff, 0x2c3440)
    } else {
        (0x1f6fd1, 0xe2ecf8)
    };
    MenuPalette {
        accent,
        selected,
        selected_text: colors.text,
        ..colors
    }
}

fn packed(value: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F) -> u32 {
    let part = |channel: f32| (channel * 255.0).round() as u32;
    part(value.r) << 16 | part(value.g) << 8 | part(value.b)
}

impl AppState {
    /// Draws the reader. Returns whether every page on screen has its image.
    pub(in super::super) fn draw_pdf(&mut self, target: &ID2D1HwndRenderTarget) -> bool {
        self.pdf_next_frame();
        let Some(regions) = self.pdf_regions() else {
            return false;
        };
        let scale = regions.scale;
        let Some(fonts) = self.chrome.fonts(scale) else {
            return false;
        };
        let dark = self.settings.is_dark();
        let palette = Palette::for_dark(dark);
        let render: ID2D1RenderTarget = match target.cast() {
            Ok(render) => render,
            Err(_) => return false,
        };
        let Ok(brush) = (unsafe { render.CreateSolidColorBrush(&overlay::WHITE, None) }) else {
            return false;
        };
        let ink = Ink {
            target: &render,
            brush,
            fonts: &fonts,
            colors: reader_palette(dark),
            scale,
            spanish: self.spanish(),
            dark,
            opacity: Cell::new(1.0),
        };
        let layout = self.chrome_layout();
        let window = PxRect::new(
            0.0,
            0.0,
            layout.image.right,
            if self.fullscreen {
                layout.image.bottom
            } else {
                layout.status.bottom
            },
        );
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        if view
            .icons
            .as_ref()
            .is_none_or(|icons| icons.cell != Icons::cell(scale))
        {
            view.icons = Icons::new(&render, scale)
                .inspect_err(|error| eprintln!("KGen View could not draw the PDF icons: {error}"))
                .ok();
        }
        view.rasters.begin_frame();
        let mut complete = false;
        let shown = view.motion.level(Part::Side, regions.side.is_some());
        // While it leaves, the panel is no longer one of the regions.
        let leaving = view.side.leaving.filter(|_| shown > 0.0);
        view.side.leaving = leaving;
        let side = regions
            .side
            .as_ref()
            .map(|side| side.moved(0.0))
            .or_else(|| {
                leaving?;
                let window = layout.image;
                Some(SideRegions::new(window, view.side.width, scale))
            })
            .map(|side| side.moved((shown - 1.0) * (side.area.right - side.area.left)));
        let mut canvas = regions.canvas;
        if let Some(side) = &side {
            canvas.left = side.area.right.max(layout.image.left);
        }
        ink.clip(canvas);
        if view.ready() {
            // At night the light theme must not leave a white frame around the pages.
            let night = view
                .motion
                .level(Part::Night, view.colors == PageColors::Night);
            if night > 0.0 && !dark {
                ink.fill(canvas, NIGHT_CANVAS, night);
            }
            for page in view.geometry.drawn() {
                view.draw_page(target, &ink, page);
            }
            view.draw_field(&ink);
            view.draw_scrollbars(&ink, &regions);
        } else {
            let text = if ink.spanish {
                "Abriendo el documento…"
            } else {
                "Opening the document…"
            };
            ink.text(&fonts.value, text, regions.canvas, ink.colors.muted);
        }
        view.draw_find_bar(&ink, &regions);
        ink.end_clip();
        if let Some(side) = &side {
            let tab = view.side.tab;
            view.side.tab = tab.or(leaving);
            view.draw_side(target, &ink, side, packed(palette.chrome));
            view.side.tab = tab;
        }
        let bar = regions.toolbar.area;
        if bar.bottom > bar.top {
            ink.fill(bar, packed(palette.chrome), 1.0);
            let line = scale.max(1.0).round();
            ink.fill(
                PxRect::new(bar.left, bar.bottom - line, bar.right, bar.bottom),
                ink.colors.border,
                1.0,
            );
            view.draw_bar(&ink, &regions.toolbar);
        }
        let level = view
            .motion
            .level(Part::Selection, regions.selection.is_some());
        if let Some(bar) = &regions.selection {
            ink.opacity.set(level);
            let bar = bar.moved(0.0, (1.0 - level) * 8.0 * scale);
            ink.surface(bar.area, 9.0);
            view.draw_bar(&ink, &bar);
        }
        let level = view.motion.level(Part::Marker, regions.marker.is_some());
        let marker = regions.marker.clone().or_else(|| {
            let below = regions.find.as_ref().map(|(bar, _)| bar.area);
            (level > 0.0)
                .then(|| Bar::marker(regions.canvas, scale, below))
                .flatten()
        });
        if let Some(bar) = &marker {
            ink.opacity.set(level);
            let bar = bar.moved(0.0, (level - 1.0) * 10.0 * scale);
            ink.surface(bar.area, 11.0);
            view.draw_bar(&ink, &bar);
            ink.opacity.set(1.0);
        }
        let level = view
            .motion
            .level(Part::Floating, regions.floating.is_some());
        let floating = regions.floating.clone().or_else(|| {
            (level > 0.0 && self.fullscreen)
                .then(|| Bar::floating(regions.canvas, scale))
                .flatten()
        });
        if let Some(bar) = &floating {
            ink.opacity.set(level);
            let bar = bar.moved(0.0, (1.0 - level) * 16.0 * scale);
            ink.surface(bar.area, 11.0);
            view.draw_bar(&ink, &bar);
        }
        if let Some((text, since)) = &view.notice {
            let age = since.elapsed();
            let part = |time: Duration| time.as_secs_f32() / NOTICE_FADE.as_secs_f32();
            let level = part(age)
                .min(part(NOTICE_TIME.saturating_sub(age)))
                .clamp(0.0, 1.0);
            view.motion.moving |= level > 0.0 && level < 1.0;
            ink.opacity.set(level);
            let width = text_width(&fonts.value, text) + 32.0 * scale;
            let middle = (regions.canvas.left + regions.canvas.right) / 2.0;
            let bottom = regions
                .floating
                .as_ref()
                .map_or(regions.canvas.bottom, |bar| bar.area.top)
                - 20.0 * scale;
            let place = PxRect::new(
                (middle - width / 2.0).round(),
                (bottom - 34.0 * scale).round(),
                (middle + width / 2.0).round(),
                bottom.round(),
            );
            ink.surface(place, 17.0);
            ink.text(&fonts.value, text, place, ink.colors.text);
        }
        let hint = view.hint && view.pressed.is_none();
        let level = view.motion.level(Part::Hint, hint);
        if hint {
            ink.opacity.set(level);
            view.draw_hint(&ink, &regions, window);
        }
        if view.ready() {
            let wanted = view.wanted(&regions);
            complete = !wanted.iter().any(|wanted| {
                matches!(wanted, Wanted::Raster(request)
                    if !request.thumbnail && view.geometry.visible(false).contains(&request.page))
            });
            self.pdf_service.want(view.generation, wanted);
        }
        complete
    }
}

#[test]
fn dates_of_the_document_are_readable() {
    assert_eq!(readable_date("D:20240131120500+01'00'"), "31/01/2024 12:05");
    assert_eq!(readable_date("D:20240131"), "31/01/2024");
    assert_eq!(readable_date("ayer"), "ayer");
    assert_eq!(readable_date(""), "");
}

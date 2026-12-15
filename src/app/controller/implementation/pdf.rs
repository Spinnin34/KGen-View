use super::*;
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
};
use windows::Win32::Graphics::Direct2D::{
    Common::{D2D_RECT_F, D2D1_COLOR_F},
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, ID2D1HwndRenderTarget,
};

const PDF_GUTTER: f32 = 18.0;
const PDF_SPREAD_GAP: f32 = 14.0;
const PDF_TEXT_CACHE_LIMIT: usize = 8;
// A tall sidebar alone can show more than eight thumbnails. Retain the byte cap.
const PDF_RASTER_LIMIT: usize = 64;
const PDF_CACHE_BYTES: usize = 256 * 1024 * 1024;
pub(super) const TIMER_PDF_SCROLL: usize = 11;

fn rotate_page_point(x: f32, y: f32, width: f32, height: f32, rotation: u16) -> (f32, f32) {
    match rotation % 360 {
        90 => (y, width - x),
        180 => (width - x, height - y),
        270 => (height - y, x),
        _ => (x, y),
    }
}

fn unrotate_page_point(x: f32, y: f32, width: f32, height: f32, rotation: u16) -> (f32, f32) {
    match rotation % 360 {
        90 => (width - y, x),
        180 => (width - x, height - y),
        270 => (y, height - x),
        _ => (x, y),
    }
}

fn rotate_page_bounds(
    bounds: crate::pdf::PdfBounds,
    width: f32,
    height: f32,
    rotation: u16,
) -> crate::pdf::PdfBounds {
    let (left, bottom, right, top) = bounds;
    let points = [
        rotate_page_point(left, bottom, width, height, rotation),
        rotate_page_point(left, top, width, height, rotation),
        rotate_page_point(right, bottom, width, height, rotation),
        rotate_page_point(right, top, width, height, rotation),
    ];
    let mut left = f32::INFINITY;
    let mut bottom = f32::INFINITY;
    let mut right = f32::NEG_INFINITY;
    let mut top = f32::NEG_INFINITY;
    for (x, y) in points {
        left = left.min(x);
        bottom = bottom.min(y);
        right = right.max(x);
        top = top.max(y);
    }
    (left, bottom, right, top)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PdfZoomMode {
    FitPage,
    FitWidth,
    Actual,
    Custom,
}

fn ensure_pdf_bitmap(
    target: &ID2D1HwndRenderTarget,
    raster: &mut PdfRaster,
    properties: &D2D1_BITMAP_PROPERTIES,
) -> bool {
    if raster.bitmap.is_none()
        && let Ok(memory) = crate::resources::gpu_budget().reserve(raster.pixels.len())
        && let Ok(bitmap) = unsafe {
            target.CreateBitmap(
                D2D_SIZE_U {
                    width: raster.width,
                    height: raster.height,
                },
                Some(raster.pixels.as_ptr().cast()),
                raster.width * 4,
                properties,
            )
        }
    {
        raster.bitmap = Some(bitmap);
        raster.memory = Some(memory);
    }
    raster.bitmap.is_some()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PdfSidebar {
    None,
    Thumbnails,
    Outline,
}

struct PdfRaster {
    requested_width: u32,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    bitmap: Option<ID2D1Bitmap>,
    memory: Option<crate::resources::Reservation>,
}

type PlacementKey = (crate::ui::layout::PxRect, u16, bool, u32, u8, usize);
struct PlacementCache {
    key: PlacementKey,
    pages: Vec<(usize, D2D_RECT_F)>,
}

fn selection_text(
    pages: &HashMap<usize, Vec<crate::pdf::PdfTextChar>>,
    a: (usize, usize),
    b: (usize, usize),
) -> Option<String> {
    let (start, end) = if a <= b { (a, b) } else { (b, a) };
    let mut selected = String::new();
    for page in start.0..=end.0 {
        let chars = pages.get(&page)?;
        let first = if page == start.0 { start.1 } else { 0 };
        let last = if page == end.0 {
            end.1.saturating_add(1)
        } else {
            chars.len()
        };
        if first > last || last > chars.len() {
            return None;
        }
        if page != start.0 {
            selected.push('\n');
        }
        selected.extend(chars[first..last].iter().map(|ch| ch.value));
    }
    Some(selected)
}

pub(crate) struct PdfView {
    info: crate::pdf::PdfOpenInfo,
    generation: u64,
    current_page: usize,
    rotation: u16,
    zoom: f32,
    zoom_mode: PdfZoomMode,
    scroll_y: f32,
    facing: bool,
    sidebar: PdfSidebar,
    outline_offset: usize,
    thumbnail_offset: Option<usize>,
    pub(super) dirty: bool,
    pub(super) saving: bool,
    pending: HashSet<usize>,
    failed: HashSet<usize>,
    rasters: HashMap<usize, PdfRaster>,
    raster_order: VecDeque<usize>,
    search: Option<crate::pdf::PdfSearchMatch>,
    text_pages: HashMap<usize, Vec<crate::pdf::PdfTextChar>>,
    text_pending: HashSet<usize>,
    text_failed: HashSet<usize>,
    selection: Option<((usize, usize), (usize, usize))>,
    selecting: bool,
    toolbar_pressed: Option<crate::ui::pdf::Action>,
    toolbar_hover: Option<crate::ui::pdf::Action>,
    toolbar_focus: Option<crate::ui::pdf::Action>,
    scroll_remaining: f32,
    placement_cache: RefCell<Option<PlacementCache>>,
    error: Option<String>,
}

impl PdfView {
    pub fn loading(path: PathBuf, generation: u64) -> Self {
        Self {
            info: crate::pdf::PdfOpenInfo {
                path,
                file_size: 0,
                pages: Vec::new(),
                bookmarks: Vec::new(),
                fields: Vec::new(),
                links: Vec::new(),
                metadata: Default::default(),
            },
            generation,
            current_page: 0,
            rotation: 0,
            zoom: 1.0,
            zoom_mode: PdfZoomMode::FitPage,
            scroll_y: 0.0,
            facing: false,
            sidebar: PdfSidebar::None,
            outline_offset: 0,
            thumbnail_offset: None,
            dirty: false,
            saving: false,
            pending: HashSet::new(),
            failed: HashSet::new(),
            rasters: HashMap::new(),
            raster_order: VecDeque::new(),
            search: None,
            text_pages: HashMap::new(),
            text_pending: HashSet::new(),
            text_failed: HashSet::new(),
            selection: None,
            selecting: false,
            toolbar_pressed: None,
            toolbar_hover: None,
            toolbar_focus: None,
            scroll_remaining: 0.0,
            placement_cache: RefCell::new(None),
            error: None,
        }
    }

    fn ready(&self) -> bool {
        !self.info.pages.is_empty()
    }

    fn canvas_area(&self, area: crate::ui::layout::PxRect) -> crate::ui::layout::PxRect {
        if self.sidebar == PdfSidebar::None {
            area
        } else {
            let width = ((area.right - area.left) * 0.30).clamp(145.0, 205.0);
            crate::ui::layout::PxRect::new(area.left + width, area.top, area.right, area.bottom)
        }
    }

    fn sidebar_area(&self, area: crate::ui::layout::PxRect) -> Option<crate::ui::layout::PxRect> {
        (self.sidebar != PdfSidebar::None).then(|| {
            let width = ((area.right - area.left) * 0.30).clamp(145.0, 205.0);
            crate::ui::layout::PxRect::new(area.left, area.top, area.left + width, area.bottom)
        })
    }

    fn thumbnail_items(&self, rail: crate::ui::layout::PxRect) -> Vec<(usize, D2D_RECT_F)> {
        if self.sidebar != PdfSidebar::Thumbnails || self.info.pages.is_empty() {
            return Vec::new();
        }
        let item_height = 136.0;
        let visible = ((rail.bottom - rail.top) / item_height).floor().max(1.0) as usize;
        let start = self
            .thumbnail_offset
            .unwrap_or_else(|| self.current_page.saturating_sub(visible / 2));
        let start = start.min(self.info.pages.len().saturating_sub(visible));
        (start..(start + visible).min(self.info.pages.len()))
            .enumerate()
            .map(|(slot, page)| {
                let top = rail.top + slot as f32 * item_height + 8.0;
                let width = (rail.right - rail.left - 24.0).max(40.0);
                let height = (item_height - 18.0).max(40.0);
                let page_size = self.page_size(page).unwrap_or((1.0, 1.0));
                let scale = (width / page_size.0).min(height / page_size.1).max(0.001);
                let w = page_size.0 * scale;
                let h = page_size.1 * scale;
                let left = rail.left + ((rail.right - rail.left) - w) / 2.0;
                let y = top + (height - h) / 2.0;
                (
                    page,
                    D2D_RECT_F {
                        left,
                        top: y,
                        right: left + w,
                        bottom: y + h,
                    },
                )
            })
            .collect()
    }

    fn outline_items(&self, rail: crate::ui::layout::PxRect) -> Vec<(usize, D2D_RECT_F)> {
        if self.sidebar != PdfSidebar::Outline || self.info.bookmarks.is_empty() {
            return Vec::new();
        }
        let row_height = 34.0;
        let visible = ((rail.bottom - rail.top) / row_height).floor().max(1.0) as usize;
        let start = self
            .outline_offset
            .min(self.info.bookmarks.len().saturating_sub(visible));
        (start..(start + visible).min(self.info.bookmarks.len()))
            .map(|index| {
                let top = rail.top + (index - start) as f32 * row_height;
                (
                    index,
                    D2D_RECT_F {
                        left: rail.left + 5.0,
                        top,
                        right: rail.right - 5.0,
                        bottom: top + row_height - 2.0,
                    },
                )
            })
            .collect()
    }

    fn page_size(&self, page: usize) -> Option<(f32, f32)> {
        let size = self.info.pages.get(page)?;
        if self.rotation.is_multiple_of(180) {
            Some((size.width, size.height))
        } else {
            Some((size.height, size.width))
        }
    }

    fn placements(&self, area: crate::ui::layout::PxRect) -> Vec<(usize, D2D_RECT_F)> {
        if !self.ready() {
            return Vec::new();
        }
        let mode = match self.zoom_mode {
            PdfZoomMode::FitPage => 0,
            PdfZoomMode::FitWidth => 1,
            PdfZoomMode::Actual => 2,
            PdfZoomMode::Custom => 3,
        };
        let key = (
            area,
            self.rotation,
            self.facing,
            self.zoom.to_bits(),
            mode,
            self.info.pages.len(),
        );
        if let Some(cache) = self
            .placement_cache
            .borrow()
            .as_ref()
            .filter(|cache| cache.key == key)
        {
            return cache
                .pages
                .iter()
                .map(|(page, rect)| {
                    (
                        *page,
                        D2D_RECT_F {
                            top: rect.top - self.scroll_y,
                            bottom: rect.bottom - self.scroll_y,
                            ..*rect
                        },
                    )
                })
                .collect();
        }
        let columns = if self.facing { 2 } else { 1 };
        let max_width = self
            .info
            .pages
            .iter()
            .enumerate()
            .filter_map(|(page, _)| self.page_size(page).map(|size| size.0))
            .fold(0.0f32, f32::max);
        let gap = if self.facing { PDF_SPREAD_GAP } else { 0.0 };
        let fit_width =
            ((area.right - area.left - gap) / (max_width * columns as f32).max(1.0)).max(0.001);
        let first_row_height = (0..columns.min(self.info.pages.len()))
            .filter_map(|page| self.page_size(page).map(|size| size.1))
            .fold(0.0f32, f32::max);
        let fit_height =
            ((area.bottom - area.top - PDF_GUTTER) / first_row_height.max(1.0)).max(0.001);
        let scale = match self.zoom_mode {
            PdfZoomMode::FitPage => fit_width.min(fit_height),
            PdfZoomMode::FitWidth => fit_width,
            PdfZoomMode::Actual => 96.0 / 72.0,
            PdfZoomMode::Custom => self.zoom,
        }
        .clamp(0.02, 8.0);
        let row_count = self.info.pages.len().div_ceil(columns);
        let mut y = area.top;
        let mut placements = Vec::with_capacity(self.info.pages.len());
        for row in 0..row_count {
            let first = row * columns;
            let end = (first + columns).min(self.info.pages.len());
            let mut row_width = 0.0;
            let mut row_height: f32 = 0.0;
            let mut pages_in_row = 0usize;
            for page in first..end {
                if let Some((width, height)) = self.page_size(page) {
                    row_width += width;
                    row_height = row_height.max(height);
                    pages_in_row += 1;
                }
            }
            row_width = row_width * scale + gap * scale * pages_in_row.saturating_sub(1) as f32;
            row_height *= scale;
            let mut x = area.left + ((area.right - area.left) - row_width) / 2.0;
            for page in first..end {
                let Some((width, height)) = self.page_size(page) else {
                    continue;
                };
                let page_width = width * scale;
                let page_height = height * scale;
                let top = y + (row_height - page_height) / 2.0;
                placements.push((
                    page,
                    D2D_RECT_F {
                        left: x,
                        top,
                        right: x + page_width,
                        bottom: top + page_height,
                    },
                ));
                x += page_width + gap * scale;
            }
            y += row_height + PDF_GUTTER;
        }
        self.placement_cache.replace(Some(PlacementCache {
            key,
            pages: placements.clone(),
        }));
        for (_, rect) in &mut placements {
            rect.top -= self.scroll_y;
            rect.bottom -= self.scroll_y;
        }
        placements
    }

    fn current_scale(&self, area: crate::ui::layout::PxRect) -> f32 {
        self.placements(area)
            .first()
            .and_then(|(page, rect)| {
                self.page_size(*page)
                    .map(|size| (rect.right - rect.left) / size.0.max(1.0))
            })
            .unwrap_or(1.0)
    }

    fn page_top(&self, page: usize, area: crate::ui::layout::PxRect) -> Option<f32> {
        self.placements(area)
            .into_iter()
            .find_map(|(index, rect)| (index == page).then_some(rect.top))
    }

    fn insert_raster(
        &mut self,
        page: usize,
        requested_width: u32,
        width: u32,
        height: u32,
        mut rgba: Vec<u8>,
    ) {
        if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
            self.failed.insert(page);
            self.error = Some("PDFium devolvió una página con datos incompletos.".into());
            return;
        }
        for pixel in rgba.as_chunks_mut::<4>().0 {
            let alpha = u16::from(pixel[3]);
            let red = (u16::from(pixel[0]) * alpha / 255) as u8;
            let green = (u16::from(pixel[1]) * alpha / 255) as u8;
            let blue = (u16::from(pixel[2]) * alpha / 255) as u8;
            pixel[0] = blue;
            pixel[1] = green;
            pixel[2] = red;
        }
        // Do not count the old thumbnail against the replacement's byte budget.
        self.rasters.remove(&page);
        self.raster_order.retain(|candidate| *candidate != page);
        while self.rasters.len() >= PDF_RASTER_LIMIT
            || self
                .rasters
                .values()
                .map(|raster| raster.pixels.len())
                .sum::<usize>()
                + rgba.len()
                > PDF_CACHE_BYTES
        {
            let Some(oldest) = self.raster_order.pop_front() else {
                break;
            };
            self.rasters.remove(&oldest);
        }
        self.rasters.insert(
            page,
            PdfRaster {
                requested_width,
                width,
                height,
                pixels: rgba,
                bitmap: None,
                memory: None,
            },
        );
        self.raster_order.push_back(page);
        self.error = None;
    }

    pub(super) fn device_lost(&mut self) {
        for raster in self.rasters.values_mut() {
            raster.bitmap = None;
            raster.memory = None;
        }
    }

    fn scroll_by(&mut self, delta: f32, area: crate::ui::layout::PxRect) {
        let placements = self.placements(area);
        let content_end = placements
            .iter()
            .rev()
            .take(if self.facing { 2 } else { 1 })
            .map(|(_, rect)| rect.bottom + self.scroll_y)
            .fold(area.bottom, f32::max);
        let max_scroll = (content_end - area.bottom).max(0.0);
        self.scroll_y = (self.scroll_y + delta).clamp(0.0, max_scroll);
        let placements = self.placements(area);
        let middle = (area.top + area.bottom) / 2.0;
        if let Some((page, _)) = placements.iter().min_by(|(_, a), (_, b)| {
            let da = ((a.top + a.bottom) / 2.0 - middle).abs();
            let db = ((b.top + b.bottom) / 2.0 - middle).abs();
            da.total_cmp(&db)
        }) {
            self.current_page = *page;
        }
    }

    fn reflow(&mut self, area: crate::ui::layout::PxRect) {
        let canvas = self.canvas_area(area);
        let fraction = self
            .placement_cache
            .borrow()
            .as_ref()
            .and_then(|cache| {
                cache.pages.get(self.current_page).map(|(_, page)| {
                    (cache.key.0.top + self.scroll_y - page.top) / (page.bottom - page.top).max(1.0)
                })
            })
            .unwrap_or(0.0);
        if let Some((_, page)) = self.placements(canvas).get(self.current_page) {
            self.scroll_y = (self.scroll_y + page.top - canvas.top
                + fraction * (page.bottom - page.top))
                .max(0.0);
        }
    }

    fn go_to_page(&mut self, page: usize, area: crate::ui::layout::PxRect) {
        if self.info.pages.is_empty() {
            return;
        }
        self.current_page = page.min(self.info.pages.len() - 1);
        self.scroll_remaining = 0.0;
        if let Some(top) = self.page_top(self.current_page, area) {
            self.scroll_y = (self.scroll_y + top - area.top).max(0.0);
        }
    }
}

impl AppState {
    fn pdf_toolbar_layout(&self) -> crate::ui::pdf::Layout {
        let chrome = self.chrome_layout();
        crate::ui::pdf::Layout::from_chrome(
            chrome.toolbar,
            chrome.scale,
            self.update_available.is_some(),
        )
    }

    pub(super) fn draw_pdf_chrome(
        &self,
        target: &ID2D1HwndRenderTarget,
        fonts: &crate::ui::status::Fonts,
    ) {
        use crate::ui::{
            layout::PxRect,
            pdf::Action,
            theme::{MenuPalette, rgb},
        };
        use windows::Win32::Graphics::{
            Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP, DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        };
        let Some(view) = self.pdf.as_ref() else {
            return;
        };
        let layout = self.pdf_toolbar_layout();
        if layout.buttons.is_empty() {
            return;
        }
        let scale = fonts.scale;
        let palette = MenuPalette::for_dark(self.settings.is_dark());
        let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&rgb(palette.surface), None) })
        else {
            return;
        };
        let spanish = self.lang() == Language::Spanish;
        let number = view.current_page + 1;
        let count = view.info.pages.len();
        let page = if count == 0 {
            "…".to_owned()
        } else if !layout.expanded || count > 9999 {
            format!("{number} / {count}")
        } else if spanish {
            format!("Página {number} de {count}")
        } else {
            format!("Page {number} of {count}")
        };
        let dark = self.settings.is_dark();
        let panel = if dark { 0x191a1d } else { 0xffffff };
        let inset = if dark { 0x27292d } else { 0xf1f3f5 };
        unsafe {
            brush.SetColor(&rgb(panel));
            target.FillRectangle(&layout.toolbar.as_d2d(), &brush);
            brush.SetColor(&rgb(palette.border));
            target.FillRectangle(
                &PxRect::new(
                    layout.toolbar.left,
                    layout.toolbar.bottom - scale,
                    layout.toolbar.right,
                    layout.toolbar.bottom,
                )
                .as_d2d(),
                &brush,
            );
            for group in layout.groups {
                let shape = group.as_rounded(7.0 * scale);
                brush.SetColor(&rgb(inset));
                target.FillRoundedRectangle(&shape, &brush);
                brush.SetColor(&rgb(palette.border));
                target.DrawRoundedRectangle(&shape, &brush, scale, None);
            }
            for (action, rect) in layout.buttons {
                let selected = match action {
                    Action::Thumbnails => view.sidebar == PdfSidebar::Thumbnails,
                    Action::Bookmarks => view.sidebar == PdfSidebar::Outline,
                    Action::Facing => view.facing,
                    Action::FitWidth => view.zoom_mode == PdfZoomMode::FitWidth,
                    Action::FitPage => view.zoom_mode == PdfZoomMode::FitPage,
                    Action::Actual => view.zoom_mode == PdfZoomMode::Actual,
                    _ => false,
                };
                let hot = view.toolbar_hover == Some(action);
                let pressed = view.toolbar_pressed == Some(action);
                let primary = action == Action::Update;
                let shape = rect.inset(scale).as_rounded(6.0 * scale);
                if primary || pressed || hot {
                    brush.SetColor(&rgb(if primary {
                        0xff974f
                    } else if pressed {
                        palette.border
                    } else {
                        palette.hover
                    }));
                    target.FillRoundedRectangle(&shape, &brush);
                }
                if selected {
                    let center = (rect.left + rect.right) * 0.5;
                    let mark = PxRect::new(
                        center - 10.0 * scale,
                        rect.bottom + 3.0 * scale,
                        center + 10.0 * scale,
                        rect.bottom + 5.0 * scale,
                    );
                    brush.SetColor(&rgb(palette.accent));
                    target.FillRoundedRectangle(&mark.as_rounded(scale), &brush);
                }
                if view.toolbar_focus == Some(action) {
                    brush.SetColor(&rgb(palette.accent));
                    target.DrawRoundedRectangle(&shape, &brush, 1.5 * scale, None);
                }
                let boundary = match action {
                    Action::Previous => number == 1,
                    Action::Next => number >= count,
                    _ => false,
                };
                brush.SetColor(&rgb(if primary {
                    0x241709
                } else if selected {
                    palette.accent
                } else if boundary {
                    if dark { 0x858890 } else { 0x7d8188 }
                } else {
                    palette.text
                }));
                let mut label_rect = rect;
                use crate::ui::icons::LineIcon;
                let vector = match action {
                    Action::FitWidth => Some(LineIcon::Width),
                    Action::FitPage => Some(LineIcon::Page),
                    Action::Open => Some(LineIcon::Folder),
                    _ => None,
                };
                if vector.is_some() || action.icon().is_some() {
                    let expanded = rect.right - rect.left > 50.0 * scale;
                    let mut icon_rect = rect;
                    if expanded {
                        icon_rect.right = rect.left + 32.0 * scale;
                        label_rect.left = icon_rect.right - 2.0 * scale;
                        label_rect.right -= 7.0 * scale;
                    }
                    if let Some(icon) = vector {
                        icon.draw(target, &brush, icon_rect, scale);
                    } else if let Some(glyph) = action.icon() {
                        target.DrawText(
                            &[glyph],
                            &fonts.icon,
                            &icon_rect.as_d2d(),
                            &brush,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    if !expanded {
                        continue;
                    }
                }
                let label = match action {
                    Action::Page => page.as_str(),
                    Action::Actual => self.status_model.zoom.as_deref().unwrap_or("100 %"),
                    _ => action.label(spanish),
                };
                target.DrawText(
                    &label.encode_utf16().collect::<Vec<_>>(),
                    &fonts.label,
                    &label_rect.as_d2d(),
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    pub(super) fn pdf_toolbar_press(&mut self, point: POINT) -> bool {
        let hit = self.pdf_toolbar_layout().hit(point);
        if let Some(view) = self.pdf.as_mut() {
            view.toolbar_pressed = hit;
        }
        hit.is_some()
    }

    pub(super) fn pdf_toolbar_hover(&mut self, point: POINT) -> bool {
        let hit = self.pdf_toolbar_layout().hit(point);
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        let changed = view.toolbar_hover != hit;
        view.toolbar_hover = hit;
        changed
    }

    pub(super) fn pdf_hover_label(&self) -> Option<&'static str> {
        let view = self.pdf.as_ref()?;
        Some(
            view.toolbar_hover
                .or(view.toolbar_focus)?
                .label(self.lang() == Language::Spanish),
        )
    }

    pub(super) fn pdf_toolbar_focus(&mut self, reverse: bool) {
        let layout = self.pdf_toolbar_layout();
        if let Some(view) = self.pdf.as_mut() {
            let current = view
                .toolbar_focus
                .and_then(|action| layout.buttons.iter().position(|(item, _)| *item == action));
            let count = layout.buttons.len();
            if count == 0 {
                view.toolbar_focus = None;
                return;
            }
            let next = match (current, reverse) {
                (Some(index), true) => (index + count - 1) % count,
                (Some(index), false) => (index + 1) % count,
                (None, true) => count - 1,
                (None, false) => 0,
            };
            view.toolbar_focus = Some(layout.buttons[next].0);
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub(super) fn pdf_toolbar_activate_focus(&mut self) -> bool {
        let Some(action) = self.pdf.as_ref().and_then(|view| view.toolbar_focus) else {
            return false;
        };
        let layout = self.pdf_toolbar_layout();
        let Some((_, rect)) = layout.buttons.iter().find(|(item, _)| *item == action) else {
            return false;
        };
        let point = POINT {
            x: ((rect.left + rect.right) / 2.0) as i32,
            y: ((rect.top + rect.bottom) / 2.0) as i32,
        };
        self.pdf_toolbar_press(point);
        self.pdf_toolbar_release(point)
    }

    pub(super) fn pdf_toolbar_release(&mut self, point: POINT) -> bool {
        let hit = self.pdf_toolbar_layout().hit(point);
        let Some(pressed) = self
            .pdf
            .as_mut()
            .and_then(|view| view.toolbar_pressed.take())
        else {
            return false;
        };
        if hit != Some(pressed) {
            return true;
        }
        use crate::ui::pdf::Action;
        match pressed {
            Action::Open => self.open_dialog(),
            Action::Thumbnails => self.pdf_toggle_thumbnails(),
            Action::Bookmarks => self.pdf_bookmarks(),
            Action::Search => self.pdf_search(),
            Action::Previous => self.pdf_navigate_page(-1),
            Action::Page => self.pdf_go_to_dialog(),
            Action::Next => self.pdf_navigate_page(1),
            Action::ZoomOut => self.pdf_zoom(1.0 / 1.15),
            Action::Actual => self.pdf_set_zoom_mode(PdfZoomMode::Actual),
            Action::ZoomIn => self.pdf_zoom(1.15),
            Action::FitWidth => self.pdf_set_zoom_mode(PdfZoomMode::FitWidth),
            Action::FitPage => self.pdf_set_zoom_mode(PdfZoomMode::FitPage),
            Action::Facing => {
                let facing = self.pdf.as_ref().is_some_and(|view| !view.facing);
                self.pdf_set_facing(facing);
            }
            Action::Rotate => self.pdf_rotate(90),
            Action::Save => self.pdf_save(),
            Action::SaveAs => {
                self.pdf_save_as();
            }
            Action::EditForm => self.pdf_edit_form(),
            Action::Print => self.pdf_print(),
            Action::Info => self.pdf_info(),
            Action::Fullscreen => self.toggle_fullscreen(),
            Action::Update => {
                if self.update_available.is_some() {
                    self.begin_update_install();
                } else {
                    self.begin_update_check(true);
                }
            }
        }
        true
    }

    pub(super) fn start_pdf(&mut self, path: PathBuf, generation: u64) {
        if std::mem::take(&mut self.startup_window_pending) {
            let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_STARTUP_WINDOW) };
        }
        self.chrome.toolbar.hovered = None;
        self.chrome.toolbar.pressed = None;
        if !self.fullscreen && !unsafe { IsZoomed(self.hwnd).as_bool() } {
            unsafe {
                let _ = ShowWindow(
                    self.hwnd,
                    windows::Win32::UI::WindowsAndMessaging::SW_MAXIMIZE,
                );
            }
        }
        self.document = None;
        self.fast_preview = None;
        self.fast_preview_bitmap = None;
        self.bitmaps.clear();
        self.active_path = Some(path.clone());
        self.loading_path = Some(path.clone());
        self.pdf = Some(PdfView::loading(path.clone(), generation));
        self.pdf_service.open(generation, path.clone(), None);
        updater::register_restart(Some(&path), None);
        self.update_title();
        self.update_status(Some(if self.lang() == Language::Spanish {
            "Abriendo PDF…"
        } else {
            "Opening PDF…"
        }));
    }

    pub(super) fn accept_pdf_results(&mut self) {
        let results = self.pdf_service.take_results();
        for result in results {
            match result {
                crate::pdf::PdfResult::Opened {
                    generation,
                    result,
                    needs_password,
                } if generation == self.generation => match result {
                    Ok(info) => {
                        if let Some(view) = self.pdf.as_mut() {
                            view.info = *info;
                            view.current_page = 0;
                            view.error = None;
                        }
                        self.loading_path = None;
                        self.load_time_ms = self
                            .load_started
                            .take()
                            .map_or(0, |time| time.elapsed().as_millis());
                        self.active_path = self.pdf.as_ref().map(|view| view.info.path.clone());
                        self.update_title();
                        self.update_pdf_status(None);
                        unsafe {
                            let _ = InvalidateRect(Some(self.hwnd), None, false);
                        }
                    }
                    Err(error) if needs_password => {
                        let title = if self.lang() == Language::Spanish {
                            "Contraseña del PDF"
                        } else {
                            "PDF password"
                        };
                        if let Some(password) =
                            crate::platform::text_prompt::prompt(self.hwnd, title, "")
                        {
                            let path = self.pdf.as_ref().map(|view| view.info.path.clone());
                            if let Some(path) = path {
                                self.pdf_service.open(generation, path, Some(password));
                            }
                        } else {
                            self.pdf = None;
                            self.loading_path = None;
                            self.show_error(&error);
                            self.update_status(None);
                        }
                    }
                    Err(error) => {
                        self.pdf = None;
                        self.loading_path = None;
                        self.load_started = None;
                        self.show_error(&error);
                        self.update_status(None);
                    }
                },
                crate::pdf::PdfResult::Rendered {
                    generation,
                    page,
                    rotation,
                    requested_width,
                    result,
                } if generation == self.generation => {
                    if let Some(view) = self.pdf.as_mut().filter(|view| view.rotation == rotation) {
                        view.pending.remove(&page);
                        match result {
                            Ok((width, height, pixels)) => {
                                view.insert_raster(page, requested_width, width, height, pixels)
                            }
                            Err(error) => {
                                view.failed.insert(page);
                                view.error = Some(error);
                            }
                        }
                    }
                    unsafe {
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                crate::pdf::PdfResult::Text {
                    generation,
                    page,
                    result,
                } if generation == self.generation => match result {
                    Ok(text) if !text.is_empty() => {
                        copy_text(self.hwnd, &text);
                        self.update_pdf_status(Some(&format!(
                            "{} {}",
                            if self.lang() == Language::Spanish {
                                "Texto copiado de la página"
                            } else {
                                "Copied text from page"
                            },
                            page + 1
                        )));
                    }
                    Ok(_) => self.update_status(Some(if self.lang() == Language::Spanish {
                        "La página no contiene texto."
                    } else {
                        "This page has no text."
                    })),
                    Err(error) => self.show_error(&error),
                },
                crate::pdf::PdfResult::TextGeometry {
                    generation,
                    page,
                    result,
                } if generation == self.generation => {
                    if let Some(view) = self.pdf.as_mut() {
                        view.text_pending.remove(&page);
                        match result {
                            Ok(chars) => {
                                if view.text_pages.len() >= PDF_TEXT_CACHE_LIMIT
                                    && !view.text_pages.contains_key(&page)
                                {
                                    let protected =
                                        view.selection.map(|(a, b)| (a.0.min(b.0), a.0.max(b.0)));
                                    let evict = view
                                        .text_pages
                                        .keys()
                                        .copied()
                                        .filter(|candidate| {
                                            protected.is_none_or(|(first, last)| {
                                                !(*candidate >= first && *candidate <= last)
                                            })
                                        })
                                        .max_by_key(|candidate| {
                                            candidate.abs_diff(view.current_page)
                                        });
                                    if let Some(evict) = evict {
                                        view.text_pages.remove(&evict);
                                    }
                                }
                                if view.text_pages.len() < PDF_TEXT_CACHE_LIMIT
                                    || view.text_pages.contains_key(&page)
                                {
                                    view.text_pages.insert(page, chars);
                                }
                            }
                            Err(error) => {
                                view.text_failed.insert(page);
                                view.error = Some(error);
                            }
                        }
                    }
                    unsafe {
                        let _ = InvalidateRect(Some(self.hwnd), None, false);
                    }
                }
                crate::pdf::PdfResult::Search {
                    generation,
                    query,
                    result,
                } if generation == self.generation => match result {
                    Ok(Some(found)) => {
                        let page = found.page;
                        let area = self.chrome_layout().image;
                        if let Some(view) = self.pdf.as_mut() {
                            view.search = Some(found);
                            view.go_to_page(page, view.canvas_area(area));
                        }
                        self.update_pdf_status(Some(&format!("{} — page {}", query, page + 1)));
                        unsafe {
                            let _ = InvalidateRect(Some(self.hwnd), None, false);
                        }
                    }
                    Ok(None) => self.update_pdf_status(Some(if self.lang() == Language::Spanish {
                        "No se encontró el texto."
                    } else {
                        "Text not found."
                    })),
                    Err(error) => self.show_error(&error),
                },
                crate::pdf::PdfResult::FieldChanged { generation, result }
                    if generation == self.generation =>
                {
                    match result {
                        Ok(field) => {
                            if let Some(view) = self.pdf.as_mut() {
                                if let Some(existing) =
                                    view.info.fields.iter_mut().find(|existing| {
                                        existing.page == field.page
                                            && existing.annotation == field.annotation
                                    })
                                {
                                    existing.value = field.value;
                                }
                                view.dirty = true;
                                view.pending.remove(&field.page);
                                view.rasters.remove(&field.page);
                                view.raster_order.retain(|page| *page != field.page);
                                view.failed.remove(&field.page);
                            }
                            self.pdf_service.render(
                                generation,
                                field.page,
                                self.pdf_page_width(field.page),
                                self.pdf.as_ref().map_or(0, |view| view.rotation),
                            );
                            if let Some(view) = self.pdf.as_mut() {
                                view.pending.insert(field.page);
                            }
                            self.update_title();
                            self.update_pdf_status(None);
                            unsafe {
                                let _ = InvalidateRect(Some(self.hwnd), None, false);
                            }
                        }
                        Err(error) => self.show_error(&error),
                    }
                }
                crate::pdf::PdfResult::Saved {
                    generation,
                    path,
                    result,
                } if generation == self.generation => match result {
                    Ok(()) => {
                        if let Some(view) = self.pdf.as_mut() {
                            view.dirty = false;
                            view.saving = false;
                            view.info.path = path.clone();
                        }
                        self.active_path = Some(path.clone());
                        self.loading_path = None;
                        updater::register_restart(Some(&path), None);
                        self.update_title();
                        self.update_pdf_status(None);
                        if let Some(action) = self.pending_action.take() {
                            self.perform_action(action);
                        }
                    }
                    Err(error) => {
                        if let Some(view) = self.pdf.as_mut() {
                            view.saving = false;
                        }
                        self.pending_action = None;
                        self.show_error(&error);
                    }
                },
                crate::pdf::PdfResult::Printed { generation, result }
                    if generation == self.generation =>
                {
                    match result {
                        Ok(()) => {
                            self.update_pdf_status(Some(if self.lang() == Language::Spanish {
                                "Impresión enviada a Windows."
                            } else {
                                "Sent the print job to Windows."
                            }))
                        }
                        Err(error) => self.show_error(&error),
                    }
                }
                _ => {}
            }
        }
    }

    pub(super) fn pdf_is_active(&self) -> bool {
        self.pdf.is_some()
    }

    pub(super) fn pdf_navigate_page(&mut self, direction: isize) {
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut()
            && view.ready()
        {
            let page = if view.facing {
                let spread = view.current_page / 2;
                if direction < 0 {
                    spread.saturating_sub(1) * 2
                } else {
                    (spread + 1) * 2
                }
            } else {
                (view.current_page as isize + direction).max(0) as usize
            }
            .min(view.info.pages.len() - 1);
            view.go_to_page(page, view.canvas_area(area));
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            self.update_pdf_status(None);
        }
    }

    pub(super) fn pdf_go_to_index(&mut self, page: usize) {
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut() {
            view.go_to_page(page, view.canvas_area(area));
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            self.update_pdf_status(None);
        }
    }

    pub(super) fn pdf_go_to_last(&mut self) {
        if let Some(last) = self
            .pdf
            .as_ref()
            .and_then(|view| view.info.pages.len().checked_sub(1))
        {
            self.pdf_go_to_index(last);
        }
    }

    pub(super) fn pdf_scroll(&mut self, delta: f32) {
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut()
            && view.ready()
        {
            view.scroll_by(delta, view.canvas_area(area));
            self.update_pdf_status(None);
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub(super) fn pdf_scroll_at(&mut self, point: POINT, delta: f32) {
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut()
            && let Some(rail) = view.sidebar_area(area)
            && point.x as f32 >= rail.left
            && point.x as f32 <= rail.right
            && point.y as f32 >= rail.top
            && point.y as f32 <= rail.bottom
        {
            match view.sidebar {
                PdfSidebar::Outline => {
                    let visible = ((rail.bottom - rail.top) / 34.0).floor().max(1.0) as usize;
                    let max_offset = view.info.bookmarks.len().saturating_sub(visible);
                    if delta > 0.0 {
                        view.outline_offset = (view.outline_offset + 3).min(max_offset);
                    } else {
                        view.outline_offset = view.outline_offset.saturating_sub(3);
                    }
                }
                PdfSidebar::Thumbnails => {
                    let visible = ((rail.bottom - rail.top) / 136.0).floor().max(1.0) as usize;
                    let max_offset = view.info.pages.len().saturating_sub(visible);
                    let offset = view
                        .thumbnail_offset
                        .unwrap_or_else(|| view.current_page.saturating_sub(visible / 2));
                    view.thumbnail_offset = Some(if delta > 0.0 {
                        (offset + 2).min(max_offset)
                    } else {
                        offset.saturating_sub(2)
                    });
                }
                PdfSidebar::None => {}
            }
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            return;
        }
        if let Some(view) = self.pdf.as_mut() {
            view.scroll_remaining = (view.scroll_remaining + delta).clamp(-1600.0, 1600.0);
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_PDF_SCROLL, 8, None);
            }
        }
    }

    pub(super) fn pdf_scroll_tick(&mut self) {
        let Some(view) = self.pdf.as_mut() else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PDF_SCROLL);
            }
            return;
        };
        let remaining = view.scroll_remaining;
        let step = if remaining.abs() < 0.5 {
            remaining
        } else {
            remaining * 0.28
        };
        view.scroll_remaining -= step;
        if view.scroll_remaining.abs() < 0.5 {
            view.scroll_remaining = 0.0;
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PDF_SCROLL);
            }
        }
        self.pdf_scroll(step);
    }

    pub(super) fn pdf_zoom(&mut self, factor: f32) {
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut() {
            let canvas = view.canvas_area(area);
            let middle = (canvas.top + canvas.bottom) / 2.0;
            let old = view
                .placements(canvas)
                .into_iter()
                .find(|(page, _)| *page == view.current_page)
                .map(|(_, rect)| {
                    ((middle - rect.top) / (rect.bottom - rect.top).max(1.0)).clamp(0.0, 1.0)
                });
            view.zoom = (view.current_scale(canvas) * factor).clamp(0.02, 8.0);
            view.zoom_mode = PdfZoomMode::Custom;
            if let Some(fraction) = old
                && let Some((_, rect)) = view
                    .placements(canvas)
                    .into_iter()
                    .find(|(page, _)| *page == view.current_page)
            {
                view.scroll_y = (view.scroll_y + rect.top + fraction * (rect.bottom - rect.top)
                    - middle)
                    .max(0.0);
            }
            view.scroll_remaining = 0.0;
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            self.update_pdf_status(None);
        }
    }

    pub(super) fn pdf_set_zoom_mode(&mut self, mode: PdfZoomMode) {
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut() {
            view.zoom_mode = mode;
            view.zoom = 1.0;
            view.go_to_page(view.current_page, view.canvas_area(area));
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            self.update_pdf_status(None);
        }
    }

    pub(super) fn pdf_rotate(&mut self, degrees: i16) {
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut() {
            view.rotation = (i32::from(view.rotation) + i32::from(degrees)).rem_euclid(360) as u16;
            view.search = None;
            view.device_lost();
            view.pending.clear();
            view.failed.clear();
            view.rasters.clear();
            view.raster_order.clear();
            view.go_to_page(view.current_page, view.canvas_area(area));
            self.update_pdf_status(None);
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub(super) fn pdf_search(&mut self) {
        let Some((generation, current_page)) = self
            .pdf
            .as_ref()
            .filter(|view| view.ready())
            .map(|view| (view.generation, view.current_page))
        else {
            return;
        };
        let title = if self.lang() == Language::Spanish {
            "Buscar en el PDF"
        } else {
            "Find in PDF"
        };
        if let Some(query) = crate::platform::text_prompt::prompt(self.hwnd, title, "") {
            if let Some(view) = self.pdf.as_mut() {
                view.search = None;
            }
            self.pdf_service.search(generation, query, current_page);
            self.update_pdf_status(Some(if self.lang() == Language::Spanish {
                "Buscando…"
            } else {
                "Searching…"
            }));
        }
    }

    pub(super) fn pdf_go_to_dialog(&mut self) {
        let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) else {
            return;
        };
        let title = if self.lang() == Language::Spanish {
            "Ir a la página"
        } else {
            "Go to page"
        };
        let current = (view.current_page + 1).to_string();
        let Some(input) = crate::platform::text_prompt::prompt(self.hwnd, title, &current) else {
            return;
        };
        let Ok(page) = input.trim().parse::<usize>() else {
            self.show_error(if self.lang() == Language::Spanish {
                "Escribe un número de página válido."
            } else {
                "Enter a valid page number."
            });
            return;
        };
        if page == 0 || page > view.info.pages.len() {
            self.show_error(if self.lang() == Language::Spanish {
                "La página está fuera del documento."
            } else {
                "That page is outside the document."
            });
            return;
        }
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut() {
            view.go_to_page(page - 1, view.canvas_area(area));
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.update_pdf_status(None);
    }

    pub(super) fn pdf_set_facing(&mut self, facing: bool) {
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut() {
            if view.facing != facing {
                let page = view.current_page;
                view.facing = facing;
                view.scroll_y = 0.0;
                view.go_to_page(page, view.canvas_area(area));
                self.update_pdf_status(None);
            }
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub(super) fn pdf_resize(&mut self) {
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut().filter(|v| v.ready()) {
            view.reflow(area);
            self.update_pdf_status(None);
        }
    }

    pub(super) fn pdf_bookmarks(&mut self) {
        let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) else {
            return;
        };
        if view.info.bookmarks.is_empty() {
            self.update_pdf_status(Some(if self.lang() == Language::Spanish {
                "El documento no contiene marcadores."
            } else {
                "This document has no bookmarks."
            }));
            return;
        }
        view.sidebar = if view.sidebar == PdfSidebar::Outline {
            PdfSidebar::None
        } else {
            PdfSidebar::Outline
        };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.pdf_resize();
    }

    pub(super) fn pdf_toggle_thumbnails(&mut self) {
        let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) else {
            return;
        };
        view.sidebar = if view.sidebar == PdfSidebar::Thumbnails {
            PdfSidebar::None
        } else {
            PdfSidebar::Thumbnails
        };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        self.pdf_resize();
    }

    pub(super) fn pdf_info(&self) {
        let Some(view) = self.pdf.as_ref() else {
            return;
        };
        let metadata = &view.info.metadata;
        let mut lines = vec![
            format!(
                "{}: {}",
                if self.lang() == Language::Spanish {
                    "Archivo"
                } else {
                    "File"
                },
                view.info.path.display()
            ),
            format!(
                "{}: {}",
                if self.lang() == Language::Spanish {
                    "Páginas"
                } else {
                    "Pages"
                },
                view.info.pages.len()
            ),
        ];
        for (label, value) in [
            ("Title", metadata.title.as_str()),
            ("Author", metadata.author.as_str()),
            ("Subject", metadata.subject.as_str()),
            ("Keywords", metadata.keywords.as_str()),
            ("Creator", metadata.creator.as_str()),
            ("Producer", metadata.producer.as_str()),
            ("Created", metadata.created.as_str()),
            ("Modified", metadata.modified.as_str()),
        ] {
            if !value.is_empty() {
                lines.push(format!("{label}: {value}"));
            }
        }
        let text = wide(&lines.join("\n"));
        let caption = wide(if self.lang() == Language::Spanish {
            "Información del PDF"
        } else {
            "PDF information"
        });
        unsafe {
            MessageBoxW(
                Some(self.hwnd),
                PCWSTR(text.as_ptr()),
                PCWSTR(caption.as_ptr()),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }

    pub(super) fn pdf_copy_text(&mut self) {
        if let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) {
            if let Some((a, b)) = view.selection {
                if let Some(selected) =
                    selection_text(&view.text_pages, a, b).filter(|text| !text.is_empty())
                {
                    copy_text(self.hwnd, &selected);
                }
                return;
            }
            self.pdf_service.text(view.generation, view.current_page);
        }
    }

    fn pdf_text_hit(&self, point: POINT) -> Option<(usize, usize)> {
        let view = self.pdf.as_ref()?;
        let area = view.canvas_area(self.chrome_layout().image);
        let (page, rect) = view.placements(area).into_iter().find(|(_, rect)| {
            (point.x as f32) >= rect.left
                && (point.x as f32) <= rect.right
                && (point.y as f32) >= rect.top
                && (point.y as f32) <= rect.bottom
        })?;
        let size = view.page_size(page)?;
        let scale = (rect.right - rect.left) / size.0;
        let original = view.info.pages.get(page)?;
        let (x, y) = unrotate_page_point(
            (point.x as f32 - rect.left) / scale,
            size.1 - (point.y as f32 - rect.top) / scale,
            original.width,
            original.height,
            view.rotation,
        );
        let (index, distance) = view
            .text_pages
            .get(&page)?
            .iter()
            .enumerate()
            .filter_map(|(index, ch)| {
                let (left, bottom, right, top) = ch.bounds?;
                let dx = (left - x).max(0.0).max(x - right);
                let dy = (bottom - y).max(0.0).max(y - top);
                Some((index, dx * dx + dy * dy))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        (distance <= 144.0).then_some((page, index))
    }

    pub(super) fn pdf_selection_begin(&mut self, point: POINT) -> bool {
        let hit = self.pdf_text_hit(point);
        if let Some(view) = self.pdf.as_mut() {
            view.selection = hit.map(|hit| (hit, hit));
            view.selecting = hit.is_some();
        }
        hit.is_some()
    }

    pub(super) fn pdf_selection_move(&mut self, point: POINT) -> bool {
        if !self.pdf.as_ref().is_some_and(|view| view.selecting) {
            return false;
        }
        let hit = self.pdf_text_hit(point);
        let Some(view) = self.pdf.as_mut().filter(|view| view.selecting) else {
            return false;
        };
        if let (Some(hit), Some((start, _))) = (hit, view.selection) {
            let first = start.0.min(hit.0);
            let last = start.0.max(hit.0);
            if (first..=last).all(|page| view.text_pages.contains_key(&page)) {
                view.selection = Some((start, hit));
            }
        }
        true
    }

    pub(super) fn pdf_selection_end(&mut self, point: POINT) -> bool {
        if !self.pdf_selection_move(point) {
            return false;
        }
        let single = if let Some(view) = self.pdf.as_mut() {
            view.selecting = false;
            if view.selection.is_some_and(|(a, b)| a == b) {
                view.selection = None;
                true
            } else {
                false
            }
        } else {
            false
        };
        if single {
            self.pdf_click(point);
        }
        true
    }

    pub(super) fn pdf_selection_cancel(&mut self) {
        if let Some(view) = self.pdf.as_mut() {
            view.selecting = false;
            view.toolbar_pressed = None;
        }
    }

    pub(super) fn pdf_selection_extend(&mut self, forward: bool) -> bool {
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        let Some((start, end)) = view.selection else {
            return false;
        };
        let next = if forward {
            let Some(chars) = view.text_pages.get(&end.0) else {
                return false;
            };
            if end.1 + 1 < chars.len() {
                Some((end.0, end.1 + 1))
            } else {
                view.text_pages
                    .get(&(end.0 + 1))
                    .filter(|chars| !chars.is_empty())
                    .map(|_| (end.0 + 1, 0))
            }
        } else if end.1 > 0 {
            Some((end.0, end.1 - 1))
        } else {
            end.0.checked_sub(1).and_then(|page| {
                view.text_pages
                    .get(&page)
                    .and_then(|chars| chars.len().checked_sub(1))
                    .map(|last| (page, last))
            })
        };
        if let Some(next) = next {
            view.selection = Some((start, next));
        }
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
        true
    }

    pub(super) fn pdf_click(&mut self, point: POINT) -> bool {
        let area = self.chrome_layout().image;
        let sidebar_target = self.pdf.as_ref().and_then(|view| {
            let rail = view.sidebar_area(area)?;
            let in_rail = point.x as f32 >= rail.left
                && point.x as f32 <= rail.right
                && point.y as f32 >= rail.top
                && point.y as f32 <= rail.bottom;
            if !in_rail {
                return None;
            }
            match view.sidebar {
                PdfSidebar::Thumbnails => view
                    .thumbnail_items(rail)
                    .into_iter()
                    .find(|(_, rect)| {
                        point.x as f32 >= rect.left
                            && point.x as f32 <= rect.right
                            && point.y as f32 >= rect.top
                            && point.y as f32 <= rect.bottom
                    })
                    .map(|(page, _)| page),
                PdfSidebar::Outline => view
                    .outline_items(rail)
                    .into_iter()
                    .find(|(_, rect)| {
                        point.x as f32 >= rect.left
                            && point.x as f32 <= rect.right
                            && point.y as f32 >= rect.top
                            && point.y as f32 <= rect.bottom
                    })
                    .and_then(|(index, _)| {
                        view.info.bookmarks.get(index).map(|bookmark| bookmark.page)
                    }),
                PdfSidebar::None => None,
            }
        });
        let in_sidebar = self
            .pdf
            .as_ref()
            .and_then(|view| view.sidebar_area(area))
            .is_some_and(|rail| {
                point.x as f32 >= rail.left
                    && point.x as f32 <= rail.right
                    && point.y as f32 >= rail.top
                    && point.y as f32 <= rail.bottom
            });
        if in_sidebar {
            if let Some(page) = sidebar_target {
                self.pdf_go_to_index(page);
            }
            return true;
        }
        let Some(view) = self.pdf.as_ref() else {
            return false;
        };
        let canvas = view.canvas_area(area);
        let Some((page, rect)) = view.placements(canvas).into_iter().find(|(_, rect)| {
            point.x as f32 >= rect.left
                && point.x as f32 <= rect.right
                && point.y as f32 >= rect.top
                && point.y as f32 <= rect.bottom
        }) else {
            return false;
        };
        let page_size = view.page_size(page).unwrap_or((1.0, 1.0));
        let scale = (rect.right - rect.left) / page_size.0.max(1.0);
        let display_x = (point.x as f32 - rect.left) / scale;
        let display_y = page_size.1 - (point.y as f32 - rect.top) / scale;
        let original_size = view
            .info
            .pages
            .get(page)
            .map_or((page_size.0, page_size.1), |size| (size.width, size.height));
        let (x, y) = unrotate_page_point(
            display_x,
            display_y,
            original_size.0,
            original_size.1,
            view.rotation,
        );
        let field = view
            .info
            .fields
            .iter()
            .find(|field| {
                field.page == page
                    && x >= field.bounds.0
                    && x <= field.bounds.2
                    && y >= field.bounds.1
                    && y <= field.bounds.3
            })
            .cloned();
        let link = view
            .info
            .links
            .iter()
            .find(|link| {
                link.page == page
                    && x >= link.bounds.0
                    && x <= link.bounds.2
                    && y >= link.bounds.1
                    && y <= link.bounds.3
            })
            .cloned();
        let generation = view.generation;
        if let Some(field) = field {
            self.pdf_edit_specific(generation, field);
            return true;
        }
        if let Some(link) = link {
            if crate::platform::remote::validate_https_url(&link.uri).is_err() {
                self.show_error(if self.lang() == Language::Spanish {
                    "Solo se pueden abrir enlaces HTTPS válidos."
                } else {
                    "Only valid HTTPS links can be opened."
                });
                return true;
            }
            let uri = wide(&link.uri);
            unsafe {
                let result = ShellExecuteW(
                    Some(self.hwnd),
                    w!("open"),
                    PCWSTR(uri.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                );
                if result.0 as isize <= 32 {
                    self.show_error(if self.lang() == Language::Spanish {
                        "No se pudo abrir el enlace."
                    } else {
                        "Could not open the link."
                    });
                }
            }
            return true;
        }
        false
    }

    pub(super) fn pdf_edit_form(&mut self) {
        let Some((generation, page, fields)) = self.pdf.as_ref().map(|view| {
            (
                view.generation,
                view.current_page,
                view.info
                    .fields
                    .iter()
                    .filter(|field| field.page == view.current_page)
                    .cloned()
                    .collect::<Vec<_>>(),
            )
        }) else {
            return;
        };
        if fields.is_empty() {
            self.update_pdf_status(Some(if self.lang() == Language::Spanish {
                "Esta página no contiene campos editables compatibles."
            } else {
                "This page has no supported editable fields."
            }));
            return;
        }
        let field = if fields.len() == 1 {
            fields[0].clone()
        } else {
            let names = fields
                .iter()
                .map(|field| field.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let title = if self.lang() == Language::Spanish {
                "Nombre del campo"
            } else {
                "Field name"
            };
            let Some(name) = crate::platform::text_prompt::prompt(self.hwnd, title, &names) else {
                return;
            };
            let Some(field) = fields
                .iter()
                .find(|field| field.name.eq_ignore_ascii_case(name.trim()))
            else {
                self.show_error(if self.lang() == Language::Spanish {
                    "No se encontró ese campo en esta página."
                } else {
                    "That field was not found on this page."
                });
                return;
            };
            field.clone()
        };
        if field.page != page {
            return;
        }
        self.pdf_edit_specific(generation, field);
    }

    fn pdf_edit_specific(&mut self, generation: u64, field: crate::pdf::PdfField) {
        let value = match field.kind {
            crate::pdf::PdfFieldKind::Text => {
                let title = format!(
                    "{} — {}",
                    if self.lang() == Language::Spanish {
                        "Editar campo"
                    } else {
                        "Edit field"
                    },
                    field.name
                );
                let Some(value) =
                    crate::platform::text_prompt::prompt(self.hwnd, &title, &field.value)
                else {
                    return;
                };
                value
            }
            crate::pdf::PdfFieldKind::CheckBox => {
                (!field.value.eq_ignore_ascii_case("true")).to_string()
            }
        };
        let Some(view) = self
            .pdf
            .as_mut()
            .filter(|view| view.generation == generation)
        else {
            return;
        };
        if view.saving {
            self.update_pdf_status(Some(if self.lang() == Language::Spanish {
                "Espera a que termine el guardado."
            } else {
                "Wait for the save to finish."
            }));
            return;
        }
        view.dirty = true;
        self.update_title();
        self.pdf_service
            .set_field(generation, field.page, field.annotation, value);
        self.update_pdf_status(None);
    }

    pub(super) fn pdf_save(&mut self) {
        let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) else {
            return;
        };
        if view.saving {
            return;
        }
        let generation = view.generation;
        let path = view.info.path.clone();
        if let Some(view) = self.pdf.as_mut() {
            view.saving = true;
        }
        self.pdf_service.save(generation, path);
        self.update_pdf_status(Some(if self.lang() == Language::Spanish {
            "Guardando PDF…"
        } else {
            "Saving PDF…"
        }));
    }

    pub(super) fn pdf_save_as(&mut self) -> bool {
        let Some(view) = self.pdf.as_ref() else {
            return false;
        };
        let mut buffer = vec![0u16; 32768];
        let source = view
            .info
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let name = wide(&source);
        let count = name.len().min(buffer.len());
        buffer[..count].copy_from_slice(&name[..count]);
        let label = if self.lang() == Language::Spanish {
            "Documento PDF (*.pdf)"
        } else {
            "PDF document (*.pdf)"
        };
        let filter = wide_with_nuls(&format!("{label}\0*.pdf\0\0"));
        let extension = wide("pdf");
        let mut dialog = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: self.hwnd,
            lpstrFilter: PCWSTR(filter.as_ptr()),
            lpstrFile: PWSTR(buffer.as_mut_ptr()),
            nMaxFile: buffer.len() as u32,
            Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR,
            lpstrDefExt: PCWSTR(extension.as_ptr()),
            ..Default::default()
        };
        if !unsafe { GetSaveFileNameW(&mut dialog) }.as_bool() {
            return false;
        }
        let mut path = PathBuf::from(String::from_utf16_lossy(&buffer[..nul_pos(&buffer)]));
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
        {
            let Some(complete) =
                crate::platform::save_path::complete(self.hwnd, path, "pdf", self.lang())
            else {
                return false;
            };
            path = complete;
        }
        if let Some(view) = self.pdf.as_ref() {
            if view.saving {
                return false;
            }
            let generation = view.generation;
            self.pdf_service.save(generation, path);
            if let Some(view) = self.pdf.as_mut() {
                view.saving = true;
            }
            self.update_pdf_status(Some(if self.lang() == Language::Spanish {
                "Guardando PDF…"
            } else {
                "Saving PDF…"
            }));
            true
        } else {
            false
        }
    }

    pub(super) fn pdf_print(&mut self) {
        let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) else {
            return;
        };
        let generation = view.generation;
        let page_count = view.info.pages.len().min(u16::MAX as usize).max(1) as u16;
        let mut dialog = PRINTDLGW {
            lStructSize: size_of::<PRINTDLGW>() as u32,
            hwndOwner: self.hwnd,
            Flags: PD_RETURNDC | PD_PAGENUMS,
            nFromPage: 1,
            nToPage: page_count,
            nMinPage: 1,
            nMaxPage: page_count,
            nCopies: 1,
            ..Default::default()
        };
        let accepted = unsafe { PrintDlgW(&mut dialog) }.as_bool();
        unsafe {
            let _ = GlobalFree((!dialog.hDevMode.0.is_null()).then_some(dialog.hDevMode));
            let _ = GlobalFree((!dialog.hDevNames.0.is_null()).then_some(dialog.hDevNames));
        }
        if !accepted {
            return;
        }
        if dialog.hDC.0.is_null() {
            self.show_error(if self.lang() == Language::Spanish {
                "Windows no devolvió una impresora."
            } else {
                "Windows did not provide a printer."
            });
            return;
        }
        self.pdf_service.print(
            generation,
            dialog.hDC.0 as usize,
            dialog.nFromPage,
            dialog.nToPage,
        );
        self.update_pdf_status(Some(if self.lang() == Language::Spanish {
            "Imprimiendo PDF…"
        } else {
            "Printing PDF…"
        }));
    }

    pub(super) fn draw_pdf(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        area: crate::ui::layout::PxRect,
    ) -> bool {
        let dark = self.settings.is_dark();
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        if !view.ready() {
            return false;
        }
        let canvas = view.canvas_area(area);
        let rail = view.sidebar_area(area);
        let placements = view.placements(canvas);
        let visible = placements
            .iter()
            .filter(|(_, rect)| rect.bottom >= canvas.top && rect.top <= canvas.bottom)
            .cloned()
            .collect::<Vec<_>>();
        for (page, rect) in &visible {
            let width = render_width(rect.right - rect.left, rect.bottom - rect.top);
            let needs_render = view
                .rasters
                .get(page)
                .is_none_or(|raster| raster.requested_width < width.saturating_sub(24));
            if needs_render && !view.pending.contains(page) && !view.failed.contains(page) {
                view.pending.insert(*page);
                self.pdf_service
                    .render(view.generation, *page, width, view.rotation);
            }
        }
        for (page, _) in visible.iter().take(PDF_TEXT_CACHE_LIMIT) {
            if !view.text_pages.contains_key(page)
                && !view.text_failed.contains(page)
                && view.text_pending.insert(*page)
            {
                self.pdf_service.text_geometry(view.generation, *page);
            }
        }
        let thumbnails = rail
            .map(|rail| view.thumbnail_items(rail))
            .unwrap_or_default();
        for (page, _) in &thumbnails {
            if !view.rasters.contains_key(page)
                && !view.pending.contains(page)
                && !view.failed.contains(page)
            {
                view.pending.insert(*page);
                self.pdf_service
                    .render(view.generation, *page, 120, view.rotation);
            }
        }
        let outline = rail
            .map(|rail| view.outline_items(rail))
            .unwrap_or_default();
        let white = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let edge = D2D1_COLOR_F {
            r: 0.25,
            g: 0.25,
            b: 0.25,
            a: 1.0,
        };
        let accent = if dark {
            crate::ui::theme::rgb(0xFF8D42)
        } else {
            crate::ui::theme::rgb(0xEA6716)
        };
        let Ok(page_brush) = (unsafe { target.CreateSolidColorBrush(&white, None) }) else {
            return false;
        };
        let shadow_color = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: if dark { 0.42 } else { 0.16 },
        };
        let Ok(shadow_brush) = (unsafe { target.CreateSolidColorBrush(&shadow_color, None) })
        else {
            return false;
        };
        let Ok(edge_brush) = (unsafe { target.CreateSolidColorBrush(&edge, None) }) else {
            return false;
        };
        let Ok(search_brush) = (unsafe { target.CreateSolidColorBrush(&accent, None) }) else {
            return false;
        };
        let selection_color = D2D1_COLOR_F { a: 0.35, ..accent };
        let Ok(selection_brush) = (unsafe { target.CreateSolidColorBrush(&selection_color, None) })
        else {
            return false;
        };
        let rail_color = if dark {
            crate::ui::theme::rgb(0x0D0D10)
        } else {
            crate::ui::theme::rgb(0xECEEF2)
        };
        let Ok(rail_brush) = (unsafe { target.CreateSolidColorBrush(&rail_color, None) }) else {
            return false;
        };
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        if let Some(rail) = rail {
            let rail_rect = rail.as_d2d();
            unsafe {
                target.FillRectangle(&rail_rect, &rail_brush);
                target.DrawRectangle(&rail_rect, &edge_brush, 1.0, None);
            }
            for (page, rect) in &thumbnails {
                unsafe {
                    let shadow_rect = D2D_RECT_F {
                        left: rect.left + 3.0,
                        top: rect.top + 4.0,
                        right: rect.right + 3.0,
                        bottom: rect.bottom + 4.0,
                    };
                    target.FillRectangle(&shadow_rect, &shadow_brush);
                    target.FillRectangle(rect, &page_brush);
                    target.DrawRectangle(rect, &edge_brush, 1.0, None);
                }
                if let Some(raster) = view.rasters.get_mut(page)
                    && ensure_pdf_bitmap(target, raster, &properties)
                    && let Some(bitmap) = raster.bitmap.as_ref()
                {
                    unsafe {
                        target.DrawBitmap(
                            bitmap,
                            Some(rect),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                }
                if *page == view.current_page {
                    unsafe {
                        target.DrawRectangle(rect, &search_brush, 2.0, None);
                    }
                }
            }
            for (index, rect) in &outline {
                let selected = view.info.bookmarks[*index].page == view.current_page;
                if selected {
                    unsafe {
                        target.FillRectangle(rect, &search_brush);
                    }
                }
            }
        }
        unsafe {
            target.PushAxisAlignedClip(
                &canvas.as_d2d(),
                windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED,
            );
        }
        for (page, rect) in visible {
            unsafe {
                target.FillRectangle(&rect, &page_brush);
                target.DrawRectangle(&rect, &edge_brush, 1.0, None);
            }
            if let Some(raster) = view.rasters.get_mut(&page)
                && ensure_pdf_bitmap(target, raster, &properties)
                && let Some(bitmap) = raster.bitmap.as_ref()
            {
                unsafe {
                    target.DrawBitmap(
                        bitmap,
                        Some(&rect),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
            }
            if let Some(search) = view.search.as_ref().filter(|search| search.page == page) {
                let size = view.page_size(page).unwrap_or((1.0, 1.0));
                let scale = (rect.right - rect.left) / size.0.max(1.0);
                for (left, bottom, right, top) in &search.bounds {
                    let original_size = view
                        .info
                        .pages
                        .get(page)
                        .map_or(size, |page| (page.width, page.height));
                    let (left, bottom, right, top) = rotate_page_bounds(
                        (*left, *bottom, *right, *top),
                        original_size.0,
                        original_size.1,
                        view.rotation,
                    );
                    let highlight = D2D_RECT_F {
                        left: rect.left + left * scale,
                        top: rect.top + (size.1 - top) * scale,
                        right: rect.left + right * scale,
                        bottom: rect.top + (size.1 - bottom) * scale,
                    };
                    unsafe {
                        target.DrawRectangle(&highlight, &search_brush, 3.0, None);
                    }
                }
            }
            if let (Some((a, b)), Some(chars)) = (view.selection, view.text_pages.get(&page)) {
                let (start, end) = if a <= b { (a, b) } else { (b, a) };
                if (start.0..=end.0).contains(&page) {
                    let first = if page == start.0 { start.1 } else { 0 };
                    let last = if page == end.0 {
                        end.1 + 1
                    } else {
                        chars.len()
                    };
                    let original = &view.info.pages[page];
                    let size = view.page_size(page).unwrap_or((1.0, 1.0));
                    let scale = (rect.right - rect.left) / size.0;
                    for ch in &chars[first.min(chars.len())..last.min(chars.len())] {
                        if let Some(bounds) = ch.bounds {
                            let (left, bottom, right, top) = rotate_page_bounds(
                                bounds,
                                original.width,
                                original.height,
                                view.rotation,
                            );
                            let highlight = D2D_RECT_F {
                                left: rect.left + left * scale,
                                top: rect.top + (size.1 - top) * scale,
                                right: rect.left + right * scale,
                                bottom: rect.top + (size.1 - bottom) * scale,
                            };
                            unsafe {
                                target.FillRectangle(&highlight, &selection_brush);
                            }
                        }
                    }
                }
            }
        }
        unsafe {
            target.PopAxisAlignedClip();
        }
        !view.rasters.is_empty()
    }

    pub(super) fn draw_pdf_sidebar_labels(
        &self,
        target: &ID2D1HwndRenderTarget,
        area: crate::ui::layout::PxRect,
        fonts: &crate::ui::status::Fonts,
    ) {
        use windows::Win32::Graphics::{
            Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP, DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
        };
        let Some(view) = self.pdf.as_ref() else {
            return;
        };
        let Some(rail) = view.sidebar_area(area) else {
            return;
        };
        let colors = crate::ui::theme::MenuPalette::for_dark(self.settings.is_dark());
        let Ok(brush) =
            (unsafe { target.CreateSolidColorBrush(&crate::ui::theme::rgb(colors.text), None) })
        else {
            return;
        };
        for (index, mut rect) in view.outline_items(rail) {
            let bookmark = &view.info.bookmarks[index];
            let label = format!("{}  ·  {}", bookmark.page + 1, bookmark.title);
            unsafe {
                brush.SetColor(&crate::ui::theme::rgb(
                    if bookmark.page == view.current_page {
                        0x211810
                    } else {
                        colors.text
                    },
                ));
            }
            rect.left += 7.0;
            rect.right -= 7.0;
            unsafe {
                target.DrawText(
                    &label.encode_utf16().collect::<Vec<_>>(),
                    &fonts.outline,
                    &rect,
                    &brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }

    fn pdf_page_width(&self, page: usize) -> u32 {
        let area = self.chrome_layout().image;
        self.pdf
            .as_ref()
            .and_then(|view| {
                view.page_size(page).map(|(width, _)| {
                    (width * view.current_scale(view.canvas_area(area))).clamp(64.0, 4096.0) as u32
                })
            })
            .unwrap_or(1024)
    }

    pub(super) fn update_pdf_status(&mut self, message: Option<&str>) {
        let Some(view) = self.pdf.as_ref() else {
            self.update_status(None);
            return;
        };
        let total = view.info.pages.len();
        let metadata = &view.info.metadata;
        self.status_model = StatusModel {
            primary: if total == 0 {
                "PDF".into()
            } else {
                format!(
                    "PDF · {} {}",
                    total,
                    if self.lang() == Language::Spanish {
                        "páginas"
                    } else {
                        "pages"
                    }
                )
            },
            position: (total > 0).then(|| format!("{} / {}", view.current_page + 1, total)),
            zoom: Some(format!(
                "{:.0} %",
                view.current_scale(view.canvas_area(self.chrome_layout().image)) * 72.0 / 96.0
                    * 100.0
            )),
            size: Some(crate::platform::text::format_bytes_decimal(
                view.info.file_size,
            )),
            date: (!metadata.title.is_empty()).then(|| metadata.title.clone()),
            message: message
                .map(str::to_owned)
                .or_else(|| view.error.clone())
                .or_else(|| view.dirty.then(|| "Modificado".into())),
        };
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
}

// Match PDFium's raster limits so large zoom levels do not request the same page forever.
fn render_width(width: f32, height: f32) -> u32 {
    let scale = (crate::pdf::MAX_PAGE_HEIGHT as f32 / height.max(1.0)).min(1.0);
    ((width * scale).round() as u32).clamp(64, crate::pdf::MAX_PAGE_WIDTH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_requests_obey_both_raster_limits() {
        assert_eq!(render_width(5000.0, 7200.0), 4096);
        assert_eq!(render_width(4000.0, 16384.0), 2000);
        assert_eq!(render_width(800.0, 1024.0), 800);
    }
    #[test]
    #[ignore = "manual PDF layout benchmark"]
    fn benchmark_pdf_layout() {
        let mut view = sample_view();
        view.info.pages = vec![
            crate::pdf::PageSize {
                width: 612.0,
                height: 792.0
            };
            5000
        ];
        let area = crate::ui::layout::PxRect::new(0.0, 0.0, 1280.0, 720.0);
        let measure = |cached: bool| {
            let started = std::time::Instant::now();
            for _ in 0..200 {
                if !cached {
                    view.placement_cache.replace(None);
                }
                std::hint::black_box(view.placements(area));
            }
            started.elapsed()
        };
        let before = measure(false);
        let after = measure(true);
        println!(
            "pdf_layout_5000_pages iterations=200 uncached_ms={:.2} cached_ms={:.2}",
            before.as_secs_f64() * 1000.0,
            after.as_secs_f64() * 1000.0
        );
    }

    #[test]
    fn selection_preserves_unicode_order_across_pages_and_drag_direction() {
        let chars = |text: &str| {
            text.chars()
                .map(|value| crate::pdf::PdfTextChar {
                    value,
                    bounds: None,
                })
                .collect()
        };
        let pages = HashMap::from([(0, chars("hola")), (1, chars("año"))]);
        assert_eq!(
            selection_text(&pages, (0, 1), (1, 1)).as_deref(),
            Some("ola\nañ")
        );
        assert_eq!(
            selection_text(&pages, (1, 1), (0, 1)).as_deref(),
            Some("ola\nañ")
        );
        assert_eq!(selection_text(&pages, (0, 1), (2, 0)), None);
    }

    #[test]
    fn cached_placements_follow_scroll_and_invalidate_on_rotation() {
        let mut view = sample_view();
        let area = crate::ui::layout::PxRect::new(0.0, 0.0, 800.0, 600.0);
        let first = view.placements(area);
        view.scroll_y = 40.0;
        let scrolled = view.placements(area);
        assert!((first[0].1.top - scrolled[0].1.top - 40.0).abs() < 0.01);
        view.rotation = 90;
        let rotated = view.placements(area);
        assert_ne!(
            scrolled[0].1.right - scrolled[0].1.left,
            rotated[0].1.right - rotated[0].1.left
        );
    }

    fn sample_view() -> PdfView {
        let mut view = PdfView::loading(PathBuf::from("sample.pdf"), 1);
        view.info.pages = vec![
            crate::pdf::PageSize {
                width: 612.0,
                height: 792.0,
            },
            crate::pdf::PageSize {
                width: 595.0,
                height: 842.0,
            },
            crate::pdf::PageSize {
                width: 800.0,
                height: 600.0,
            },
        ];
        view
    }

    #[test]
    fn resizing_and_opening_sidebar_preserves_reading_position() {
        let mut view = sample_view();
        view.zoom_mode = PdfZoomMode::FitWidth;
        let area = crate::ui::layout::PxRect::new(0.0, 66.0, 1280.0, 900.0);
        view.go_to_page(1, area);
        let rect = view.placements(area)[1].1;
        view.scroll_y += (rect.bottom - rect.top) * 0.25;
        view.sidebar = PdfSidebar::Thumbnails;
        let smaller = crate::ui::layout::PxRect::new(0.0, 66.0, 800.0, 700.0);
        view.reflow(smaller);
        let rect = view.placements(view.canvas_area(smaller))[1].1;
        assert!(((smaller.top - rect.top) / (rect.bottom - rect.top) - 0.25).abs() < 0.001);
    }
    #[test]
    fn rotating_a_page_swaps_its_layout_dimensions() {
        let mut view = sample_view();
        assert_eq!(view.page_size(0), Some((612.0, 792.0)));
        view.rotation = 90;
        assert_eq!(view.page_size(0), Some((792.0, 612.0)));
    }

    #[test]
    fn facing_pages_keep_all_pages_in_two_column_rows() {
        let mut view = sample_view();
        view.facing = true;
        let area = crate::ui::layout::PxRect::new(0.0, 0.0, 1200.0, 800.0);
        let placements = view.placements(area);
        assert_eq!(placements.len(), 3);
        assert!(placements[0].1.right <= placements[1].1.left);
        assert!(placements[2].1.top > placements[0].1.top);
    }

    #[test]
    fn thumbnail_strip_tracks_the_current_page() {
        let mut view = sample_view();
        view.sidebar = PdfSidebar::Thumbnails;
        view.current_page = 2;
        let rail = crate::ui::layout::PxRect::new(0.0, 0.0, 180.0, 600.0);
        let thumbnails = view.thumbnail_items(rail);
        assert!(thumbnails.iter().any(|(page, _)| *page == 2));
        assert!(
            thumbnails
                .iter()
                .all(|(_, rect)| rect.left >= rail.left && rect.right <= rail.right)
        );
    }

    #[test]
    fn page_rotation_maps_search_bounds_and_clicks_back_to_pdf_space() {
        let bounds = (10.0, 20.0, 30.0, 40.0);
        let rotated = rotate_page_bounds(bounds, 100.0, 200.0, 90);
        assert_eq!(rotated, (20.0, 70.0, 40.0, 90.0));
        let point = unrotate_page_point(25.0, 75.0, 100.0, 200.0, 90);
        assert_eq!(point, (25.0, 25.0));
    }
}

use super::*;
use std::collections::{HashMap, VecDeque};
use windows::Win32::Graphics::Direct2D::{
    Common::{D2D_RECT_F, D2D1_COLOR_F},
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, ID2D1HwndRenderTarget,
};

const PDF_GUTTER: f32 = 18.0;
const PDF_SPREAD_GAP: f32 = 14.0;
const PDF_CACHE_LIMIT: usize = 8;
const PDF_CACHE_BYTES: usize = 256 * 1024 * 1024;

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
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    bitmap: Option<ID2D1Bitmap>,
    memory: Option<crate::resources::Reservation>,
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
    pub(super) dirty: bool,
    pub(super) saving: bool,
    pending: HashSet<usize>,
    failed: HashSet<usize>,
    rasters: HashMap<usize, PdfRaster>,
    raster_order: VecDeque<usize>,
    search: Option<crate::pdf::PdfSearchMatch>,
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
            dirty: false,
            saving: false,
            pending: HashSet::new(),
            failed: HashSet::new(),
            rasters: HashMap::new(),
            raster_order: VecDeque::new(),
            search: None,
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
        let start = self.current_page.saturating_sub(visible / 2);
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
        let mut y = area.top - self.scroll_y;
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

    fn insert_raster(&mut self, page: usize, width: u32, height: u32, mut rgba: Vec<u8>) {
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
        while self.rasters.len() >= PDF_CACHE_LIMIT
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
            if oldest != page {
                self.rasters.remove(&oldest);
            }
        }
        self.rasters.insert(
            page,
            PdfRaster {
                width,
                height,
                pixels: rgba,
                bitmap: None,
                memory: None,
            },
        );
        self.raster_order.retain(|candidate| *candidate != page);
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
            .last()
            .map_or(area.bottom, |(_, rect)| rect.bottom + self.scroll_y);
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

    fn go_to_page(&mut self, page: usize, area: crate::ui::layout::PxRect) {
        if self.info.pages.is_empty() {
            return;
        }
        self.current_page = page.min(self.info.pages.len() - 1);
        if let Some(top) = self.page_top(self.current_page, area) {
            self.scroll_y = (self.scroll_y + top - area.top).max(0.0);
        }
    }
}

impl AppState {
    pub(super) fn start_pdf(&mut self, path: PathBuf, generation: u64) {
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
                    result,
                } if generation == self.generation => {
                    if let Some(view) = self.pdf.as_mut().filter(|view| view.rotation == rotation) {
                        view.pending.remove(&page);
                        match result {
                            Ok((width, height, pixels)) => {
                                view.insert_raster(page, width, height, pixels)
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
            && view.sidebar == PdfSidebar::Outline
            && let Some(rail) = view.sidebar_area(area)
            && point.x as f32 >= rail.left
            && point.x as f32 <= rail.right
            && point.y as f32 >= rail.top
            && point.y as f32 <= rail.bottom
        {
            let visible = ((rail.bottom - rail.top) / 34.0).floor().max(1.0) as usize;
            let max_offset = view.info.bookmarks.len().saturating_sub(visible);
            if delta < 0.0 {
                view.outline_offset = (view.outline_offset + 3).min(max_offset);
            } else {
                view.outline_offset = view.outline_offset.saturating_sub(3);
            }
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            return;
        }
        self.pdf_scroll(delta);
    }

    pub(super) fn pdf_zoom(&mut self, factor: f32) {
        let area = self.chrome_layout().image;
        if let Some(view) = self.pdf.as_mut() {
            view.zoom = (view.current_scale(view.canvas_area(area)) * factor).clamp(0.02, 8.0);
            view.zoom_mode = PdfZoomMode::Custom;
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            self.update_pdf_status(None);
        }
    }

    pub(super) fn pdf_set_zoom_mode(&mut self, mode: PdfZoomMode) {
        if let Some(view) = self.pdf.as_mut() {
            view.zoom_mode = mode;
            view.zoom = 1.0;
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            self.update_pdf_status(None);
        }
    }

    pub(super) fn pdf_rotate(&mut self, degrees: i16) {
        if let Some(view) = self.pdf.as_mut() {
            view.rotation = (i32::from(view.rotation) + i32::from(degrees)).rem_euclid(360) as u16;
            view.search = None;
            view.device_lost();
            view.pending.clear();
            view.failed.clear();
            view.rasters.clear();
            view.raster_order.clear();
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
        if let Some(view) = self.pdf.as_mut() {
            if view.facing != facing {
                view.facing = facing;
                view.scroll_y = 0.0;
                view.current_page = 0;
                view.device_lost();
                view.pending.clear();
                view.failed.clear();
            }
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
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
        self.update_pdf_status(None);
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
        self.update_pdf_status(None);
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
            self.pdf_service.text(view.generation, view.current_page);
        }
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
            Flags: OFN_EXPLORER | OFN_PATHMUSTEXIST | OFN_OVERWRITEPROMPT,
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
            path.set_extension("pdf");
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
            let width = (rect.right - rect.left).round().max(64.0) as u32;
            let needs_render = view
                .rasters
                .get(page)
                .is_none_or(|raster| raster.width < width.saturating_sub(24));
            if needs_render && !view.pending.contains(page) && !view.failed.contains(page) {
                view.pending.insert(*page);
                self.pdf_service
                    .render(view.generation, *page, width, view.rotation);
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
        let accent = D2D1_COLOR_F {
            r: 0.15,
            g: 0.43,
            b: 0.82,
            a: 0.9,
        };
        let Ok(page_brush) = (unsafe { target.CreateSolidColorBrush(&white, None) }) else {
            return false;
        };
        let Ok(edge_brush) = (unsafe { target.CreateSolidColorBrush(&edge, None) }) else {
            return false;
        };
        let Ok(search_brush) = (unsafe { target.CreateSolidColorBrush(&accent, None) }) else {
            return false;
        };
        let rail_color = if dark {
            D2D1_COLOR_F {
                r: 0.13,
                g: 0.13,
                b: 0.13,
                a: 1.0,
            }
        } else {
            D2D1_COLOR_F {
                r: 0.91,
                g: 0.91,
                b: 0.91,
                a: 1.0,
            }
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
        }
        !view.rasters.is_empty()
    }

    pub(super) fn draw_pdf_sidebar_labels(
        &self,
        hdc: windows::Win32::Graphics::Gdi::HDC,
        area: crate::ui::layout::PxRect,
    ) {
        use windows::Win32::Graphics::Gdi::{
            DEFAULT_GUI_FONT, DT_END_ELLIPSIS, DT_LEFT, DT_SINGLELINE, DT_VCENTER, DrawTextW,
            GetStockObject, SelectObject, SetBkMode, SetTextColor, TRANSPARENT,
        };
        let Some(view) = self
            .pdf
            .as_ref()
            .filter(|view| view.sidebar == PdfSidebar::Outline)
        else {
            return;
        };
        let Some(rail) = view.sidebar_area(area) else {
            return;
        };
        let old_font = unsafe { SelectObject(hdc, GetStockObject(DEFAULT_GUI_FONT)) };
        unsafe {
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(
                hdc,
                windows::Win32::Foundation::COLORREF(if self.settings.is_dark() {
                    0x00FFFFFF
                } else {
                    0x00202020
                }),
            );
        }
        for (index, rect) in view.outline_items(rail) {
            let bookmark = &view.info.bookmarks[index];
            let mut label = wide(&format!("{}  ·  {}", bookmark.title, bookmark.page + 1));
            let mut text_rect = RECT {
                left: rect.left.round() as i32 + 7,
                top: rect.top.round() as i32,
                right: rect.right.round() as i32 - 7,
                bottom: rect.bottom.round() as i32,
            };
            unsafe {
                DrawTextW(
                    hdc,
                    &mut label,
                    &mut text_rect,
                    DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS,
                );
            }
        }
        unsafe {
            SelectObject(hdc, old_font);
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
                format!("PDF · {} páginas", total)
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

#[cfg(test)]
mod tests {
    use super::*;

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

//! Filmstrip below the image and full-size folder grid. Both draw thumbnails
//! of the list that navigation already uses: folder, ZIP or remote catalog.
use super::*;
use crate::ui::{
    layout::PxRect,
    overlay::{self, fit_name},
    status::Fonts,
    theme::{MenuPalette, rgb},
};
use std::collections::HashMap;
use thumbnails::{ThumbnailService, ThumbnailTarget};
use windows::Win32::{
    Graphics::Direct2D::{
        Common::D2D1_GRADIENT_STOP, D2D1_ANTIALIAS_MODE_ALIASED, D2D1_EXTEND_MODE_CLAMP,
        D2D1_GAMMA_2_2, D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, ID2D1SolidColorBrush,
    },
    UI::Input::KeyboardAndMouse::{VK_DOWN, VK_RETURN, VK_TAB, VK_UP},
};

/// Aim for the native thumbnail width. Geometry never depends on which
/// pictures have finished decoding, so cells stay put while loading.
const CELL_WIDTH: f32 = thumbnails::THUMBNAIL_SIDE as f32;
const GAP: f32 = 10.0;
const MARGIN: f32 = 20.0;
const HEADER: f32 = 56.0;
const CAPTION: f32 = 27.0;
const CORNER: f32 = 5.0;
const STRIP_HEIGHT: f32 = 76.0;
const STRIP_THUMB: f32 = 54.0;
const STRIP_CELL: f32 = 64.0;
/// Enough for the visible part of a 4K window and its neighbours.
const MAX_THUMBNAILS: usize = 320;
const MAX_BITMAPS: usize = 220;
/// Kept after closing the grid: enough to fill a 1080p window at once.
const CLOSED_THUMBNAILS: usize = 96;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GridStyle {
    Mosaic,
    Details,
}

impl GridStyle {
    fn label(self, language: Language) -> &'static str {
        match self {
            Self::Mosaic => language.pick("Mosaico", "Mosaic"),
            Self::Details => language.pick("Detalles", "Details"),
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Mosaic => Self::Details,
            Self::Details => Self::Mosaic,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Image(usize),
    Style(GridStyle),
}

struct Thumb {
    frame: Option<crate::imaging::Frame>,
    bitmap: Option<(ID2D1Bitmap, crate::resources::Reservation)>,
    used: u64,
    /// The folder changed: keep it on screen until the new version arrives.
    stale: bool,
}

pub(in crate::app::controller) struct Gallery {
    pub(super) open: bool,
    scroll: f32,
    scrolling: Option<Motion>,
    reveal: Option<Motion>,
    strip_index: Option<f32>,
    sliding: Option<Motion>,
    selected: usize,
    hovered: Option<Hit>,
    style: GridStyle,
    thumbs: HashMap<PathBuf, Thumb>,
    service: ThumbnailService,
    target_epoch: u64,
    clock: u64,
    waiting: bool,
}

impl Gallery {
    pub(super) fn new() -> Self {
        Self {
            open: false,
            scroll: 0.,
            scrolling: None,
            reveal: None,
            strip_index: None,
            sliding: None,
            selected: 0,
            hovered: None,
            style: GridStyle::Mosaic,
            thumbs: HashMap::new(),
            service: ThumbnailService::new(),
            target_epoch: 0,
            clock: 0,
            waiting: false,
        }
    }

    pub(super) fn selected(&self) -> usize {
        self.selected
    }

    pub(super) fn mark_stale(&mut self) {
        for thumb in self.thumbs.values_mut() {
            thumb.stale = true;
        }
    }

    pub(super) fn rename(&mut self, old: &Path, new: &Path) {
        if let Some(thumb) = self.thumbs.remove(old) {
            self.thumbs.insert(new.to_path_buf(), thumb);
        }
    }

    pub(super) fn shutdown(&mut self) {
        self.service.shutdown();
    }

    pub(super) fn release_bitmaps(&mut self) {
        for thumb in self.thumbs.values_mut() {
            thumb.bitmap = None;
        }
    }

    fn keep_recent(&mut self, count: usize) {
        if self.thumbs.len() > count {
            let mut ages: Vec<_> = self.thumbs.values().map(|thumb| thumb.used).collect();
            ages.sort_unstable();
            let limit = ages[ages.len() - count].min(self.clock);
            self.thumbs.retain(|_, thumb| thumb.used >= limit);
        }
    }

    fn evict(&mut self) {
        let clock = self.clock;
        self.keep_recent(MAX_THUMBNAILS);
        if self
            .thumbs
            .values()
            .filter(|thumb| thumb.bitmap.is_some())
            .count()
            > MAX_BITMAPS
        {
            for thumb in self.thumbs.values_mut().filter(|t| t.used != clock) {
                thumb.bitmap = None;
            }
        }
    }

    /// Uploads on demand. Returns `None` while the thumbnail is not available.
    fn bitmap(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        path: &Path,
    ) -> Option<(ID2D1Bitmap, f32, f32)> {
        let clock = self.clock;
        let thumb = self.thumbs.get_mut(path)?;
        thumb.used = clock;
        let frame = thumb.frame.as_ref()?;
        if thumb.bitmap.is_none() {
            thumb.bitmap = Some(upload(target, frame)?);
        }
        let (bitmap, _) = thumb.bitmap.as_ref()?;
        Some((bitmap.clone(), frame.width as f32, frame.height as f32))
    }
}

/// Creates a Direct2D bitmap inside the shared GPU budget.
pub(super) fn upload(
    target: &ID2D1HwndRenderTarget,
    frame: &crate::imaging::Frame,
) -> Option<(ID2D1Bitmap, crate::resources::Reservation)> {
    let memory = crate::resources::gpu_budget()
        .reserve(frame.pixels.len())
        .ok()?;
    let properties = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let bitmap = unsafe {
        target.CreateBitmap(
            D2D_SIZE_U {
                width: frame.width,
                height: frame.height,
            },
            Some(frame.pixels.as_ptr().cast()),
            frame.width * 4,
            &properties,
        )
    }
    .ok()?;
    Some((bitmap, memory))
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid {
    area: PxRect,
    scale: f32,
    style: GridStyle,
    columns: usize,
    count: usize,
    /// Size of a cell, including the optional caption.
    cell: (f32, f32),
    gap: f32,
    left: f32,
}

impl Grid {
    fn new(area: PxRect, scale: f32, count: usize, style: GridStyle) -> Self {
        let gap = (GAP * scale).round();
        let room = (area.right - area.left).max(1.0);
        let margin = (MARGIN * scale).min(room * 0.06);
        let inner = (room - 2.0 * margin).max(1.0);
        let columns = ((inner + gap) / (CELL_WIDTH * scale + gap))
            .round()
            .max(1.0) as usize;
        let width = ((inner + gap) / columns as f32 - gap).floor().max(1.0);
        let used = columns as f32 * width + (columns - 1) as f32 * gap;
        let caption = if style == GridStyle::Details {
            (CAPTION * scale).round()
        } else {
            0.0
        };
        Self {
            area,
            scale,
            style,
            columns,
            count,
            cell: (width, (width * 2.0 / 3.0).round() + caption),
            gap,
            left: (area.left + (room - used) / 2.0).round(),
        }
    }

    /// The heading stays in place. Drawing, scrolling and hit testing all
    /// start at the same clipping edge below it.
    fn body(&self) -> PxRect {
        let height = self.area.bottom - self.area.top;
        let header = if height < 88.0 * self.scale {
            0.0
        } else {
            (HEADER * self.scale).min(height * 0.45).round()
        };
        PxRect {
            top: self.area.top + header,
            ..self.area
        }
    }

    fn buttons(&self) -> Option<[(GridStyle, PxRect); 2]> {
        let bottom = self.body().top;
        let right = self.area.right - (self.left - self.area.left);
        let room = right - self.left;
        if bottom <= self.area.top || room < 110.0 * self.scale {
            return None;
        }
        let width = (if room >= 410.0 * self.scale {
            94.0
        } else {
            36.0
        } * self.scale)
            .round();
        let top = ((self.area.top + bottom - 30.0 * self.scale) / 2.0).round();
        let button = |x| PxRect::new(x, top, x + width, top + 30.0 * self.scale);
        Some([
            (GridStyle::Mosaic, button(right - 2.0 * width)),
            (GridStyle::Details, button(right - width)),
        ])
    }

    fn view(&self) -> f32 {
        (self.area.bottom - self.body().top).max(1.0)
    }

    fn pitch(&self) -> f32 {
        self.cell.1 + self.gap
    }

    fn content(&self) -> f32 {
        let rows = self.count.div_ceil(self.columns) as f32;
        rows * self.pitch() + self.gap
    }

    fn clamp(&self, scroll: f32) -> f32 {
        scroll.clamp(0.0, (self.content() - self.view()).max(0.0))
    }

    fn rect(&self, index: usize, scroll: f32) -> PxRect {
        let left = self.left + (index % self.columns) as f32 * (self.cell.0 + self.gap);
        let top = self.body().top + self.gap - scroll.round()
            + (index / self.columns) as f32 * self.pitch();
        PxRect::new(left, top, left + self.cell.0, top + self.cell.1)
    }

    fn picture(&self, cell: PxRect) -> PxRect {
        PxRect {
            bottom: cell.top + (self.cell.0 * 2.0 / 3.0).round(),
            ..cell
        }
    }

    fn rows(&self, scroll: f32) -> std::ops::Range<usize> {
        let first = (scroll.round() / self.pitch()).floor() as usize;
        let last = ((scroll.round() + self.view()) / self.pitch()).ceil() as usize;
        (first * self.columns).min(self.count)..(last * self.columns).min(self.count)
    }

    fn hit(&self, scroll: f32, point: POINT) -> Option<Hit> {
        if !self.body().contains(point) {
            return self
                .buttons()?
                .into_iter()
                .find_map(|(style, rect)| rect.contains(point).then_some(Hit::Style(style)));
        }
        self.rows(scroll)
            .find(|&index| self.rect(index, scroll).contains(point))
            .map(Hit::Image)
    }

    /// Expose the selection with enough room for the focus outline.
    fn reveal(&self, scroll: f32, index: usize) -> f32 {
        let top = (index / self.columns) as f32 * self.pitch();
        let bottom = top + self.pitch() + self.gap;
        self.clamp(scroll.min(top).max((bottom - self.view()).min(top)))
    }

    fn centre(&self, index: usize) -> f32 {
        let row = (index / self.columns) as f32;
        self.clamp(self.gap + row * self.pitch() + (self.cell.1 - self.view()) / 2.0)
    }
}

/// Left edge of the first filmstrip cell, keeping the current one centred.
fn strip_origin(area: PxRect, cell: f32, count: usize, current: usize) -> f32 {
    let width = area.right - area.left;
    let content = count as f32 * cell;
    if content <= width {
        return area.left + (width - content) / 2.0;
    }
    let offset = (current as f32 + 0.5) * cell - width / 2.0;
    area.left - offset.clamp(0.0, content - width)
}

impl AppState {
    pub(super) fn strip_height(&self, scale: f32) -> f32 {
        if self.settings.filmstrip && !self.fullscreen && !self.gallery.open && self.shows_images()
        {
            (STRIP_HEIGHT * scale).round()
        } else {
            0.0
        }
    }

    pub(super) fn shows_images(&self) -> bool {
        self.pdf.is_none() && self.video.as_ref().is_none_or(|view| view.closing)
    }

    pub(super) fn toggle_filmstrip(&mut self) {
        self.settings.filmstrip = !self.settings.filmstrip;
        self.settings.save();
        self.schedule_view();
        self.invalidate();
    }

    pub(super) fn toggle_gallery(&mut self) {
        if self.gallery.open {
            self.close_gallery();
        } else if self.shows_images() && self.nav_len() > 0 {
            self.close_compare();
            self.close_loupe();
            self.leave_picker();
            self.gallery.open = true;
            self.gallery.scrolling = None;
            self.gallery.reveal = Some(Motion::new(0.35, 1., 0.19));
            self.gallery.selected = self.nav_index().unwrap_or(0);
            self.gallery.hovered = None;
            self.gallery.scroll = self.grid().centre(self.gallery.selected);
            self.invalidate();
        }
    }

    /// For an assistant: `off`, `mosaic` or `details`.
    pub(super) fn show_gallery(&mut self, style: &str) -> Result<(), String> {
        if style == "off" {
            self.close_gallery();
            return Ok(());
        }
        if !self.gallery.open {
            self.toggle_gallery();
        }
        if !self.gallery.open {
            return Err("There are no pictures for the gallery.".into());
        }
        self.set_grid_style(if style == "details" {
            GridStyle::Details
        } else {
            GridStyle::Mosaic
        });
        Ok(())
    }

    pub(super) fn close_gallery(&mut self) {
        if std::mem::take(&mut self.gallery.open) {
            self.gallery.hovered = None;
            self.gallery.keep_recent(CLOSED_THUMBNAILS);
            // The filmstrip uploads again the few that it shows.
            self.gallery.release_bitmaps();
            self.invalidate();
        }
    }

    fn grid(&self) -> Grid {
        let layout = self.chrome_layout();
        Grid::new(
            layout.image,
            layout.scale,
            self.nav_len(),
            self.gallery.style,
        )
    }

    fn set_grid_style(&mut self, style: GridStyle) {
        if self.gallery.style != style {
            // Changing the caption height should not take someone who scrolled
            // away from the selection back to a different part of the folder.
            let grid = self.grid();
            let row = self.gallery.scroll / grid.pitch();
            let visible = grid
                .rows(self.gallery.scroll)
                .contains(&self.gallery.selected);
            self.gallery.style = style;
            self.gallery.scrolling = None;
            self.gallery.reveal = Some(Motion::new(0.45, 1., 0.16));
            self.gallery.hovered = None;
            let grid = self.grid();
            let scroll = grid.clamp(row * grid.pitch());
            self.gallery.scroll = if visible {
                grid.reveal(scroll, self.gallery.selected)
            } else {
                scroll
            };
            self.invalidate();
        }
    }

    pub(super) fn gallery_status(&mut self, layout: &ChromeLayout) -> StatusModel {
        if let Some(Hit::Style(style)) = self.gallery.hovered {
            return StatusModel::message(match style {
                GridStyle::Mosaic => self.lang().pick("Mosaico de fotos", "Photo mosaic"),
                GridStyle::Details => self.lang().pick(
                    "Imágenes completas con nombre",
                    "Full images with filenames",
                ),
            });
        }
        let index = match self.gallery.hovered {
            Some(Hit::Image(index)) => index,
            _ => self.gallery.selected,
        };
        let hint = self.lang().pick(
            "Intro  Abrir     ·     Tab  Cambiar vista     ·     Esc  Salir",
            "Enter  Open     ·     Tab  Switch view     ·     Esc  Exit",
        );
        let count = self.nav_len();
        let mut line = format!("{} / {count}", index + 1);
        if let Some(fonts) = self.chrome.fonts(layout.scale) {
            let room = layout.status.right - layout.status.left - 20.0 * layout.scale;
            line.push_str("     ");
            let available = room - overlay::text_width(&fonts.outline, &line);
            if let Some((name, width)) = fit_name(&self.nav_name(index), &fonts.outline, available)
            {
                line.push_str(&name);
                let suffix = format!("        {hint}");
                if width + overlay::text_width(&fonts.outline, &suffix) <= available {
                    line.push_str(&suffix);
                }
            }
        }
        StatusModel::message(line)
    }

    fn open_gallery_item(&mut self, index: usize) {
        let Some(path) = self.nav_path(index) else {
            return;
        };
        self.close_gallery();
        if self.active_path.as_ref() != Some(&path) {
            self.prefetch_enabled = true;
            self.request_leave(PendingAction::Load(path));
        }
    }

    pub(super) fn select_gallery_item(&mut self, index: usize) {
        self.gallery.hovered = None;
        self.gallery.selected = index.min(self.nav_len().saturating_sub(1));
        self.gallery.scrolling = None;
        self.gallery.scroll = self
            .grid()
            .reveal(self.gallery.scroll, self.gallery.selected);
        self.invalidate();
    }

    pub(super) fn gallery_key(&mut self, key: u32, ctrl: bool) -> bool {
        if !self.gallery.open || ctrl {
            return false;
        }
        let grid = self.grid();
        let (selected, last) = (self.gallery.selected, self.nav_len().saturating_sub(1));
        let page = ((grid.view() / grid.pitch()) as usize).max(1) * grid.columns;
        let next = match key {
            k if k == VK_LEFT.0 as u32 => selected.saturating_sub(1),
            k if k == VK_RIGHT.0 as u32 => selected + 1,
            k if k == VK_UP.0 as u32 => selected.checked_sub(grid.columns).unwrap_or(selected),
            k if k == VK_DOWN.0 as u32 => selected + grid.columns,
            k if k == VK_PRIOR.0 as u32 => selected.saturating_sub(page),
            k if k == VK_NEXT.0 as u32 => selected + page,
            k if k == VK_HOME.0 as u32 => 0,
            k if k == VK_END.0 as u32 => last,
            k if k == VK_TAB.0 as u32 => {
                self.set_grid_style(self.gallery.style.other());
                return true;
            }
            k if k == VK_RETURN.0 as u32 || k == VK_SPACE.0 as u32 => {
                self.open_gallery_item(selected);
                return true;
            }
            k if k == VK_ESCAPE.0 as u32 => {
                self.close_gallery();
                return true;
            }
            // The other single-image commands would act on a hidden picture.
            k if k == VK_DELETE.0 as u32 => return true,
            _ => return false,
        };
        self.select_gallery_item(next.min(last));
        true
    }

    pub(super) fn gallery_wheel(&mut self, delta: i16) -> bool {
        if !self.gallery.open {
            return false;
        }
        let grid = self.grid();
        let step = f32::from(delta) / 120.0 * grid.pitch() * 0.75;
        let goal = grid.clamp(self.gallery.scrolling.map_or(self.gallery.scroll, |m| m.to) - step);
        self.gallery.scrolling = Some(Motion::new(self.gallery.scroll, goal, 0.18));
        self.gallery.hovered = None;
        self.invalidate();
        true
    }

    fn gallery_hit(&self, point: POINT) -> Option<Hit> {
        if self.gallery.open {
            return self.grid().hit(self.gallery.scroll, point);
        }
        let (area, cell, origin) = self.strip()?;
        area.contains(point)
            .then(|| (point.x as f32 - origin) / cell)
            .filter(|index| *index >= 0.0)
            .map(|index| index as usize)
            .filter(|index| *index < self.nav_len())
            .map(Hit::Image)
    }

    fn strip(&self) -> Option<(PxRect, f32, f32)> {
        let layout = self.chrome_layout();
        let height = self.strip_height(layout.scale);
        if height == 0.0 {
            return None;
        }
        let area = PxRect::new(
            layout.image.left,
            layout.image.bottom,
            layout.image.right,
            layout.image.bottom + height,
        );
        let cell = STRIP_CELL * layout.scale;
        let index = self
            .gallery
            .strip_index
            .unwrap_or(self.nav_index().unwrap_or(0) as f32);
        let start = strip_origin(area, cell, self.nav_len(), index.floor() as usize);
        let end = strip_origin(area, cell, self.nav_len(), index.ceil() as usize);
        let origin = start + (end - start) * index.fract();
        Some((area, cell, origin))
    }

    /// Returns true when the click belongs to the grid or the filmstrip.
    pub(super) fn gallery_press(&mut self, point: POINT) -> bool {
        if let Some(hit) = self.gallery_hit(point) {
            match hit {
                Hit::Image(index) => self.open_gallery_item(index),
                Hit::Style(style) => self.set_grid_style(style),
            }
            return true;
        }
        let layout = self.chrome_layout();
        (self.gallery.open && layout.image.contains(point))
            || self
                .strip()
                .is_some_and(|(area, _, _)| area.contains(point))
    }

    pub(super) fn gallery_hover(&mut self, point: POINT) -> bool {
        let hovered = if self.shows_images() {
            self.gallery_hit(point)
        } else {
            None
        };
        std::mem::replace(&mut self.gallery.hovered, hovered) != hovered
    }

    pub(super) fn accept_thumbnails(&mut self) {
        let clock = self.gallery.clock;
        for thumbnail in self.gallery.service.take() {
            let thumb = Thumb {
                frame: thumbnail.frame,
                bitmap: None,
                used: clock,
                stale: false,
            };
            self.gallery.thumbs.insert(thumbnail.path, thumb);
        }
        self.gallery.evict();
        if self.gallery.open || self.settings.filmstrip {
            self.invalidate();
        }
    }

    fn request_thumbnails(&mut self, indices: impl Iterator<Item = usize>) {
        let targets: Vec<_> = indices
            .filter_map(|index| self.nav_path(index))
            .filter(|path| {
                self.gallery
                    .thumbs
                    .get(path)
                    .is_none_or(|thumb| thumb.stale)
            })
            .filter_map(|path| {
                let archive_member = self
                    .active_archive
                    .and_then(|index| self.archive_sessions.get(index))
                    .and_then(|archive| archive.member_ref(&path));
                // Remote images appear once they have been downloaded.
                (self.remote_catalog.is_none() || path.is_file()).then_some(ThumbnailTarget {
                    path,
                    archive_member,
                })
            })
            .collect();
        if targets.is_empty() && !self.gallery.waiting {
            return;
        }
        self.gallery.waiting = !targets.is_empty();
        let language = self.lang();
        self.gallery.service.request(targets, self.hwnd, language);
    }

    /// Draws the grid over the image or, when closed, the filmstrip.
    pub(super) fn draw_gallery(&mut self, target: &ID2D1HwndRenderTarget, layout: &ChromeLayout) {
        if !self.shows_images() {
            self.gallery.open = false;
            return;
        }
        if self.gallery.target_epoch != self.target_epoch {
            self.gallery.target_epoch = self.target_epoch;
            self.gallery.release_bitmaps();
        }
        self.gallery.clock += 1;
        let count = self.nav_len();
        if count == 0 {
            self.gallery.open = false;
        }
        let current = self.nav_index();
        if self.gallery.open {
            if let Some(m) = self.gallery.scrolling.take() {
                let (y, running) = m.sample();
                self.gallery.scroll = y;
                if running {
                    self.gallery.scrolling = Some(m);
                    self.motion_frame();
                }
            }
            if self.gallery.reveal.is_some_and(|m| m.sample().1) {
                self.motion_frame()
            } else {
                self.gallery.reveal = None
            }

            let grid = Grid::new(layout.image, layout.scale, count, self.gallery.style);
            self.gallery.selected = self.gallery.selected.min(count - 1);
            self.gallery.scroll = grid.clamp(self.gallery.scroll);
            let scroll = self.gallery.scroll;
            let visible = grid.rows(scroll);
            let dark = self.settings.is_dark();
            unsafe { target.PushAxisAlignedClip(&grid.area.as_d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
            self.fill(target, grid.area, Palette::for_dark(dark).canvas);
            if let Some(fonts) = self.chrome.fonts(layout.scale) {
                self.draw_grid_header(target, &grid, &fonts);
                unsafe {
                    target.PushAxisAlignedClip(&grid.body().as_d2d(), D2D1_ANTIALIAS_MODE_ALIASED)
                };
                for index in visible.clone() {
                    let cell = grid.rect(index, scroll);
                    self.draw_grid_cell(target, &grid, index, cell, &fonts, dark);
                }
                unsafe { target.PopAxisAlignedClip() };
            }
            self.draw_scrollbar(target, &grid);
            unsafe { target.PopAxisAlignedClip() };
            let ahead = visible.end..(visible.end + grid.columns * 2).min(count);
            let behind = visible.start.saturating_sub(grid.columns)..visible.start;
            self.request_visible_tags(visible.clone().chain(ahead.clone()));
            self.request_thumbnails(visible.chain(ahead).chain(behind));
        } else if self.strip_height(layout.scale) > 0. {
            let goal = current.unwrap_or(0) as f32;
            let position = self.gallery.strip_index.unwrap_or(goal);
            if self.gallery.sliding.map_or(position, |m| m.to) != goal {
                let start = position.clamp(goal - 4., goal + 4.);
                self.gallery.sliding = Some(Motion::new(start, goal, 0.20));
            }
            let mut active = goal;
            if let Some(m) = self.gallery.sliding.take() {
                let (index, running) = m.sample();
                active = index;
                if running {
                    self.gallery.sliding = Some(m);
                    self.motion_frame();
                }
            }
            self.gallery.strip_index = Some(active);
            let Some((area, cell, origin)) = self.strip() else {
                return;
            };

            unsafe { target.PushAxisAlignedClip(&area.as_d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
            self.fill(
                target,
                area,
                Palette::for_dark(self.settings.is_dark()).chrome,
            );
            let palette = Palette::for_dark(self.settings.is_dark());
            self.fill(
                target,
                PxRect::new(
                    area.left,
                    area.top,
                    area.right,
                    area.top + layout.scale.max(1.0),
                ),
                palette.divider,
            );
            let first = ((area.left - origin) / cell).max(0.0) as usize;
            let last = (((area.right - origin) / cell).ceil().max(0.0) as usize).min(count);
            let thumb = STRIP_THUMB * layout.scale;
            let top = ((area.top + area.bottom - thumb) / 2.0).round();
            for index in first..last {
                let left = (origin + index as f32 * cell + (cell - thumb) / 2.0).round();
                let slot = PxRect::new(left, top, left + thumb, top + thumb);
                self.draw_strip_cell(
                    target,
                    layout.scale,
                    index,
                    slot,
                    (1. - (index as f32 - active).abs()).max(0.),
                );
            }
            if let Ok(brush) = unsafe { target.CreateSolidColorBrush(&palette.accent, None) } {
                let left = (origin + active * cell + (cell - thumb) / 2.).round();
                let ring =
                    PxRect::new(left, top, left + thumb, top + thumb).inset(-3. * layout.scale);
                unsafe {
                    target.DrawRoundedRectangle(
                        &ring.as_rounded(7. * layout.scale),
                        &brush,
                        2. * layout.scale,
                        None,
                    );
                }
            }
            unsafe { target.PopAxisAlignedClip() };
            let middle = current.unwrap_or(first);
            let mut order: Vec<_> = (first..last).collect();
            order.sort_by_key(|index| index.abs_diff(middle));
            self.request_visible_tags(order.iter().copied());
            self.request_thumbnails(order.into_iter());
        }
        self.gallery.evict();
    }

    pub(super) fn fill(
        &self,
        target: &ID2D1HwndRenderTarget,
        rect: PxRect,
        color: windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F,
    ) {
        if let Ok(brush) = unsafe { target.CreateSolidColorBrush(&color, None) } {
            unsafe { target.FillRectangle(&rect.as_d2d(), &brush) };
        }
    }

    fn grid_title(&self) -> String {
        if let Some(catalog) = &self.remote_catalog {
            return catalog.title.clone();
        }
        let path = self
            .active_archive
            .and_then(|index| self.archive_sessions.get(index))
            .map(|archive| archive.source_path().to_path_buf())
            .or_else(|| {
                let mut path = self.nav_path(self.gallery.selected)?;
                path.pop();
                Some(path)
            });
        path.map(|path| {
            path.file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned()
        })
        .unwrap_or_default()
    }

    fn draw_grid_header(&self, target: &ID2D1HwndRenderTarget, grid: &Grid, fonts: &Fonts) {
        let bottom = grid.body().top;
        let scale = grid.scale;
        if bottom <= grid.area.top {
            return;
        }
        let colors = MenuPalette::for_dark(self.settings.is_dark());
        let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&rgb(colors.text), None) }) else {
            return;
        };
        let buttons = grid.buttons();
        let right = buttons.map_or(grid.area.right, |[(_, first), _]| first.left - 16.0 * scale);
        let room = right - grid.left;
        let count = grid.count;
        let images = match (self.lang(), count) {
            (Language::Spanish, 1) => "1 imagen".to_owned(),
            (Language::Spanish, _) => format!("{count} imágenes"),
            (Language::English, 1) => "1 image".to_owned(),
            (Language::English, _) => format!("{count} images"),
        };
        let count_width = overlay::text_width(&fonts.outline, &images);
        let gap = 12.0 * scale;
        let reserve = if room > count_width + gap + 90.0 * scale {
            count_width + gap
        } else {
            0.0
        };
        let line = PxRect::new(grid.left, grid.area.top + 4.0 * scale, right, bottom);
        let mut x = line.left;
        if let Some((title, width)) = fit_name(&self.grid_title(), &fonts.title, room - reserve) {
            overlay::text(target, &brush, &fonts.title, &title, line);
            x += width + gap;
        }
        if right - x >= count_width {
            unsafe { brush.SetColor(&rgb(colors.muted)) };
            let rest = PxRect::new(x, line.top + 3.0 * scale, line.right, line.bottom);
            overlay::text(target, &brush, &fonts.outline, &images, rest);
        }

        if let Some(buttons) = buttons {
            for (style, rect) in buttons {
                let active = style == grid.style;
                let hovered = self.gallery.hovered == Some(Hit::Style(style));
                if active || hovered {
                    let bg = if active {
                        colors.selected
                    } else {
                        colors.hover
                    };
                    unsafe {
                        brush.SetColor(&rgb(bg));
                        target.FillRoundedRectangle(&rect.as_rounded(6.0 * scale), &brush);
                    }
                }
                let foreground = if active {
                    colors.selected_text
                } else if hovered {
                    colors.text
                } else {
                    colors.muted
                };
                unsafe { brush.SetColor(&rgb(foreground)) };
                let with_label = rect.right - rect.left > 50.0 * scale;
                let x = rect.left + if with_label { 12.0 } else { 11.0 } * scale;
                draw_view_icon(target, &brush, style, x, rect.top + 8.0 * scale, scale);
                if with_label {
                    let label = PxRect {
                        left: x + 22.0 * scale,
                        ..rect
                    };
                    overlay::text(
                        target,
                        &brush,
                        &fonts.outline,
                        style.label(self.lang()),
                        label,
                    );
                }
            }
        }
    }

    fn draw_grid_cell(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        grid: &Grid,
        index: usize,
        cell: PxRect,
        fonts: &Fonts,
        dark: bool,
    ) {
        let Some(path) = self.nav_path(index) else {
            return;
        };
        let scale = grid.scale;
        let colors = MenuPalette::for_dark(dark);
        let palette = Palette::for_dark(dark);
        let selected = self.gallery.selected == index;
        let hovered = self.gallery.hovered == Some(Hit::Image(index));
        let active = selected || hovered;
        let mut frame = grid.picture(cell);
        let opacity = self.gallery.reveal.map_or(1., |m| m.sample().0);
        let shift = (8. * scale * (1. - opacity)).round();
        frame.top += shift;
        frame.bottom += shift;
        let radius = CORNER * scale;
        let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&palette.chrome, None) }) else {
            return;
        };
        if let Some((bitmap, width, height)) = self.gallery.bitmap(target, &path) {
            let size = (width, height);
            let shown = thumbnail_placement(size, frame, scale);
            if grid.style == GridStyle::Mosaic {
                frame = shown;
            }
            overlay::picture(target, &bitmap, size, shown, None, radius, opacity);
        } else if self
            .gallery
            .thumbs
            .get(&path)
            .is_some_and(|thumb| thumb.frame.is_none())
        {
            unsafe { brush.SetColor(&rgb(colors.muted)) };
            overlay::text(target, &brush, &fonts.icon, "\u{E7BA}", frame);
        }
        if active {
            // Leave a gap between picture and focus line, even for photos
            // that contain the accent colour.
            let (color, weight) = if selected {
                (palette.accent, 2.0)
            } else {
                (rgb(colors.muted), 1.0)
            };
            unsafe {
                brush.SetColor(&color);
                target.DrawRoundedRectangle(
                    &frame.inset(-3.0 * scale).as_rounded(radius + 3.0 * scale),
                    &brush,
                    weight * scale,
                    None,
                );
            }
        }
        let caption = match grid.style {
            GridStyle::Details => {
                let color = if selected {
                    colors.selected_text
                } else if hovered {
                    colors.text
                } else {
                    colors.muted
                };
                unsafe { brush.SetColor(&rgb(color)) };
                Some(PxRect::new(
                    cell.left + scale,
                    frame.bottom - shift + 5.0 * scale,
                    cell.right - scale,
                    cell.bottom,
                ))
            }
            GridStyle::Mosaic
                if active
                    && frame.right - frame.left >= 78. * scale
                    && frame.bottom - frame.top >= 60.0 * scale =>
            {
                shade_caption(target, frame, scale);
                unsafe { brush.SetColor(&overlay::WHITE) };
                Some(PxRect::new(
                    frame.left + 10.0 * scale,
                    frame.bottom - 34.0 * scale,
                    frame.right - 10.0 * scale,
                    frame.bottom - 2.0 * scale,
                ))
            }
            _ => None,
        };
        if let Some(caption) = caption
            && let Some((text, _)) = fit_name(
                &self.nav_name(index),
                &fonts.outline,
                caption.right - caption.left,
            )
        {
            overlay::text(target, &brush, &fonts.outline, &text, caption);
        }
        self.draw_thumbnail_badges(target, &path, frame, scale, fonts);
    }

    /// One metadata row leaves the bottom of the picture free for its name.
    fn draw_thumbnail_badges(
        &self,
        target: &ID2D1HwndRenderTarget,
        path: &Path,
        picture: PxRect,
        scale: f32,
        fonts: &Fonts,
    ) {
        let edge = 6.0 * scale;
        let radius = 10.0 * scale;
        if picture.bottom - picture.top < 2.0 * (radius + edge) {
            return;
        }
        let mut right = picture.right - edge;
        let top = picture.top + edge;
        if self.library.marks.contains_key(path) {
            self.draw_mark_dot(
                target,
                path,
                (right - radius, top + radius),
                radius,
                Some(&fonts.label),
            );
            right -= 2.0 * radius + edge;
        }
        let mut x = picture.left + edge;
        let group = self
            .duplicate_group(path)
            .map(|group| (group + 1).to_string());
        let rating = self
            .library
            .tags(path)
            .filter(|tags| tags.stars > 0)
            .map(|tags| format!("★ {}", tags.stars));
        for text in [group, rating].into_iter().flatten() {
            let size = overlay::pill_size(&fonts.value, &text, scale * 0.85);
            let rect = overlay::place(size, x, top, overlay::Anchor::Left);
            if rect.right <= right {
                overlay::pill(target, &fonts.value, &text, rect);
                x = rect.right + 4.0 * scale;
            }
        }
    }

    fn draw_strip_cell(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        scale: f32,
        index: usize,
        slot: PxRect,
        emphasis: f32,
    ) {
        let Some(path) = self.nav_path(index) else {
            return;
        };
        let palette = Palette::for_dark(self.settings.is_dark());
        let hovered = self.gallery.hovered == Some(Hit::Image(index));
        let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&palette.accent, None) }) else {
            return;
        };
        if let Some((bitmap, width, height)) = self.gallery.bitmap(target, &path) {
            let crop = overlay::cover((width, height), slot);
            // The others step back so the open image stands out.
            let opacity = if hovered { 1.0 } else { 0.6 + 0.4 * emphasis };
            overlay::picture(
                target,
                &bitmap,
                (width, height),
                slot,
                Some(crop),
                5.0 * scale,
                opacity,
            );
        } else {
            unsafe {
                brush.SetColor(&palette.hover);
                target.FillRoundedRectangle(&slot.as_rounded(5.0 * scale), &brush);
            }
        }
        let radius = 4.0 * scale;
        self.draw_mark_dot(
            target,
            &path,
            (
                slot.right - 4.0 * scale - radius,
                slot.top + 4.0 * scale + radius,
            ),
            radius,
            None,
        );
    }

    fn draw_scrollbar(&self, target: &ID2D1HwndRenderTarget, grid: &Grid) {
        let (view, content) = (grid.view(), grid.content());
        if content <= view {
            return;
        }
        let height = (view * view / content).max(32.0 * grid.scale).min(view);
        let top = grid.body().top + (view - height) * self.gallery.scroll / (content - view);
        let right = grid.area.right - 4.0 * grid.scale;
        let bar = PxRect::new(right - 4.0 * grid.scale, top, right, top + height);
        let color = rgb(MenuPalette::for_dark(self.settings.is_dark()).border);
        if let Ok(brush) = unsafe { target.CreateSolidColorBrush(&color, None) } {
            unsafe { target.FillRoundedRectangle(&bar.as_rounded(2.0 * grid.scale), &brush) };
        }
    }
}

fn thumbnail_placement(size: (f32, f32), frame: PxRect, scale: f32) -> PxRect {
    let (width, height) = size;
    if width.max(height) < 96.0 {
        let (x, y) = (
            (frame.left + frame.right) / 2.0,
            (frame.top + frame.bottom) / 2.0,
        );
        let (w, h) = (width * scale / 2.0, height * scale / 2.0);
        let area = PxRect::new(
            (x - w).max(frame.left),
            (y - h).max(frame.top),
            (x + w).min(frame.right),
            (y + h).min(frame.bottom),
        );
        overlay::fit(size, area)
    } else {
        overlay::fit(size, frame)
    }
}

fn draw_view_icon(
    target: &ID2D1HwndRenderTarget,
    brush: &ID2D1SolidColorBrush,
    style: GridStyle,
    x: f32,
    y: f32,
    scale: f32,
) {
    let block = |dx: f32, dy: f32, width, height| {
        let (x, y) = ((x + dx * scale).round(), (y + dy * scale).round());
        let rect = PxRect::new(x, y, x + width * scale, y + height * scale);
        unsafe { target.FillRoundedRectangle(&rect.as_rounded(scale), brush) };
    };
    for row in [0.0, 8.0] {
        block(0.0, row, 6.0, 6.0);
        match style {
            GridStyle::Mosaic => block(8.0, row, 6.0, 6.0),
            GridStyle::Details => {
                block(8.0, row, 7.0, 2.0);
                block(8.0, row + 4.0, 5.0, 1.5);
            }
        }
    }
}

/// Darken just the lower edge beneath the filename on the active photos.
fn shade_caption(target: &ID2D1HwndRenderTarget, frame: PxRect, scale: f32) {
    let stops = [
        D2D1_GRADIENT_STOP {
            position: 0.0,
            color: overlay::color(0, 0.0),
        },
        D2D1_GRADIENT_STOP {
            position: 0.7,
            color: overlay::color(0, 0.65),
        },
        D2D1_GRADIENT_STOP {
            position: 1.0,
            color: overlay::color(0, 0.78),
        },
    ];
    let mut gradient = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default();
    gradient.startPoint.Y = frame.bottom - 55.0 * scale;
    gradient.endPoint.Y = frame.bottom;
    let brush = unsafe {
        target
            .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)
            .and_then(|stops| target.CreateLinearGradientBrush(&gradient, None, &stops))
    };
    if let Ok(brush) = brush {
        unsafe { target.FillRoundedRectangle(&frame.as_rounded(CORNER * scale), &brush) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_scrolls_only_as_far_as_needed_and_hits_visible_cells() {
        let grid = Grid::new(
            PxRect::new(0.0, 50.0, 680.0, 450.0),
            1.0,
            100,
            GridStyle::Details,
        );
        assert_eq!(grid.columns, 3);
        // The first row keeps the heading in view.
        assert_eq!(grid.reveal(100.0, 2), 0.0);
        let scroll = grid.reveal(0.0, 40);
        let cell = grid.rect(40, scroll);
        assert!(cell.bottom <= grid.area.bottom && cell.top >= grid.area.top);
        assert_eq!(grid.reveal(scroll, 40), scroll);
        let point = POINT {
            x: cell.left as i32 + 10,
            y: cell.top as i32 + 10,
        };
        assert_eq!(grid.hit(scroll, point), Some(Hit::Image(40)));
        assert!(grid.rows(scroll).contains(&40));
        assert!(grid.hit(scroll, POINT { x: 10, y: 10 }).is_none());
        assert_eq!(grid.clamp(1e9), grid.content() - grid.view());
    }

    #[test]
    fn header_controls_keep_their_hit_areas_while_thumbnails_scroll() {
        for (width, scale) in [(1040.0, 1.0), (485.0, 1.5), (605.0, 2.0)] {
            let area = PxRect::new(0.0, 56.0, width, 780.0);
            for style in [GridStyle::Mosaic, GridStyle::Details] {
                let grid = Grid::new(area, scale, 201, style);
                let scroll = grid.centre(104);
                for (value, rect) in grid.buttons().unwrap() {
                    let point = POINT {
                        x: rect.left as i32 + 5,
                        y: rect.top as i32 + 5,
                    };
                    assert_eq!(grid.hit(scroll, point), Some(Hit::Style(value)));
                    assert!(rect.bottom < grid.body().top);
                }
                let cell = grid.rect(104, scroll);
                let point = POINT {
                    x: cell.left as i32 + 6,
                    y: cell.bottom as i32 - 3,
                };
                assert_eq!(grid.hit(scroll, point), Some(Hit::Image(104)));
                assert_eq!(
                    grid.hit(
                        scroll,
                        POINT {
                            x: cell.right as i32 + 3,
                            ..point
                        }
                    ),
                    None
                );
                assert_eq!(grid.hit(scroll, POINT { x: 8, y: 58 }), None);
                assert!(grid.rect(200, grid.reveal(scroll, 200)).bottom <= area.bottom);
            }
        }
    }

    #[test]
    fn mosaic_keeps_portraits_panoramas_and_icons_whole() {
        let frame = PxRect::new(0., 0., 180., 120.);
        assert_eq!(
            thumbnail_placement((100., 200.), frame, 1.),
            PxRect::new(60., 0., 120., 120.)
        );
        assert_eq!(
            thumbnail_placement((360., 80.), frame, 1.),
            PxRect::new(0., 40., 180., 80.)
        );
        assert_eq!(
            thumbnail_placement((32., 32.), frame, 1.),
            PxRect::new(74., 44., 106., 76.)
        );
    }

    #[test]
    fn filmstrip_centres_the_current_image_and_stops_at_the_ends() {
        let area = PxRect::new(0.0, 0.0, 500.0, 80.0);
        assert_eq!(strip_origin(area, 100.0, 3, 0), 100.0);
        assert_eq!(strip_origin(area, 100.0, 50, 0), 0.0);
        assert_eq!(strip_origin(area, 100.0, 50, 10), -800.0);
        assert_eq!(strip_origin(area, 100.0, 50, 49), -4500.0);
    }
}

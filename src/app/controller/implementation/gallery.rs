//! Filmstrip below the image and full-size folder grid. Both draw thumbnails
//! of the list that navigation already uses: folder, ZIP or remote catalog.
use super::*;
use crate::ui::{layout::PxRect, overlay, status::Fonts, theme::MenuPalette, theme::rgb};
use std::collections::HashMap;
use thumbnails::{ThumbnailService, ThumbnailTarget};
use windows::Win32::{
    Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED,
    UI::Input::KeyboardAndMouse::{VK_DOWN, VK_RETURN, VK_UP},
};

/// Narrowest and widest cell of the grid, in device-independent pixels.
const CELL_MIN: f32 = 168.0;
const CELL_MAX: f32 = 232.0;
const GAP: f32 = 16.0;
const ROW_GAP: f32 = 10.0;
const MARGIN: f32 = 28.0;
/// Room for the folder name above the first row.
const HEADER: f32 = 58.0;
const CAPTION: f32 = 26.0;
/// Height of the picture area for each unit of cell width.
const BOX_RATIO: f32 = 0.78;
const STRIP_HEIGHT: f32 = 76.0;
const STRIP_THUMB: f32 = 54.0;
const STRIP_CELL: f32 = 64.0;
/// Enough for the visible part of a 4K window and its neighbours.
const MAX_THUMBNAILS: usize = 320;
const MAX_BITMAPS: usize = 220;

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
    selected: usize,
    hovered: Option<usize>,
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
            scroll: 0.0,
            selected: 0,
            hovered: None,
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

    fn evict(&mut self) {
        let clock = self.clock;
        if self.thumbs.len() > MAX_THUMBNAILS {
            let mut ages: Vec<_> = self.thumbs.values().map(|thumb| thumb.used).collect();
            ages.sort_unstable();
            let limit = ages[ages.len() - MAX_THUMBNAILS].min(clock);
            self.thumbs.retain(|_, thumb| thumb.used >= limit);
        }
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
    columns: usize,
    count: usize,
    /// Size of a cell: the picture and its name below it.
    cell: (f32, f32),
    gap: f32,
    left: f32,
}

impl Grid {
    /// The columns fill the width: cells grow until another one fits.
    fn new(area: PxRect, scale: f32, count: usize) -> Self {
        let gap = GAP * scale;
        let room = area.right - area.left;
        let inner = (room - 2.0 * MARGIN * scale).max(1.0);
        let columns = (((inner + gap) / (CELL_MIN * scale + gap)) as usize).max(1);
        let width = ((inner - (columns - 1) as f32 * gap) / columns as f32)
            .min(CELL_MAX * scale)
            .floor();
        let used = columns as f32 * width + (columns - 1) as f32 * gap;
        Self {
            area,
            scale,
            columns,
            count,
            cell: (width, (width * BOX_RATIO + CAPTION * scale).round()),
            gap,
            left: (area.left + (room - used) / 2.0).round(),
        }
    }

    fn view(&self) -> f32 {
        (self.area.bottom - self.area.top).max(1.0)
    }

    fn header(&self) -> f32 {
        HEADER * self.scale
    }

    /// Distance from one row to the next.
    fn pitch(&self) -> f32 {
        self.cell.1 + ROW_GAP * self.scale
    }

    fn content(&self) -> f32 {
        let rows = self.count.div_ceil(self.columns) as f32;
        self.header() + rows * self.pitch() + MARGIN * self.scale
    }

    fn clamp(&self, scroll: f32) -> f32 {
        scroll.clamp(0.0, (self.content() - self.view()).max(0.0))
    }

    fn rect(&self, index: usize, scroll: f32) -> PxRect {
        let left = self.left + (index % self.columns) as f32 * (self.cell.0 + self.gap);
        let top =
            self.area.top + self.header() - scroll + (index / self.columns) as f32 * self.pitch();
        PxRect::new(left, top, left + self.cell.0, top + self.cell.1)
    }

    /// The part of a cell for the picture, above its name.
    fn picture(&self, cell: PxRect) -> PxRect {
        PxRect::new(
            cell.left,
            cell.top,
            cell.right,
            cell.top + (self.cell.0 * BOX_RATIO).round(),
        )
    }

    fn rows(&self, scroll: f32) -> std::ops::Range<usize> {
        let pitch = self.pitch();
        let first = ((scroll - self.header()) / pitch).floor().max(0.0) as usize;
        let last = ((scroll + self.view() - self.header()) / pitch)
            .ceil()
            .max(0.0) as usize;
        (first * self.columns).min(self.count)..((last + 1) * self.columns).min(self.count)
    }

    fn hit(&self, scroll: f32, point: POINT) -> Option<usize> {
        if !self.area.contains(point) {
            return None;
        }
        self.rows(scroll)
            .find(|&index| self.rect(index, scroll).contains(point))
    }

    /// Smallest scroll that shows the whole cell. The first row also shows the heading.
    fn reveal(&self, scroll: f32, index: usize) -> f32 {
        let row = (index / self.columns) as f32;
        let top = if row == 0.0 {
            0.0
        } else {
            self.header() + row * self.pitch() - 12.0 * self.scale
        };
        let bottom = self.header() + row * self.pitch() + self.cell.1 + 12.0 * self.scale;
        self.clamp(scroll.min(top).max(bottom - self.view()))
    }

    /// Scroll that puts the row of this cell in the middle.
    fn centre(&self, index: usize) -> f32 {
        let row = (index / self.columns) as f32;
        self.clamp(self.header() + row * self.pitch() + self.cell.1 / 2.0 - self.view() / 2.0)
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
        if self.settings.filmstrip && !self.fullscreen && self.shows_images() {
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
            self.gallery.open = true;
            self.gallery.selected = self.nav_index().unwrap_or(0);
            self.gallery.hovered = None;
            self.gallery.scroll = self.grid().centre(self.gallery.selected);
            self.invalidate();
        }
    }

    pub(super) fn close_gallery(&mut self) {
        if std::mem::take(&mut self.gallery.open) {
            self.gallery.hovered = None;
            self.invalidate();
        }
    }

    fn grid(&self) -> Grid {
        let layout = self.chrome_layout();
        Grid::new(layout.image, layout.scale, self.nav_len())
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
        self.gallery.selected = index.min(self.nav_len().saturating_sub(1));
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
        self.gallery.scroll = grid.clamp(self.gallery.scroll - step);
        self.gallery.hovered = None;
        self.invalidate();
        true
    }

    fn gallery_hit(&self, point: POINT) -> Option<usize> {
        if self.gallery.open {
            return self.grid().hit(self.gallery.scroll, point);
        }
        let (area, cell, origin) = self.strip()?;
        area.contains(point)
            .then(|| (point.x as f32 - origin) / cell)
            .filter(|index| *index >= 0.0)
            .map(|index| index as usize)
            .filter(|index| *index < self.nav_len())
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
        let origin = strip_origin(area, cell, self.nav_len(), self.nav_index().unwrap_or(0));
        Some((area, cell, origin))
    }

    /// Returns true when the click belongs to the grid or the filmstrip.
    pub(super) fn gallery_press(&mut self, point: POINT) -> bool {
        if let Some(index) = self.gallery_hit(point) {
            self.open_gallery_item(index);
            return true;
        }
        let layout = self.chrome_layout();
        (self.gallery.open && layout.image.contains(point))
            || self
                .strip()
                .is_some_and(|(area, _, _)| area.contains(point))
    }

    pub(super) fn gallery_hover(&mut self, point: POINT) {
        let hovered = if self.shows_images() {
            self.gallery_hit(point)
        } else {
            None
        };
        if hovered != self.gallery.hovered {
            self.gallery.hovered = hovered;
            self.invalidate();
        }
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
            for thumb in self.gallery.thumbs.values_mut() {
                thumb.bitmap = None;
            }
        }
        self.gallery.clock += 1;
        let count = self.nav_len();
        if count == 0 {
            self.gallery.open = false;
        }
        let current = self.nav_index();
        if self.gallery.open {
            let grid = Grid::new(layout.image, layout.scale, count);
            self.gallery.selected = self.gallery.selected.min(count - 1);
            self.gallery.scroll = grid.clamp(self.gallery.scroll);
            let scroll = self.gallery.scroll;
            let visible = grid.rows(scroll);
            unsafe { target.PushAxisAlignedClip(&grid.area.as_d2d(), D2D1_ANTIALIAS_MODE_ALIASED) };
            self.fill(
                target,
                grid.area,
                Palette::for_dark(self.settings.is_dark()).canvas,
            );
            if let Some(fonts) = self.chrome.fonts(layout.scale) {
                self.draw_grid_header(target, &grid, &fonts);
                for index in visible.clone() {
                    let cell = grid.rect(index, scroll);
                    self.draw_grid_cell(target, &grid, index, cell, &fonts);
                }
            }
            self.draw_scrollbar(target, &grid);
            unsafe { target.PopAxisAlignedClip() };
            let ahead = visible.end..(visible.end + grid.columns * 2).min(count);
            let behind = visible.start.saturating_sub(grid.columns)..visible.start;
            self.request_visible_tags(visible.clone().chain(ahead.clone()));
            self.request_thumbnails(visible.chain(ahead).chain(behind));
        } else if let Some((area, cell, origin)) = self.strip() {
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
                self.draw_strip_cell(target, layout.scale, index, slot, current == Some(index));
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

    fn draw_grid_header(&self, target: &ID2D1HwndRenderTarget, grid: &Grid, fonts: &Fonts) {
        let top = grid.area.top - self.gallery.scroll;
        if top + grid.header() <= grid.area.top {
            return;
        }
        let colors = MenuPalette::for_dark(self.settings.is_dark());
        let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&rgb(colors.text), None) }) else {
            return;
        };
        let scale = grid.scale;
        let folder = self
            .nav_path(self.gallery.selected)
            .and_then(|path| {
                let parent = path.parent()?;
                Some(parent.file_name().map_or_else(
                    || parent.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                ))
            })
            .unwrap_or_default();
        let count = grid.count;
        let images = match (self.lang(), count) {
            (Language::Spanish, 1) => "1 imagen".to_owned(),
            (Language::Spanish, _) => format!("{count} imágenes"),
            (Language::English, 1) => "1 image".to_owned(),
            (Language::English, _) => format!("{count} images"),
        };
        let line = PxRect::new(
            grid.left,
            top + 18.0 * scale,
            grid.area.right - MARGIN * scale,
            top + 42.0 * scale,
        );
        overlay::text(target, &brush, &fonts.title, &folder, line);
        let shift = if folder.is_empty() {
            0.0
        } else {
            overlay::text_width(&fonts.title, &folder) + 10.0 * scale
        };
        unsafe { brush.SetColor(&rgb(colors.muted)) };
        let rest = PxRect::new(line.left + shift, line.top + scale, line.right, line.bottom);
        overlay::text(target, &brush, &fonts.outline, &images, rest);
    }

    fn draw_grid_cell(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        grid: &Grid,
        index: usize,
        cell: PxRect,
        fonts: &Fonts,
    ) {
        let Some(path) = self.nav_path(index) else {
            return;
        };
        let scale = grid.scale;
        let dark = self.settings.is_dark();
        let colors = MenuPalette::for_dark(dark);
        let palette = Palette::for_dark(dark);
        let selected = self.gallery.selected == index;
        let hovered = self.gallery.hovered == Some(index);
        let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&palette.hover, None) }) else {
            return;
        };
        let back = cell.inset(-6.0 * scale);
        if selected || hovered {
            unsafe { target.FillRoundedRectangle(&back.as_rounded(8.0 * scale), &brush) };
        }
        if selected {
            unsafe {
                brush.SetColor(&palette.accent);
                target.DrawRoundedRectangle(
                    &back.inset(scale).as_rounded(7.0 * scale),
                    &brush,
                    2.0 * scale,
                    None,
                );
            }
        }
        let frame = grid.picture(cell).inset(4.0 * scale);
        let failed = self
            .gallery
            .thumbs
            .get(&path)
            .is_some_and(|thumb| thumb.frame.is_none());
        let shown = if let Some((bitmap, width, height)) = self.gallery.bitmap(target, &path) {
            let mut area = frame;
            if width.max(height) < 96.0 {
                // Small icons keep their size instead of turning into a blur.
                let (w, h) = (width * scale.max(1.0), height * scale.max(1.0));
                let (x, y) = (
                    (frame.left + frame.right) / 2.0,
                    (frame.top + frame.bottom) / 2.0,
                );
                area = PxRect::new(
                    (x - w / 2.0).max(frame.left),
                    (y - h / 2.0).max(frame.top),
                    (x + w / 2.0).min(frame.right),
                    (y + h / 2.0).min(frame.bottom),
                );
            }
            let shown = overlay::fit((width, height), area);
            overlay::picture(
                target,
                &bitmap,
                (width, height),
                shown,
                None,
                4.0 * scale,
                1.0,
            );
            Some(shown)
        } else {
            // Waiting for the thumbnail, or it could not be read.
            unsafe {
                brush.SetColor(&palette.raised);
                if selected || hovered {
                    brush.SetColor(&palette.divider);
                }
                target.FillRoundedRectangle(&frame.as_rounded(4.0 * scale), &brush);
            }
            if failed {
                unsafe { brush.SetColor(&rgb(colors.muted)) };
                overlay::text(target, &brush, &fonts.icon, "\u{E7BA}", frame);
            }
            None
        };
        if let Some(picture) = shown {
            self.draw_thumbnail_badges(target, &path, picture, scale, fonts);
        }
        unsafe {
            brush.SetColor(&rgb(if selected { colors.text } else { colors.muted }));
        }
        let caption = PxRect::new(
            cell.left + 2.0 * scale,
            frame.bottom + 4.0 * scale,
            cell.right - 2.0 * scale,
            cell.bottom,
        );
        let room = ((caption.right - caption.left) / (6.6 * scale)) as usize;
        overlay::text(
            target,
            &brush,
            &fonts.value,
            &shorten(&self.nav_name(index), room),
            caption,
        );
    }

    /// Rating, mark and duplicate group, in the corners of the picture itself.
    fn draw_thumbnail_badges(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        path: &Path,
        picture: PxRect,
        scale: f32,
        fonts: &Fonts,
    ) {
        let edge = 6.0 * scale;
        let fits = |rect: PxRect| rect.left >= picture.left && rect.right <= picture.right;
        let stars = self.library.tags(path).map_or(0, |tags| tags.stars);
        if stars > 0 {
            let text = format!("★ {stars}");
            let size = overlay::pill_size(&fonts.value, &text, scale * 0.85);
            let rect = overlay::place(
                size,
                picture.left + edge,
                picture.bottom - edge - size.1,
                overlay::Anchor::Left,
            );
            if fits(rect) {
                overlay::pill(target, &fonts.value, &text, rect);
            }
        }
        if let Some(group) = self.duplicate_group(path) {
            let text = (group + 1).to_string();
            let size = overlay::pill_size(&fonts.value, &text, scale * 0.85);
            let rect = overlay::place(
                size,
                picture.left + edge,
                picture.top + edge,
                overlay::Anchor::Left,
            );
            if fits(rect) {
                overlay::pill(target, &fonts.value, &text, rect);
            }
        }
        let radius = 10.0 * scale;
        if picture.right - picture.left > 4.0 * radius {
            self.draw_mark_dot(
                target,
                path,
                (picture.right - edge - radius, picture.top + edge + radius),
                radius,
                Some(&fonts.label),
            );
        }
    }

    fn draw_strip_cell(
        &mut self,
        target: &ID2D1HwndRenderTarget,
        scale: f32,
        index: usize,
        slot: PxRect,
        current: bool,
    ) {
        let Some(path) = self.nav_path(index) else {
            return;
        };
        let palette = Palette::for_dark(self.settings.is_dark());
        let hovered = self.gallery.hovered == Some(index);
        let Ok(brush) = (unsafe { target.CreateSolidColorBrush(&palette.accent, None) }) else {
            return;
        };
        if current {
            unsafe {
                target.DrawRoundedRectangle(
                    &slot.inset(-3.0 * scale).as_rounded(7.0 * scale),
                    &brush,
                    2.0 * scale,
                    None,
                );
            }
        }
        if let Some((bitmap, width, height)) = self.gallery.bitmap(target, &path) {
            let crop = overlay::cover((width, height), slot);
            // The others step back so the open image stands out.
            let opacity = if current || hovered { 1.0 } else { 0.6 };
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
        let top = grid.area.top + (view - height) * self.gallery.scroll / (content - view);
        let right = grid.area.right - 4.0 * grid.scale;
        let bar = PxRect::new(right - 4.0 * grid.scale, top, right, top + height);
        let color = rgb(MenuPalette::for_dark(self.settings.is_dark()).border);
        if let Ok(brush) = unsafe { target.CreateSolidColorBrush(&color, None) } {
            unsafe { target.FillRoundedRectangle(&bar.as_rounded(2.0 * grid.scale), &brush) };
        }
    }
}

/// Keeps both ends of a file name, where the number and extension usually are.
pub(super) fn shorten(name: &str, limit: usize) -> String {
    let count = name.chars().count();
    if count <= limit.max(5) {
        return name.to_owned();
    }
    let tail = limit.max(5) / 2;
    let head = limit.max(5) - tail - 1;
    let start: String = name.chars().take(head).collect();
    let end: String = name.chars().skip(count - tail).collect();
    format!("{start}…{end}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_scrolls_only_as_far_as_needed_and_hits_visible_cells() {
        let grid = Grid::new(PxRect::new(0.0, 50.0, 680.0, 450.0), 1.0, 100);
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
        assert_eq!(grid.hit(scroll, point), Some(40));
        assert!(grid.rows(scroll).contains(&40));
        assert!(grid.hit(scroll, POINT { x: 10, y: 10 }).is_none());
        assert_eq!(grid.clamp(1e9), grid.content() - grid.view());
    }

    #[test]
    fn filmstrip_centres_the_current_image_and_stops_at_the_ends() {
        let area = PxRect::new(0.0, 0.0, 500.0, 80.0);
        assert_eq!(strip_origin(area, 100.0, 3, 0), 100.0);
        assert_eq!(strip_origin(area, 100.0, 50, 0), 0.0);
        assert_eq!(strip_origin(area, 100.0, 50, 10), -800.0);
        assert_eq!(strip_origin(area, 100.0, 50, 49), -4500.0);
    }

    #[test]
    fn long_names_keep_the_number_and_extension() {
        assert_eq!(shorten("foto.jpg", 12), "foto.jpg");
        let short = shorten("vacaciones_en_la_playa_0123.jpg", 15);
        assert_eq!(short.chars().count(), 15);
        assert!(short.ends_with("123.jpg"));
    }
}

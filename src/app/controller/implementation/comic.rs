//! Reading mode for CBZ files: facing pages, manga order and the last page.
use super::view::visible_region;
use super::*;
use archive::is_comic;
use aux_render::{AuxKind, AuxRequest, AuxResult, AuxSource};
use history::Item;
use std::collections::HashMap;

type Size = (u32, u32);

/// The page next to the open one.
struct Facing {
    index: usize,
    /// Its size, or the one of the open page until it is known.
    size: Size,
    on_the_right: bool,
    document: Option<ImageDocument>,
    bitmap: Option<(ID2D1Bitmap, crate::resources::Reservation)>,
    epoch: u64,
    request: u64,
    view: Option<((u32, u32, u32, u32), Size)>,
}

pub(in crate::app::controller) struct Comic {
    spread: bool,
    right_to_left: bool,
    source: PathBuf,
    /// Pages that were already decoded. The other ones count as portrait.
    sizes: HashMap<usize, Size>,
    facing: Option<Facing>,
    request: u64,
}

impl Comic {
    pub(super) fn release_bitmap(&mut self) {
        if let Some(facing) = &mut self.facing {
            facing.bitmap = None;
        }
    }

    pub(super) fn new() -> Self {
        Self {
            spread: Settings::comic_spread(),
            right_to_left: Settings::comic_right_to_left(),
            source: PathBuf::new(),
            sizes: HashMap::new(),
            facing: None,
            request: 0,
        }
    }

    pub(super) fn spread(&self) -> bool {
        self.spread
    }

    pub(super) fn right_to_left(&self) -> bool {
        self.right_to_left
    }
}

/// First page and length of the spread with that page. The cover and wide pages
/// are shown alone.
fn spread_of(index: usize, count: usize, sizes: &HashMap<usize, Size>) -> (usize, usize) {
    let wide = |page| sizes.get(&page).is_some_and(|size: &Size| size.0 > size.1);
    let mut start = 0;
    loop {
        let paired = start > 0 && start + 1 < count && !wide(start) && !wide(start + 1);
        let length = 1 + usize::from(paired);
        if index < start + length || start >= count {
            return (start, length);
        }
        start += length;
    }
}

/// The page to open when moving one spread, if there is one.
fn turn(
    index: usize,
    forward: bool,
    count: usize,
    spread: bool,
    sizes: &HashMap<usize, Size>,
) -> Option<usize> {
    let place = |page| {
        if spread {
            spread_of(page, count, sizes)
        } else {
            (page, 1)
        }
    };
    let (start, length) = place(index);
    if forward {
        Some(start + length).filter(|next| *next < count)
    } else {
        Some(place(start.checked_sub(1)?).0)
    }
}

/// Place of the facing page beside the open one, with the same height.
fn facing_rect(open: D2D_RECT_F, (width, height): Size, on_the_right: bool) -> (D2D_RECT_F, f32) {
    let zoom = (open.bottom - open.top) / height.max(1) as f32;
    let left = if on_the_right {
        open.right
    } else {
        open.left - width as f32 * zoom
    };
    let rect = D2D_RECT_F {
        left,
        right: left + width as f32 * zoom,
        ..open
    };
    (rect, zoom)
}

impl AppState {
    fn comic_source(&self) -> Option<PathBuf> {
        let archive = self.archive_sessions.get(self.active_archive?)?;
        is_comic(archive.source_path()).then(|| archive.source_path().to_path_buf())
    }

    fn reads_spreads(&self) -> bool {
        self.comic.spread && self.comic_source().is_some()
    }

    /// The previous spread stays until the next one is ready.
    pub(super) fn holds_page(&self) -> bool {
        self.comic.facing.is_some() && self.document.is_some() && self.reads_spreads()
    }

    /// Chooses the facing page of the image that has just opened.
    pub(super) fn refresh_spread(&mut self) {
        self.comic.facing = None;
        let (Some(source), Some(cursor), Some(document)) =
            (self.comic_source(), self.archive_cursor, &self.document)
        else {
            self.comic.sizes.clear();
            return;
        };
        let size = document.view_dimensions();
        if self.comic.source != source {
            self.comic.source = source;
            self.comic.sizes.clear();
        }
        self.comic.sizes.insert(cursor, size);
        let Some(archive) = self
            .active_archive
            .and_then(|index| self.archive_sessions.get(index))
        else {
            return;
        };
        for (path, document) in &self.cache {
            if let Some(index) = archive.member_index(path) {
                self.comic.sizes.insert(index, document.view_dimensions());
            }
        }
        if !self.comic.spread {
            return;
        }
        let (start, length) = spread_of(cursor, archive.member_count(), &self.comic.sizes);
        if length < 2 {
            return;
        }
        let index = if cursor == start { start + 1 } else { start };
        let Some(path) = archive.member_path_at(index) else {
            return;
        };
        let archive_member = archive.member_ref(&path);
        let ready = self
            .cache
            .iter()
            .find(|(cached, _)| *cached == path)
            .map(|(_, document)| document.clone());
        self.comic.request += 1;
        self.comic.facing = Some(Facing {
            index,
            size: self.comic.sizes.get(&index).copied().unwrap_or(size),
            on_the_right: (index > cursor) != self.comic.right_to_left,
            document: ready.clone(),
            bitmap: None,
            epoch: 0,
            request: self.comic.request,
            view: None,
        });
        if ready.is_none() {
            let area = self.image_area();
            let work = AuxRequest {
                kind: AuxKind::Facing,
                id: self.comic.request,
                source: AuxSource::File {
                    path,
                    archive_member,
                },
                request: DecodeRequest::preview((
                    (area.right - area.left).max(1) as u32,
                    (area.bottom - area.top).max(1) as u32,
                )),
            };
            let language = self.lang();
            self.aux.submit(work, self.hwnd, language);
        }
    }

    pub(super) fn accept_facing(&mut self, payload: AuxResult) {
        let Some(facing) = self
            .comic
            .facing
            .as_mut()
            .filter(|facing| facing.request == payload.id)
        else {
            return;
        };
        let size = match &payload.result {
            Ok(document) => document.view_dimensions(),
            Err(error) => {
                eprintln!("KGen View could not decode the facing page: {error}");
                // Counts as wide, so the open page stays alone.
                (2, 1)
            }
        };
        self.comic.sizes.insert(facing.index, size);
        if size.0 > size.1 {
            self.refresh_spread();
        } else if let Ok(document) = payload.result {
            facing.size = size;
            facing.document = Some(document);
            facing.bitmap = None;
        }
        self.schedule_view();
        self.update_status(None);
        self.invalidate_image();
    }

    /// Left edge and width of both pages, in pixels of the open one.
    pub(super) fn view_span(&self, (width, height): Size) -> (f32, f32) {
        let width = width as f32;
        match &self.comic.facing {
            Some(facing) if self.compare.is_none() => {
                let other = facing.size.0 as f32 * height as f32 / facing.size.1.max(1) as f32;
                let left = if facing.on_the_right { 0.0 } else { -other };
                (left, width + other)
            }
            _ => (0.0, width),
        }
    }

    /// Asks for the visible part of the facing page at the current zoom.
    pub(super) fn request_facing_view(&mut self) {
        let Some(destination) = self.calculate_view() else {
            return;
        };
        let area = self.image_area();
        let language = self.lang();
        let Some(facing) = &mut self.comic.facing else {
            return;
        };
        let Some(document) = &facing.document else {
            return;
        };
        let size = document.view_dimensions();
        let (rect, zoom) = facing_rect(destination, size, facing.on_the_right);
        if rect.right <= area.left as f32 || rect.left >= area.right as f32 {
            return;
        }
        let view = visible_region(area, rect, zoom, size);
        if facing.view == Some(view) {
            return;
        }
        facing.view = Some(view);
        let mut request = DecodeRequest::preview(view.1);
        request.region = Some(view.0);
        self.comic.request += 1;
        facing.request = self.comic.request;
        let work = AuxRequest {
            kind: AuxKind::Facing,
            id: self.comic.request,
            source: AuxSource::Document(Box::new(document.clone())),
            request,
        };
        self.aux.submit(work, self.hwnd, language);
    }

    pub(super) fn draw_facing(&mut self, target: &ID2D1HwndRenderTarget, open: D2D_RECT_F) {
        if self.compare.is_some() {
            return;
        }
        let epoch = self.target_epoch;
        let Some(facing) = &mut self.comic.facing else {
            return;
        };
        if facing.epoch != epoch {
            facing.epoch = epoch;
            facing.bitmap = None;
        }
        let Some(document) = &facing.document else {
            return;
        };
        if facing.bitmap.is_none() {
            facing.bitmap = gallery::upload(target, document.current_frame());
        }
        if let Some((bitmap, _)) = &facing.bitmap {
            let (rect, zoom) = facing_rect(open, document.view_dimensions(), facing.on_the_right);
            let (l, t, r, b) = document.rendered_region;
            let region = D2D_RECT_F {
                left: rect.left + l as f32 * zoom,
                top: rect.top + t as f32 * zoom,
                right: rect.left + r as f32 * zoom,
                bottom: rect.top + b as f32 * zoom,
            };
            unsafe {
                target.DrawBitmap(
                    bitmap,
                    Some(&region),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
    }

    /// Turns the page. Returns false when the open file is not a comic.
    pub(super) fn turn_page(&mut self, offset: isize) -> bool {
        if self.slideshow || self.comic_source().is_none() {
            return false;
        }
        let (count, spread) = (self.nav_len(), self.reads_spreads());
        let Some(cursor) = self.archive_cursor else {
            return false;
        };
        let forward = offset > 0;
        match turn(cursor, forward, count, spread, &self.comic.sizes)
            .and_then(|page| self.nav_path(page))
        {
            Some(path) => {
                self.prefetch_enabled = true;
                self.navigation_direction = offset.signum();
                self.request_leave(PendingAction::Load(path));
            }
            None => {
                let language = self.lang();
                self.update_status(Some(if forward {
                    language.pick("Es la última página.", "This is the last page.")
                } else {
                    language.pick("Es la primera página.", "This is the first page.")
                }));
            }
        }
        true
    }

    /// The arrows follow the reading direction.
    pub(super) fn navigate_arrow(&mut self, offset: isize) {
        let reversed = self.comic.right_to_left && self.comic_source().is_some();
        self.navigate(if reversed { -offset } else { offset });
    }

    /// The numbers of the pages on screen.
    pub(super) fn spread_label(&self) -> Option<String> {
        let other = self.comic.facing.as_ref()?.index;
        let cursor = self.archive_cursor?;
        Some(format!(
            "{}–{}/{}",
            cursor.min(other) + 1,
            cursor.max(other) + 1,
            self.nav_len()
        ))
    }

    pub(super) fn toggle_spread(&mut self) {
        self.comic.spread = !self.comic.spread;
        Settings::set_comic_spread(self.comic.spread);
        let language = self.lang();
        self.comic_changed(if self.comic.spread {
            language.pick("Doble página en archivos CBZ", "Facing pages in CBZ files")
        } else {
            language.pick("Una página en archivos CBZ", "Single page in CBZ files")
        });
    }

    pub(super) fn toggle_right_to_left(&mut self) {
        self.comic.right_to_left = !self.comic.right_to_left;
        Settings::set_comic_right_to_left(self.comic.right_to_left);
        let language = self.lang();
        self.comic_changed(if self.comic.right_to_left {
            language.pick(
                "Los archivos CBZ se leen de derecha a izquierda",
                "CBZ files are read from right to left",
            )
        } else {
            language.pick(
                "Los archivos CBZ se leen de izquierda a derecha",
                "CBZ files are read from left to right",
            )
        });
    }

    fn comic_changed(&mut self, notice: &str) {
        if self.load_started.is_none() {
            self.refresh_spread();
            self.zoom_mode = ZoomMode::Fit;
            self.view_key = None;
            self.schedule_view();
        }
        self.invalidate();
        self.update_status(Some(notice));
    }

    /// The page where the reader left a comic.
    pub(super) fn last_page(&mut self, path: &Path) -> Option<String> {
        if !is_comic(path) {
            return None;
        }
        let path = path.canonicalize().ok()?;
        self.history.page(&Item::new(&path, None)?)
    }

    pub(super) fn remember_page(&mut self) {
        let page = self
            .active_path
            .as_deref()
            .and_then(|path| self.active_archive_member(path))
            .filter(|(archive, _)| is_comic(archive.source_path()))
            .and_then(|(archive, member)| {
                let path = archive.source_path().canonicalize().ok()?;
                Some((Item::new(&path, None)?, member.to_owned()))
            });
        if let Some((item, member)) = page {
            self.history.set_page(item, member);
        }
    }
}

#[test]
fn covers_and_wide_pages_are_alone() {
    let sizes = HashMap::from([(4, (30, 20)), (1, (20, 30))]);
    let spreads: Vec<_> = (0..9).map(|page| spread_of(page, 9, &sizes)).collect();
    let expected = [
        (0, 1),
        (1, 2),
        (1, 2),
        (3, 1),
        (4, 1),
        (5, 2),
        (5, 2),
        (7, 2),
        (7, 2),
    ];
    assert_eq!(spreads, expected);
    assert_eq!(turn(2, true, 9, true, &sizes), Some(3));
    assert_eq!(turn(5, false, 9, true, &sizes), Some(4));
    assert_eq!(turn(3, false, 9, true, &sizes), Some(1));
    assert_eq!(turn(7, true, 9, true, &sizes), None);
    assert_eq!(turn(0, false, 9, true, &sizes), None);
    assert_eq!(turn(7, true, 9, false, &sizes), Some(8));
}

#[test]
fn facing_pages_share_their_height() {
    let open = D2D_RECT_F {
        left: 100.0,
        top: 0.0,
        right: 200.0,
        bottom: 150.0,
    };
    let (right, zoom) = facing_rect(open, (200, 300), true);
    assert_eq!((right.left, right.right, zoom), (200.0, 300.0, 0.5));
    let (left, _) = facing_rect(open, (200, 300), false);
    assert_eq!((left.left, left.right, left.bottom), (0.0, 100.0, 150.0));
}

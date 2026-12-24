//! The PDF reader: its state, where its controls are and what they do.

mod document;
mod events;
mod find;
mod geometry;
mod input;
mod paint;
mod raster;
mod selection;
mod side;

pub(super) use geometry::PdfZoomMode;

use std::collections::{HashMap, VecDeque};

use super::*;
use crate::{
    pdf::{
        FieldEdit, PageColors, PageDetails, PdfField, PdfOpenInfo, PdfTarget, TextPosition, Wanted,
    },
    platform::menu::MenuEntry,
    ui::{
        layout::PxRect,
        line_edit::EditBox,
        pdf::{Bar, Button, Icons},
    },
};
use find::Find;
use geometry::Geometry;
use input::{Grab, Hit};
use raster::Rasters;
use selection::Selection;
use side::Side;

/// Movement of the page.
pub(super) const TIMER_PDF_SCROLL: usize = 11;
/// Everything that appears or goes away after a while.
pub(super) const TIMER_PDF_CLOCK: usize = 13;
const CLOCK_MS: u32 = 90;
const HINT_DELAY: Duration = Duration::from_millis(450);
const NOTICE_TIME: Duration = Duration::from_millis(2600);
const BAR_TIME: Duration = Duration::from_millis(2200);
const CARET_TIME: u128 = 530;
const MAX_HISTORY: usize = 100;

/// How to go back from an edit.
#[derive(Clone, Debug)]
enum Undo {
    Field {
        page: usize,
        annotation: usize,
        edit: FieldEdit,
    },
    Highlight {
        start: TextPosition,
        end: TextPosition,
        add: bool,
    },
}

/// An edit that the worker has not confirmed yet.
struct PendingEdit {
    pages: std::ops::RangeInclusive<usize>,
    undo: Option<Undo>,
}

/// Which text receives the keyboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Typing {
    #[default]
    Nothing,
    Page,
    Find,
    Field,
}

struct FieldEditor {
    field: PdfField,
    edit: EditBox,
}

/// Smooth movement towards a place.
struct Glide {
    to: (f64, f64),
    /// The page stays marked until the end.
    page: Option<usize>,
    last: Instant,
}

pub(crate) struct PdfView {
    info: PdfOpenInfo,
    generation: u64,
    password_tries: u32,
    geometry: Geometry,
    colors: PageColors,
    rasters: Rasters,
    icons: Option<Icons>,
    details: HashMap<usize, (u32, PageDetails)>,
    revisions: HashMap<usize, u32>,
    failed: HashSet<Wanted>,
    side: Side,
    find: Find,
    selection: Option<Selection>,
    /// Selecting text also highlights it.
    marker: bool,
    typing: Typing,
    page_edit: EditBox,
    field_edit: Option<FieldEditor>,
    /// List field whose menu is open.
    choosing: Option<PdfField>,
    glide: Option<Glide>,
    grab: Option<Grab>,
    hover: Option<Hit>,
    pressed: Option<Hit>,
    focus: Option<Button>,
    pointer: POINT,
    /// Places before and after following a link.
    back: Vec<PdfTarget>,
    forward: Vec<PdfTarget>,
    popup: Option<(Vec<MenuEntry>, RECT)>,
    hint_since: Option<Instant>,
    hint: bool,
    notice: Option<(String, Instant)>,
    bar_since: Option<Instant>,
    caret_since: Instant,
    pending: VecDeque<PendingEdit>,
    undo: Vec<Undo>,
    dirty: bool,
    pub(super) saving: bool,
    error: Option<String>,
}

/// Where everything is in the window.
struct Regions {
    scale: f32,
    toolbar: Bar,
    side: Option<SideRegions>,
    canvas: PxRect,
    find: Option<(Bar, PxRect)>,
    floating: Option<Bar>,
    selection: Option<Bar>,
}

struct SideRegions {
    area: PxRect,
    tabs: Bar,
    body: PxRect,
}

impl PdfView {
    fn loading(path: PathBuf, generation: u64) -> Self {
        let preferences = Settings::pdf_preferences();
        Self {
            info: PdfOpenInfo {
                path,
                file_size: 0,
                pages: Vec::new(),
                bookmarks: Vec::new(),
                metadata: Default::default(),
            },
            generation,
            password_tries: 0,
            geometry: Geometry::new(
                match preferences.zoom {
                    1 => PdfZoomMode::FitPage,
                    2 => PdfZoomMode::Actual,
                    _ => PdfZoomMode::FitWidth,
                },
                preferences.facing,
                preferences.cover,
            ),
            colors: PageColors::ALL
                .get(preferences.colors as usize)
                .copied()
                .unwrap_or_default(),
            rasters: Rasters::default(),
            icons: None,
            details: HashMap::new(),
            revisions: HashMap::new(),
            failed: HashSet::new(),
            side: Side::new(
                match preferences.side {
                    1 => Some(Button::Pages),
                    2 => Some(Button::Outline),
                    4 => Some(Button::Info),
                    _ => None,
                },
                preferences.side_width as f32,
            ),
            find: Find::default(),
            selection: None,
            marker: false,
            typing: Typing::Nothing,
            page_edit: EditBox::default(),
            field_edit: None,
            choosing: None,
            glide: None,
            grab: None,
            hover: None,
            pressed: None,
            focus: None,
            pointer: POINT { x: -1, y: -1 },
            back: Vec::new(),
            forward: Vec::new(),
            popup: None,
            hint_since: None,
            hint: false,
            notice: None,
            bar_since: None,
            caret_since: Instant::now(),
            pending: VecDeque::new(),
            undo: Vec::new(),
            dirty: false,
            saving: false,
            error: None,
        }
    }

    fn ready(&self) -> bool {
        !self.info.pages.is_empty()
    }

    /// There are changes that are not in the file.
    pub(super) fn modified(&self) -> bool {
        self.dirty || !self.pending.is_empty()
    }

    pub(super) fn device_lost(&mut self) {
        self.icons = None;
        self.rasters.device_lost();
    }

    fn revision(&self, page: usize) -> u32 {
        self.revisions.get(&page).copied().unwrap_or(0)
    }

    fn details(&self, page: usize) -> Option<&PageDetails> {
        self.details.get(&page).map(|(_, details)| details)
    }

    fn save_preferences(&self) {
        Settings::set_pdf_preferences(crate::settings::PdfPreferences {
            zoom: match self.geometry.mode() {
                PdfZoomMode::FitPage => 1,
                PdfZoomMode::Actual => 2,
                _ => 0,
            },
            facing: self.geometry.facing(),
            cover: self.geometry.cover(),
            colors: self.colors as u32,
            side: match self.side.tab {
                Some(Button::Pages) => 1,
                Some(Button::Outline) => 2,
                Some(Button::Info) => 4,
                _ => 0,
            },
            side_width: self.side.width.round() as u32,
        });
    }

    fn typed(&mut self) -> Option<&mut EditBox> {
        match self.typing {
            Typing::Nothing => None,
            Typing::Page => Some(&mut self.page_edit),
            Typing::Find => Some(&mut self.find.edit),
            Typing::Field => self.field_edit.as_mut().map(|editor| &mut editor.edit),
        }
    }

    fn caret_visible(&self) -> bool {
        (self.caret_since.elapsed().as_millis() / CARET_TIME).is_multiple_of(2)
    }

    /// Selected area of the last page on screen, for the small bar.
    fn selection_area(&self) -> Option<PxRect> {
        let selection = self.selection?;
        let page = selection
            .head
            .0
            .min(self.info.pages.len().saturating_sub(1));
        if !self.geometry.visible(false).contains(&page) {
            return None;
        }
        self.details(page).and_then(|details| {
            selection
                .boxes(page, &details.chars)
                .iter()
                .filter_map(|rect| self.geometry.place(page, rect))
                .reduce(|a, b| {
                    PxRect::new(
                        a.left.min(b.left),
                        a.top.min(b.top),
                        a.right.max(b.right),
                        a.bottom.max(b.bottom),
                    )
                })
        })
    }
}

impl AppState {
    fn pdf_regions(&mut self) -> Option<Regions> {
        let layout = self.chrome_layout();
        let update = self.update_available.is_some();
        let fullscreen = self.fullscreen;
        let view = self.pdf.as_mut()?;
        let scale = layout.scale;
        let pages = view.info.pages.len();
        let mut canvas = layout.image;
        let side = view.side.tab.filter(|_| pages > 0).map(|_| {
            let room = (canvas.right - canvas.left) * 0.6;
            let width = (view.side.width * scale).min(room).round();
            let area = PxRect::new(canvas.left, canvas.top, canvas.left + width, canvas.bottom);
            canvas.left = area.right;
            let tabs = PxRect::new(
                area.left,
                area.top,
                area.right - scale,
                (area.top + 44.0 * scale).min(area.bottom),
            );
            SideRegions {
                area,
                tabs: Bar::tabs(tabs, scale),
                body: PxRect::new(area.left, tabs.bottom, tabs.right, area.bottom),
            }
        });
        view.geometry.set_viewport(canvas, scale);
        if let Some(side) = &side {
            if view.side.tab == Some(Button::Pages) {
                view.side.arrange(side.body, scale, &view.geometry);
            }
            // The limits change with the window and with the results.
            let height = f64::from(side.body.bottom - side.body.top);
            view.side
                .scroll_to(view.side.scroll(), height, view.find.matches.len(), scale);
        }
        let ready = view.ready();
        let selecting = matches!(view.grab, Some(Grab::Select { .. }));
        Some(Regions {
            scale,
            toolbar: Bar::toolbar(layout.toolbar, scale, pages, update),
            find: (view.find.open && ready)
                .then(|| Bar::find(canvas, scale))
                .flatten(),
            floating: (fullscreen && ready && view.bar_since.is_some())
                .then(|| Bar::floating(canvas, scale, pages))
                .flatten(),
            selection: view
                .selection_area()
                .filter(|_| !selecting && !view.marker)
                .and_then(|area| Bar::selection(canvas, area, scale)),
            side,
            canvas,
        })
    }

    pub(super) fn pdf_is_active(&self) -> bool {
        self.pdf.is_some()
    }

    fn spanish(&self) -> bool {
        self.lang() == Language::Spanish
    }

    /// Runs while something in the view has to change on its own.
    fn pdf_start_clock(&self) {
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_PDF_CLOCK, CLOCK_MS, None);
        }
    }

    pub(super) fn pdf_clock(&mut self) {
        let mut busy = false;
        let mut changed = false;
        if let Some(view) = self.pdf.as_mut() {
            if view
                .notice
                .as_ref()
                .is_some_and(|(_, since)| since.elapsed() > NOTICE_TIME)
            {
                view.notice = None;
                changed = true;
            }
            if let Some(since) = view.hint_since
                && !view.hint
                && since.elapsed() > HINT_DELAY
            {
                view.hint = true;
                changed = true;
            }
            let over_bar = matches!(view.hover, Some(Hit::Button(_)));
            if let Some(since) = view.bar_since
                && since.elapsed() > BAR_TIME
                && !over_bar
                && view.typing != Typing::Page
            {
                view.bar_since = None;
                changed = true;
            }
            let typing = view.typing != Typing::Nothing;
            changed |= typing;
            busy = typing
                || view.notice.is_some()
                || view.bar_since.is_some()
                || (view.hint_since.is_some() && !view.hint);
        }
        if !busy {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PDF_CLOCK);
            }
        }
        if changed {
            self.invalidate();
        }
    }

    /// Short message over the page.
    fn pdf_notice(&mut self, text: impl Into<String>) {
        if let Some(view) = self.pdf.as_mut() {
            view.notice = Some((text.into(), Instant::now()));
            self.pdf_start_clock();
            self.invalidate();
        }
    }

    fn pdf_type(&mut self, typing: Typing) {
        if let Some(view) = self.pdf.as_mut() {
            view.typing = typing;
            view.caret_since = Instant::now();
            view.focus = None;
        }
        self.pdf_start_clock();
        self.invalidate();
    }

    /// Runs an action of any of the bars.
    fn pdf_button(&mut self, button: Button) {
        if !self.pdf.as_ref().is_some_and(PdfView::ready)
            && !matches!(
                button,
                Button::Open
                    | Button::Update
                    | Button::Fullscreen
                    | Button::LeaveFullscreen
                    | Button::Close
            )
        {
            return;
        }
        match button {
            Button::Sidebar => self.pdf_toggle_side(),
            Button::Open => self.open_dialog(),
            Button::Search => self.pdf_search(),
            Button::Previous => self.pdf_navigate_page(-1),
            Button::Next => self.pdf_navigate_page(1),
            Button::Page => self.pdf_edit_page(),
            Button::ZoomOut => self.pdf_zoom(false),
            Button::ZoomIn => self.pdf_zoom(true),
            Button::Zoom => self.pdf_zoom_menu(),
            Button::FitWidth => self.pdf_set_zoom_mode(PdfZoomMode::FitWidth),
            Button::FitPage => self.pdf_set_zoom_mode(PdfZoomMode::FitPage),
            Button::Facing => self.pdf_toggle_facing(),
            Button::Rotate => self.pdf_rotate(1),
            Button::Highlight => self.pdf_highlight(),
            Button::Colors => {
                let next = self.pdf.as_ref().map(|view| view.colors.next());
                self.pdf_set_colors(next.unwrap_or_default());
            }
            Button::Print => self.pdf_print(),
            Button::Save => self.pdf_save(),
            Button::Fullscreen | Button::LeaveFullscreen => self.toggle_fullscreen(),
            Button::More => self.pdf_more_menu(),
            Button::Update => {
                if self.update_available.is_some() {
                    self.begin_update_install();
                } else {
                    self.begin_update_check(true);
                }
            }
            Button::Pages | Button::Outline | Button::Results | Button::Info => {
                self.pdf_show_side(Some(button));
            }
            Button::MatchCase | Button::WholeWords => {
                if let Some(view) = self.pdf.as_mut() {
                    let options = &mut view.find.options;
                    if button == Button::MatchCase {
                        options.match_case = !options.match_case;
                    } else {
                        options.whole_words = !options.whole_words;
                    }
                }
                self.pdf_start_search();
            }
            Button::FindPrevious => self.pdf_find_step(false),
            Button::FindNext => self.pdf_find_step(true),
            // The side panel and the search bar close where they are.
            Button::Close => self.pdf_close_search(),
            Button::Copy => self.pdf_copy_text(),
        }
        self.invalidate();
    }

    // Movement

    fn pdf_glide(&mut self, to: (f64, f64), page: Option<usize>) {
        if let Some(view) = self.pdf.as_mut() {
            view.glide = Some(Glide {
                to,
                page,
                last: Instant::now(),
            });
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_PDF_SCROLL, 8, None);
            }
        }
    }

    /// Moves the document by pixels.
    fn pdf_scroll(&mut self, dx: f64, dy: f64) {
        if self.pdf_regions().is_none() {
            return;
        }
        if let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) {
            let from = view
                .glide
                .as_ref()
                .map_or(view.geometry.scroll(), |glide| glide.to);
            let ((width, height), (view_width, view_height)) = view.geometry.extent();
            let to = (
                (from.0 + dx).clamp(0.0, (width - view_width).max(0.0)),
                (from.1 + dy).clamp(0.0, (height - view_height).max(0.0)),
            );
            self.pdf_glide(to, None);
        }
    }

    pub(super) fn pdf_scroll_tick(&mut self) {
        let selecting = self.pdf_select_beyond();
        let mut done = !selecting;
        if let Some(view) = self.pdf.as_mut()
            && let Some(glide) = view.glide.as_mut()
        {
            let elapsed = glide.last.elapsed().as_secs_f64().min(0.05);
            glide.last = Instant::now();
            let part = 1.0 - (-elapsed * 17.0).exp();
            let from = view.geometry.scroll();
            let (dx, dy) = (glide.to.0 - from.0, glide.to.1 - from.1);
            let page = glide.page;
            let arrived = dx.abs().max(dy.abs()) < 1.5;
            // Positions are whole pixels, so always move at least one.
            let step = |distance: f64| {
                let moved = distance * part;
                if moved.abs() < 1.0 {
                    distance.clamp(-1.0, 1.0)
                } else {
                    moved
                }
            };
            let next = if arrived {
                glide.to
            } else {
                (from.0 + step(dx), from.1 + step(dy))
            };
            view.geometry.scroll_to(next.0, next.1);
            if let Some(page) = page {
                view.geometry.set_current(page);
            }
            if arrived || view.geometry.scroll() == from {
                view.glide = None;
            } else {
                done = false;
            }
        }
        if done {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PDF_SCROLL);
            }
        }
        self.pdf_page_changed();
    }

    /// Follows the page in the side panel and refreshes the window.
    fn pdf_page_changed(&mut self) {
        self.pdf_reveal_side();
        self.update_pdf_status();
    }

    fn pdf_reveal_side(&mut self) {
        let Some(regions) = self.pdf_regions() else {
            return;
        };
        let (Some(view), Some(side)) = (self.pdf.as_mut(), regions.side) else {
            return;
        };
        let page = view.geometry.current();
        let item = match view.side.tab {
            Some(Button::Pages) => Some(page),
            Some(Button::Outline) => view.side.current_row(page, &view.info.bookmarks),
            Some(Button::Results) => view.find.current,
            _ => None,
        };
        // Do not move the list while the reader is looking at it.
        if let Some(item) = item
            && !side.area.contains(view.pointer)
        {
            view.side
                .reveal(item, side.body, view.find.matches.len(), regions.scale);
        }
    }

    /// Goes to a page, smoothly when it is near.
    fn pdf_go(&mut self, page: usize, y: Option<f32>) {
        if self.pdf_regions().is_none() {
            return;
        }
        let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) else {
            return;
        };
        let page = page.min(view.info.pages.len() - 1);
        let to = view.geometry.position(page, y);
        let (_, (_, height)) = view.geometry.extent();
        if (to.1 - view.geometry.scroll().1).abs() < height * 2.5 {
            self.pdf_glide(to, Some(page));
        } else {
            view.glide = None;
            view.geometry.jump(page, y);
        }
        self.pdf_page_changed();
    }

    /// Goes far away and remembers the way back.
    fn pdf_visit(&mut self, target: PdfTarget) {
        if let Some(view) = self.pdf.as_mut() {
            let (page, y) = view.geometry.reading_place();
            view.back.push(PdfTarget { page, y: Some(y) });
            if view.back.len() > MAX_HISTORY {
                view.back.remove(0);
            }
            view.forward.clear();
        }
        self.pdf_go(target.page, target.y);
    }

    pub(super) fn pdf_history(&mut self, forward: bool) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        let (page, y) = view.geometry.reading_place();
        let here = PdfTarget { page, y: Some(y) };
        let (from, to) = if forward {
            (&mut view.forward, &mut view.back)
        } else {
            (&mut view.back, &mut view.forward)
        };
        if let Some(target) = from.pop() {
            to.push(here);
            self.pdf_go(target.page, target.y);
        }
    }

    pub(super) fn pdf_navigate_page(&mut self, direction: isize) {
        if let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) {
            let page = view.geometry.neighbor(direction > 0);
            self.pdf_go(page, None);
        }
    }

    fn pdf_go_to_end(&mut self, last: bool) {
        if let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) {
            let page = if last { view.info.pages.len() - 1 } else { 0 };
            self.pdf_visit(PdfTarget { page, y: None });
        }
    }

    /// Page or screen forwards, as fits the zoom.
    fn pdf_turn(&mut self, direction: isize) {
        let Some(view) = self.pdf.as_ref() else {
            return;
        };
        if view.geometry.mode() == PdfZoomMode::FitPage {
            self.pdf_navigate_page(direction);
        } else {
            let (_, (_, height)) = view.geometry.extent();
            self.pdf_scroll(0.0, height * 0.88 * direction as f64);
        }
    }

    // Zoom and arrangement

    /// Changes the arrangement of the pages and refreshes everything that depends on it.
    fn pdf_arrange(&mut self, change: impl FnOnce(&mut Geometry)) {
        self.pdf_commit_field();
        if self.pdf_regions().is_none() {
            return;
        }
        if let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) {
            view.glide = None;
            change(&mut view.geometry);
            view.save_preferences();
            self.pdf_page_changed();
        }
    }

    pub(super) fn pdf_zoom(&mut self, closer: bool) {
        self.pdf_arrange(|geometry| geometry.set_zoom(geometry.zoom_step(closer), None));
    }

    fn pdf_zoom_at(&mut self, factor: f32, point: POINT) {
        self.pdf_arrange(|geometry| {
            geometry.set_zoom(
                geometry.zoom() * factor,
                Some((point.x as f32, point.y as f32)),
            );
        });
    }

    pub(super) fn pdf_set_zoom(&mut self, percent: u32) {
        self.pdf_arrange(|geometry| geometry.set_zoom(percent as f32 / 100.0, None));
    }

    pub(super) fn pdf_set_zoom_mode(&mut self, mode: PdfZoomMode) {
        self.pdf_arrange(|geometry| geometry.set_mode(mode));
    }

    pub(super) fn pdf_rotate(&mut self, quarters: i32) {
        self.pdf_arrange(|geometry| geometry.rotate(quarters));
    }

    pub(super) fn pdf_set_facing(&mut self, facing: bool, cover: bool) {
        self.pdf_arrange(|geometry| geometry.set_facing(facing, cover));
    }

    pub(super) fn pdf_toggle_facing(&mut self) {
        if let Some(view) = self.pdf.as_ref() {
            let (facing, cover) = (view.geometry.facing(), view.geometry.cover());
            self.pdf_set_facing(!facing, cover);
        }
    }

    pub(super) fn pdf_toggle_cover(&mut self) {
        if let Some(view) = self.pdf.as_ref() {
            let cover = !(view.geometry.facing() && view.geometry.cover());
            self.pdf_set_facing(true, cover);
        }
    }

    pub(super) fn pdf_set_colors(&mut self, colors: PageColors) {
        let spanish = self.spanish();
        if let Some(view) = self.pdf.as_mut() {
            view.colors = colors;
            view.save_preferences();
        }
        self.pdf_notice(match (colors, spanish) {
            (PageColors::Original, true) => "Colores originales",
            (PageColors::Original, false) => "Original colors",
            (PageColors::Sepia, _) => "Sepia",
            (PageColors::Night, true) => "Modo noche",
            (PageColors::Night, false) => "Night mode",
        });
    }

    pub(super) fn pdf_resize(&mut self) {
        if self.pdf_regions().is_some() {
            if let Some(view) = self.pdf.as_mut() {
                view.glide = None;
            }
            self.update_pdf_status();
        }
    }

    // Side panel

    pub(super) fn pdf_show_side(&mut self, tab: Option<Button>) {
        if let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) {
            view.side.tab = tab;
            view.glide = None;
            if let Some(tab) = tab.filter(|tab| *tab != Button::Results) {
                view.side.last = tab;
            }
            view.save_preferences();
            self.pdf_page_changed();
        }
    }

    fn pdf_toggle_side(&mut self) {
        if let Some(view) = self.pdf.as_ref() {
            let tab = view.side.tab.is_none().then_some(view.side.last);
            self.pdf_show_side(tab);
        }
    }

    /// Opens a tab, or closes the panel when it is already there.
    pub(super) fn pdf_toggle_tab(&mut self, tab: Button) {
        let open = self
            .pdf
            .as_ref()
            .is_some_and(|view| view.side.tab == Some(tab));
        self.pdf_show_side((!open).then_some(tab));
    }

    // Search

    pub(super) fn pdf_search(&mut self) {
        let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) else {
            return;
        };
        view.find.open = true;
        let selected = view.selection.and_then(|selection| {
            let (start, end) = selection.ordered();
            let details = view.details(start.0).filter(|_| start.0 == end.0)?;
            let text = selection::page_text(&details.chars, start.1..=end.1);
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            (!text.is_empty() && text.chars().count() <= 120).then_some(text)
        });
        if let Some(text) = selected {
            view.find.edit = EditBox::new(&text, false);
            view.selection = None;
            self.pdf_start_search();
        } else {
            view.find.edit.line.select_all();
        }
        self.pdf_type(Typing::Find);
    }

    fn pdf_start_search(&mut self) {
        if let Some(view) = self.pdf.as_mut() {
            let id = view.find.restart();
            let query = view.find.edit.line.text().trim().to_owned();
            if query.is_empty() {
                self.pdf_service.cancel_search(view.generation);
            } else {
                self.pdf_service.search(
                    view.generation,
                    id,
                    query,
                    view.find.options,
                    view.geometry.current(),
                );
            }
        }
        self.invalidate();
    }

    fn pdf_close_search(&mut self) {
        if let Some(view) = self.pdf.as_mut()
            && std::mem::take(&mut view.find.open)
        {
            view.find.restart();
            self.pdf_service.cancel_search(view.generation);
            if view.typing == Typing::Find {
                view.typing = Typing::Nothing;
            }
            if view.side.tab == Some(Button::Results) {
                view.side.tab = Some(view.side.last);
            }
            self.invalidate();
        }
    }

    fn pdf_find_step(&mut self, forward: bool) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        if !view.find.open {
            return self.pdf_search();
        }
        if view.find.step(forward).is_some() {
            self.pdf_show_match();
        }
    }

    fn pdf_choose_match(&mut self, index: usize) {
        if let Some(view) = self.pdf.as_mut()
            && index < view.find.matches.len()
        {
            view.find.current = Some(index);
            self.pdf_show_match();
        }
    }

    /// Moves to the current result unless it is already in sight.
    fn pdf_show_match(&mut self) {
        let Some(regions) = self.pdf_regions() else {
            return;
        };
        let Some(view) = self.pdf.as_ref() else {
            return;
        };
        let Some(found) = view
            .find
            .current
            .and_then(|current| view.find.matches.get(current))
        else {
            return;
        };
        let page = found.page;
        let Some(rect) = found.rects.first().copied() else {
            self.pdf_go(page, None);
            return;
        };
        let canvas = regions.canvas;
        let margin = 60.0 * regions.scale;
        let visible = view.glide.is_none()
            && view.geometry.visible(false).contains(&page)
            && view.geometry.place(page, &rect).is_some_and(|place| {
                place.top >= canvas.top + margin
                    && place.bottom <= canvas.bottom - margin
                    && place.left >= canvas.left
                    && place.right <= canvas.right
            });
        if visible {
            self.pdf_reveal_side();
            self.invalidate();
        } else {
            // Leave a third of the window over the result.
            let above = (canvas.bottom - canvas.top) / 3.0 / view.geometry.scale(page);
            self.pdf_go(page, Some((rect.top - above).max(0.0)));
            self.pdf_center_across(page, &rect);
        }
    }

    /// Brings a wide page to the column of the result.
    fn pdf_center_across(&mut self, page: usize, rect: &crate::pdf::PageRect) {
        if let Some(view) = self.pdf.as_mut()
            && let Some(place) = view.geometry.place(page, rect)
        {
            let canvas = view.geometry.viewport();
            if place.left >= canvas.left && place.right <= canvas.right {
                return;
            }
            let shift = f64::from((place.left + place.right - canvas.left - canvas.right) / 2.0);
            let scroll = view.geometry.scroll();
            if let Some(glide) = view.glide.as_mut() {
                glide.to.0 = scroll.0 + shift;
            } else {
                view.geometry.scroll_to(scroll.0 + shift, scroll.1);
            }
        }
    }

    // Page number

    pub(super) fn pdf_edit_page(&mut self) {
        let Some(regions) = self.pdf_regions() else {
            return;
        };
        let bar = regions.floating.as_ref().unwrap_or(&regions.toolbar);
        let visible = bar.rect(Button::Page).is_some();
        if let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) {
            if visible {
                let page = view.geometry.current() + 1;
                view.page_edit = EditBox::new(&page.to_string(), false);
                self.pdf_type(Typing::Page);
            } else if self.fullscreen {
                // Show the bar first.
                view.bar_since = Some(Instant::now());
                view.page_edit = EditBox::new(&(view.geometry.current() + 1).to_string(), false);
                self.pdf_type(Typing::Page);
            }
        }
    }

    fn pdf_accept_page(&mut self) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        view.typing = Typing::Nothing;
        let count = view.info.pages.len();
        let page = view.page_edit.line.text().trim().parse::<usize>();
        match page {
            Ok(page) if (1..=count).contains(&page) => self.pdf_visit(PdfTarget {
                page: page - 1,
                y: None,
            }),
            _ => {
                let text = if self.spanish() {
                    format!("Escribe un número del 1 al {count}")
                } else {
                    format!("Enter a number from 1 to {count}")
                };
                self.pdf_notice(text);
            }
        }
        self.invalidate();
    }

    // Menus

    /// Opens a menu under a control or next to the mouse.
    fn pdf_popup(&mut self, entries: Vec<MenuEntry>, area: PxRect) {
        let mut corners = [
            POINT {
                x: area.left.round() as i32,
                y: area.top.round() as i32,
            },
            POINT {
                x: area.right.round() as i32,
                y: area.bottom.round() as i32,
            },
        ];
        for corner in &mut corners {
            unsafe {
                let _ = ClientToScreen(self.hwnd, corner);
            }
        }
        if let Some(view) = self.pdf.as_mut() {
            view.hint_since = None;
            view.hint = false;
            view.popup = Some((
                entries,
                RECT {
                    left: corners[0].x,
                    top: corners[0].y,
                    right: corners[1].x,
                    bottom: corners[1].y,
                },
            ));
            let _ = unsafe {
                PostMessageW(
                    Some(self.hwnd),
                    WM_OPEN_APPLICATION_MENU,
                    WPARAM(PDF_MENU),
                    LPARAM(0),
                )
            };
        }
    }

    pub(super) fn take_pdf_popup(&mut self) -> Option<(Vec<MenuEntry>, RECT)> {
        self.pdf.as_mut()?.popup.take()
    }

    /// Place of a button in the bar that shows it now.
    fn pdf_button_area(&mut self, button: Button) -> Option<PxRect> {
        let regions = self.pdf_regions()?;
        regions
            .floating
            .as_ref()
            .and_then(|bar| bar.rect(button))
            .or_else(|| regions.toolbar.rect(button))
    }

    fn pdf_zoom_menu(&mut self) {
        let Some(area) = self.pdf_button_area(Button::Zoom) else {
            return;
        };
        let spanish = self.spanish();
        let Some(view) = self.pdf.as_ref() else {
            return;
        };
        let mode = view.geometry.mode();
        let zoom = (view.geometry.zoom() * 100.0).round() as u32;
        let mut entries: Vec<_> = cmd::PDF_ZOOMS
            .iter()
            .enumerate()
            .map(|(index, percent)| {
                MenuEntry::item(cmd::PDF_ZOOM_FIRST + index, format!("{percent} %"))
                    .checked(*percent == zoom)
            })
            .collect();
        entries.push(MenuEntry::Separator);
        let pick = |a: &'static str, b: &'static str| if spanish { a } else { b };
        entries.push(
            MenuEntry::item(
                cmd::FIT_WIDTH,
                pick("Ajustar al ancho\tW", "Fit to width\tW"),
            )
            .checked(mode == PdfZoomMode::FitWidth),
        );
        entries.push(
            MenuEntry::item(cmd::FIT, pick("Ajustar a la página\tF", "Fit the page\tF"))
                .checked(mode == PdfZoomMode::FitPage),
        );
        entries.push(
            MenuEntry::item(cmd::ACTUAL, pick("Tamaño real\t1", "Actual size\t1"))
                .checked(mode == PdfZoomMode::Actual),
        );
        self.pdf_popup(entries, area);
    }

    fn pdf_more_menu(&mut self) {
        let Some(area) = self.pdf_button_area(Button::More) else {
            return;
        };
        let spanish = self.spanish();
        let Some(view) = self.pdf.as_ref() else {
            return;
        };
        let pick = |a: &'static str, b: &'static str| if spanish { a } else { b };
        let (facing, cover) = (view.geometry.facing(), view.geometry.cover());
        let mut entries = vec![
            MenuEntry::item(cmd::OPEN, pick("Abrir...\tCtrl+O", "Open...\tCtrl+O")),
            MenuEntry::item(
                cmd::SAVE_AS,
                pick("Guardar como...\tCtrl+Mayús+S", "Save as...\tCtrl+Shift+S"),
            ),
            MenuEntry::item(
                cmd::PDF_PRINT,
                pick("Imprimir...\tCtrl+P", "Print...\tCtrl+P"),
            ),
            MenuEntry::Separator,
            MenuEntry::item(
                cmd::PDF_COPY_IMAGE,
                pick("Copiar la página como imagen", "Copy the page as an image"),
            ),
            MenuEntry::item(
                cmd::PDF_SAVE_IMAGE,
                pick(
                    "Guardar la página como imagen...",
                    "Save the page as an image...",
                ),
            ),
            MenuEntry::item(
                cmd::PDF_EXTRACT,
                pick("Extraer páginas...", "Extract pages..."),
            ),
            MenuEntry::Separator,
        ];
        if !view.back.is_empty() {
            entries.push(MenuEntry::item(
                cmd::PDF_BACK,
                pick("Volver\tAlt+←", "Back\tAlt+←"),
            ));
        }
        if !view.forward.is_empty() {
            entries.push(MenuEntry::item(
                cmd::PDF_FORWARD,
                pick("Avanzar\tAlt+→", "Forward\tAlt+→"),
            ));
        }
        entries.extend([
            MenuEntry::item(
                cmd::PDF_DOUBLE_PAGE,
                pick("Doble página\tD", "Facing pages\tD"),
            )
            .checked(facing),
            MenuEntry::item(
                cmd::PDF_COVER,
                pick("Doble página con portada", "Facing pages with a cover"),
            )
            .checked(facing && cover),
            MenuEntry::item(
                cmd::PDF_ROTATE_RIGHT,
                pick("Girar a la derecha\tR", "Rotate right\tR"),
            ),
            MenuEntry::item(
                cmd::PDF_ROTATE_LEFT,
                pick("Girar a la izquierda\tMayús+R", "Rotate left\tShift+R"),
            ),
            MenuEntry::Group(
                pick("Color de la página", "Page color").to_owned(),
                [
                    (PageColors::Original, pick("Original", "Original")),
                    (PageColors::Sepia, "Sepia"),
                    (PageColors::Night, pick("Noche", "Night")),
                ]
                .into_iter()
                .map(|(colors, name)| {
                    MenuEntry::item(cmd::PDF_COLORS_FIRST + colors as usize, name)
                        .checked(view.colors == colors)
                })
                .collect(),
            ),
            MenuEntry::Separator,
            MenuEntry::item(
                cmd::FULLSCREEN,
                pick("Pantalla completa\tF11", "Full screen\tF11"),
            ),
            MenuEntry::item(cmd::INFO, pick("Información\tI", "Information\tI")),
        ]);
        self.pdf_popup(entries, area);
    }

    pub(super) fn update_pdf_status(&mut self) {
        let spanish = self.spanish();
        let regions = self.pdf_regions();
        let Some(view) = self.pdf.as_ref() else {
            self.update_status(None);
            return;
        };
        if !view.ready() || regions.is_none() {
            self.update_status(Some(if spanish {
                "Abriendo PDF…"
            } else {
                "Opening PDF…"
            }));
            return;
        }
        let page = view.geometry.current();
        let total = view.info.pages.len();
        let size = view.info.pages[page];
        self.status_model = StatusModel {
            primary: format!(
                "PDF · {total} {}",
                match (total, spanish) {
                    (1, true) => "página",
                    (_, true) => "páginas",
                    (1, false) => "page",
                    _ => "pages",
                }
            ),
            position: Some(format!("{} / {total}", page + 1)),
            zoom: Some(format!("{:.0} %", view.geometry.zoom() * 100.0)),
            size: Some(crate::platform::text::format_bytes_decimal(
                view.info.file_size,
            )),
            date: Some(paper_size(size.width, size.height)),
            message: view.error.clone().or_else(|| {
                view.modified().then(|| {
                    if spanish {
                        "Cambios sin guardar"
                    } else {
                        "Unsaved changes"
                    }
                    .to_owned()
                })
            }),
        };
        self.invalidate();
    }
}

/// Millimetres of a page measured in points.
fn paper_size(width: f32, height: f32) -> String {
    let side = |points: f32| (points * 25.4 / 72.0).round();
    format!("{} × {} mm", side(width), side(height))
}

#[test]
fn paper_sizes_are_in_millimetres() {
    assert_eq!(paper_size(595.276, 841.89), "210 × 297 mm");
    assert_eq!(paper_size(792.0, 612.0), "279 × 216 mm");
}

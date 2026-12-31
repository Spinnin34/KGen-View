//! The PDF reader: its state, where its controls are and what they do.

mod assistant;
mod document;
mod events;
mod find;
mod geometry;
mod input;
mod motion;
mod paint;
mod raster;
mod selection;
mod side;

pub(super) use geometry::PdfZoomMode;

use std::collections::{HashMap, VecDeque};

use super::*;
use crate::{
    pdf::{
        FieldEdit, MARK_COLORS, MarkStyle, PageColors, PageDetails, PdfField, PdfOpenInfo,
        PdfTarget, TextPosition, Wanted,
    },
    platform::menu::MenuEntry,
    ui::{
        layout::PxRect,
        line_edit::EditBox,
        pdf::{Bar, Button, Icons, MARKERS, STYLES},
    },
};
use find::Find;
use geometry::Geometry;
use input::{Grab, Hit};
use motion::{Motion, Spring};
use raster::Rasters;
use selection::Selection;
use side::Side;

/// Selection that goes past the edge.
pub(super) const TIMER_PDF_SCROLL: usize = 11;
/// Everything that appears or goes away after a while.
pub(super) const TIMER_PDF_CLOCK: usize = 13;
const CLOCK_MS: u32 = 90;
const HINT_DELAY: Duration = Duration::from_millis(450);
const NOTICE_TIME: Duration = Duration::from_millis(2600);
const NOTICE_FADE: Duration = Duration::from_millis(180);
const BAR_TIME: Duration = Duration::from_millis(2200);
const CARET_TIME: u128 = 530;
const MAX_HISTORY: usize = 100;
/// Saved by the versions that also had a sepia mode.
const NIGHT_PREFERENCE: u32 = 2;

/// How to go back from an edit.
#[derive(Clone, Debug)]
enum Undo {
    Field {
        page: usize,
        annotation: usize,
        edit: FieldEdit,
    },
    Mark {
        start: TextPosition,
        end: TextPosition,
        /// Without a style, marks of any kind go away.
        style: Option<MarkStyle>,
        /// Without a color, the mark goes away.
        color: Option<usize>,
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
    Find,
    Field,
}

struct FieldEditor {
    field: PdfField,
    edit: EditBox,
}

/// Smooth movement towards a place.
struct Glide {
    x: Spring,
    y: Spring,
    /// The page stays marked until the end.
    page: Option<usize>,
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
    /// Selecting text also marks it.
    marker: bool,
    /// What the marker does, and its color.
    mark_style: MarkStyle,
    mark_color: usize,
    /// The last mark, until the image of the page has it.
    marking: Option<(Selection, MarkStyle, usize)>,
    typing: Typing,
    field_edit: Option<FieldEditor>,
    /// List field whose menu is open.
    choosing: Option<PdfField>,
    glide: Option<Glide>,
    motion: Motion,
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
    caret_shown: bool,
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
    marker: Option<Bar>,
}

struct SideRegions {
    area: PxRect,
    tabs: Bar,
    body: PxRect,
}

impl SideRegions {
    /// The panel at the left of the window. `width` is in DIP.
    fn new(window: PxRect, width: f32, scale: f32) -> Self {
        let room = (window.right - window.left) * 0.6;
        let right = window.left + (width * scale).min(room).round();
        let area = PxRect::new(window.left, window.top, right, window.bottom);
        let tabs = PxRect::new(
            area.left,
            area.top,
            area.right - scale,
            (area.top + 44.0 * scale).min(area.bottom),
        );
        Self {
            area,
            tabs: Bar::tabs(tabs, scale),
            body: PxRect::new(area.left, tabs.bottom, tabs.right, area.bottom),
        }
    }

    fn moved(&self, dx: f32) -> Self {
        Self {
            area: self.area.moved(dx, 0.0),
            tabs: self.tabs.moved(dx, 0.0),
            body: self.body.moved(dx, 0.0),
        }
    }
}

impl PdfView {
    fn loading(path: PathBuf, generation: u64) -> Self {
        let preferences = Settings::pdf_preferences();
        let animations = crate::ui::screenshot::animations_enabled();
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
            colors: if preferences.colors == NIGHT_PREFERENCE {
                PageColors::Night
            } else {
                PageColors::Original
            },
            rasters: Rasters::new(animations),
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
            mark_style: MarkStyle::ALL
                .get(preferences.mark_style as usize)
                .copied()
                .unwrap_or_default(),
            mark_color: (preferences.marker as usize).min(MARK_COLORS.len() - 1),
            marking: None,
            typing: Typing::Nothing,
            field_edit: None,
            choosing: None,
            glide: None,
            motion: Motion::new(animations),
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
            caret_shown: false,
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
            colors: match self.colors {
                PageColors::Original => 0,
                PageColors::Night => NIGHT_PREFERENCE,
            },
            marker: self.mark_color as u32,
            mark_style: self.mark_style as u32,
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
        let ready = view.ready();
        let mut canvas = layout.image;
        let side = SideRegions::new(canvas, view.side.width, scale);
        view.side.arrange(side.body, scale, &view.geometry);
        let side = view.side.tab.filter(|_| ready).map(|_| {
            canvas.left = side.area.right;
            side
        });
        view.geometry.set_viewport(canvas, scale);
        if let Some(side) = &side {
            // The limits change with the window and with the results.
            let height = f64::from(side.body.bottom - side.body.top);
            view.side.limit(height, view.find.matches.len(), scale);
        }
        let selecting = matches!(view.grab, Some(Grab::Select { .. }));
        let find = (view.find.open && ready)
            .then(|| Bar::find(canvas, scale))
            .flatten();
        let below = find.as_ref().map(|(bar, _)| bar.area);
        let marked = !selecting && view.selected_marks().next().is_some();
        Some(Regions {
            scale,
            toolbar: Bar::toolbar(layout.toolbar, scale, update),
            marker: (view.marker && ready)
                .then(|| Bar::marker(canvas, scale, below))
                .flatten(),
            find,
            floating: (fullscreen && ready && view.bar_since.is_some())
                .then(|| Bar::floating(canvas, scale))
                .flatten(),
            selection: view
                .selection_area()
                .filter(|_| !selecting)
                .and_then(|area| Bar::selection(canvas, area, scale, marked)),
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
            {
                view.bar_since = None;
                changed = true;
            }
            let typing = view.typing != Typing::Nothing;
            let caret = typing && view.caret_visible();
            changed |= caret != std::mem::replace(&mut view.caret_shown, caret);
            // The message goes away little by little.
            changed |= view
                .notice
                .as_ref()
                .is_some_and(|(_, since)| since.elapsed() + NOTICE_FADE * 2 > NOTICE_TIME);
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
            Button::FitWidth => self.pdf_set_zoom_mode(PdfZoomMode::FitWidth),
            Button::FitPage => self.pdf_set_zoom_mode(PdfZoomMode::FitPage),
            Button::Facing => self.pdf_toggle_facing(),
            Button::Rotate => self.pdf_rotate(1),
            Button::Highlight => self.pdf_marker(),
            Button::Erase => self.pdf_unmark(),
            Button::Marker | Button::Underline | Button::Strike | Button::TextColor => {
                if let Some(style) = STYLES.iter().position(|style| *style == button) {
                    self.pdf_choose_style(MarkStyle::ALL[style]);
                }
            }
            Button::Yellow
            | Button::Green
            | Button::Blue
            | Button::Pink
            | Button::Red
            | Button::Purple => {
                if let Some(color) = MARKERS.iter().position(|marker| *marker == button) {
                    self.pdf_choose_marker(color);
                }
            }
            Button::Colors | Button::Day => self.pdf_toggle_night(),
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
            Button::FindPrevious => self.pdf_find_step(false),
            Button::FindNext => self.pdf_find_step(true),
            // The side panel and the search bar close where they are.
            Button::Close => self.pdf_close_search(),
            Button::Copy => self.pdf_copy_text(),
            // Only a drawing.
            Button::Arrow => {}
        }
        self.invalidate();
    }

    // Movement

    fn pdf_glide(&mut self, to: (f64, f64), page: Option<usize>) {
        if let Some(view) = self.pdf.as_mut() {
            if let Some(glide) = &mut view.glide {
                // Keep the speed.
                (glide.x.to, glide.y.to, glide.page) = (to.0, to.1, page);
            } else {
                let from = view.geometry.scroll();
                view.glide = Some(Glide {
                    x: Spring::new(from.0, to.0),
                    y: Spring::new(from.1, to.1),
                    page,
                });
            }
            self.invalidate();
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
                .map_or(view.geometry.scroll(), |glide| (glide.x.to, glide.y.to));
            let ((width, height), (view_width, view_height)) = view.geometry.extent();
            let to = (
                (from.0 + dx).clamp(0.0, (width - view_width).max(0.0)),
                (from.1 + dy).clamp(0.0, (height - view_height).max(0.0)),
            );
            self.pdf_glide(to, None);
        }
    }

    /// Continues the selection past the edge of the window.
    pub(super) fn pdf_scroll_tick(&mut self) {
        if self.pdf_select_beyond() {
            self.pdf_page_changed();
        } else {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_PDF_SCROLL);
            }
        }
    }

    /// Starts a frame: everything that moves takes its next place.
    fn pdf_next_frame(&mut self) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        let seconds = view.motion.begin_frame();
        let mut moving = view.geometry.morphing() | view.side.step(seconds);
        let mut scrolled = false;
        if let Some(glide) = view.glide.as_mut() {
            let going = glide.x.step(seconds) | glide.y.step(seconds);
            view.geometry.scroll_to(glide.x.at, glide.y.at);
            if let Some(page) = glide.page {
                view.geometry.set_current(page);
            }
            if !going {
                view.glide = None;
            }
            moving |= going;
            scrolled = true;
        }
        view.motion.moving = moving;
        if scrolled {
            self.pdf_page_changed();
        }
    }

    /// The reader needs another frame.
    pub(super) fn pdf_is_moving(&self) -> bool {
        self.pdf.as_ref().is_some_and(|view| view.motion.moving)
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
        let distance = to.1 - view.geometry.scroll().1;
        if distance.abs() > height * 2.5 {
            // From far away only the arrival can be seen.
            view.glide = None;
            view.geometry
                .scroll_to(to.0, to.1 - distance.signum() * height * 0.6);
        }
        self.pdf_glide(to, Some(page));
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
            let before = view.motion.enabled.then(|| view.geometry.clone());
            let zoom = view.geometry.zoom();
            change(&mut view.geometry);
            if let Some(before) = before {
                view.geometry.morph(&before);
            }
            view.save_preferences();
            let now = view.geometry.zoom();
            self.pdf_page_changed();
            // The status bar shows it the rest of the time.
            if self.fullscreen && (now - zoom).abs() > 0.004 {
                self.pdf_notice(format!("{:.0} %", now * 100.0));
            }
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

    pub(super) fn pdf_toggle_night(&mut self) {
        if let Some(view) = self.pdf.as_mut() {
            view.colors = match view.colors {
                PageColors::Original => PageColors::Night,
                PageColors::Night => PageColors::Original,
            };
            view.save_preferences();
            self.invalidate();
        }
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
            let before = view.motion.enabled.then(|| view.geometry.clone());
            view.side.set_tab(tab);
            view.glide = None;
            if let Some(tab) = tab.filter(|tab| *tab != Button::Results) {
                view.side.last = tab;
            }
            view.save_preferences();
            // The pages make room for the panel.
            self.pdf_regions();
            if let (Some(before), Some(view)) = (before, self.pdf.as_mut()) {
                view.geometry.morph(&before);
            }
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
                self.pdf_service
                    .search(view.generation, id, query, view.geometry.current());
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
                view.side.set_tab(Some(view.side.last));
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
                glide.x.to = scroll.0 + shift;
            } else {
                view.geometry.scroll_to(scroll.0 + shift, scroll.1);
            }
        }
    }

    /// Asks for the number of a page.
    pub(super) fn pdf_ask_page(&mut self) {
        let spanish = self.spanish();
        let Some(view) = self.pdf.as_ref().filter(|view| view.ready()) else {
            return;
        };
        let count = view.info.pages.len();
        let current = (view.geometry.current() + 1).to_string();
        let title = if spanish {
            format!("Ir a la página (1-{count})")
        } else {
            format!("Go to page (1-{count})")
        };
        let Some(answer) = crate::platform::text_prompt::prompt(self.hwnd, &title, &current) else {
            return;
        };
        match answer.trim().parse::<usize>() {
            Ok(page) if (1..=count).contains(&page) => self.pdf_visit(PdfTarget {
                page: page - 1,
                y: None,
            }),
            _ => self.pdf_notice(if spanish {
                format!("Escribe un número del 1 al {count}")
            } else {
                format!("Enter a number from 1 to {count}")
            }),
        }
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
            MenuEntry::item(cmd::PDF_NIGHT, pick("Modo noche\tN", "Night mode\tN"))
                .checked(view.colors == PageColors::Night),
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

//! Mouse and keyboard of the PDF reader.

use super::*;
use crate::{
    pdf::{LinkTarget, PdfFieldKind},
    ui::line_edit::EditKey,
};
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{VK_DOWN, VK_F3, VK_RETURN, VK_TAB, VK_UP},
    WindowsAndMessaging::{GetCursorPos, IDC_HAND, IDC_IBEAM, IDC_SIZEALL, IDC_SIZEWE, SetCursor},
};

/// What is under the mouse.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Hit {
    Button(Button),
    /// Empty part of a bar.
    Bar,
    CloseSide,
    FindText,
    FieldText,
    SideItem(usize),
    /// Arrow of a bookmark.
    Fold(usize),
    SideEdge,
    SideScroll,
    SideBlank,
    ScrollY,
    ScrollX,
    Field(usize, usize),
    Link(usize, usize),
    Text(TextPosition),
    Canvas,
}

/// What the pressed mouse button is moving.
#[derive(Clone, Debug)]
pub(super) enum Grab {
    /// `word` is the first word of a double click.
    Select {
        word: Option<(TextPosition, TextPosition)>,
    },
    Pan {
        from: POINT,
        scroll: (f64, f64),
        moved: bool,
    },
    /// Distance from the start of the bar to the mouse.
    ScrollY(f32),
    ScrollX(f32),
    SideScroll(f32),
    SideEdge,
    Edit,
    Press(POINT),
}

/// Bar over the content, as long as the visible part. `None` when everything fits.
pub(super) fn scrollbar(
    track: (f32, f32),
    content: f64,
    view: f64,
    position: f64,
    scale: f32,
) -> Option<(f32, f32)> {
    let length = track.1 - track.0;
    if content <= view + 1.0 || length < 40.0 * scale {
        return None;
    }
    let bar = ((view / content) as f32 * length).max(32.0 * scale);
    let start = track.0 + (position / (content - view)) as f32 * (length - bar);
    Some((start, start + bar))
}

/// Position of the content when the bar starts at `start`.
fn scrollbar_position(track: (f32, f32), bar: f32, start: f32, content: f64, view: f64) -> f64 {
    let room = (track.1 - track.0 - bar).max(1.0);
    f64::from(((start - track.0) / room).clamp(0.0, 1.0)) * (content - view)
}

const BAR_WIDTH: f32 = 14.0;

impl Regions {
    pub(super) fn track_y(&self) -> PxRect {
        let canvas = self.canvas;
        PxRect::new(
            canvas.right - BAR_WIDTH * self.scale,
            canvas.top + 2.0 * self.scale,
            canvas.right,
            canvas.bottom - 2.0 * self.scale,
        )
    }

    pub(super) fn track_x(&self) -> PxRect {
        let canvas = self.canvas;
        PxRect::new(
            canvas.left + 2.0 * self.scale,
            canvas.bottom - BAR_WIDTH * self.scale,
            canvas.right - BAR_WIDTH * self.scale,
            canvas.bottom,
        )
    }
}

impl SideRegions {
    pub(super) fn track(&self, scale: f32) -> PxRect {
        PxRect::new(
            self.body.right - 12.0 * scale,
            self.body.top + 2.0 * scale,
            self.body.right,
            self.body.bottom - 2.0 * scale,
        )
    }
}

impl PdfView {
    fn side_bar(&self, side: &SideRegions, scale: f32) -> Option<(f32, f32)> {
        let track = side.track(scale);
        scrollbar(
            (track.top, track.bottom),
            self.side.extent(self.find.matches.len(), scale),
            f64::from(side.body.bottom - side.body.top),
            self.side.scroll(),
            scale,
        )
    }

    pub(super) fn hit(&self, regions: &Regions, point: POINT) -> Option<Hit> {
        let (x, y) = (point.x as f32, point.y as f32);
        let bar = |bar: &Bar| {
            bar.area
                .contains(point)
                .then(|| bar.hit(point).map_or(Hit::Bar, Hit::Button))
        };
        if let Some(hit) = regions.floating.as_ref().and_then(bar) {
            return Some(hit);
        }
        if let Some((find, text)) = &regions.find
            && find.area.contains(point)
        {
            return Some(match find.hit(point) {
                Some(button) => Hit::Button(button),
                None if point.x as f32 <= text.right => Hit::FindText,
                None => Hit::Bar,
            });
        }
        if let Some(hit) = regions.selection.as_ref().and_then(bar) {
            return Some(hit);
        }
        if let Some(hit) = bar(&regions.toolbar) {
            return Some(hit);
        }
        if let Some(side) = &regions.side {
            if (x - side.area.right).abs() < 4.0 * regions.scale
                && y >= side.area.top
                && y < side.area.bottom
            {
                return Some(Hit::SideEdge);
            }
            if side.tabs.area.contains(point) {
                return Some(match side.tabs.hit(point) {
                    Some(Button::Close) => Hit::CloseSide,
                    Some(button) => Hit::Button(button),
                    None => Hit::Bar,
                });
            }
            if side.area.contains(point) {
                return Some(self.side_hit(side, regions.scale, point));
            }
        }
        if !self.ready() || !regions.canvas.contains(point) {
            return None;
        }
        if let Some(editor) = &self.field_edit
            && editor.edit.area.contains(point)
        {
            return Some(Hit::FieldText);
        }
        let ((width, height), (view_width, view_height)) = self.geometry.extent();
        if height > view_height + 1.0 && regions.track_y().contains(point) {
            return Some(Hit::ScrollY);
        }
        if width > view_width + 1.0 && regions.track_x().contains(point) {
            return Some(Hit::ScrollX);
        }
        let Some((page, place)) = self.geometry.page_at(x, y, false) else {
            return Some(Hit::Canvas);
        };
        let Some(details) = self.details(page) else {
            return Some(Hit::Canvas);
        };
        if let Some(field) = selection::field_at(details, place) {
            return Some(Hit::Field(page, field));
        }
        if let Some(link) = details
            .links
            .iter()
            .position(|link| link.rect.contains(place.0, place.1))
        {
            return Some(Hit::Link(page, link));
        }
        Some(
            selection::char_at(&details.chars, place, true)
                .map_or(Hit::Canvas, |char| Hit::Text((page, char))),
        )
    }

    fn side_hit(&self, side: &SideRegions, scale: f32, point: POINT) -> Hit {
        if side.track(scale).contains(point) && self.side_bar(side, scale).is_some() {
            return Hit::SideScroll;
        }
        let results = self.find.matches.len();
        let (x, y) = (point.x as f32, point.y as f32);
        let Some(item) = self.side.item_at(x, y, side.body, results, scale) else {
            return Hit::SideBlank;
        };
        if self.side.tab == Some(Button::Outline)
            && let Some(bookmark) = self.side.bookmark(item)
            && side::has_children(&self.info.bookmarks, bookmark)
        {
            let depth = self.info.bookmarks[bookmark].depth;
            if x < side.body.left + 6.0 * scale + Side::indent(depth, scale) {
                return Hit::Fold(bookmark);
            }
        }
        Hit::SideItem(item)
    }

    /// Text of the page nearest to the mouse.
    fn text_near(&self, point: POINT) -> Option<TextPosition> {
        let (page, place) = self
            .geometry
            .page_at(point.x as f32, point.y as f32, true)?;
        let index = selection::char_at(&self.details(page)?.chars, place, false)?;
        Some((page, index))
    }

    fn word(&self, (page, index): TextPosition) -> (TextPosition, TextPosition) {
        let (first, last) = self.details(page).map_or((index, index), |details| {
            selection::word_at(&details.chars, index)
        });
        ((page, first), (page, last))
    }

    /// Moves the end of the selection to the mouse.
    fn extend_selection(&mut self, point: POINT) {
        let Some(at) = self.text_near(point) else {
            return;
        };
        let word = match &self.grab {
            Some(Grab::Select { word }) => *word,
            _ => return,
        };
        if let Some((first, last)) = word {
            let (start, end) = self.word(at);
            self.selection = Some(if start < first {
                Selection {
                    anchor: last,
                    head: start,
                }
            } else {
                Selection {
                    anchor: first,
                    head: end.max(last),
                }
            });
        } else if let Some(selection) = &mut self.selection {
            selection.head = at;
        }
    }
}

impl AppState {
    fn pdf_hit(&mut self, point: POINT) -> Option<Hit> {
        let regions = self.pdf_regions()?;
        self.pdf.as_ref()?.hit(&regions, point)
    }

    /// Returns whether the reader keeps the mouse.
    pub(in super::super) fn pdf_press(&mut self, point: POINT, double: bool) -> bool {
        let Some(regions) = self.pdf_regions() else {
            return false;
        };
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        view.pointer = point;
        view.hint = false;
        view.hint_since = None;
        view.focus = None;
        let Some(hit) = view.hit(&regions, point) else {
            return false;
        };
        view.pressed = Some(hit.clone());
        // A click elsewhere ends the text that was being written.
        let keeps = match (&hit, view.typing) {
            (Hit::FieldText, Typing::Field) => true,
            (_, Typing::Field) => false,
            (Hit::Button(Button::Page), Typing::Page) => true,
            (_, Typing::Page) => false,
            _ => true,
        };
        if !keeps {
            if view.typing == Typing::Field {
                self.pdf_commit_field();
            } else {
                view.typing = Typing::Nothing;
            }
        }
        let Some(view) = self.pdf.as_mut() else {
            return true;
        };
        if matches!(hit, Hit::Canvas | Hit::Text(_) | Hit::Link(..)) && view.typing == Typing::Find
        {
            // The search stays open, but the keyboard goes back to the page.
            view.typing = Typing::Nothing;
        }
        let (x, y) = (point.x as f32, point.y as f32);
        view.grab = match hit {
            Hit::FindText | Hit::FieldText => {
                let typing = match hit {
                    Hit::FindText => Typing::Find,
                    _ => Typing::Field,
                };
                view.typing = typing;
                view.caret_since = Instant::now();
                if let Some(edit) = view.typed() {
                    if double {
                        edit.line.select_all();
                    } else {
                        edit.point(point, shift);
                    }
                }
                Some(Grab::Edit)
            }
            Hit::Button(Button::Page) if view.typing == Typing::Page => {
                view.page_edit.point(point, shift);
                Some(Grab::Edit)
            }
            Hit::SideEdge => Some(Grab::SideEdge),
            Hit::SideScroll => regions.side.as_ref().and_then(|side| {
                let bar = view.side_bar(side, regions.scale)?;
                Some(Grab::SideScroll(grip(bar, y)))
            }),
            Hit::ScrollY => {
                view.glide = None;
                let track = regions.track_y();
                let ((_, height), (_, shown)) = view.geometry.extent();
                let position = view.geometry.scroll().1;
                scrollbar(
                    (track.top, track.bottom),
                    height,
                    shown,
                    position,
                    regions.scale,
                )
                .map(|bar| Grab::ScrollY(grip(bar, y)))
            }
            Hit::ScrollX => {
                view.glide = None;
                let track = regions.track_x();
                let ((width, _), (shown, _)) = view.geometry.extent();
                let position = view.geometry.scroll().0;
                scrollbar(
                    (track.left, track.right),
                    width,
                    shown,
                    position,
                    regions.scale,
                )
                .map(|bar| Grab::ScrollX(grip(bar, x)))
            }
            Hit::Text(at) => {
                let word = double.then(|| view.word(at));
                view.selection = Some(match (word, view.selection) {
                    (Some((first, last)), _) => Selection {
                        anchor: first,
                        head: last,
                    },
                    (None, Some(selection)) if shift => Selection {
                        head: at,
                        ..selection
                    },
                    _ => Selection {
                        anchor: at,
                        head: at,
                    },
                });
                Some(Grab::Select { word })
            }
            Hit::Canvas => {
                view.selection = None;
                view.glide = None;
                Some(Grab::Pan {
                    from: point,
                    scroll: view.geometry.scroll(),
                    moved: false,
                })
            }
            _ => Some(Grab::Press(point)),
        };
        if matches!(view.grab, Some(Grab::Edit)) {
            self.pdf_start_clock();
        }
        // Clicking on the track moves the bar under the mouse.
        self.pdf_drag(point);
        self.invalidate();
        true
    }

    pub(in super::super) fn pdf_pan(&mut self, point: POINT) {
        let Some(regions) = self.pdf_regions() else {
            return;
        };
        if let Some(view) = self.pdf.as_mut()
            && view.ready()
            && regions.canvas.contains(point)
        {
            view.glide = None;
            view.pressed = None;
            view.grab = Some(Grab::Pan {
                from: point,
                scroll: view.geometry.scroll(),
                moved: true,
            });
        }
    }

    /// Follows the mouse while a button is pressed.
    fn pdf_drag(&mut self, point: POINT) -> bool {
        let Some(regions) = self.pdf_regions() else {
            return false;
        };
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        let Some(grab) = view.grab.clone() else {
            return false;
        };
        let scale = regions.scale;
        let far = |from: POINT| {
            (point.x - from.x).abs().max((point.y - from.y).abs()) as f32 > 4.0 * scale
        };
        let scroll = view.geometry.scroll();
        let (content, shown) = view.geometry.extent();
        let side_body = regions
            .side
            .as_ref()
            .map(|side| f64::from(side.body.bottom - side.body.top));
        match grab {
            Grab::Edit => {
                if let Some(edit) = view.typed() {
                    edit.point(point, true);
                }
            }
            Grab::Select { .. } => {
                view.extend_selection(point);
                let canvas = regions.canvas;
                if (point.y as f32) < canvas.top || point.y as f32 >= canvas.bottom {
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_PDF_SCROLL, 16, None);
                    }
                }
            }
            Grab::Pan {
                from,
                scroll: start,
                moved,
            } => {
                if !moved && !far(from) {
                    return true;
                }
                view.geometry.scroll_to(
                    start.0 - f64::from(point.x - from.x),
                    start.1 - f64::from(point.y - from.y),
                );
                view.grab = Some(Grab::Pan {
                    from,
                    scroll: start,
                    moved: true,
                });
                self.pdf_page_changed();
            }
            Grab::ScrollY(offset) => {
                let track = regions.track_y();
                let track = (track.top, track.bottom);
                if let Some(bar) = scrollbar(track, content.1, shown.1, scroll.1, scale) {
                    let start = point.y as f32 - offset;
                    let to = scrollbar_position(track, bar.1 - bar.0, start, content.1, shown.1);
                    view.geometry.scroll_to(scroll.0, to);
                    self.pdf_page_changed();
                }
            }
            Grab::ScrollX(offset) => {
                let track = regions.track_x();
                let track = (track.left, track.right);
                if let Some(bar) = scrollbar(track, content.0, shown.0, scroll.0, scale) {
                    let start = point.x as f32 - offset;
                    let to = scrollbar_position(track, bar.1 - bar.0, start, content.0, shown.0);
                    view.geometry.scroll_to(to, scroll.1);
                    self.pdf_page_changed();
                }
            }
            Grab::SideScroll(offset) => {
                if let (Some(side), Some(shown)) = (&regions.side, side_body)
                    && let Some(bar) = view.side_bar(side, scale)
                {
                    let track = side.track(scale);
                    let results = view.find.matches.len();
                    let to = scrollbar_position(
                        (track.top, track.bottom),
                        bar.1 - bar.0,
                        point.y as f32 - offset,
                        view.side.extent(results, scale),
                        shown,
                    );
                    view.side.scroll_to(to, shown, results, scale);
                }
            }
            Grab::SideEdge => {
                if let Some(side) = &regions.side {
                    let width = (point.x as f32 - side.area.left) / scale;
                    view.side.width = width.clamp(side::MIN_WIDTH, side::MAX_WIDTH);
                    self.update_pdf_status();
                }
            }
            Grab::Press(from) => {
                // Dragging from a link selects its text.
                if far(from)
                    && matches!(view.pressed, Some(Hit::Link(..)))
                    && let Some(at) = view.text_near(from)
                {
                    view.pressed = None;
                    view.selection = Some(Selection {
                        anchor: at,
                        head: at,
                    });
                    view.grab = Some(Grab::Select { word: None });
                    view.extend_selection(point);
                }
            }
        }
        self.invalidate();
        true
    }

    /// Scrolls while the selection goes past the edge. Returns whether it has to continue.
    pub(super) fn pdf_select_beyond(&mut self) -> bool {
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        if !matches!(view.grab, Some(Grab::Select { .. })) {
            return false;
        }
        let canvas = view.geometry.viewport();
        let y = view.pointer.y as f32;
        let past = if y < canvas.top {
            y - canvas.top
        } else if y >= canvas.bottom {
            y - canvas.bottom + 1.0
        } else {
            return false;
        };
        let scroll = view.geometry.scroll();
        let step = f64::from((past * 0.35).clamp(-45.0, 45.0));
        view.geometry
            .scroll_to(scroll.0, scroll.1 + step + step.signum() * 2.0);
        // The end of the selection is on the page and not outside of the window.
        let edge = POINT {
            x: view.pointer.x,
            y: y.clamp(canvas.top + 1.0, canvas.bottom - 2.0) as i32,
        };
        view.extend_selection(edge);
        true
    }

    /// Returns whether the mouse belongs to the reader.
    pub(in super::super) fn pdf_hover(&mut self, point: POINT) -> bool {
        if self.fullscreen
            && let Some(view) = self.pdf.as_mut()
            && (view.pointer.x, view.pointer.y) != (point.x, point.y)
        {
            if view.bar_since.is_none() {
                self.pdf_start_clock();
                self.invalidate();
            }
            if let Some(view) = self.pdf.as_mut() {
                view.bar_since = Some(Instant::now());
            }
        }
        if let Some(view) = self.pdf.as_mut() {
            view.pointer = point;
        }
        if self.pdf_drag(point) {
            return true;
        }
        let hit = self.pdf_hit(point);
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        // Moving over text does not change how anything looks.
        let hit = hit.filter(|hit| !matches!(hit, Hit::Text(_) | Hit::Canvas | Hit::Bar));
        if view.hover != hit {
            let hinted = matches!(hit, Some(Hit::Button(_) | Hit::CloseSide));
            // The next button shows its name at once.
            view.hint &= hinted;
            view.hint_since = hinted.then(Instant::now);
            view.hover = hit;
            if hinted && !view.hint {
                self.pdf_start_clock();
            }
            self.invalidate();
        }
        false
    }

    pub(in super::super) fn pdf_leave(&mut self) {
        if let Some(view) = self.pdf.as_mut()
            && view.grab.is_none()
        {
            view.pointer = POINT { x: -1, y: -1 };
            view.hover = None;
            view.hint = false;
            view.hint_since = None;
            self.invalidate();
        }
    }

    pub(in super::super) fn pdf_release(&mut self, point: POINT) -> bool {
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        let Some(grab) = view.grab.take() else {
            return false;
        };
        let pressed = view.pressed.take();
        match grab {
            Grab::Select { word } => {
                // A click without moving only removes the selection.
                if word.is_none()
                    && view
                        .selection
                        .is_some_and(|selection| selection.anchor == selection.head)
                {
                    view.selection = None;
                } else if view.marker {
                    self.pdf_highlight_selection(true);
                }
            }
            Grab::SideEdge => {
                view.save_preferences();
                self.pdf_page_changed();
            }
            Grab::Press(_) if pressed.is_some() && self.pdf_hit(point) == pressed => {
                self.pdf_activate(pressed);
            }
            _ => {}
        }
        self.invalidate();
        true
    }

    pub(in super::super) fn pdf_cancel_grab(&mut self) {
        if let Some(view) = self.pdf.as_mut() {
            view.pressed = None;
            view.grab = None;
        }
    }

    fn pdf_activate(&mut self, hit: Option<Hit>) {
        match hit {
            Some(Hit::Button(button)) => self.pdf_button(button),
            Some(Hit::CloseSide) => self.pdf_show_side(None),
            Some(Hit::Fold(bookmark)) => {
                if let Some(view) = self.pdf.as_mut() {
                    view.side.toggle(bookmark, &view.info.bookmarks);
                }
            }
            Some(Hit::SideItem(item)) => self.pdf_side_item(item),
            Some(Hit::Field(page, field)) => {
                let field = self
                    .pdf
                    .as_ref()
                    .and_then(|view| view.details(page)?.fields.get(field).cloned());
                if let Some(field) = field {
                    self.pdf_edit_field(field);
                }
            }
            Some(Hit::Link(page, link)) => {
                let target = self
                    .pdf
                    .as_ref()
                    .and_then(|view| Some(view.details(page)?.links.get(link)?.target.clone()));
                match target {
                    Some(LinkTarget::Place(target)) => self.pdf_visit(target),
                    Some(LinkTarget::Web(url)) => self.pdf_open_link(&url),
                    None => {}
                }
            }
            _ => {}
        }
    }

    fn pdf_side_item(&mut self, item: usize) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        match view.side.tab {
            Some(Button::Pages) => self.pdf_visit(PdfTarget {
                page: item,
                y: None,
            }),
            Some(Button::Outline) => {
                let target = view.side.bookmark(item).and_then(|bookmark| {
                    Some((bookmark, view.info.bookmarks.get(bookmark)?.target))
                });
                match target {
                    Some((_, Some(target))) => self.pdf_visit(target),
                    Some((bookmark, None)) => view.side.toggle(bookmark, &view.info.bookmarks),
                    None => {}
                }
            }
            Some(Button::Results) => self.pdf_choose_match(item),
            _ => {}
        }
    }

    fn pdf_open_link(&mut self, url: &str) {
        let spanish = self.spanish();
        let lower = url.trim().to_ascii_lowercase();
        let secure = crate::platform::remote::validate_https_url(url).is_ok();
        let known = lower.starts_with("http://") || lower.starts_with("mailto:");
        if !secure
            && (!known || url.len() > 4096 || url.chars().any(|c| c.is_control() || c == '"'))
        {
            self.pdf_notice(if spanish {
                "Este tipo de enlace no se puede abrir"
            } else {
                "This kind of link cannot be opened"
            });
            return;
        }
        if !secure {
            let question = wide(&if spanish {
                format!("¿Quieres abrir este enlace?\n\n{url}")
            } else {
                format!("Do you want to open this link?\n\n{url}")
            });
            let answer = unsafe {
                MessageBoxW(
                    Some(self.hwnd),
                    PCWSTR(question.as_ptr()),
                    w!("KGen View"),
                    MB_YESNO | MB_ICONQUESTION,
                )
            };
            if answer != windows::Win32::UI::WindowsAndMessaging::IDYES {
                return;
            }
        }
        let url = wide(url.trim());
        let result = unsafe {
            ShellExecuteW(
                Some(self.hwnd),
                w!("open"),
                PCWSTR(url.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if result.0 as isize <= 32 {
            self.pdf_notice(if spanish {
                "No se pudo abrir el enlace"
            } else {
                "Could not open the link"
            });
        }
    }

    pub(in super::super) fn pdf_wheel(&mut self, point: POINT, delta: i16, sideways: bool) {
        let Some(regions) = self.pdf_regions() else {
            return;
        };
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) else {
            return;
        };
        let turns = f32::from(delta) / 120.0;
        let scale = regions.scale;
        if let Some(side) = &regions.side
            && side.area.contains(point)
        {
            let results = view.find.matches.len();
            let to = view.side.scroll() - f64::from(turns * 96.0 * scale);
            let height = f64::from(side.body.bottom - side.body.top);
            view.side.scroll_to(to, height, results, scale);
            view.hover = None;
            self.invalidate();
        } else if ctrl {
            self.pdf_zoom_at(1.12f32.powf(turns), point);
        } else {
            let distance = f64::from(turns * 110.0 * scale);
            if sideways {
                self.pdf_scroll(distance, 0.0);
            } else if shift {
                self.pdf_scroll(-distance, 0.0);
            } else {
                self.pdf_scroll(0.0, -distance);
            }
        }
    }

    pub(in super::super) fn pdf_cursor(&mut self) -> bool {
        let mut point = POINT::default();
        unsafe {
            if GetCursorPos(&mut point).is_err() || !ScreenToClient(self.hwnd, &mut point).as_bool()
            {
                return false;
            }
        }
        let hit = self.pdf_hit(point);
        let Some(view) = self.pdf.as_ref() else {
            return false;
        };
        let typing = view.typing == Typing::Page;
        let shape = match (&view.grab, hit) {
            (Some(Grab::Pan { moved: true, .. }), _) => IDC_SIZEALL,
            (Some(Grab::Select { .. } | Grab::Edit), _) => IDC_IBEAM,
            (Some(Grab::SideEdge), _) | (None, Some(Hit::SideEdge)) => IDC_SIZEWE,
            (_, Some(Hit::Text(_) | Hit::FindText | Hit::FieldText)) => IDC_IBEAM,
            (_, Some(Hit::Button(Button::Page))) if typing => IDC_IBEAM,
            (_, Some(Hit::Field(page, field))) => {
                let text = view
                    .details(page)
                    .and_then(|details| details.fields.get(field))
                    .is_some_and(|field| matches!(field.kind, PdfFieldKind::Text { .. }));
                if text { IDC_IBEAM } else { IDC_HAND }
            }
            (_, Some(Hit::Link(..) | Hit::SideItem(_) | Hit::Fold(_))) => IDC_HAND,
            _ => return false,
        };
        let Ok(cursor) = (unsafe { LoadCursorW(None, shape) }) else {
            return false;
        };
        unsafe { SetCursor(Some(cursor)) };
        true
    }

    /// Menu of the right button.
    pub(in super::super) fn pdf_context_menu(&mut self, point: POINT) {
        let Some(regions) = self.pdf_regions() else {
            return;
        };
        let spanish = self.spanish();
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        if !view.ready() || !regions.canvas.contains(point) {
            return;
        }
        view.pointer = point;
        let hit = view.hit(&regions, point);
        if !matches!(
            hit,
            Some(Hit::Canvas | Hit::Text(_) | Hit::Link(..) | Hit::Field(..))
        ) {
            return;
        }
        let place = view.geometry.page_at(point.x as f32, point.y as f32, false);
        let marked = place.is_some_and(|(page, (x, y))| {
            view.details(page)
                .is_some_and(|details| details.highlights.iter().any(|mark| mark.contains(x, y)))
        });
        if let Some((page, _)) = place {
            // The actions are for the page under the mouse.
            view.geometry.set_current(page);
        }
        let selected = view.selection.is_some();
        let modified = !view.undo.is_empty();
        let pick = |a: &'static str, b: &'static str| if spanish { a } else { b };
        let mut entries = Vec::new();
        if selected {
            entries.extend([
                MenuEntry::item(cmd::PDF_COPY_TEXT, pick("Copiar\tCtrl+C", "Copy\tCtrl+C")),
                MenuEntry::item(cmd::PDF_HIGHLIGHT, pick("Resaltar\tH", "Highlight\tH")),
                MenuEntry::item(
                    cmd::PDF_SEARCH,
                    pick("Buscar la selección", "Find the selection"),
                ),
            ]);
        }
        if marked {
            entries.push(MenuEntry::item(
                cmd::PDF_UNHIGHLIGHT,
                pick("Quitar el resaltado", "Remove the highlight"),
            ));
        }
        if !entries.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        entries.push(MenuEntry::item(
            cmd::PDF_SELECT_ALL,
            pick("Seleccionar todo\tCtrl+A", "Select all\tCtrl+A"),
        ));
        if modified {
            entries.push(MenuEntry::item(
                cmd::UNDO,
                pick("Deshacer\tCtrl+Z", "Undo\tCtrl+Z"),
            ));
        }
        entries.extend([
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
            MenuEntry::item(cmd::PDF_ROTATE_RIGHT, pick("Girar\tR", "Rotate\tR")),
            MenuEntry::item(
                cmd::PDF_PRINT,
                pick("Imprimir...\tCtrl+P", "Print...\tCtrl+P"),
            ),
        ]);
        let (x, y) = (point.x as f32, point.y as f32);
        self.pdf_popup(entries, PxRect::new(x, y, x, y));
    }

    // Keyboard

    pub(in super::super) fn pdf_char(&mut self, unit: u16) -> bool {
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        let typing = view.typing;
        let changed = view.typed().is_some_and(|edit| edit.line.char(unit));
        if changed {
            view.caret_since = Instant::now();
            if typing == Typing::Find {
                self.pdf_start_search();
            }
            self.invalidate();
        }
        typing != Typing::Nothing
    }

    /// Returns whether the text took the key.
    fn pdf_typing_key(&mut self, key: u32, ctrl: bool, shift: bool) -> bool {
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        let typing = view.typing;
        let is = |code: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| {
            key == u32::from(code.0)
        };
        if is(VK_ESCAPE) {
            match typing {
                Typing::Find => self.pdf_close_search(),
                _ => {
                    view.typing = Typing::Nothing;
                    view.field_edit = None;
                }
            }
            self.invalidate();
            return true;
        }
        if is(VK_RETURN) {
            match typing {
                Typing::Find => self.pdf_find_step(!shift),
                Typing::Page => self.pdf_accept_page(),
                _ => {
                    let multiline = view.field_edit.as_ref().is_some_and(|editor| {
                        editor.field.kind == PdfFieldKind::Text { multiline: true }
                    });
                    if multiline && !ctrl {
                        if let Some(edit) = view.typed() {
                            edit.line.insert("\n");
                        }
                    } else {
                        self.pdf_commit_field();
                    }
                }
            }
            self.invalidate();
            return true;
        }
        if is(VK_TAB) {
            match typing {
                Typing::Field => self.pdf_next_field(!shift),
                Typing::Find => {}
                _ => view.typing = Typing::Nothing,
            }
            self.invalidate();
            return true;
        }
        let Some(edit) = view.typed() else {
            view.typing = Typing::Nothing;
            return false;
        };
        let result = edit.line.key(key, ctrl, shift);
        let selected = edit.line.selected().to_owned();
        view.caret_since = Instant::now();
        let changed = match result {
            EditKey::Copy | EditKey::Cut => {
                if !selected.is_empty() {
                    copy_text(self.hwnd, &selected);
                }
                let cut = result == EditKey::Cut && !selected.is_empty();
                if cut && let Some(edit) = self.pdf.as_mut().and_then(PdfView::typed) {
                    edit.line.insert("");
                }
                cut
            }
            EditKey::Paste => {
                let text = read_text(self.hwnd).unwrap_or_default();
                if let Some(edit) = self.pdf.as_mut().and_then(PdfView::typed) {
                    edit.line.insert(&text);
                }
                true
            }
            EditKey::Changed => true,
            EditKey::Moved => false,
            // Letters arrive as text. The other shortcuts still work.
            EditKey::Ignored if ctrl => return key == 0x5A,
            EditKey::Ignored => return !(0x70..=0x87).contains(&key),
        };
        if changed && typing == Typing::Find {
            self.pdf_start_search();
        }
        self.invalidate();
        true
    }

    pub(in super::super) fn pdf_key(&mut self, key: u32, ctrl: bool, shift: bool) {
        let Some(view) = self.pdf.as_ref() else {
            return;
        };
        if view.typing != Typing::Nothing && self.pdf_typing_key(key, ctrl, shift) {
            return;
        }
        let is = |code: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| {
            key == u32::from(code.0)
        };
        if ctrl {
            match key {
                0x30 | 0x60 => self.pdf_set_zoom_mode(PdfZoomMode::FitPage),
                0x31 | 0x61 => self.pdf_set_zoom_mode(PdfZoomMode::Actual),
                0x32 | 0x62 => self.pdf_set_zoom_mode(PdfZoomMode::FitWidth),
                0x41 => self.pdf_select_all(),
                0x42 => self.pdf_toggle_side(),
                0x43 => self.pdf_copy_text(),
                0x46 => self.pdf_search(),
                0x47 => self.pdf_edit_page(),
                0x4F => self.open_dialog(),
                0x50 => self.pdf_print(),
                0x53 if shift => {
                    self.pdf_save_as();
                }
                0x53 => self.pdf_save(),
                0x5A => self.pdf_undo(),
                _ if is(VK_HOME) => self.pdf_go_to_end(false),
                _ if is(VK_END) => self.pdf_go_to_end(true),
                _ if is(VK_ADD) || is(VK_OEM_PLUS) => self.pdf_zoom(true),
                _ if is(VK_SUBTRACT) || is(VK_OEM_MINUS) => self.pdf_zoom(false),
                _ => {}
            }
            return;
        }
        let step = f64::from(self.chrome_layout().scale) * 64.0;
        match key {
            0x31 => self.pdf_set_zoom_mode(PdfZoomMode::Actual),
            0x44 => self.pdf_toggle_facing(),
            0x46 => self.pdf_set_zoom_mode(PdfZoomMode::FitPage),
            0x48 => self.pdf_highlight(),
            0x49 => self.pdf_toggle_tab(Button::Info),
            0x4E => self.pdf_button(Button::Colors),
            0x50 => self.pdf_print(),
            0x52 => self.pdf_rotate(if shift { -1 } else { 1 }),
            0x54 => self.pdf_toggle_tab(Button::Pages),
            0x57 => self.pdf_set_zoom_mode(PdfZoomMode::FitWidth),
            _ if is(VK_LEFT) || is(VK_RIGHT) => {
                let forward = is(VK_RIGHT);
                if shift && self.pdf_extend_selection(forward) {
                    return;
                }
                let wide = self.pdf.as_ref().is_some_and(|view| {
                    let ((width, _), (shown, _)) = view.geometry.extent();
                    width > shown + 1.0
                });
                if wide {
                    self.pdf_scroll(if forward { step } else { -step }, 0.0);
                } else {
                    self.pdf_navigate_page(if forward { 1 } else { -1 });
                }
            }
            _ if is(VK_UP) => self.pdf_scroll(0.0, -step),
            _ if is(VK_DOWN) => self.pdf_scroll(0.0, step),
            _ if is(VK_PRIOR) => self.pdf_turn(-1),
            _ if is(VK_NEXT) => self.pdf_turn(1),
            _ if is(VK_SPACE) => self.pdf_turn(if shift { -1 } else { 1 }),
            _ if is(VK_HOME) => self.pdf_go_to_end(false),
            _ if is(VK_END) => self.pdf_go_to_end(true),
            _ if is(VK_F3) => self.pdf_find_step(!shift),
            _ if is(VK_F11) => self.toggle_fullscreen(),
            _ if is(VK_F9) => self.handle_command(cmd::RELOAD),
            _ if is(VK_ADD) || is(VK_OEM_PLUS) => self.pdf_zoom(true),
            _ if is(VK_SUBTRACT) || is(VK_OEM_MINUS) => self.pdf_zoom(false),
            _ if is(VK_TAB) => self.pdf_move_focus(shift),
            _ if is(VK_RETURN) => {
                if let Some(button) = self.pdf.as_ref().and_then(|view| view.focus) {
                    self.pdf_button(button);
                }
            }
            _ if is(VK_ESCAPE) => self.pdf_escape(),
            _ => {}
        }
    }

    /// Leaves one thing at a time.
    fn pdf_escape(&mut self) {
        let Some(view) = self.pdf.as_mut() else {
            return;
        };
        if view.focus.take().is_some()
            || std::mem::take(&mut view.marker)
            || view.selection.take().is_some()
        {
            self.invalidate();
        } else if view.find.open {
            self.pdf_close_search();
        } else if self.fullscreen {
            self.toggle_fullscreen();
        }
    }

    /// Moves between the buttons of the toolbar without the mouse.
    fn pdf_move_focus(&mut self, back: bool) {
        let Some(regions) = self.pdf_regions() else {
            return;
        };
        let bar = regions.floating.as_ref().unwrap_or(&regions.toolbar);
        let mut buttons = bar.buttons.clone();
        buttons.sort_by(|a, b| a.1.left.total_cmp(&b.1.left));
        let count = buttons.len();
        if let Some(view) = self.pdf.as_mut()
            && count > 0
        {
            let current = view
                .focus
                .and_then(|focus| buttons.iter().position(|(button, _)| *button == focus));
            let next = match (current, back) {
                (Some(at), true) => (at + count - 1) % count,
                (Some(at), false) => (at + 1) % count,
                (None, true) => count - 1,
                (None, false) => 0,
            };
            view.focus = Some(buttons[next].0);
            self.invalidate();
        }
    }

    pub(in super::super) fn pdf_select_all(&mut self) {
        if let Some(view) = self.pdf.as_mut().filter(|view| view.ready()) {
            view.selection = Some(Selection {
                anchor: (0, 0),
                head: (view.info.pages.len() - 1, usize::MAX),
            });
            self.invalidate();
        }
    }

    fn pdf_extend_selection(&mut self, forward: bool) -> bool {
        let Some(view) = self.pdf.as_mut() else {
            return false;
        };
        let Some(selection) = view.selection else {
            return false;
        };
        let (page, index) = selection.head;
        let count = |page: usize| view.details(page).map_or(0, |details| details.chars.len());
        let index = index.min(count(page).saturating_sub(1));
        let head = if forward {
            if index + 1 < count(page) {
                Some((page, index + 1))
            } else {
                (count(page + 1) > 0).then_some((page + 1, 0))
            }
        } else if index > 0 {
            Some((page, index - 1))
        } else {
            page.checked_sub(1)
                .and_then(|page| Some((page, count(page).checked_sub(1)?)))
        };
        if let Some(head) = head {
            view.selection = Some(Selection { head, ..selection });
            self.invalidate();
        }
        true
    }
}

/// Where the mouse holds the bar. A click outside of it takes the middle.
fn grip(bar: (f32, f32), at: f32) -> f32 {
    if (bar.0..bar.1).contains(&at) {
        at - bar.0
    } else {
        (bar.1 - bar.0) / 2.0
    }
}

#[test]
fn scrollbars_reach_both_ends() {
    let track = (100.0, 700.0);
    assert_eq!(scrollbar(track, 500.0, 600.0, 0.0, 1.0), None);
    let top = scrollbar(track, 6000.0, 600.0, 0.0, 1.0).unwrap();
    let bottom = scrollbar(track, 6000.0, 600.0, 5400.0, 1.0).unwrap();
    assert_eq!((top, bottom), ((100.0, 160.0), (640.0, 700.0)));
    // Very long documents still have something to hold.
    let tiny = scrollbar(track, 6e7, 600.0, 3e7, 1.0).unwrap();
    assert_eq!(tiny.1 - tiny.0, 32.0);
    for start in [0.0, 240.0, 900.0] {
        let position = scrollbar_position(track, 60.0, start, 6000.0, 600.0);
        assert!((0.0..=5400.0).contains(&position));
        let bar = scrollbar(track, 6000.0, 600.0, position, 1.0).unwrap();
        assert!((bar.0 - start.clamp(100.0, 640.0)).abs() < 0.1);
    }
    assert_eq!(
        (grip((10.0, 50.0), 15.0), grip((10.0, 50.0), 90.0)),
        (5.0, 20.0)
    );
}

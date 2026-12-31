use super::*;
use crate::platform::playback::{Aspect, SubtitleStyle};
use crate::ui::theme::MenuPalette;
use windows::Win32::{
    Graphics::{
        Direct2D::ID2D1Factory,
        DirectWrite::{DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING},
        Gdi::ClientToScreen,
    },
    UI::WindowsAndMessaging::GetClientRect,
};

const ROW: f32 = 33.0;
const HEADER: f32 = 43.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuPage {
    Root,
    Playback,
    Subtitles,
    SubtitleStyle,
    Picture,
    Audio,
    Chapters,
    List,
    File,
    Information,
    Options,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuCommand {
    Page(MenuPage),
    Rate(f32),
    Loop,
    Section,
    AutoNext,
    Resume,
    Sounds,
    PreviousFrame,
    NextFrame,
    PreviousPosition,
    GoTo,
    Navigate(isize),
    Update,
    Volume(i32),
    Mute,
    Audio(i32),
    Subtitle(i32),
    LoadSubtitles,
    SubtitleDelay(i64),
    SubtitleStyle(SubtitleStyle),
    Framing(Aspect, u32),
    Rotate,
    FlipHorizontal,
    FlipVertical,
    ResetPicture,
    Chapter(i64),
    Mini,
    PlayItem(usize),
    MoveItem(usize, isize),
    RemoveItem(usize),
    AddVideos,
    Shuffle,
    ClearList,
    OpenLink,
    CopyInformation,
    File(usize),
    ApplicationMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowKind {
    Action,
    Page,
    Switch(bool),
    Choice(bool),
    /// A value between two buttons.
    Stepper,
    /// A video of the list, with buttons to move it and take it out.
    Item(bool),
    Text,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MenuRow {
    label: String,
    detail: String,
    kind: RowKind,
    icon: Option<Icon>,
    command: Option<MenuCommand>,
    /// Buttons of the row. The ones without a command are off.
    controls: Vec<(Icon, Option<MenuCommand>)>,
    /// A line above separates it from the previous rows.
    divided: bool,
}

impl MenuRow {
    fn new(label: impl Into<String>, detail: impl Into<String>, kind: RowKind) -> Self {
        Self {
            label: label.into(),
            detail: detail.into(),
            kind,
            icon: None,
            command: None,
            controls: Vec::new(),
            divided: false,
        }
    }

    pub fn action(
        label: impl Into<String>,
        detail: impl Into<String>,
        command: MenuCommand,
    ) -> Self {
        Self {
            command: Some(command),
            ..Self::new(label, detail, RowKind::Action)
        }
    }

    pub fn page(label: impl Into<String>, detail: impl Into<String>, page: MenuPage) -> Self {
        Self {
            command: Some(MenuCommand::Page(page)),
            ..Self::new(label, detail, RowKind::Page)
        }
    }

    pub fn switch(label: impl Into<String>, on: bool, command: MenuCommand) -> Self {
        Self {
            command: Some(command),
            ..Self::new(label, "", RowKind::Switch(on))
        }
    }

    pub fn choice(
        label: impl Into<String>,
        detail: impl Into<String>,
        on: bool,
        command: MenuCommand,
    ) -> Self {
        Self {
            command: Some(command),
            ..Self::new(label, detail, RowKind::Choice(on))
        }
    }

    pub fn stepper(
        label: impl Into<String>,
        value: impl Into<String>,
        less: Option<MenuCommand>,
        more: Option<MenuCommand>,
    ) -> Self {
        Self {
            controls: vec![(Icon::Minus, less), (Icon::Plus, more)],
            ..Self::new(label, value, RowKind::Stepper)
        }
    }

    pub fn item(label: impl Into<String>, current: bool, index: usize, count: usize) -> Self {
        let shift = |allowed: bool, offset| allowed.then_some(MenuCommand::MoveItem(index, offset));
        Self {
            command: Some(MenuCommand::PlayItem(index)),
            controls: vec![
                (Icon::Up, shift(index > 0, -1)),
                (Icon::Down, shift(index + 1 < count, 1)),
                (Icon::Close, Some(MenuCommand::RemoveItem(index))),
            ],
            ..Self::new(label, "", RowKind::Item(current))
        }
    }

    pub fn text(label: impl Into<String>, value: impl Into<String>) -> Self {
        Self::new(label, value, RowKind::Text)
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn divided(mut self) -> Self {
        self.divided = true;
        self
    }

    fn chosen(&self) -> bool {
        matches!(self.kind, RowKind::Choice(true) | RowKind::Item(true))
    }

    /// Left side of a button, counted from the right edge of the menu.
    fn control_left(&self, index: usize) -> f32 {
        match (self.kind, index) {
            (RowKind::Stepper, 0) => 138.0,
            (RowKind::Stepper, _) => 40.0,
            _ => 98.0 - index as f32 * CONTROL,
        }
    }

    /// The button at a distance from the right edge.
    fn control_at(&self, from_right: f32) -> Option<usize> {
        (0..self.controls.len()).find(|index| {
            let left = self.control_left(*index);
            from_right <= left && from_right > left - CONTROL
        })
    }

    /// Where the label has to end, counted from the right edge.
    fn label_end(&self) -> f32 {
        match self.kind {
            RowKind::Stepper => 140.0,
            RowKind::Item(_) => 100.0,
            RowKind::Switch(_) => 50.0,
            RowKind::Text if self.detail.is_empty() => 15.0,
            RowKind::Text => 210.0,
            _ if self.detail.is_empty() => 36.0,
            _ => 128.0,
        }
    }
}

const CONTROL: f32 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuHit {
    Back,
    Close,
    Row(usize),
    /// A button inside a row.
    Control(usize, usize),
}

impl MenuHit {
    fn row(self) -> Option<usize> {
        match self {
            Self::Row(row) | Self::Control(row, _) => Some(row),
            Self::Back | Self::Close => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct MenuLayout {
    origin: POINT,
    size: SIZE,
    scale: f32,
    visible_rows: usize,
}

impl MenuLayout {
    fn new(client: RECT, dock: &PanelLayout, row_count: usize) -> Option<Self> {
        let width = client.right - client.left;
        let height = client.bottom - client.top;
        if width < 96 || height < 100 {
            return None;
        }
        let scale = dock.scale.min(width as f32 / 300.0);
        let inset = (8.0 * scale).round() as i32;
        let mut bottom = dock.body_top() - inset;
        if bottom - client.top < (120.0 * scale).round() as i32 {
            bottom = client.bottom - inset;
        }
        let available = (bottom - client.top - inset) as f32 / scale;
        let visible_rows = (((available - 50.0) / ROW).floor() as usize)
            .max(1)
            .min(row_count.max(1));
        let size = SIZE {
            cx: (324.0 * scale).round().min((width - inset * 2) as f32) as i32,
            cy: ((50.0 + visible_rows as f32 * ROW) * scale).round() as i32,
        };
        Some(Self {
            origin: POINT {
                x: (dock.offset.x + dock.size.cx - size.cx).max(client.left + inset),
                y: bottom - size.cy,
            },
            size,
            scale,
            visible_rows,
        })
    }

    fn hit(self, point: POINT, first: usize, count: usize, back: bool) -> Option<MenuHit> {
        let x = point.x as f32;
        let y = point.y as f32 / self.scale;
        if x < 0.0 || x >= self.size.cx as f32 || y < 0.0 || point.y >= self.size.cy {
            return None;
        }
        if y < HEADER {
            if x >= self.size.cx as f32 - 42.0 * self.scale {
                return Some(MenuHit::Close);
            }
            return (back && x < 41.0 * self.scale).then_some(MenuHit::Back);
        }
        let index = ((y - HEADER) / ROW) as usize;
        (index < self.visible_rows && index + first < count).then_some(MenuHit::Row(index + first))
    }
}

pub struct VideoMenu {
    layer: Layer,
    painter: Option<MenuPainter>,
    /// The open pages, with the first row that each one showed.
    pages: Vec<(MenuPage, usize)>,
    title: &'static str,
    rows: Vec<MenuRow>,
    layout: Option<MenuLayout>,
    screen: POINT,
    first: usize,
    focus: Option<usize>,
    hover: Option<MenuHit>,
    pressed: Option<MenuHit>,
    pressed_command: Option<MenuCommand>,
    clicked_command: Option<MenuCommand>,
    dirty: bool,
    /// The chosen row has to be visible when a page opens.
    show_chosen: bool,
}

impl VideoMenu {
    pub fn new(owner: windows::Win32::Foundation::HWND, factory: &ID2D1Factory) -> Result<Self> {
        Ok(Self {
            layer: Layer::new(owner, factory, LayerKind::Menu)?,
            painter: None,
            pages: Vec::new(),
            title: "",
            rows: Vec::new(),
            layout: None,
            screen: POINT::default(),
            first: 0,
            focus: None,
            hover: None,
            pressed: None,
            pressed_command: None,
            clicked_command: None,
            dirty: true,
            show_chosen: false,
        })
    }

    pub fn open(&mut self) {
        self.pages.clear();
        self.enter(MenuPage::Root);
    }

    pub fn enter(&mut self, page: MenuPage) {
        if let Some((_, first)) = self.pages.last_mut() {
            *first = self.first;
        }
        self.pages.push((page, 0));
        self.show_page(0);
        self.show_chosen = true;
    }

    /// Returns to the page that led to this one.
    pub fn back(&mut self) {
        if self.pages.len() > 1 {
            self.pages.pop();
            let first = self.pages.last().map_or(0, |(_, first)| *first);
            self.show_page(first);
        }
    }

    fn show_page(&mut self, first: usize) {
        self.first = first;
        self.focus = None;
        self.hover = None;
        self.cancel_press();
        self.show_chosen = false;
        self.dirty = true;
    }

    pub fn page(&self) -> Option<MenuPage> {
        self.pages.last().map(|(page, _)| *page)
    }

    fn can_go_back(&self) -> bool {
        self.pages.len() > 1
    }

    pub fn opened(&self) -> bool {
        !self.pages.is_empty()
    }

    pub fn close(&mut self) {
        self.pages.clear();
        self.layer.hide();
        self.cancel_press();
        self.dirty = true;
    }

    pub fn set_rows(&mut self, title: &'static str, rows: Vec<MenuRow>) {
        if self.title != title || self.rows != rows {
            self.title = title;
            self.rows = rows;
            let visible_rows = self.layout.map_or(1, |layout| layout.visible_rows);
            self.first = self.first.min(self.rows.len().saturating_sub(visible_rows));
            if self.focus.is_some_and(|row| row >= self.rows.len()) {
                self.focus = None;
            }
            let missing = |hit: Option<MenuHit>| {
                hit.and_then(MenuHit::row)
                    .is_some_and(|row| row >= self.rows.len())
            };
            if missing(self.hover) {
                self.hover = None;
            }
            if missing(self.pressed) {
                self.pressed = None;
                self.pressed_command = None;
            }
            self.dirty = true;
        }
    }

    pub fn local(&self, client: POINT) -> Option<POINT> {
        let layout = self.layout?;
        let point = POINT {
            x: client.x - layout.origin.x,
            y: client.y - layout.origin.y,
        };
        (self.layer.visible
            && (0..layout.size.cx).contains(&point.x)
            && (0..layout.size.cy).contains(&point.y))
        .then_some(point)
    }

    fn hit(&self, point: POINT) -> Option<MenuHit> {
        let layout = self.layout?;
        let hit = layout.hit(point, self.first, self.rows.len(), self.can_go_back())?;
        let MenuHit::Row(index) = hit else {
            return Some(hit);
        };
        let from_right = (layout.size.cx - point.x) as f32 / layout.scale;
        let control = self.rows.get(index)?.control_at(from_right);
        Some(control.map_or(hit, |control| MenuHit::Control(index, control)))
    }

    pub fn hover_at(&mut self, client: POINT, moved: bool) -> bool {
        if !moved {
            return false;
        }
        let hit = self.local(client).and_then(|point| self.hit(point));
        if self.hover == hit && self.focus.is_none() {
            return false;
        }
        self.hover = hit;
        self.focus = None;
        self.dirty = true;
        true
    }

    pub fn press(&mut self, point: POINT) {
        self.pressed = self.hit(point);
        self.pressed_command = self.pressed.and_then(|hit| self.command_at(hit));
        self.clicked_command = None;
    }

    pub fn release(&mut self, point: POINT) -> Option<MenuHit> {
        let hit = self.hit(point);
        let pressed = self.pressed.take();
        let command = self.pressed_command.take();
        self.clicked_command = (pressed == hit).then_some(command).flatten();
        pressed.filter(|pressed| Some(*pressed) == hit)
    }

    pub fn cancel_press(&mut self) {
        self.pressed = None;
        self.pressed_command = None;
        self.clicked_command = None;
    }

    fn command_at(&self, hit: MenuHit) -> Option<MenuCommand> {
        match hit {
            MenuHit::Row(row) => self.rows.get(row)?.command,
            MenuHit::Control(row, control) => self.rows.get(row)?.controls.get(control)?.1,
            MenuHit::Back | MenuHit::Close => None,
        }
    }

    pub fn take_command_at(&mut self, hit: MenuHit) -> Option<MenuCommand> {
        self.clicked_command.take().or_else(|| self.command_at(hit))
    }

    pub fn focused(&self) -> Option<MenuHit> {
        self.focus.map(MenuHit::Row).or(self.hover)
    }

    /// A button of the row with the keyboard focus.
    pub fn focused_control(&self, control: usize) -> Option<MenuHit> {
        let row = self.focus?;
        (control < self.rows.get(row)?.controls.len()).then_some(MenuHit::Control(row, control))
    }

    pub fn move_focus(&mut self, step: isize) {
        let count = self.rows.len();
        if count == 0 {
            return;
        }
        let start = self.focus.or(self.hover.and_then(MenuHit::row));
        let row = start.map_or_else(
            || if step < 0 { count - 1 } else { 0 },
            |index| (index as isize + step).rem_euclid(count as isize) as usize,
        );
        let visible = self.layout.map_or(1, |layout| layout.visible_rows);
        if row < self.first {
            self.first = row;
        }
        if row >= self.first + visible {
            self.first = row + 1 - visible;
        }
        self.focus = Some(row);
        self.hover = None;
        self.dirty = true;
    }

    pub fn scroll(&mut self, rows: isize) {
        if let Some(layout) = self.layout {
            let maximum = self.rows.len().saturating_sub(layout.visible_rows);
            self.first = self.first.saturating_add_signed(rows).min(maximum);
            self.focus = None;
            self.hover = None;
            self.dirty = true;
        }
    }

    pub fn draw(
        &mut self,
        owner: windows::Win32::Foundation::HWND,
        dock: &PanelLayout,
    ) -> Result<()> {
        let mut client = RECT::default();
        unsafe {
            GetClientRect(owner, &mut client)?;
        }
        let Some(layout) = MenuLayout::new(client, dock, self.rows.len()) else {
            self.close();
            return Ok(());
        };
        let mut origin = layout.origin;
        unsafe {
            let _ = ClientToScreen(owner, &mut origin);
        }
        if !self.dirty && self.layout == Some(layout) && self.screen == origin && self.layer.visible
        {
            return Ok(());
        }
        if std::mem::take(&mut self.show_chosen)
            && let Some(chosen) = self.rows.iter().position(MenuRow::chosen)
            && chosen >= layout.visible_rows
        {
            self.first = chosen - layout.visible_rows / 2;
        }
        self.first = self
            .first
            .min(self.rows.len().saturating_sub(layout.visible_rows));
        let layout_changed = self.layout != Some(layout);
        self.layout = Some(layout);
        self.screen = origin;
        if layout_changed {
            self.hover = None;
        }
        let highlight = self.focused();
        let back = self.can_go_back();
        let painter = &mut self.painter;
        self.layer.render(origin, layout.size, |target| {
            if painter
                .as_ref()
                .is_none_or(|painter| painter.scale != layout.scale)
            {
                *painter = Some(MenuPainter::new(target, layout.scale)?);
            }
            painter.as_ref().unwrap().draw(
                target, layout, self.title, &self.rows, self.first, highlight, back,
            );
            Ok(())
        })?;
        self.dirty = false;
        Ok(())
    }
}

struct MenuPainter {
    scale: f32,
    title: IDWriteTextFormat,
    text: IDWriteTextFormat,
    detail: IDWriteTextFormat,
    value: IDWriteTextFormat,
    icons: VideoIcons,
    brush: ID2D1SolidColorBrush,
}

impl MenuPainter {
    fn new(target: &ID2D1DCRenderTarget, scale: f32) -> Result<Self> {
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let title = text_format(
            &factory,
            w!("Segoe UI Semibold"),
            14.0 * scale,
            DWRITE_TEXT_ALIGNMENT_LEADING,
        )?;
        Ok(Self {
            scale,
            title,
            text: text_format(
                &factory,
                w!("Segoe UI"),
                12.5 * scale,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?,
            detail: text_format(
                &factory,
                w!("Segoe UI"),
                11.5 * scale,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            )?,
            value: text_format(
                &factory,
                w!("Segoe UI"),
                11.5 * scale,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?,
            icons: VideoIcons::new(target, scale, 15.0)?,
            brush: unsafe { target.CreateSolidColorBrush(&INK, None)? },
        })
    }

    fn draw(
        &self,
        target: &ID2D1DCRenderTarget,
        layout: MenuLayout,
        title: &str,
        rows: &[MenuRow],
        first: usize,
        highlight: Option<MenuHit>,
        back: bool,
    ) {
        const PALETTE: MenuPalette = MenuPalette {
            surface: 0x111111,
            border: 0x383838,
            hover: 0x303030,
            text: 0xf4f4f4,
            muted: 0xb4b4b8,
            selected: 0x292929,
            selected_text: 0xffffff,
            accent: 0xffffff,
        };
        let scale = layout.scale;
        let width = layout.size.cx as f32;
        let height = layout.size.cy as f32;
        let brush = &self.brush;
        let fill = |rect: PxRect, color: D2D1_COLOR_F, radius: f32| unsafe {
            brush.SetColor(&color);
            target.FillRoundedRectangle(&rect.as_rounded(radius * scale), brush);
        };
        let text = |value: &[u16], region: PxRect, font: &IDWriteTextFormat, color| unsafe {
            brush.SetColor(&color);
            target.DrawText(
                value,
                font,
                &region.as_d2d(),
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        };
        let r = |left, top, right, bottom| {
            PxRect::new(left * scale, top * scale, right * scale, bottom * scale)
        };
        let right = width / scale;
        let bounds = PxRect::new(0.5, 0.5, width - 0.5, height - 0.5);
        fill(bounds, rgb(PALETTE.surface), 8.0);
        unsafe {
            brush.SetColor(&rgb(PALETTE.border));
            target.DrawRoundedRectangle(&bounds.as_rounded(8.0 * scale), brush, 1.0, None);
        }
        fill(r(12.0, 40.0, right - 12.0, 40.8), rgb(PALETTE.border), 0.0);
        let close = r(right - 37.0, 7.0, right - 7.0, 36.0);
        if highlight == Some(MenuHit::Close) {
            fill(close, rgb(PALETTE.hover), 5.0);
        }
        self.icons.draw(target, Icon::Close, close, 0.75);
        if back {
            let back = r(7.0, 7.0, 37.0, 36.0);
            if highlight == Some(MenuHit::Back) {
                fill(back, rgb(PALETTE.hover), 5.0);
            }
            self.icons.draw(target, Icon::Back, back, 0.75);
        }
        text(
            &title.encode_utf16().collect::<Vec<_>>(),
            r(if back { 42.0 } else { 15.0 }, 4.0, right - 40.0, 39.0),
            &self.title,
            rgb(PALETTE.text),
        );
        for (index, row) in rows
            .iter()
            .enumerate()
            .skip(first)
            .take(layout.visible_rows)
        {
            let top = HEADER + (index - first) as f32 * ROW;
            let bottom = top + ROW - 2.0;
            let color = rgb(if row.kind == RowKind::Text {
                PALETTE.muted
            } else {
                PALETTE.text
            });
            if row.divided && index > first {
                fill(
                    r(12.0, top - 1.4, right - 12.0, top - 0.6),
                    rgb(PALETTE.border),
                    0.0,
                );
            }
            let active = highlight == Some(MenuHit::Row(index));
            if active && row.kind != RowKind::Text {
                fill(r(7.0, top, right - 8.0, bottom), rgb(PALETTE.hover), 5.0);
            } else if row.chosen() {
                fill(r(7.0, top, right - 8.0, bottom), rgb(PALETTE.selected), 5.0);
            }
            let mut left = 15.0;
            if let Some(icon) = row.icon {
                self.icons
                    .draw(target, icon, r(13.0, top, 35.0, bottom), 0.85);
                left = 43.0;
            }
            let end = right - row.label_end();
            text(
                &row.label.encode_utf16().collect::<Vec<_>>(),
                r(left, top, end, bottom),
                &self.text,
                color,
            );
            match row.kind {
                RowKind::Switch(on) => {
                    let middle = (top + bottom) * 0.5;
                    let pill = r(right - 43.0, middle - 7.5, right - 15.0, middle + 7.5);
                    fill(pill, if on { rgb(PALETTE.accent) } else { TRACK }, 7.5);
                    let x = right - if on { 22.5 } else { 35.5 };
                    fill(
                        r(x - 5.0, middle - 5.0, x + 5.0, middle + 5.0),
                        rgb(if on { PALETTE.surface } else { PALETTE.text }),
                        5.0,
                    );
                }
                RowKind::Choice(true) => {
                    let marker = r(right - 31.0, top, right - 13.0, bottom);
                    self.icons.draw(target, Icon::Check, marker, 1.0);
                }
                RowKind::Page => {
                    let marker = r(right - 31.0, top, right - 13.0, bottom);
                    self.icons.draw(target, Icon::Chevron, marker, 0.75);
                }
                _ => {}
            }
            for (control, (icon, command)) in row.controls.iter().enumerate() {
                let x = right - row.control_left(control);
                let area = r(x, top + 2.0, x + CONTROL, bottom - 2.0);
                let hot = highlight == Some(MenuHit::Control(index, control));
                if command.is_some() && (hot || row.kind == RowKind::Stepper) {
                    let color = if hot { 0x4a4a4e } else { 0x262628 };
                    fill(area, rgb(color), 5.0);
                }
                let opacity = match command {
                    None => 0.25,
                    Some(_) if hot || active || row.kind == RowKind::Stepper => 0.9,
                    Some(_) => 0.45,
                };
                self.icons.draw(target, *icon, area, opacity);
            }
            if !row.detail.is_empty() {
                let detail = row.detail.encode_utf16().collect::<Vec<_>>();
                if row.kind == RowKind::Stepper {
                    let area = r(right - 110.0, top, right - 40.0, bottom);
                    text(&detail, area, &self.value, rgb(PALETTE.text));
                } else {
                    let (tail, color) = match row.kind {
                        RowKind::Text => (15.0, PALETTE.text),
                        RowKind::Action => (17.0, PALETTE.muted),
                        _ => (35.0, PALETTE.muted),
                    };
                    let area = r(end + 2.0, top, right - tail, bottom);
                    text(&detail, area, &self.detail, rgb(color));
                }
            }
        }
        if rows.len() > layout.visible_rows {
            let top = HEADER + 1.0;
            let track = layout.visible_rows as f32 * ROW - 3.0;
            let thumb_top = top + track * first as f32 / rows.len() as f32;
            let thumb_bottom = thumb_top + track * layout.visible_rows as f32 / rows.len() as f32;
            fill(
                r(right - 4.0, thumb_top, right - 2.0, thumb_bottom),
                TRACK,
                1.0,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_stays_in_the_client_and_hits_the_visible_rows() {
        for dpi in [1.0, 1.5, 2.0] {
            for (width, height) in [(100, 100), (280, 200), (880, 500), (3840, 2160)] {
                let client = RECT {
                    left: 5,
                    top: 7,
                    right: width + 5,
                    bottom: height + 7,
                };
                let dock = PanelLayout::new(client, dpi).unwrap();
                let menu = MenuLayout::new(client, &dock, 32).unwrap();
                assert!(menu.origin.x >= client.left && menu.origin.y >= client.top);
                assert!(menu.origin.x + menu.size.cx <= client.right);
                assert!(menu.origin.y + menu.size.cy <= client.bottom);
                let row = POINT {
                    x: menu.size.cx / 2,
                    y: (53.0 * menu.scale).round() as i32,
                };
                assert_eq!(menu.hit(row, 10, 32, true), Some(MenuHit::Row(10)));
                assert_eq!(menu.hit(row, 32, 32, true), None);
            }
        }
    }

    #[test]
    fn row_buttons_do_not_overlap_and_ends_are_off() {
        let stepper = MenuRow::stepper("Zoom", "100 %", None, Some(MenuCommand::Rotate));
        assert_eq!(stepper.control_at(130.0), Some(0));
        assert_eq!(stepper.control_at(75.0), None);
        assert_eq!(stepper.control_at(20.0), Some(1));
        let item = MenuRow::item("a.mp4", true, 0, 2);
        let hits: Vec<_> = [90.0, 60.0, 30.0, 5.0].map(|x| item.control_at(x)).into();
        assert_eq!(hits, [Some(0), Some(1), Some(2), None]);
        assert_eq!(item.controls[0].1, None);
        assert_eq!(item.controls[1].1, Some(MenuCommand::MoveItem(0, 1)));
        assert!(item.label_end() >= item.control_left(0));
    }
}

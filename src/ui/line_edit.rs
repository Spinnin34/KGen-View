//! Text editing drawn by the viewer, for the search bar, the page number and the form fields of
//! the PDF reader.

use windows::Win32::{
    Foundation::POINT,
    Graphics::{
        Direct2D::{
            D2D1_ANTIALIAS_MODE_ALIASED, D2D1_DRAW_TEXT_OPTIONS_NONE, ID2D1RenderTarget,
            ID2D1SolidColorBrush,
        },
        DirectWrite::{
            DWRITE_FACTORY_TYPE_SHARED, DWRITE_HIT_TEST_METRICS, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_LEADING,
            DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
            IDWriteTextLayout,
        },
    },
    UI::Input::KeyboardAndMouse::{
        VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_RIGHT, VK_UP,
    },
};

use super::{
    layout::PxRect,
    overlay::{color, ellipse},
};

/// What the owner of the text has to do after a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditKey {
    Ignored,
    Moved,
    Changed,
    Copy,
    Cut,
    Paste,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct LineEdit {
    text: String,
    /// Byte positions, always between two characters.
    caret: usize,
    anchor: usize,
    multiline: bool,
    /// First half of a character that arrives in two messages.
    high: Option<u16>,
}

impl LineEdit {
    pub fn new(text: &str, multiline: bool) -> Self {
        let mut edit = Self {
            multiline,
            ..Self::default()
        };
        edit.insert(text);
        edit.select_all();
        edit
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn select_all(&mut self) {
        (self.anchor, self.caret) = (0, self.text.len());
    }

    fn range(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn selected(&self) -> &str {
        let (start, end) = self.range();
        &self.text[start..end]
    }

    /// Replaces the selection.
    pub fn insert(&mut self, value: &str) {
        let clean: String = value
            .replace("\r\n", "\n")
            .chars()
            .map(|c| if c == '\r' { '\n' } else { c })
            .map(|c| if c == '\t' { ' ' } else { c })
            .filter_map(|c| match c {
                '\n' if self.multiline => Some(c),
                '\n' => Some(' '),
                c => (!c.is_control()).then_some(c),
            })
            .collect();
        let (start, end) = self.range();
        self.text.replace_range(start..end, &clean);
        self.caret = start + clean.len();
        self.anchor = self.caret;
    }

    /// Adds what `WM_CHAR` brings. Returns whether the text changed.
    pub fn char(&mut self, unit: u16) -> bool {
        if (0xd800..0xdc00).contains(&unit) {
            self.high = Some(unit);
            return false;
        }
        let units = [self.high.take().unwrap_or(0), unit];
        let units = if units[0] == 0 { &units[1..] } else { &units };
        let Some(Ok(value)) = char::decode_utf16(units.iter().copied()).next() else {
            return false;
        };
        if value.is_control() {
            return false;
        }
        self.insert(value.encode_utf8(&mut [0; 4]));
        true
    }

    fn before(&self, position: usize, word: bool) -> usize {
        let head = &self.text[..position];
        if !word {
            return head.char_indices().next_back().map_or(0, |(at, _)| at);
        }
        let trimmed = head.trim_end();
        trimmed
            .char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(at, c)| at + c.len_utf8())
    }

    fn after(&self, position: usize, word: bool) -> usize {
        let tail = &self.text[position..];
        if !word {
            return position + tail.chars().next().map_or(0, char::len_utf8);
        }
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        position + tail.len() - tail[end..].trim_start().len()
    }

    fn line_start(&self, position: usize) -> usize {
        self.text[..position].rfind('\n').map_or(0, |at| at + 1)
    }

    fn line_end(&self, position: usize) -> usize {
        self.text[position..]
            .find('\n')
            .map_or(self.text.len(), |at| position + at)
    }

    /// The same column of the previous or next line.
    fn other_line(&self, down: bool) -> usize {
        let start = self.line_start(self.caret);
        let column = self.text[start..self.caret].chars().count();
        let target = if down {
            let end = self.line_end(self.caret);
            if end == self.text.len() {
                return end;
            }
            end + 1
        } else {
            if start == 0 {
                return 0;
            }
            self.line_start(start - 1)
        };
        let line = &self.text[target..self.line_end(target)];
        target
            + line
                .char_indices()
                .nth(column)
                .map_or(line.len(), |(at, _)| at)
    }

    pub fn key(&mut self, key: u32, ctrl: bool, shift: bool) -> EditKey {
        let is = |code: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY| {
            key == u32::from(code.0)
        };
        let (start, end) = self.range();
        let selected = start != end;
        let target = if is(VK_LEFT) {
            if selected && !shift && !ctrl {
                start
            } else {
                self.before(self.caret, ctrl)
            }
        } else if is(VK_RIGHT) {
            if selected && !shift && !ctrl {
                end
            } else {
                self.after(self.caret, ctrl)
            }
        } else if is(VK_HOME) {
            if ctrl { 0 } else { self.line_start(self.caret) }
        } else if is(VK_END) {
            if ctrl {
                self.text.len()
            } else {
                self.line_end(self.caret)
            }
        } else if self.multiline && (is(VK_UP) || is(VK_DOWN)) {
            self.other_line(is(VK_DOWN))
        } else {
            return self.edit_key(key, ctrl);
        };
        self.caret = target;
        if !shift {
            self.anchor = target;
        }
        EditKey::Moved
    }

    fn edit_key(&mut self, key: u32, ctrl: bool) -> EditKey {
        let erase = key == u32::from(VK_BACK.0);
        if erase || key == u32::from(VK_DELETE.0) {
            if self.caret == self.anchor {
                self.anchor = if erase {
                    self.before(self.caret, ctrl)
                } else {
                    self.after(self.caret, ctrl)
                };
            }
            if self.caret == self.anchor {
                return EditKey::Moved;
            }
            self.insert("");
            return EditKey::Changed;
        }
        match key {
            0x41 if ctrl => {
                self.select_all();
                EditKey::Moved
            }
            0x43 if ctrl => EditKey::Copy,
            0x56 if ctrl => EditKey::Paste,
            0x58 if ctrl => EditKey::Cut,
            _ => EditKey::Ignored,
        }
    }

    fn units(&self, position: usize) -> u32 {
        self.text[..position].encode_utf16().count() as u32
    }

    fn position(&self, units: u32) -> usize {
        let mut count = 0;
        for (at, value) in self.text.char_indices() {
            if count >= units {
                return at;
            }
            count += value.len_utf16() as u32;
        }
        self.text.len()
    }
}

/// Colors and font of the text.
pub(crate) struct EditStyle<'a> {
    pub format: &'a IDWriteTextFormat,
    pub text: u32,
    pub accent: u32,
    /// Shown while there is no text.
    pub hint: &'a str,
    pub hint_color: u32,
    pub scale: f32,
}

/// The text together with its place on screen.
#[derive(Default)]
pub(crate) struct EditBox {
    pub line: LineEdit,
    pub area: PxRect,
    scroll: (f32, f32),
    layout: Option<IDWriteTextLayout>,
}

impl EditBox {
    pub fn new(text: &str, multiline: bool) -> Self {
        Self {
            line: LineEdit::new(text, multiline),
            ..Default::default()
        }
    }

    fn layout(&self, text: &str, format: &IDWriteTextFormat) -> Option<IDWriteTextLayout> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let area = self.area;
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()?;
            let layout = factory
                .CreateTextLayout(
                    &units,
                    format,
                    (area.right - area.left).max(1.0),
                    (area.bottom - area.top).max(1.0),
                )
                .ok()?;
            layout
                .SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)
                .ok()?;
            layout
                .SetParagraphAlignment(if self.line.multiline {
                    DWRITE_PARAGRAPH_ALIGNMENT_NEAR
                } else {
                    DWRITE_PARAGRAPH_ALIGNMENT_CENTER
                })
                .ok()?;
            layout.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP).ok()?;
            Some(layout)
        }
    }

    pub fn draw(
        &mut self,
        target: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        area: PxRect,
        style: &EditStyle<'_>,
        caret_visible: bool,
    ) {
        self.area = area;
        let empty = self.line.text.is_empty();
        let shown = if empty { style.hint } else { &self.line.text };
        let Some(layout) = self.layout(shown, style.format) else {
            return;
        };
        let caret_units = self.line.units(self.line.caret);
        let (mut x, mut y) = (0.0, 0.0);
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        if unsafe { layout.HitTestTextPosition(caret_units, false, &mut x, &mut y, &mut metrics) }
            .is_err()
        {
            return;
        }
        // Keep the caret inside.
        let caret_width = (1.2 * style.scale).round().max(1.0);
        let follow = |scroll: f32, start: f32, end: f32, room: f32| {
            scroll.min(start).max(end - room).max(0.0)
        };
        self.scroll.0 = follow(self.scroll.0, x, x + caret_width, area.right - area.left);
        self.scroll.1 = if self.line.multiline {
            follow(self.scroll.1, y, y + metrics.height, area.bottom - area.top)
        } else {
            0.0
        };
        let origin = ellipse(area.left - self.scroll.0, area.top - self.scroll.1, 0.0).point;
        unsafe {
            target.PushAxisAlignedClip(&area.as_d2d(), D2D1_ANTIALIAS_MODE_ALIASED);
        }
        let (start, end) = self.line.range();
        if start != end && !empty {
            let (start, end) = (self.line.units(start), self.line.units(end));
            let mut boxes = vec![DWRITE_HIT_TEST_METRICS::default(); 256];
            let mut count = 0;
            let found = unsafe {
                layout.HitTestTextRange(
                    start,
                    end - start,
                    origin.X,
                    origin.Y,
                    Some(&mut boxes),
                    &mut count,
                )
            };
            if found.is_ok() {
                unsafe { brush.SetColor(&color(style.accent, 0.35)) };
                for part in boxes.iter().take(count as usize) {
                    let rect = PxRect::new(
                        part.left,
                        part.top,
                        part.left + part.width,
                        part.top + part.height,
                    );
                    unsafe { target.FillRectangle(&rect.as_d2d(), brush) };
                }
            }
        }
        unsafe {
            brush.SetColor(&color(
                if empty { style.hint_color } else { style.text },
                1.0,
            ));
            target.DrawTextLayout(origin, &layout, brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            if caret_visible {
                brush.SetColor(&color(style.accent, 1.0));
                let left = (origin.X + x).round();
                let caret = PxRect::new(
                    left,
                    origin.Y + y,
                    left + caret_width,
                    origin.Y + y + metrics.height,
                );
                target.FillRectangle(&caret.as_d2d(), brush);
            }
            target.PopAxisAlignedClip();
        }
        self.layout = Some(layout);
    }

    /// Moves the caret with the mouse.
    pub fn point(&mut self, point: POINT, extend: bool) {
        let Some(layout) = &self.layout else {
            return;
        };
        let (mut trailing, mut inside) = Default::default();
        let mut metrics = DWRITE_HIT_TEST_METRICS::default();
        let hit = unsafe {
            layout.HitTestPoint(
                point.x as f32 - self.area.left + self.scroll.0,
                point.y as f32 - self.area.top + self.scroll.1,
                &mut trailing,
                &mut inside,
                &mut metrics,
            )
        };
        if hit.is_err() {
            return;
        }
        let units = metrics.textPosition
            + if trailing.as_bool() {
                metrics.length
            } else {
                0
            };
        self.line.caret = self.line.position(units);
        if !extend {
            self.line.anchor = self.line.caret;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: u32 = VK_LEFT.0 as u32;
    const RIGHT: u32 = VK_RIGHT.0 as u32;
    const BACK: u32 = VK_BACK.0 as u32;

    #[test]
    fn typing_replaces_the_selection_and_joins_surrogates() {
        let mut edit = LineEdit::new("12", false);
        assert_eq!(edit.selected(), "12");
        assert!(edit.char(u16::from(b'7')));
        assert_eq!(edit.text(), "7");
        let mut units = [0; 2];
        '𝄞'.encode_utf16(&mut units);
        assert!(!edit.char(units[0]));
        assert!(edit.char(units[1]));
        assert_eq!(edit.text(), "7𝄞");
        // Control characters of the shortcuts are not text.
        assert!(!edit.char(6));
        assert_eq!(edit.key(BACK, false, false), EditKey::Changed);
        assert_eq!(edit.text(), "7");
    }

    #[test]
    fn words_and_accents_are_whole_steps() {
        let mut edit = LineEdit::new("año nuevo feliz", false);
        edit.key(RIGHT, false, false);
        edit.key(LEFT, true, false);
        edit.key(LEFT, true, true);
        assert_eq!(edit.selected(), "nuevo ");
        assert_eq!(edit.key(BACK, false, false), EditKey::Changed);
        assert_eq!(edit.text(), "año feliz");
        edit.key(u32::from(VK_HOME.0), false, false);
        edit.key(RIGHT, false, false);
        edit.key(RIGHT, false, true);
        assert_eq!(edit.selected(), "ñ");
        edit.key(BACK, false, false);
        edit.key(BACK, true, false);
        assert_eq!(edit.text(), "o feliz");
        assert_eq!(edit.key(BACK, false, false), EditKey::Moved);
        assert_eq!(edit.key(0x43, true, false), EditKey::Copy);
        assert_eq!(edit.key(0x43, false, false), EditKey::Ignored);
    }

    #[test]
    fn lines_keep_the_column() {
        let mut edit = LineEdit::new("uno\r\ndos tres\rx", true);
        assert_eq!(edit.text(), "uno\ndos tres\nx");
        let (up, down) = (u32::from(VK_UP.0), u32::from(VK_DOWN.0));
        edit.key(u32::from(VK_HOME.0), true, false);
        edit.key(RIGHT, false, false);
        edit.key(RIGHT, false, false);
        edit.key(down, false, false);
        edit.char(u16::from(b'!'));
        assert_eq!(edit.text(), "uno\ndo!s tres\nx");
        edit.key(down, false, false);
        edit.char(u16::from(b'?'));
        edit.key(up, false, false);
        edit.char(u16::from(b'-'));
        assert_eq!(edit.text(), "uno\ndo-!s tres\nx?");
        // One line fields turn line breaks into spaces.
        assert_eq!(LineEdit::new("a\nb", false).text(), "a b");
    }
}

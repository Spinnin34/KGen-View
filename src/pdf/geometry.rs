//! Coordinates of a page. PDFium reports user space, whose origin depends on the crop box and on
//! the rotation stored in the page. The viewer only sees display space: points from the top-left
//! corner of the page as it is shown before the reader rotates it.

/// A rectangle in display space. `top` is above `bottom` and has the smaller value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PageRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl PageRect {
    pub fn new(x1: f32, y1: f32, x2: f32, y2: f32) -> Self {
        Self {
            left: x1.min(x2),
            top: y1.min(y2),
            right: x1.max(x2),
            bottom: y1.max(y2),
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        self.left < other.right
            && other.left < self.right
            && self.top < other.bottom
            && other.top < self.bottom
    }

    /// Whether it is inside `other`. Without `whole`, sharing some part is enough.
    pub fn is_inside(&self, other: &Self, whole: bool) -> bool {
        const EDGE: f32 = 1.0;
        if !whole {
            return self.overlaps(other);
        }
        self.left >= other.left - EDGE
            && self.right <= other.right + EDGE
            && self.top >= other.top - EDGE
            && self.bottom <= other.bottom + EDGE
    }

    pub fn union(&self, other: &Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }

    /// Turns the rectangle clockwise together with a page of the given size.
    pub fn rotated(&self, size: (f32, f32), quarters: u16) -> Self {
        let (x1, y1) = rotate_point((self.left, self.top), size, quarters);
        let (x2, y2) = rotate_point((self.right, self.bottom), size, quarters);
        Self::new(x1, y1, x2, y2)
    }
}

/// Turns a point clockwise together with a page of the given size.
pub(crate) fn rotate_point((x, y): (f32, f32), (w, h): (f32, f32), quarters: u16) -> (f32, f32) {
    match quarters % 4 {
        1 => (h - y, x),
        2 => (w - x, h - y),
        3 => (y, w - x),
        _ => (x, y),
    }
}

/// Undoes `rotate_point`. The size is the one of the page before turning it.
pub(crate) fn unrotate_point(point: (f32, f32), (w, h): (f32, f32), quarters: u16) -> (f32, f32) {
    let turned = if quarters % 2 == 1 { (h, w) } else { (w, h) };
    rotate_point(point, turned, 4 - quarters % 4)
}

/// Joins the boxes of consecutive characters into one rectangle for each line. Lines are vertical
/// in turned pages.
pub(crate) fn line_rects(boxes: impl IntoIterator<Item = PageRect>) -> Vec<PageRect> {
    let mut lines: Vec<PageRect> = Vec::new();
    let mut last = PageRect::default();
    for rect in boxes {
        let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
        if width <= 0.0 && height <= 0.0 {
            continue;
        }
        if let Some(line) = lines.last_mut() {
            let across = line.bottom.min(rect.bottom) - line.top.max(rect.top);
            let line_height = line.bottom - line.top;
            let gap = (rect.left - line.right).max(line.left - rect.right);
            // A long jump sideways is another column.
            let same_row =
                across > height.min(line_height) * 0.5 && gap < line_height.min(height * 2.0) * 3.0;
            let last_width = last.right - last.left;
            let along = last.right.min(rect.right) - last.left.max(rect.left);
            let jump = (rect.top - last.bottom).max(last.top - rect.bottom);
            let same_column = along > width.min(last_width) * 0.5
                && jump < width * 0.5
                && line.right - line.left < last_width.max(width) * 1.5;
            if same_row || same_column {
                *line = line.union(&rect);
                last = rect;
                continue;
            }
        }
        lines.push(rect);
        last = rect;
    }
    lines
}

/// Where the user space of a page is in display space.
#[derive(Clone, Copy, Debug)]
pub(super) struct PageSpace {
    /// Left and top edges of the visible box, in user space.
    pub origin: (f32, f32),
    /// Size of that box before the rotation stored in the page.
    pub size: (f32, f32),
    pub quarters: u16,
}

impl PageSpace {
    pub fn point(&self, x: f32, y: f32) -> (f32, f32) {
        rotate_point(
            (x - self.origin.0, self.origin.1 - y),
            self.size,
            self.quarters,
        )
    }

    pub fn rect(&self, left: f32, bottom: f32, right: f32, top: f32) -> PageRect {
        let (x1, y1) = self.point(left, top);
        let (x2, y2) = self.point(right, bottom);
        PageRect::new(x1, y1, x2, y2)
    }

    /// Left, bottom, right and top in user space.
    pub fn user_rect(&self, rect: &PageRect) -> (f32, f32, f32, f32) {
        let user = |x, y| {
            let (x, y) = unrotate_point((x, y), self.size, self.quarters);
            (x + self.origin.0, self.origin.1 - y)
        };
        let (x1, y1) = user(rect.left, rect.top);
        let (x2, y2) = user(rect.right, rect.bottom);
        (x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turning_a_page_can_be_undone() {
        let size = (100.0, 200.0);
        for quarters in 0..4 {
            let turned = rotate_point((10.0, 30.0), size, quarters);
            assert_eq!(unrotate_point(turned, size, quarters), (10.0, 30.0));
        }
        // The top-left corner goes to the top-right one.
        assert_eq!(rotate_point((0.0, 0.0), size, 1), (200.0, 0.0));
        let rect = PageRect::new(10.0, 20.0, 30.0, 40.0).rotated(size, 1);
        assert_eq!(rect, PageRect::new(160.0, 10.0, 180.0, 30.0));
    }

    #[test]
    fn user_space_follows_the_crop_box_and_the_page_rotation() {
        for quarters in 0..4 {
            let space = PageSpace {
                origin: (50.0, 750.0),
                size: (400.0, 600.0),
                quarters,
            };
            let rect = space.rect(60.0, 700.0, 90.0, 740.0);
            assert_eq!(space.user_rect(&rect), (60.0, 700.0, 90.0, 740.0));
        }
        let plain = PageSpace {
            origin: (50.0, 750.0),
            size: (400.0, 600.0),
            quarters: 0,
        };
        assert_eq!(plain.point(50.0, 750.0), (0.0, 0.0));
    }

    #[test]
    fn characters_join_by_line_and_column() {
        let char_box = |x: f32, y: f32| PageRect::new(x, y, x + 5.0, y + 10.0);
        let lines = line_rects([
            char_box(0.0, 0.0),
            char_box(6.0, 1.0),
            PageRect::default(),
            char_box(0.0, 14.0),
            char_box(300.0, 14.0),
        ]);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], PageRect::new(0.0, 0.0, 11.0, 11.0));
        let turned =
            (0..5).map(|i| PageRect::new(20.0, i as f32 * 6.0, 32.0, i as f32 * 6.0 + 5.0));
        assert_eq!(line_rects(turned), [PageRect::new(20.0, 0.0, 32.0, 29.0)]);
    }
}

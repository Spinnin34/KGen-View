use super::layout::PxRect;
use windows::Win32::Foundation::POINT;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Open,
    Thumbnails,
    Bookmarks,
    Search,
    Previous,
    Page,
    Next,
    ZoomOut,
    Actual,
    ZoomIn,
    FitWidth,
    FitPage,
    Facing,
    Rotate,
    Save,
    SaveAs,
    EditForm,
    Print,
    Info,
    Fullscreen,
    Update,
}

const DOCUMENT: &[Action] = &[
    Action::Open,
    Action::Thumbnails,
    Action::Bookmarks,
    Action::Search,
];
const PAGES: &[Action] = &[Action::Previous, Action::Page, Action::Next];
const ZOOM: &[Action] = &[Action::ZoomOut, Action::Actual, Action::ZoomIn];
const VIEW: &[Action] = &[
    Action::FitWidth,
    Action::FitPage,
    Action::Facing,
    Action::Rotate,
];
const TOOLS: &[Action] = &[
    Action::EditForm,
    Action::Save,
    Action::SaveAs,
    Action::Print,
    Action::Info,
    Action::Fullscreen,
];

impl Action {
    pub fn label(self, spanish: bool) -> &'static str {
        match (self, spanish) {
            (Self::Open, true) => "Abrir",
            (Self::Open, false) => "Open",
            (Self::Thumbnails, true) => "Páginas",
            (Self::Thumbnails, false) => "Pages",
            (Self::Bookmarks, true) => "Índice",
            (Self::Bookmarks, false) => "Outline",
            (Self::Search, true) => "Buscar",
            (Self::Search, false) => "Search",
            (Self::Previous, true) => "Página anterior",
            (Self::Previous, false) => "Previous page",
            (Self::Page, true) => "Ir a la página",
            (Self::Page, false) => "Go to page",
            (Self::Next, true) => "Página siguiente",
            (Self::Next, false) => "Next page",
            (Self::ZoomOut, true) => "Alejar",
            (Self::ZoomOut, false) => "Zoom out",
            (Self::Actual, true) => "Tamaño real",
            (Self::Actual, false) => "Actual size",
            (Self::ZoomIn, true) => "Acercar",
            (Self::ZoomIn, false) => "Zoom in",
            (Self::FitWidth, true) => "Ancho",
            (Self::FitWidth, false) => "Width",
            (Self::FitPage, true) => "Ajustar",
            (Self::FitPage, false) => "Fit",
            (Self::Facing, true) => "Doble",
            (Self::Facing, false) => "Spread",
            (Self::Rotate, true) => "Girar",
            (Self::Rotate, false) => "Rotate",
            (Self::Save, true) => "Guardar",
            (Self::Save, false) => "Save",
            (Self::SaveAs, true) => "Guardar como",
            (Self::SaveAs, false) => "Save as…",
            (Self::EditForm, true) => "Campos",
            (Self::EditForm, false) => "Fields",
            (Self::Print, true) => "Imprimir",
            (Self::Print, false) => "Print",
            (Self::Info, _) => "Info",
            (Self::Fullscreen, true) => "Pantalla completa",
            (Self::Fullscreen, false) => "Fullscreen",
            (Self::Update, true) => "Actualizar",
            (Self::Update, false) => "Update",
        }
    }

    pub fn icon(self) -> Option<u16> {
        Some(match self {
            Self::Thumbnails => 0xe80a,
            Self::Bookmarks => 0xe8a4,
            Self::Search => 0xe721,
            Self::Previous => 0xe76b,
            Self::Next => 0xe76c,
            Self::ZoomOut => 0xe738,
            Self::ZoomIn => 0xe710,
            Self::Facing => 0xe736,
            Self::Rotate => 0xe7ad,
            Self::Save => 0xe74e,
            Self::SaveAs => 0xe792,
            Self::EditForm => 0xe70f,
            Self::Print => 0xe749,
            Self::Info => 0xe946,
            Self::Fullscreen => 0xe740,
            Self::Page
            | Self::Actual
            | Self::Update
            | Self::Open
            | Self::FitWidth
            | Self::FitPage => return None,
        })
    }
    fn width_dip(self, expanded: bool) -> f32 {
        match self {
            Self::Page => {
                if expanded {
                    148.0
                } else {
                    96.0
                }
            }
            Self::Actual => 64.0,
            Self::Update => 94.0,
            Self::Open
            | Self::Search
            | Self::Thumbnails
            | Self::Bookmarks
            | Self::Print
            | Self::Save
                if expanded =>
            {
                96.0
            }
            _ => {
                if expanded {
                    38.0
                } else {
                    32.0
                }
            }
        }
    }
}

pub struct Layout {
    pub toolbar: PxRect,
    pub buttons: Vec<(Action, PxRect)>,
    pub groups: Vec<PxRect>,
    pub expanded: bool,
}

impl Layout {
    pub fn from_chrome(toolbar: PxRect, scale: f32, has_update: bool) -> Self {
        let scale = scale.max(1.0);
        let width = (toolbar.right - toolbar.left) / scale;
        let expanded = width >= if has_update { 1480.0 } else { 1380.0 };
        let mut layout = Self {
            toolbar,
            buttons: Vec::with_capacity(21),
            groups: Vec::with_capacity(2),
            expanded,
        };
        let top = toolbar.top + ((toolbar.bottom - toolbar.top - 32.0 * scale) / 2.0).max(0.0);
        let bottom = (top + 32.0 * scale).min(toolbar.bottom);
        if bottom <= top {
            return layout;
        }
        let gap = if expanded { 18.0 } else { 10.0 };
        let mut left = 10.0;
        let mut right = width - left;
        let span = |items: &[Action]| items.iter().map(|a| a.width_dip(expanded)).sum::<f32>();
        let mut place = |items: &[Action], mut x: f32, grouped: bool| {
            let start = x;
            for &action in items {
                let next = x + action.width_dip(expanded);
                let rect = PxRect::new(
                    toolbar.left + x * scale,
                    top,
                    toolbar.left + next * scale,
                    bottom,
                );
                layout.buttons.push((action, rect));
                x = next;
            }
            if grouped {
                layout.groups.push(PxRect::new(
                    toolbar.left + start * scale,
                    top,
                    toolbar.left + x * scale,
                    bottom,
                ));
            }
        };
        if has_update && right - left >= span(&[Action::Update]) {
            right -= span(&[Action::Update]);
            place(&[Action::Update], right, false);
            right -= gap;
        }
        // Keep navigation and zoom together. Compact windows shed secondary
        // tools first, with their commands still available in the main menu.
        let mut middle = span(PAGES);
        let zoom = right - left >= middle + gap + span(ZOOM);
        if zoom {
            middle += gap + span(ZOOM);
        }
        let mut spare = right - left - middle;
        let mut view_count = 0;
        for items in [DOCUMENT, VIEW, TOOLS] {
            let count = (0..=items.len())
                .rev()
                .find(|&n| span(&items[..n]) + gap <= spare)
                .unwrap_or(0);
            if count == 0 {
                continue;
            }
            let items = &items[..count];
            let length = span(items);
            spare -= length + gap;
            if items[0] == Action::Open {
                place(items, left, false);
                left += length + gap;
            } else if items[0] == Action::FitWidth {
                view_count = count;
                middle += length + gap;
            } else {
                right -= length;
                place(items, right, false);
                right -= gap;
            }
        }
        if right - left >= middle {
            let mut x = ((width - middle) / 2.0).max(left).min(right - middle);
            place(PAGES, x, true);
            x += span(PAGES) + gap;
            if zoom {
                place(ZOOM, x, true);
                x += span(ZOOM) + gap;
                place(&VIEW[..view_count], x, false);
            }
        } else if right - left >= Action::Page.width_dip(expanded) {
            place(&[Action::Page], left, true);
        }
        layout.buttons.sort_by(|a, b| a.1.left.total_cmp(&b.1.left));
        layout
    }

    pub fn hit(&self, point: POINT) -> Option<Action> {
        self.buttons
            .iter()
            .find_map(|(action, rect)| rect.contains(point).then_some(*action))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_pdf_toolbar_reserves_update_and_hides_in_fullscreen() {
        for scale in [1.0, 1.25, 2.0] {
            let layout = Layout::from_chrome(
                PxRect::new(0.0, 0.0, 960.0 * scale, 43.0 * scale),
                scale,
                true,
            );
            assert_eq!(layout.buttons.len(), 21);
            assert_eq!(
                layout.buttons.last().map(|item| item.0),
                Some(Action::Update)
            );
            assert!(
                layout
                    .buttons
                    .windows(2)
                    .all(|pair| pair[0].1.right <= pair[1].1.left)
            );
            assert!(
                Layout::from_chrome(PxRect::new(0.0, 0.0, 1920.0, 0.0), scale, true)
                    .buttons
                    .is_empty()
            );
        }
    }
    #[test]
    fn controls_never_overlap_across_window_sizes() {
        for width in 100..2000 {
            for update in [false, true] {
                let layout =
                    Layout::from_chrome(PxRect::new(0.0, 0.0, width as f32, 50.0), 1.0, update);
                assert!(
                    layout
                        .buttons
                        .iter()
                        .all(|(_, r)| r.left >= 0.0 && r.right <= width as f32)
                );
                assert!(
                    layout
                        .buttons
                        .windows(2)
                        .all(|p| p[0].1.right <= p[1].1.left)
                );
                if width >= 960 {
                    assert_eq!(layout.buttons.len(), 20 + usize::from(update));
                }
            }
        }
    }
    #[test]
    fn toolbar_buttons_stay_within_toolbar() {
        let toolbar = PxRect::new(0.0, 0.0, 1920.0, 33.0);
        let layout = Layout::from_chrome(toolbar, 1.0, false);
        assert!(!layout.buttons.is_empty());
        for (action, rect) in &layout.buttons {
            assert!(rect.right <= layout.toolbar.right);
            assert!(rect.bottom <= layout.toolbar.bottom);
            let center = POINT {
                x: ((rect.left + rect.right) / 2.0) as i32,
                y: ((rect.top + rect.bottom) / 2.0) as i32,
            };
            assert_eq!(layout.hit(center), Some(*action));
        }
    }
}

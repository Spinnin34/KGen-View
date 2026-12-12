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

const GROUPS: &[&[Action]] = &[
    &[Action::Open, Action::Thumbnails, Action::Bookmarks],
    &[Action::Previous, Action::Page, Action::Next],
    &[
        Action::ZoomOut,
        Action::Actual,
        Action::ZoomIn,
        Action::FitWidth,
        Action::FitPage,
    ],
    &[Action::Facing, Action::Rotate, Action::Fullscreen],
    &[
        Action::Search,
        Action::EditForm,
        Action::Save,
        Action::SaveAs,
        Action::Print,
        Action::Info,
    ],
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
            (Self::SaveAs, true) => "Guardar…",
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
            Self::Open => 0xe8e5,
            Self::Thumbnails => 0xe80a,
            Self::Bookmarks => 0xe8a4,
            Self::Search => 0xe721,
            Self::Previous => 0xe76b,
            Self::Next => 0xe76c,
            Self::ZoomOut => 0xe738,
            Self::ZoomIn => 0xe710,
            Self::FitWidth => 0xe9a9,
            Self::FitPage => 0xe8a5,
            Self::Facing => 0xe736,
            Self::Rotate => 0xe7ad,
            Self::Save => 0xe74e,
            Self::SaveAs => 0xe792,
            Self::EditForm => 0xe70f,
            Self::Print => 0xe749,
            Self::Info => 0xe946,
            Self::Fullscreen => 0xe740,
            Self::Page | Self::Actual | Self::Update => return None,
        })
    }
    fn width_dip(self, expanded: bool) -> f32 {
        match self {
            Self::Page => 96.0,
            Self::Actual => 62.0,
            Self::Update => 86.0,
            Self::Open
            | Self::Search
            | Self::Thumbnails
            | Self::Bookmarks
            | Self::Print
            | Self::Save
                if expanded =>
            {
                86.0
            }
            _ => 32.0,
        }
    }
}

pub struct Layout {
    pub toolbar: PxRect,
    pub buttons: Vec<(Action, PxRect)>,
    pub separators: Vec<f32>,
}

impl Layout {
    pub fn from_chrome(toolbar: PxRect, scale: f32, has_update: bool) -> Self {
        let scale = scale.max(1.0);
        let pad = 8.0 * scale;
        let gap = 2.0 * scale;
        let group_gap = 12.0 * scale;
        let mut buttons = Vec::new();
        let mut separators = Vec::new();
        let mut x = toolbar.left + pad;
        let mut end = toolbar.right - pad;
        let top = toolbar.top + 5.0 * scale;
        let bottom = toolbar.bottom - 5.0 * scale;
        if bottom > top {
            let update = Action::Update.width_dip(false) * scale;
            if has_update && end - x >= update {
                buttons.push((Action::Update, PxRect::new(end - update, top, end, bottom)));
                end -= update + group_gap;
            }
            let expanded = end - x >= 1250.0 * scale;
            for group in GROUPS {
                let start = x;
                if !buttons.is_empty() && x > toolbar.left + pad {
                    x += group_gap;
                }
                let before = buttons.len();
                for &action in *group {
                    let width = action.width_dip(expanded) * scale;
                    if x + width > end {
                        break;
                    }
                    buttons.push((action, PxRect::new(x, top, x + width, bottom)));
                    x += width + gap;
                }
                if buttons.len() == before {
                    x = start;
                } else if start > toolbar.left + pad {
                    separators.push(start + group_gap * 0.5);
                }
            }
            if has_update && !buttons.is_empty() && buttons[0].0 == Action::Update {
                buttons.rotate_left(1);
            }
        }
        Self {
            toolbar,
            buttons,
            separators,
        }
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

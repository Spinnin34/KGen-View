use super::layout::PxRect;
use windows::Win32::Foundation::{POINT, RECT};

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
            (Self::Previous, _) => "‹",
            (Self::Page, _) => "1 / 1",
            (Self::Next, _) => "›",
            (Self::ZoomOut, _) => "−",
            (Self::Actual, _) => "100%",
            (Self::ZoomIn, _) => "+",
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
            (Self::Fullscreen, _) => "⛶",
            (Self::Update, true) => "Actualizar",
            (Self::Update, false) => "Update",
        }
    }

    fn width_dip(self) -> f32 {
        match self {
            Self::Previous | Self::Next | Self::ZoomOut | Self::ZoomIn | Self::Fullscreen => 26.0,
            Self::Page | Self::Actual => 54.0,
            Self::Info => 42.0,
            Self::SaveAs | Self::Print | Self::Update => 64.0,
            _ => 56.0,
        }
    }
}

pub struct Layout {
    pub toolbar: PxRect,
    pub buttons: Vec<(Action, PxRect)>,
    pub separators: Vec<f32>,
    pub content: PxRect,
}

impl Layout {
    pub fn from_chrome(toolbar: PxRect, content: PxRect, scale: f32, has_update: bool) -> Self {
        let scale = scale.max(1.0);
        let pad_x = 8.0 * scale;
        let gap = 3.0 * scale;
        let group_gap = 10.0 * scale;
        let btn_h = (24.0 * scale).min((toolbar.bottom - toolbar.top - 4.0 * scale).max(18.0));
        let top = toolbar.top + ((toolbar.bottom - toolbar.top - btn_h) * 0.5).max(0.0);

        let mut buttons = Vec::with_capacity(20);
        let mut separators = Vec::new();
        let mut x = toolbar.left + pad_x;
        let max_x = toolbar.right - pad_x;

        for (group_idx, group) in GROUPS.iter().enumerate() {
            if group_idx > 0 && x + group_gap < max_x {
                separators.push(x + group_gap * 0.5);
                x += group_gap;
            }
            for &action in *group {
                let w = action.width_dip() * scale;
                if x + w > max_x {
                    break;
                }
                buttons.push((action, PxRect::new(x, top, x + w, top + btn_h)));
                x += w + gap;
            }
        }

        if has_update {
            let w = Action::Update.width_dip() * scale;
            if x + group_gap + w <= max_x {
                separators.push(x + group_gap * 0.5);
                x += group_gap;
                buttons.push((Action::Update, PxRect::new(x, top, x + w, top + btn_h)));
            }
        }

        Self {
            toolbar,
            buttons,
            separators,
            content,
        }
    }

    pub fn new(client: RECT, scale: f32) -> Self {
        let width = client.right.max(1) as f32;
        let height = client.bottom.max(1) as f32;
        let scale = scale.max(1.0);
        let toolbar_h = 33.0 * scale;
        let status_h = 20.0 * scale;
        let toolbar = PxRect::new(0.0, 0.0, width, toolbar_h.min(height));
        let content = PxRect::new(
            0.0,
            toolbar.bottom,
            width,
            (height - status_h).max(toolbar.bottom),
        );
        Self::from_chrome(toolbar, content, scale, false)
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
    fn toolbar_buttons_stay_within_toolbar_and_above_content() {
        let layout = Layout::new(
            RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 900,
            },
            1.0,
        );
        assert!(!layout.buttons.is_empty());
        for (action, rect) in &layout.buttons {
            assert!(rect.right <= layout.toolbar.right);
            assert!(rect.bottom <= layout.content.top);
            let center = POINT {
                x: ((rect.left + rect.right) / 2.0) as i32,
                y: ((rect.top + rect.bottom) / 2.0) as i32,
            };
            assert_eq!(layout.hit(center), Some(*action));
        }
    }
}

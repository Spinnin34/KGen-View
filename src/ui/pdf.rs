use super::layout::PxRect;
use windows::Win32::Foundation::{POINT, RECT};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    Thumbnails,
    Bookmarks,
    Search,
    Previous,
    Page,
    Next,
    ZoomOut,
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

const ACTIONS: &[Action] = &[
    Action::Open,
    Action::Thumbnails,
    Action::Bookmarks,
    Action::Search,
    Action::Previous,
    Action::Page,
    Action::Next,
    Action::ZoomOut,
    Action::ZoomIn,
    Action::FitWidth,
    Action::FitPage,
    Action::Facing,
    Action::Rotate,
    Action::Save,
    Action::SaveAs,
    Action::EditForm,
    Action::Print,
    Action::Info,
    Action::Fullscreen,
    Action::Update,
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
            (Self::Page, _) => "#",
            (Self::Next, _) => "›",
            (Self::ZoomOut, _) => "−",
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
}

pub struct Layout {
    pub buttons: Vec<(Action, PxRect)>,
    pub content: PxRect,
}

impl Layout {
    pub fn new(client: RECT, scale: f32) -> Self {
        let width = client.right.max(1) as f32;
        let height = client.bottom.max(1) as f32;
        let scale = scale.max(1.0);
        let gap = 4.0 * scale;
        let button_width = 66.0 * scale;
        let button_height = 30.0 * scale;
        let columns = (((width - gap) / (button_width + gap)) as usize).max(1);
        let mut buttons = Vec::with_capacity(ACTIONS.len());
        for (index, action) in ACTIONS.iter().copied().enumerate() {
            let x = gap + (index % columns) as f32 * (button_width + gap);
            let y = gap + (index / columns) as f32 * (button_height + gap);
            buttons.push((
                action,
                PxRect::new(x, y, (x + button_width).min(width), y + button_height),
            ));
        }
        let top =
            (gap + ACTIONS.len().div_ceil(columns) as f32 * (button_height + gap)).min(height);
        Self {
            buttons,
            content: PxRect::new(0.0, top, width, (height - 28.0 * scale).max(top)),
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
    fn controls_wrap_without_overlapping_the_document() {
        for width in [320, 800, 1920] {
            let layout = Layout::new(
                RECT {
                    left: 0,
                    top: 0,
                    right: width,
                    bottom: 900,
                },
                1.0,
            );
            assert_eq!(layout.buttons.len(), ACTIONS.len());
            for (action, rect) in &layout.buttons {
                assert!(rect.right <= width as f32);
                assert!(rect.bottom <= layout.content.top);
                let center = POINT {
                    x: ((rect.left + rect.right) / 2.0) as i32,
                    y: ((rect.top + rect.bottom) / 2.0) as i32,
                };
                assert!(layout.hit(center) == Some(*action));
            }
        }
    }
}

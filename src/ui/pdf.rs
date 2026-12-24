//! Buttons of the PDF reader: icons, names and places.

use windows::Win32::{
    Foundation::POINT,
    Graphics::{
        Direct2D::{
            Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
            D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_PROPERTIES,
            D2D1_OPACITY_MASK_CONTENT_GRAPHICS, ID2D1Bitmap, ID2D1RenderTarget,
            ID2D1SolidColorBrush,
        },
        Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
    },
};

use super::layout::PxRect;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Sidebar,
    Open,
    Search,
    Previous,
    Next,
    ZoomOut,
    ZoomIn,
    FitWidth,
    FitPage,
    Facing,
    Rotate,
    Highlight,
    Colors,
    Print,
    Save,
    Fullscreen,
    More,
    Update,
    Pages,
    Outline,
    Results,
    Info,
    MatchCase,
    WholeWords,
    FindPrevious,
    FindNext,
    Close,
    Copy,
    LeaveFullscreen,
    /// These two show a value instead of an icon.
    Page,
    Zoom,
}

const ICONS: [&[u8]; Button::Page as usize] = [
    include_bytes!("../../resources/pdf-icons/sidebar.svg"),
    include_bytes!("../../resources/pdf-icons/open.svg"),
    include_bytes!("../../resources/pdf-icons/search.svg"),
    include_bytes!("../../resources/pdf-icons/previous.svg"),
    include_bytes!("../../resources/pdf-icons/next.svg"),
    include_bytes!("../../resources/pdf-icons/zoom-out.svg"),
    include_bytes!("../../resources/pdf-icons/zoom-in.svg"),
    include_bytes!("../../resources/pdf-icons/fit-width.svg"),
    include_bytes!("../../resources/pdf-icons/fit-page.svg"),
    include_bytes!("../../resources/pdf-icons/facing.svg"),
    include_bytes!("../../resources/pdf-icons/rotate.svg"),
    include_bytes!("../../resources/pdf-icons/highlight.svg"),
    include_bytes!("../../resources/pdf-icons/colors.svg"),
    include_bytes!("../../resources/pdf-icons/print.svg"),
    include_bytes!("../../resources/pdf-icons/save.svg"),
    include_bytes!("../../resources/pdf-icons/fullscreen.svg"),
    include_bytes!("../../resources/pdf-icons/more.svg"),
    include_bytes!("../../resources/pdf-icons/update.svg"),
    include_bytes!("../../resources/pdf-icons/pages.svg"),
    include_bytes!("../../resources/pdf-icons/outline.svg"),
    include_bytes!("../../resources/pdf-icons/results.svg"),
    include_bytes!("../../resources/pdf-icons/info.svg"),
    include_bytes!("../../resources/pdf-icons/match-case.svg"),
    include_bytes!("../../resources/pdf-icons/whole-words.svg"),
    include_bytes!("../../resources/pdf-icons/up.svg"),
    include_bytes!("../../resources/pdf-icons/down.svg"),
    include_bytes!("../../resources/pdf-icons/close.svg"),
    include_bytes!("../../resources/pdf-icons/copy.svg"),
    include_bytes!("../../resources/pdf-icons/leave-fullscreen.svg"),
];

const LEFT: &[Button] = &[Button::Sidebar, Button::Open, Button::Search];
const MIDDLE: &[Button] = &[
    Button::Previous,
    Button::Page,
    Button::Next,
    Button::ZoomOut,
    Button::Zoom,
    Button::ZoomIn,
    Button::FitWidth,
    Button::FitPage,
    Button::Facing,
    Button::Rotate,
];
const RIGHT: &[Button] = &[
    Button::Highlight,
    Button::Colors,
    Button::Print,
    Button::Save,
    Button::Fullscreen,
    Button::More,
    Button::Update,
];
/// The first ones leave the bar first when the window is narrow. The menu keeps their commands.
const EXPENDABLE: &[Button] = &[
    Button::Rotate,
    Button::Fullscreen,
    Button::Facing,
    Button::Open,
    Button::Print,
    Button::Colors,
    Button::FitPage,
    Button::FitWidth,
    Button::Highlight,
    Button::ZoomIn,
    Button::ZoomOut,
    Button::Zoom,
    Button::Save,
    Button::Previous,
    Button::Next,
    Button::Update,
    Button::Search,
    Button::Sidebar,
    Button::More,
];
/// A thin line goes before these.
const GROUP_START: &[Button] = &[Button::ZoomOut, Button::FitWidth, Button::FindPrevious];

const SIZE: f32 = 34.0;
const RULE: f32 = 13.0;

impl Button {
    /// Name and shortcut.
    pub fn label(self, spanish: bool) -> (&'static str, &'static str) {
        let (spanish_name, english, shortcut) = match self {
            Self::Sidebar => ("Panel lateral", "Side panel", "Ctrl+B"),
            Self::Open => ("Abrir", "Open", "Ctrl+O"),
            Self::Search => ("Buscar", "Find", "Ctrl+F"),
            Self::Previous => ("Página anterior", "Previous page", "←"),
            Self::Next => ("Página siguiente", "Next page", "→"),
            Self::ZoomOut => ("Alejar", "Zoom out", "Ctrl −"),
            Self::ZoomIn => ("Acercar", "Zoom in", "Ctrl +"),
            Self::FitWidth => ("Ajustar al ancho", "Fit to width", "W"),
            Self::FitPage => ("Ajustar a la página", "Fit the page", "F"),
            Self::Facing => ("Doble página", "Facing pages", "D"),
            Self::Rotate => ("Girar", "Rotate", "R"),
            Self::Highlight => ("Resaltar texto", "Highlight text", "H"),
            Self::Colors => ("Color de la página", "Page color", "N"),
            Self::Print => ("Imprimir", "Print", "Ctrl+P"),
            Self::Save => ("Guardar cambios", "Save changes", "Ctrl+S"),
            Self::Fullscreen => ("Pantalla completa", "Full screen", "F11"),
            Self::LeaveFullscreen => ("Salir de pantalla completa", "Leave full screen", "Esc"),
            Self::More => ("Más opciones", "More options", ""),
            Self::Update => ("Actualizar KGen View", "Update KGen View", ""),
            Self::Pages => ("Páginas", "Pages", ""),
            Self::Outline => ("Índice", "Outline", ""),
            Self::Results => ("Resultados", "Results", ""),
            Self::Info => ("Información", "Information", "I"),
            Self::MatchCase => ("Mayúsculas y minúsculas", "Match case", ""),
            Self::WholeWords => ("Palabras completas", "Whole words", ""),
            Self::FindPrevious => ("Resultado anterior", "Previous result", "Shift+F3"),
            Self::FindNext => ("Resultado siguiente", "Next result", "F3"),
            Self::Close => ("Cerrar", "Close", "Esc"),
            Self::Copy => ("Copiar", "Copy", "Ctrl+C"),
            Self::Page => ("Ir a una página", "Go to a page", "Ctrl+G"),
            Self::Zoom => ("Elegir zoom", "Choose the zoom", ""),
        };
        (if spanish { spanish_name } else { english }, shortcut)
    }
}

/// Width in DIP of the page number that can be edited, and of the whole control.
pub fn page_widths(count: usize) -> (f32, f32) {
    let digits = count.max(1).to_string().len().max(2) as f32;
    let field = digits * 7.5 + 16.0;
    (field, field + digits * 7.5 + 22.0)
}

/// A row of buttons.
#[derive(Clone, Debug, Default)]
pub struct Bar {
    pub area: PxRect,
    pub buttons: Vec<(Button, PxRect)>,
    /// Centers of the thin lines between groups.
    pub rules: Vec<f32>,
    pub page_field: f32,
}

impl Bar {
    fn width(button: Button, pages: usize) -> f32 {
        match button {
            Button::Page => page_widths(pages).1,
            Button::Zoom => 54.0,
            _ => SIZE,
        }
    }

    /// Space of consecutive buttons in DIP.
    fn span(items: &[Button], pages: usize) -> f32 {
        items
            .iter()
            .enumerate()
            .map(|(index, &button)| {
                let rule = index > 0 && GROUP_START.contains(&button);
                Self::width(button, pages) + if rule { RULE } else { 0.0 }
            })
            .sum()
    }

    fn place(&mut self, items: &[Button], mut x: f32, scale: f32, pages: usize) {
        let middle = (self.area.top + self.area.bottom) / 2.0;
        let half = (SIZE * scale / 2.0).min((self.area.bottom - self.area.top) / 2.0);
        for (index, &button) in items.iter().enumerate() {
            if index > 0 && GROUP_START.contains(&button) {
                self.rules.push((x + RULE * scale / 2.0).round());
                x += RULE * scale;
            }
            let right = x + Self::width(button, pages) * scale;
            let rect = PxRect::new(
                x.round(),
                (middle - half).round(),
                right.round(),
                (middle + half).round(),
            );
            self.buttons.push((button, rect));
            x = right;
        }
    }

    /// The bar over the document.
    pub fn toolbar(area: PxRect, scale: f32, pages: usize, update: bool) -> Self {
        let mut bar = Self {
            area,
            page_field: page_widths(pages).0 * scale,
            ..Default::default()
        };
        if area.bottom - area.top < 8.0 * scale {
            return bar;
        }
        const EDGE: f32 = 8.0;
        const GAP: f32 = 14.0;
        let width = (area.right - area.left) / scale - EDGE * 2.0;
        let mut groups = [LEFT.to_vec(), MIDDLE.to_vec(), RIGHT.to_vec()];
        if !update {
            groups[2].retain(|button| *button != Button::Update);
        }
        let mut expendable = EXPENDABLE.iter();
        let spans = loop {
            let spans = groups.each_ref().map(|group| Self::span(group, pages));
            if spans.iter().sum::<f32>() + GAP * 2.0 <= width {
                break spans;
            }
            let Some(button) = expendable.next() else {
                // Not even the page number fits.
                if spans[1] > width {
                    return bar;
                }
                break spans;
            };
            for group in &mut groups {
                group.retain(|item| item != button);
            }
        };
        let left = area.left + EDGE * scale;
        let right = area.right - (EDGE + spans[2]) * scale;
        let first = left + if spans[0] > 0.0 { spans[0] + GAP } else { 0.0 } * scale;
        let last = right - (spans[1] + if spans[2] > 0.0 { GAP } else { 0.0 }) * scale;
        let center = (area.left + area.right - spans[1] * scale) / 2.0;
        bar.place(&groups[0], left, scale, pages);
        bar.place(&groups[1], center.min(last).max(first), scale, pages);
        bar.place(&groups[2], right, scale, pages);
        bar
    }

    /// Controls over the page in full screen.
    pub fn floating(canvas: PxRect, scale: f32, pages: usize) -> Option<Self> {
        let items = [
            Button::Previous,
            Button::Page,
            Button::Next,
            Button::ZoomOut,
            Button::Zoom,
            Button::ZoomIn,
            Button::FitWidth,
            Button::FitPage,
            Button::Colors,
            Button::Search,
            Button::LeaveFullscreen,
        ];
        let width = Self::span(&items, pages) + 14.0;
        let left = (canvas.left + canvas.right - width * scale) / 2.0;
        let bottom = canvas.bottom - 18.0 * scale;
        (left > canvas.left).then(|| {
            Self::panel(
                PxRect::new(left, bottom - 46.0 * scale, left + width * scale, bottom),
                &items,
                scale,
                pages,
            )
        })
    }

    /// What can be done with the selected text, next to it.
    pub fn selection(canvas: PxRect, text: PxRect, scale: f32) -> Option<Self> {
        let items = [Button::Copy, Button::Highlight, Button::Search];
        let (width, height) = ((Self::span(&items, 0) + 10.0) * scale, 42.0 * scale);
        let margin = 8.0 * scale;
        let mut top = text.top - height - margin;
        if top < canvas.top + margin {
            top = text.bottom + margin;
        }
        if top < canvas.top || top + height > canvas.bottom || canvas.right - canvas.left < width {
            return None;
        }
        let left = ((text.left + text.right - width) / 2.0)
            .min(canvas.right - width - margin * 2.0)
            .max(canvas.left + margin);
        Some(Self::panel(
            PxRect::new(left, top, left + width, top + height),
            &items,
            scale,
            0,
        ))
    }

    fn panel(area: PxRect, items: &[Button], scale: f32, pages: usize) -> Self {
        let area = PxRect::new(
            area.left.round(),
            area.top.round(),
            area.right.round(),
            area.bottom.round(),
        );
        let mut bar = Self {
            area,
            page_field: page_widths(pages).0 * scale,
            ..Default::default()
        };
        let room = (area.right - area.left) - Self::span(items, pages) * scale;
        bar.place(items, area.left + room / 2.0, scale, pages);
        bar
    }

    /// Tabs of the side panel.
    pub fn tabs(area: PxRect, scale: f32) -> Self {
        let mut bar = Self {
            area,
            ..Default::default()
        };
        let items = [
            Button::Pages,
            Button::Outline,
            Button::Results,
            Button::Info,
        ];
        bar.place(&items, area.left + 6.0 * scale, scale, 0);
        bar.place(
            &[Button::Close],
            area.right - (SIZE + 6.0) * scale,
            scale,
            0,
        );
        bar.buttons.retain(|(_, rect)| rect.right <= area.right);
        bar
    }

    /// The search bar and the place for its text.
    pub fn find(canvas: PxRect, scale: f32) -> Option<(Self, PxRect)> {
        let margin = 12.0 * scale;
        let room = canvas.right - canvas.left - margin * 2.0;
        let width = (440.0 * scale).min(room);
        if width < 200.0 * scale {
            return None;
        }
        let mut items = vec![
            Button::MatchCase,
            Button::WholeWords,
            Button::FindPrevious,
            Button::FindNext,
            Button::Close,
        ];
        if width < 340.0 * scale {
            items.drain(..2);
        }
        let right = canvas.right - margin - 6.0 * scale;
        let area = PxRect::new(
            (right - width).round(),
            (canvas.top + margin).round(),
            right.round(),
            (canvas.top + margin + 44.0 * scale).round(),
        );
        let mut bar = Self {
            area,
            ..Default::default()
        };
        let start = area.right - (Self::span(&items, 0) + 5.0) * scale;
        bar.place(&items, start, scale, 0);
        let text = PxRect::new(
            area.left + 14.0 * scale,
            area.top + 6.0 * scale,
            start - 6.0 * scale,
            area.bottom - 6.0 * scale,
        );
        Some((bar, text))
    }

    pub fn hit(&self, point: POINT) -> Option<Button> {
        self.buttons
            .iter()
            .find_map(|(button, rect)| rect.contains(point).then_some(*button))
    }

    pub fn rect(&self, button: Button) -> Option<PxRect> {
        self.buttons
            .iter()
            .find_map(|(item, rect)| (*item == button).then_some(*rect))
    }
}

/// All icons in one bitmap. Only their shape counts: the brush gives the color.
pub struct Icons {
    bitmap: ID2D1Bitmap,
    pub cell: u32,
}

impl Icons {
    pub fn cell(scale: f32) -> u32 {
        (20.0 * scale).round().clamp(16.0, 256.0) as u32
    }

    pub fn new(target: &ID2D1RenderTarget, scale: f32) -> windows::core::Result<Self> {
        let cell = Self::cell(scale);
        let bytes = super::icons::render_icons(&ICONS, cell)?;
        let width = cell * ICONS.len() as u32;
        let properties = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U {
            width,
            height: cell,
        };
        let bitmap = unsafe {
            target.CreateBitmap(size, Some(bytes.as_ptr().cast()), width * 4, &properties)?
        };
        Ok(Self { bitmap, cell })
    }

    /// Draws the icon in the middle of the area, on whole pixels.
    pub fn draw(
        &self,
        target: &ID2D1RenderTarget,
        brush: &ID2D1SolidColorBrush,
        button: Button,
        area: PxRect,
    ) {
        let index = button as usize;
        if index >= ICONS.len() {
            return;
        }
        let cell = self.cell as f32;
        let left = ((area.left + area.right - cell) / 2.0).round();
        let top = ((area.top + area.bottom - cell) / 2.0).round();
        let source = PxRect::new(index as f32 * cell, 0.0, (index + 1) as f32 * cell, cell);
        unsafe {
            // Direct2D asks for this mode to use a mask.
            let mode = target.GetAntialiasMode();
            target.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            target.FillOpacityMask(
                &self.bitmap,
                brush,
                D2D1_OPACITY_MASK_CONTENT_GRAPHICS,
                Some(&PxRect::new(left, top, left + cell, top + cell).as_d2d()),
                Some(&source.as_d2d()),
            );
            target.SetAntialiasMode(mode);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn separate(bar: &Bar) {
        let mut buttons: Vec<_> = bar.buttons.iter().map(|(_, rect)| *rect).collect();
        buttons.sort_by(|a, b| a.left.total_cmp(&b.left));
        assert!(buttons.windows(2).all(|pair| pair[0].right <= pair[1].left));
        assert!(
            buttons
                .iter()
                .all(|rect| rect.left >= bar.area.left && rect.right <= bar.area.right)
        );
    }

    #[test]
    fn controls_never_overlap_and_important_ones_stay() {
        for scale in [1.0, 1.25, 2.0] {
            for width in (60..2000).step_by(7) {
                for update in [false, true] {
                    let area = PxRect::new(0.0, 0.0, width as f32 * scale, 44.0 * scale);
                    let bar = Bar::toolbar(area, scale, 12_345, update);
                    separate(&bar);
                    let has = |button| bar.rect(button).is_some();
                    if width > 330 {
                        assert!(has(Button::Page) && has(Button::Search) && has(Button::More));
                    }
                    if width > 1000 {
                        assert_eq!(bar.buttons.len(), 19 + usize::from(update));
                    }
                }
            }
        }
        // Full screen has no toolbar.
        let hidden = Bar::toolbar(PxRect::new(0.0, 0.0, 1920.0, 0.0), 1.0, 5, true);
        assert!(hidden.buttons.is_empty());
    }

    #[test]
    fn floating_bars_stay_over_the_page() {
        let canvas = PxRect::new(200.0, 40.0, 1100.0, 800.0);
        let inside = |area: PxRect| {
            area.left >= canvas.left
                && area.top >= canvas.top
                && area.right <= canvas.right
                && area.bottom <= canvas.bottom
        };
        let bar = Bar::floating(canvas, 1.0, 240).unwrap();
        separate(&bar);
        assert!(inside(bar.area));
        for y in [45.0, 400.0, 740.0] {
            let text = PxRect::new(1050.0, y, 1090.0, y + 14.0);
            let bar = Bar::selection(canvas, text, 1.0).unwrap();
            assert!(inside(bar.area) && (bar.area.top > text.bottom || bar.area.bottom < text.top));
        }
        let (bar, text) = Bar::find(canvas, 1.0).unwrap();
        separate(&bar);
        assert!(inside(bar.area) && text.right > text.left + 100.0);
        assert!(text.right <= bar.buttons[0].1.left);
        assert!(Bar::find(PxRect::new(0.0, 0.0, 150.0, 400.0), 1.0).is_none());
    }

    #[test]
    fn every_icon_draws_inside_its_cell() {
        const SIDE: usize = 40;
        let bytes = crate::ui::icons::render_icons(&ICONS, SIDE as u32).unwrap();
        for index in 0..ICONS.len() {
            let alpha =
                |x: usize, y: usize| bytes[(y * SIDE * ICONS.len() + index * SIDE + x) * 4 + 3];
            let ink = (0..SIDE * SIDE)
                .filter(|at| alpha(at % SIDE, at / SIDE) > 128)
                .count();
            assert!((25..SIDE * SIDE / 2).contains(&ink), "icon {index}: {ink}");
            for at in 0..SIDE {
                assert_eq!(
                    alpha(at, 0) | alpha(at, SIDE - 1) | alpha(0, at) | alpha(SIDE - 1, at),
                    0
                );
            }
        }
    }
}

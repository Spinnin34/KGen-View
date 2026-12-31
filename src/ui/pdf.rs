//! Buttons of the PDF reader: icons, names and places.

use windows::Win32::{
    Foundation::{E_FAIL, POINT},
    Graphics::{
        Direct2D::{
            Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
            D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            D2D1_BITMAP_PROPERTIES, D2D1_OPACITY_MASK_CONTENT_GRAPHICS, ID2D1Bitmap,
            ID2D1RenderTarget, ID2D1SolidColorBrush,
        },
        Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
    },
};

use windows::core::Error;

use super::layout::PxRect;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Button {
    Sidebar,
    Open,
    Search,
    FitPage,
    FitWidth,
    Facing,
    Rotate,
    Highlight,
    /// Turns the night mode on and off.
    Colors,
    /// What `Colors` shows during the night mode.
    Day,
    Print,
    Save,
    Fullscreen,
    More,
    Update,
    Pages,
    Outline,
    Results,
    Info,
    FindPrevious,
    FindNext,
    Close,
    Copy,
    LeaveFullscreen,
    Erase,
    // What the marker does.
    Marker,
    Underline,
    Strike,
    TextColor,
    /// Closed part of the outline.
    Arrow,
    // Colors of the marker, without a picture.
    Yellow,
    Green,
    Blue,
    Pink,
    Red,
    Purple,
}

/// In the order of the colors of the document.
pub const MARKERS: [Button; 6] = [
    Button::Yellow,
    Button::Green,
    Button::Blue,
    Button::Pink,
    Button::Red,
    Button::Purple,
];
/// In the order of `MarkStyle::ALL`.
pub const STYLES: [Button; 4] = [
    Button::Marker,
    Button::Underline,
    Button::Strike,
    Button::TextColor,
];

const ICONS: [&[u8]; Button::Arrow as usize + 1] = [
    include_bytes!("../../resources/pdf-icons/sidebar.png"),
    include_bytes!("../../resources/pdf-icons/open.png"),
    include_bytes!("../../resources/pdf-icons/search.png"),
    include_bytes!("../../resources/pdf-icons/page.png"),
    include_bytes!("../../resources/pdf-icons/page.png"),
    include_bytes!("../../resources/pdf-icons/facing.png"),
    include_bytes!("../../resources/pdf-icons/rotate.png"),
    include_bytes!("../../resources/pdf-icons/highlight.png"),
    include_bytes!("../../resources/pdf-icons/night.png"),
    include_bytes!("../../resources/pdf-icons/day.png"),
    include_bytes!("../../resources/pdf-icons/print.png"),
    include_bytes!("../../resources/toolbar/save.svg"),
    include_bytes!("../../resources/toolbar/fullscreen.svg"),
    include_bytes!("../../resources/pdf-icons/more.svg"),
    include_bytes!("../../resources/toolbar/download.svg"),
    include_bytes!("../../resources/pdf-icons/pages.png"),
    include_bytes!("../../resources/pdf-icons/outline.png"),
    include_bytes!("../../resources/pdf-icons/results.png"),
    include_bytes!("../../resources/pdf-icons/info.png"),
    include_bytes!("../../resources/pdf-icons/up.svg"),
    include_bytes!("../../resources/pdf-icons/down.svg"),
    include_bytes!("../../resources/pdf-icons/close.svg"),
    include_bytes!("../../resources/toolbar/copy.svg"),
    include_bytes!("../../resources/pdf-icons/leave-fullscreen.svg"),
    include_bytes!("../../resources/toolbar/trash.svg"),
    include_bytes!("../../resources/pdf-icons/highlight.png"),
    include_bytes!("../../resources/pdf-icons/underline.svg"),
    include_bytes!("../../resources/pdf-icons/strike.svg"),
    include_bytes!("../../resources/pdf-icons/text-color.svg"),
    include_bytes!("../../resources/pdf-icons/arrow.svg"),
];

const LEFT: &[Button] = &[
    Button::Sidebar,
    Button::Open,
    Button::Search,
    Button::FitPage,
    Button::FitWidth,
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
const FLOATING: &[Button] = &[
    Button::FitPage,
    Button::FitWidth,
    Button::Facing,
    Button::Rotate,
    Button::Colors,
    Button::Search,
    Button::LeaveFullscreen,
];
/// The first ones leave the bar first when the window is narrow. The menu keeps their commands.
const EXPENDABLE: &[Button] = &[
    Button::Rotate,
    Button::Fullscreen,
    Button::Open,
    Button::Facing,
    Button::Print,
    Button::FitWidth,
    Button::FitPage,
    Button::Colors,
    Button::Highlight,
    Button::Save,
    Button::Update,
    Button::Search,
    Button::Sidebar,
    Button::More,
];
/// A thin line goes before these.
const GROUP_START: &[Button] = &[
    Button::FitPage,
    Button::Print,
    Button::Fullscreen,
    Button::FindPrevious,
    Button::Marker,
    Button::Yellow,
];

const SIZE: f32 = 34.0;
const RULE: f32 = 13.0;

impl Button {
    /// Name and shortcut.
    pub fn label(self, spanish: bool) -> (&'static str, &'static str) {
        let (spanish_name, english, shortcut) = match self {
            Self::Sidebar => ("Panel lateral", "Side panel", "Ctrl+B"),
            Self::Open => ("Abrir", "Open", "Ctrl+O"),
            Self::Search => ("Buscar", "Find", "Ctrl+F"),
            Self::FitWidth => ("Ajustar al ancho", "Fit to width", "W"),
            Self::FitPage => ("Ajustar a la página", "Fit the page", "F"),
            Self::Facing => ("Doble página", "Facing pages", "D"),
            Self::Rotate => ("Girar", "Rotate", "R"),
            Self::Highlight => ("Marcar texto", "Mark text", "H"),
            Self::Colors => ("Modo noche", "Night mode", "N"),
            Self::Day => ("Modo claro", "Light mode", "N"),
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
            Self::FindPrevious => ("Resultado anterior", "Previous result", "Shift+F3"),
            Self::FindNext => ("Resultado siguiente", "Next result", "F3"),
            Self::Close => ("Cerrar", "Close", "Esc"),
            Self::Copy => ("Copiar", "Copy", "Ctrl+C"),
            Self::Arrow => ("Desplegar", "Unfold", ""),
            Self::Erase => ("Quitar la marca", "Remove the mark", ""),
            Self::Marker => ("Resaltar", "Highlight", "H"),
            Self::Underline => ("Subrayar", "Underline", "U"),
            Self::Strike => ("Tachar", "Strike through", "S"),
            Self::TextColor => ("Color de letra", "Text color", "C"),
            Self::Yellow => ("Amarillo", "Yellow", ""),
            Self::Green => ("Verde", "Green", ""),
            Self::Blue => ("Azul", "Blue", ""),
            Self::Pink => ("Rosa", "Pink", ""),
            Self::Red => ("Rojo", "Red", ""),
            Self::Purple => ("Morado", "Purple", ""),
        };
        (if spanish { spanish_name } else { english }, shortcut)
    }

    /// Color of the icon, from the family of the image toolbar. The rest use the color of the text.
    pub fn tint(self, dark: bool) -> Option<u32> {
        let value = match self {
            Self::Open => 0xffb95c,
            Self::Search | Self::Info => 0x5bb2ff,
            Self::Sidebar | Self::Results => 0x9f82ff,
            Self::FitPage | Self::FitWidth | Self::Pages => 0x45d3c0,
            Self::Facing | Self::Copy => 0xc27bff,
            Self::Rotate => 0xf584d8,
            Self::Highlight | Self::Marker | Self::Day => 0xffdc5e,
            Self::Underline => 0x5bb2ff,
            Self::Strike => 0xf584d8,
            Self::TextColor => 0xff8a5c,
            Self::Colors => 0x8fa2ff,
            Self::Print => 0x64c8f5,
            Self::Outline => 0x8ddb6e,
            Self::Save => 0x5b9dff,
            Self::Fullscreen | Self::LeaveFullscreen | Self::Erase => 0xff6464,
            _ => return None,
        };
        if dark {
            return Some(value);
        }
        // The same hue needs more depth over a light bar.
        let part = |shift: u32| ((value >> shift & 0xff) * 68 / 100) << shift;
        Some(part(16) | part(8) | part(0))
    }
}

/// A row of buttons.
#[derive(Clone, Debug, Default)]
pub struct Bar {
    pub area: PxRect,
    pub buttons: Vec<(Button, PxRect)>,
    /// Centers of the thin lines between groups.
    pub rules: Vec<f32>,
}

impl Bar {
    /// Space of consecutive buttons in DIP.
    fn span(items: &[Button]) -> f32 {
        let rules = items
            .iter()
            .skip(1)
            .filter(|item| GROUP_START.contains(item));
        items.len() as f32 * SIZE + rules.count() as f32 * RULE
    }

    fn place(&mut self, items: &[Button], mut x: f32, scale: f32) {
        let middle = (self.area.top + self.area.bottom) / 2.0;
        let half = (SIZE * scale / 2.0).min((self.area.bottom - self.area.top) / 2.0);
        for (index, &button) in items.iter().enumerate() {
            if index > 0 && GROUP_START.contains(&button) {
                self.rules.push((x + RULE * scale / 2.0).round());
                x += RULE * scale;
            }
            let right = x + SIZE * scale;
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

    /// The same bar in another place.
    pub fn moved(&self, dx: f32, dy: f32) -> Self {
        Self {
            area: self.area.moved(dx, dy),
            buttons: self
                .buttons
                .iter()
                .map(|(button, rect)| (*button, rect.moved(dx, dy)))
                .collect(),
            rules: self.rules.iter().map(|x| x + dx).collect(),
        }
    }

    /// The bar over the document, with its buttons at both ends.
    pub fn toolbar(area: PxRect, scale: f32, update: bool) -> Self {
        let mut bar = Self {
            area,
            ..Default::default()
        };
        if area.bottom - area.top < 8.0 * scale {
            return bar;
        }
        const EDGE: f32 = 8.0;
        const GAP: f32 = 20.0;
        let width = (area.right - area.left) / scale - EDGE * 2.0;
        let mut groups = [LEFT.to_vec(), RIGHT.to_vec()];
        if !update {
            groups[1].retain(|button| *button != Button::Update);
        }
        let mut expendable = EXPENDABLE.iter();
        while groups.iter().map(|group| Self::span(group)).sum::<f32>() + GAP > width {
            let Some(button) = expendable.next() else {
                return bar;
            };
            for group in &mut groups {
                group.retain(|item| item != button);
            }
        }
        let right = area.right - (EDGE + Self::span(&groups[1])) * scale;
        bar.place(&groups[0], area.left + EDGE * scale, scale);
        bar.place(&groups[1], right, scale);
        bar
    }

    /// Controls over the page in full screen.
    pub fn floating(canvas: PxRect, scale: f32) -> Option<Self> {
        let width = Self::span(FLOATING) + 14.0;
        let left = (canvas.left + canvas.right - width * scale) / 2.0;
        let bottom = canvas.bottom - 18.0 * scale;
        (left > canvas.left).then(|| {
            Self::panel(
                PxRect::new(left, bottom - 46.0 * scale, left + width * scale, bottom),
                FLOATING,
                scale,
            )
        })
    }

    /// What can be done with the selected text, next to it.
    pub fn selection(canvas: PxRect, text: PxRect, scale: f32, marked: bool) -> Option<Self> {
        // Without room for everything, the menu keeps the kinds of mark.
        let room = canvas.right - canvas.left;
        let items = [&STYLES[..], &[]].into_iter().find_map(|styles| {
            let mut items = vec![Button::Copy, Button::Search];
            items.extend(styles);
            items.extend(MARKERS);
            if marked {
                items.push(Button::Erase);
            }
            ((Self::span(&items) + 26.0) * scale <= room).then_some(items)
        })?;
        let (width, height) = ((Self::span(&items) + 10.0) * scale, 42.0 * scale);
        let margin = 8.0 * scale;
        let mut top = text.top - height - margin;
        if top < canvas.top + margin {
            top = text.bottom + margin;
        }
        if top < canvas.top || top + height > canvas.bottom {
            return None;
        }
        let left = ((text.left + text.right - width) / 2.0)
            .min(canvas.right - width - margin * 2.0)
            .max(canvas.left + margin);
        Some(Self::panel(
            PxRect::new(left, top, left + width, top + height),
            &items,
            scale,
        ))
    }

    /// Kinds and colors of the marker, at the right and below the search.
    pub fn marker(canvas: PxRect, scale: f32, find: Option<PxRect>) -> Option<Self> {
        let right = canvas.right - 18.0 * scale;
        let items = [[&STYLES[..], &MARKERS[..]].concat(), MARKERS.to_vec()]
            .into_iter()
            .find(|items| right - (Self::span(items) + 10.0) * scale > canvas.left)?;
        let (width, height) = ((Self::span(&items) + 10.0) * scale, 42.0 * scale);
        let top = find.map_or(canvas.top + 12.0 * scale, |find| find.bottom + 8.0 * scale);
        (top + height < canvas.bottom).then(|| {
            let area = PxRect::new(right - width, top, right, top + height);
            Self::panel(area, &items, scale)
        })
    }

    fn panel(area: PxRect, items: &[Button], scale: f32) -> Self {
        let area = PxRect::new(
            area.left.round(),
            area.top.round(),
            area.right.round(),
            area.bottom.round(),
        );
        let mut bar = Self {
            area,
            ..Default::default()
        };
        let room = (area.right - area.left) - Self::span(items) * scale;
        bar.place(items, area.left + room / 2.0, scale);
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
        bar.place(&items, area.left + 6.0 * scale, scale);
        bar.place(&[Button::Close], area.right - (SIZE + 6.0) * scale, scale);
        bar.buttons.retain(|(_, rect)| rect.right <= area.right);
        bar
    }

    /// The search bar and the place for its text.
    pub fn find(canvas: PxRect, scale: f32) -> Option<(Self, PxRect)> {
        let margin = 12.0 * scale;
        let room = canvas.right - canvas.left - margin * 2.0;
        let width = (380.0 * scale).min(room);
        if width < 200.0 * scale {
            return None;
        }
        let items = [Button::FindPrevious, Button::FindNext, Button::Close];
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
        let start = area.right - (Self::span(&items) + 5.0) * scale;
        bar.place(&items, start, scale);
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

/// Draws every icon in a row of square cells. The pictures only bring their shape, except the one
/// of the update, which is the same as in the image toolbar.
fn masks(cell: u32) -> windows::core::Result<Vec<u8>> {
    use image::imageops;
    let failed = |error: image::ImageError| Error::new(E_FAIL, error.to_string());
    let width = cell * ICONS.len() as u32;
    let mut atlas = image::RgbaImage::new(width, cell);
    let edge = (cell / 20).max(1);
    let side = cell - edge * 2;
    for (index, source) in ICONS.iter().enumerate() {
        let picture = if source.starts_with(b"\x89PNG") {
            let mut picture = image::load_from_memory(source)
                .map_err(failed)?
                .into_rgba8();
            if index == Button::FitWidth as usize {
                // The same page lying down, with its corner in the same place.
                picture = imageops::flip_vertical(&imageops::rotate90(&picture));
            }
            imageops::resize(&picture, side, side, imageops::FilterType::CatmullRom)
        } else {
            let bytes = super::icons::render_icons(&[*source], side)?;
            image::RgbaImage::from_raw(side, side, bytes).ok_or_else(|| Error::from(E_FAIL))?
        };
        let left = index as u32 * cell + edge;
        for (x, y, pixel) in picture.enumerate_pixels() {
            let value = if index == Button::Update as usize {
                *pixel
            } else {
                image::Rgba([pixel[3]; 4])
            };
            atlas.put_pixel(left + x, edge + y, value);
        }
    }
    Ok(atlas.into_raw())
}

/// All icons in one bitmap. The brush gives the color to the ones that only have a shape.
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
        let bytes = masks(cell)?;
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
        let place = PxRect::new(left, top, left + cell, top + cell).as_d2d();
        if button == Button::Update {
            unsafe {
                target.DrawBitmap(
                    &self.bitmap,
                    Some(&place),
                    brush.GetColor().a,
                    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    Some(&source.as_d2d()),
                );
            }
            return;
        }
        unsafe {
            // Direct2D asks for this mode to use a mask.
            let mode = target.GetAntialiasMode();
            target.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED);
            target.FillOpacityMask(
                &self.bitmap,
                brush,
                D2D1_OPACITY_MASK_CONTENT_GRAPHICS,
                Some(&place),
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
                    let bar = Bar::toolbar(area, scale, update);
                    separate(&bar);
                    let has = |button| bar.rect(button).is_some();
                    if width > 180 {
                        assert!(has(Button::Sidebar) && has(Button::Search) && has(Button::More));
                    }
                    if width > 600 {
                        assert_eq!(bar.buttons.len(), 13 + usize::from(update));
                        // Nothing in the middle.
                        let middle = POINT {
                            x: (width as f32 * scale / 2.0) as i32,
                            y: (22.0 * scale) as i32,
                        };
                        assert!(width < 1100 || bar.hit(middle).is_none());
                    }
                }
            }
        }
        // Full screen has no toolbar.
        let hidden = Bar::toolbar(PxRect::new(0.0, 0.0, 1920.0, 0.0), 1.0, true);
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
        let bar = Bar::floating(canvas, 1.0).unwrap();
        separate(&bar);
        assert!(inside(bar.area));
        for y in [45.0, 400.0, 740.0] {
            let text = PxRect::new(1050.0, y, 1090.0, y + 14.0);
            let bar = Bar::selection(canvas, text, 1.0, true).unwrap();
            assert!(inside(bar.area) && (bar.area.top > text.bottom || bar.area.bottom < text.top));
        }
        let (bar, text) = Bar::find(canvas, 1.0).unwrap();
        separate(&bar);
        assert!(inside(bar.area) && text.right > text.left + 100.0);
        assert!(text.right <= bar.buttons[0].1.left);
        let marker = Bar::marker(canvas, 1.0, Some(bar.area)).unwrap();
        assert!(inside(marker.area) && marker.area.top > bar.area.bottom);
        // A narrow window keeps the colors.
        let narrow = PxRect::new(0.0, 0.0, 330.0, 400.0);
        let text = PxRect::new(20.0, 200.0, 90.0, 214.0);
        for (bar, count) in [
            (Bar::marker(narrow, 1.0, None).unwrap(), 6),
            (Bar::selection(narrow, text, 1.0, false).unwrap(), 8),
        ] {
            separate(&bar);
            assert!(bar.area.left >= 0.0 && bar.area.right <= 330.0);
            assert_eq!(bar.buttons.len(), count);
        }
        assert!(Bar::find(PxRect::new(0.0, 0.0, 150.0, 400.0), 1.0).is_none());
    }

    #[test]
    fn every_icon_draws_inside_its_cell() {
        const SIDE: usize = 40;
        let bytes = masks(SIDE as u32).unwrap();
        for index in 0..ICONS.len() {
            let alpha =
                |x: usize, y: usize| bytes[(y * SIDE * ICONS.len() + index * SIDE + x) * 4 + 3];
            let ink = (0..SIDE * SIDE)
                .filter(|at| alpha(at % SIDE, at / SIDE) > 128)
                .count();
            assert!(
                (25..SIDE * SIDE * 9 / 10).contains(&ink),
                "icon {index}: {ink}"
            );
            for at in 0..SIDE {
                assert_eq!(
                    alpha(at, 0) | alpha(at, SIDE - 1) | alpha(0, at) | alpha(SIDE - 1, at),
                    0
                );
            }
        }
    }
}

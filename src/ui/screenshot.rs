use std::time::Instant;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, SIZE},
        Graphics::{
            Direct2D::{
                Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
                D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory,
                ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_TEXT_ALIGNMENT_CENTER, DWriteCreateFactory, IDWriteFactory,
                IDWriteTextFormat,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
        UI::WindowsAndMessaging::{
            GWL_EXSTYLE, GWLP_HWNDPARENT, GetWindowDisplayAffinity, GetWindowLongPtrW,
            SPI_GETCLIENTAREAANIMATION, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
            SetWindowLongPtrW, SetWindowPos, SystemParametersInfoW, WDA_EXCLUDEFROMCAPTURE,
            WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WS_EX_TRANSPARENT,
        },
    },
    core::{Result, w},
};

use super::{
    layout::PxRect,
    theme::rgb,
    video::{Layer, LayerKind, WM_CAPTURE_TOOLBAR_LEAVE, text_format},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Region,
    FullScreen,
    Freeze,
    Eyedropper,
    Record,
    Cancel,
}

const ACTIONS: [Action; 6] = [
    Action::Region,
    Action::Freeze,
    Action::Eyedropper,
    Action::FullScreen,
    Action::Record,
    Action::Cancel,
];
const TOOLBAR_WIDTH: f32 = 258.0;
pub(super) const TOOLBAR_HEIGHT: f32 = 48.0;
// Transparent padding keeps the vertical shutter blur inside the layer.
pub(super) const PAD: f32 = 9.0;
const ICONS: [&[u8]; 13] = [
    include_bytes!("../../resources/capture-icons/screenshot.svg"),
    include_bytes!("../../resources/capture-icons/pause.svg"),
    include_bytes!("../../resources/capture-icons/play-button.svg"),
    include_bytes!("../../resources/capture-icons/color-picker.svg"),
    include_bytes!("../../resources/capture-icons/monitor.svg"),
    include_bytes!("../../resources/capture-icons/check.svg"),
    include_bytes!("../../resources/capture-icons/logout.svg"),
    include_bytes!("../../resources/capture-icons/record.svg"),
    include_bytes!("../../resources/capture-icons/microphone.svg"),
    include_bytes!("../../resources/capture-icons/microphone-off.svg"),
    include_bytes!("../../resources/capture-icons/speaker.svg"),
    include_bytes!("../../resources/capture-icons/speaker-off.svg"),
    include_bytes!("../../resources/capture-icons/sliders.svg"),
];
pub(super) fn variants(icons: &[&[u8]], size: u32) -> Result<Vec<u8>> {
    let mut bytes = super::icons::render_icons(icons, size)?;
    bytes.reserve(bytes.len());
    for i in (3..bytes.len()).step_by(4) {
        let alpha = bytes[i];
        bytes.extend_from_slice(&[0, 0, 0, alpha]);
    }
    Ok(bytes)
}

#[derive(Clone, Copy)]
pub(super) enum Icon {
    Region,
    Pause,
    Play,
    Picker,
    Monitor,
    Check,
    Exit,
    Record,
    Microphone,
    MicrophoneOff,
    Speaker,
    SpeakerOff,
    Settings,
}

/// Objects reused between captures. Loading Direct2D and rasterizing the icons
/// is the slowest part of opening the toolbar.
#[derive(Default)]
pub(crate) struct ToolbarResources {
    factories: Option<(ID2D1Factory, IDWriteFactory)>,
    icons: Option<(u32, Vec<u8>)>,
}

impl ToolbarResources {
    pub(crate) fn prepare(&mut self, dpi: u32) -> Result<()> {
        self.factories()?;
        self.icons(super::icons::cell_size(dpi.max(96) as f32 / 96.0))?;
        Ok(())
    }

    pub(super) fn factories(&mut self) -> Result<&(ID2D1Factory, IDWriteFactory)> {
        if self.factories.is_none() {
            self.factories = Some(unsafe {
                (
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?,
                    DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                )
            });
        }
        self.factories
            .as_ref()
            .ok_or_else(|| windows::Win32::Foundation::E_UNEXPECTED.into())
    }

    pub(super) fn icons(&mut self, size: u32) -> Result<&[u8]> {
        if self
            .icons
            .as_ref()
            .is_none_or(|(cached, _)| *cached != size)
        {
            self.icons = Some((size, variants(&ICONS, size)?));
        }
        Ok(self.icons.as_ref().map_or(&[], |(_, bytes)| bytes))
    }
}

pub(super) fn atlas(size: u32, bytes: &[u8], target: &ID2D1DCRenderTarget) -> Result<ID2D1Bitmap> {
    let stride = bytes
        .len()
        .checked_div(2 * size as usize)
        .ok_or(windows::Win32::Foundation::E_INVALIDARG)?;
    if !stride.is_multiple_of(4) || stride == 0 || bytes.len() != stride * 2 * size as usize {
        return Err(windows::Win32::Foundation::E_INVALIDARG.into());
    }
    let stride = u32::try_from(stride).map_err(|_| windows::Win32::Foundation::E_INVALIDARG)?;
    let properties = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    unsafe {
        target.CreateBitmap(
            D2D_SIZE_U {
                width: stride / 4,
                height: size * 2,
            },
            Some(bytes.as_ptr().cast()),
            stride,
            &properties,
        )
    }
}

pub(super) fn draw_icon(
    target: &ID2D1DCRenderTarget,
    bitmap: &ID2D1Bitmap,
    icon: Icon,
    dark: bool,
    area: PxRect,
) {
    draw_cell(target, bitmap, icon as u32, dark, area, 1.0);
}

pub(super) fn draw_cell(
    target: &ID2D1DCRenderTarget,
    bitmap: &ID2D1Bitmap,
    index: u32,
    dark: bool,
    area: PxRect,
    opacity: f32,
) {
    let cell = unsafe { bitmap.GetPixelSize() }.height as f32 / 2.;
    let x = index as f32 * cell;
    let y = if dark { cell } else { 0.0 };
    let source = PxRect::new(x, y, x + cell, y + cell);
    unsafe {
        target.DrawBitmap(
            bitmap,
            Some(&area.as_d2d()),
            opacity,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            Some(&source.as_d2d()),
        );
    }
}

fn toolbar_geometry(work: RECT, dpi: u32) -> (f32, POINT, SIZE) {
    let scale = (dpi.max(96) as f32 / 96.0)
        .min((work.right - work.left - 16).max(1) as f32 / TOOLBAR_WIDTH);
    let size = SIZE {
        cx: (TOOLBAR_WIDTH * scale).round().max(1.0) as i32,
        cy: ((TOOLBAR_HEIGHT + PAD * 2.0) * scale).round().max(1.0) as i32,
    };
    let origin = POINT {
        x: work.left + (work.right - work.left - size.cx) / 2,
        y: work.top + ((16.0 - PAD) * scale).round() as i32,
    };
    (scale, origin, size)
}

fn button_rect(action: Action) -> PxRect {
    let x = match action {
        Action::Region => 6.0,
        Action::Freeze => 46.0,
        Action::Eyedropper => 86.0,
        Action::FullScreen => 126.0,
        Action::Record => 166.0,
        Action::Cancel => 216.0,
    };
    PxRect::new(x, PAD + 6.0, x + 36.0, PAD + 42.0)
}

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub(super) struct Motion {
    pub(super) active: bool,
    pub(super) offset: i32,
    pub(super) radius: usize,
}

pub(super) fn entrance(seconds: f32, scale: f32) -> Motion {
    // Cubic ease-out with about two DIP of overshoot. Blur tracks speed,
    // not elapsed frame count, so missed ticks do not extend the animation.
    let u = (1.0 - seconds / 0.265).clamp(0.0, 1.0);
    let offset = 68.0 * u * u * (1.0 - 2.0 * u);
    let speed = (2.0 * u - 6.0 * u * u).abs();
    Motion {
        active: u > 0.0,
        offset: (offset * scale).round() as i32,
        radius: ((speed * 2.0 - 0.6).max(0.0) * scale).round() as usize,
    }
}

pub(super) fn vertical_blur(pixels: &mut [u8], width: usize, radius: usize) {
    let stride = width * 4;
    let source = pixels.to_vec();
    let mut sums = vec![0u32; stride];
    let divisor = (2 * radius + 1) as u32;
    let height = pixels.len() / stride;
    for row in 0..height + radius {
        if row < height {
            let input = &source[row * stride..];
            for (sum, &v) in sums.iter_mut().zip(input) {
                *sum += u32::from(v);
            }
        }
        if row > 2 * radius {
            let old = (row - 2 * radius - 1) * stride;
            for (sum, &v) in sums.iter_mut().zip(&source[old..]) {
                *sum -= u32::from(v);
            }
        }
        if row >= radius {
            let start = (row - radius) * stride;
            for (out, sum) in pixels[start..].iter_mut().zip(&sums) {
                *out = (sum / divisor) as u8;
            }
        }
    }
}

pub(super) fn animations_enabled() -> bool {
    let mut enabled = 1i32;
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut enabled as *mut i32).cast()),
            Default::default(),
        )
    };
    enabled != 0
}

pub(crate) struct CaptureToolbar {
    layer: Layer,
    atlas: ID2D1Bitmap,
    origin: POINT,
    size: SIZE,
    scale: f32,
    start: Instant,
    motion: Motion,
    frozen: bool,
    eyedropper: bool,
    selection: Option<(i32, i32)>,
    hovered: Option<Action>,
    pressed: Option<Action>,
    hint: Layer,
    last_color: Option<u32>,
    animate: bool,
    font: IDWriteTextFormat,
    spanish: bool,
}

impl CaptureToolbar {
    pub(crate) fn new(
        owner: HWND,
        work: RECT,
        dpi: u32,
        spanish: bool,
        frozen: bool,
        resources: &mut ToolbarResources,
    ) -> Result<Self> {
        let (scale, origin, size) = toolbar_geometry(work, dpi);
        let cell = super::icons::cell_size(scale);
        let (factory, fonts) = resources.factories()?.clone();
        let layer = Layer::new(owner, &factory, LayerKind::Capture)?;
        let animate = animations_enabled();
        let hint = Layer::new(owner, &factory, LayerKind::ColorHint)?;
        let mut toolbar = Self {
            atlas: atlas(cell, resources.icons(cell)?, layer.target())?,
            layer,
            origin,
            size,
            scale,
            last_color: None,
            animate,
            hint,
            font: text_format(
                &fonts,
                w!("Segoe UI Semibold"),
                13.0 * scale,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?,
            spanish,
            frozen,
            eyedropper: false,
            selection: None,
            hovered: None,
            pressed: None,
            start: Instant::now(),
            motion: if animate {
                entrance(0.0, scale)
            } else {
                Motion::default()
            },
        };
        toolbar.draw()?;
        Ok(toolbar)
    }

    pub(crate) fn input(&mut self, message: u32, position: LPARAM) -> Result<Option<Action>> {
        if !self.layer.visible {
            return Ok(None);
        }
        let point = POINT {
            x: position.0 as i16 as i32,
            y: (position.0 >> 16) as i16 as i32,
        };
        let hit = ACTIONS
            .into_iter()
            .find(|&action| button_rect(action).scaled(self.scale).contains(point));
        let before = (self.hovered, self.pressed);
        let mut clicked = None;
        match message {
            WM_MOUSEMOVE => self.hovered = hit,
            WM_LBUTTONDOWN => {
                self.hovered = hit;
                self.pressed = hit;
            }
            WM_LBUTTONUP => {
                clicked = self.pressed.take().filter(|&p| Some(p) == hit);
                self.hovered = hit;
            }
            WM_CAPTURECHANGED => self.pressed = None,
            WM_CAPTURE_TOOLBAR_LEAVE => self.hovered = None,
            _ => {}
        }
        if before != (self.hovered, self.pressed) {
            self.draw()?;
        }
        if message == WM_MOUSEMOVE
            && (before.0 != hit || !self.hint.visible)
            && self.pressed.is_none()
        {
            if let Some(action) = hit {
                let tr = |es, en| if self.spanish { es } else { en };
                let label = match action {
                    Action::Region => tr("Recorte", "Region").to_owned(),
                    Action::Freeze => if self.frozen {
                        tr("En vivo", "Live")
                    } else {
                        tr("Fijar", "Freeze")
                    }
                    .to_owned(),
                    Action::Eyedropper => tr("Pipeta", "Pick color").to_owned(),
                    Action::FullScreen => if self.selection.is_some() {
                        tr("Confirmar", "Confirm")
                    } else {
                        tr("Pantalla", "Screen")
                    }
                    .to_owned(),
                    Action::Record => tr("Grabar vídeo", "Record video").to_owned(),
                    Action::Cancel => tr("Salir · Esc", "Exit · Esc").to_owned(),
                };
                let rect = button_rect(action).scaled(self.scale);
                let center = self.origin.x + ((rect.left + rect.right) * 0.5).round() as i32;
                self.draw_hint(
                    POINT {
                        x: center - (HINT_WIDTH * 0.5 * self.scale) as i32,
                        y: self.origin.y + self.size.cy,
                    },
                    &label,
                    None,
                )?;
            } else {
                self.hint.hide();
            }
        } else if message == WM_CAPTURE_TOOLBAR_LEAVE || message == WM_LBUTTONDOWN {
            self.hint.hide();
        }
        Ok(clicked)
    }

    pub(crate) fn entering(&self) -> bool {
        self.motion.active
    }

    pub(crate) fn finish_entrance(&mut self) -> Result<()> {
        self.motion = Motion::default();
        self.draw()
    }

    pub(crate) fn set_selecting(
        &mut self,
        selecting: bool,
        selection: Option<(i32, i32)>,
    ) -> Result<()> {
        let changed = self.selection != selection;
        self.selection = selection;
        let old = self.motion;
        if selecting {
            self.motion = Motion::default();
        } else if self.entering() && self.pressed.is_none() {
            self.motion = entrance(self.start.elapsed().as_secs_f32(), self.scale);
        }
        if selecting {
            self.hint.hide();
            self.hovered = None;
            self.pressed = None;
        }
        if changed || old != self.motion {
            self.draw()?;
        }
        Ok(())
    }

    pub(crate) fn detach_for_exit(&mut self) -> bool {
        if !self.animate || !self.layer.visible {
            return false;
        }
        self.hint.hide();
        let hwnd = self.layer.window();
        unsafe {
            let mut affinity = 0;
            if GetWindowDisplayAffinity(hwnd, &mut affinity).is_err()
                || affinity != WDA_EXCLUDEFROMCAPTURE.0
            {
                return false;
            }
            SetWindowLongPtrW(self.hint.window(), GWLP_HWNDPARENT, 0);
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style | WS_EX_TRANSPARENT.0 as isize);
            if SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, 0) == 0 {
                return false;
            }
        }
        true
    }

    pub(crate) fn start_exit(&mut self) {
        self.start = Instant::now();
    }

    pub(crate) fn exit_frame(&mut self) -> Result<bool> {
        let remaining = 0.265 - self.start.elapsed().as_secs_f32();
        if remaining <= 0.0 {
            return Ok(false);
        }
        let next = entrance(remaining, self.scale);
        if self.motion != next {
            self.motion = next;
            self.draw()?;
        }
        Ok(true)
    }

    pub(crate) fn set_frozen(&mut self, frozen: bool) -> Result<()> {
        self.frozen = frozen;
        self.draw()
    }
    pub(crate) fn set_eyedropper(&mut self, active: bool) -> Result<()> {
        self.eyedropper = active;
        self.hint.hide();
        self.draw()
    }
    pub(crate) fn hide(&mut self) {
        self.layer.hide();
        self.hint.hide();
    }
    pub(crate) fn is_visible(&self) -> bool {
        self.layer.visible
    }
    pub(crate) fn show(&mut self) -> Result<()> {
        self.draw()
    }

    pub(crate) fn show_color(
        &mut self,
        point: POINT,
        work: RECT,
        color: u32,
        label: &str,
    ) -> Result<()> {
        let origin = hint_origin(point, work, self.scale);
        if self.hint.visible && self.last_color == Some(color) {
            return unsafe {
                SetWindowPos(
                    self.hint.window(),
                    None,
                    origin.x,
                    origin.y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                )
            };
        }
        self.draw_hint(origin, label, Some(color))
    }

    fn draw_hint(&mut self, origin: POINT, label: &str, color: Option<u32>) -> Result<()> {
        self.last_color = color;
        render_hint(&mut self.hint, &self.font, self.scale, origin, label, color)
    }

    fn draw(&mut self) -> Result<()> {
        let scale = self.scale;
        let size = self.size;
        let origin = POINT {
            y: self.origin.y + self.motion.offset,
            ..self.origin
        };
        let radius = self.motion.radius;
        let mut blur = |pixels: &mut [u8]| vertical_blur(pixels, size.cx as usize, radius);
        self.layer.render_filtered(
            origin,
            size,
            |target| {
                let brush = unsafe { target.CreateSolidColorBrush(&rgb(0x101010), None)? };
                let fill = |rect: PxRect, r: f32, color| unsafe {
                    brush.SetColor(&rgb(color));
                    target.FillRoundedRectangle(&rect.scaled(scale).as_rounded(r * scale), &brush);
                };
                let bar = PxRect::new(0.0, PAD, TOOLBAR_WIDTH, PAD + TOOLBAR_HEIGHT);
                fill(bar, 15.0, 0x444444);
                fill(bar.inset(1.0), 14.0, 0x0c0c0c);
                fill(
                    PxRect::new(208.0, PAD + 14.0, 209.0, PAD + 34.0),
                    0.0,
                    0x383838,
                );
                for action in ACTIONS {
                    let rect = button_rect(action);
                    let (icon, active) = match action {
                        Action::Region => {
                            (Icon::Region, !self.eyedropper && self.selection.is_none())
                        }
                        Action::Freeze => (
                            if self.frozen { Icon::Play } else { Icon::Pause },
                            self.frozen,
                        ),
                        Action::Eyedropper => (Icon::Picker, self.eyedropper),
                        Action::FullScreen => {
                            if self.selection.is_some() {
                                (Icon::Check, true)
                            } else {
                                (Icon::Monitor, false)
                            }
                        }
                        Action::Record => (Icon::Record, false),
                        Action::Cancel => (Icon::Exit, false),
                    };
                    let pressed = self.pressed == Some(action);
                    let hot = self.hovered == Some(action);
                    if active || hot || pressed {
                        fill(
                            rect,
                            10.0,
                            if pressed {
                                0xbcbcbc
                            } else if active {
                                0xf6f6f6
                            } else {
                                0x303030
                            },
                        );
                    }
                    let pad = match icon {
                        Icon::Pause | Icon::Play | Icon::Exit => 10.0,
                        _ => 8.0,
                    };
                    draw_icon(
                        target,
                        &self.atlas,
                        icon,
                        active || pressed,
                        rect.inset(pad + if pressed { 1.0 } else { 0.0 })
                            .scaled(scale),
                    );
                }
                Ok(())
            },
            if radius > 0 { Some(&mut blur) } else { None },
        )
    }
}

pub(super) const HINT_WIDTH: f32 = 116.;
pub(super) const HINT_HEIGHT: f32 = 34.;

/// Draws the dark label shared by the capture and recording bars.
pub(super) fn render_hint(
    hint: &mut Layer,
    font: &IDWriteTextFormat,
    scale: f32,
    origin: POINT,
    label: &str,
    color: Option<u32>,
) -> Result<()> {
    let size = SIZE {
        cx: (HINT_WIDTH * scale).round().max(1.0) as i32,
        cy: (HINT_HEIGHT * scale).round().max(1.0) as i32,
    };
    hint.render(origin, size, |target| {
        let brush = unsafe { target.CreateSolidColorBrush(&rgb(0x101010), None)? };
        unsafe {
            target.FillRoundedRectangle(
                &PxRect::new(0.0, 0.0, HINT_WIDTH, HINT_HEIGHT)
                    .scaled(scale)
                    .as_rounded(8.0 * scale),
                &brush,
            );
            if let Some(color) = color {
                let chip = PxRect::new(5.0, 5.0, 29.0, 29.0)
                    .scaled(scale)
                    .as_rounded(8.0 * scale);
                brush.SetColor(&rgb(color));
                target.FillRoundedRectangle(&chip, &brush);
                brush.SetColor(&rgb(0xffffff));
                target.DrawRoundedRectangle(&chip, &brush, scale, None);
            }
            brush.SetColor(&rgb(0xffffff));
            target.DrawText(
                &label.encode_utf16().collect::<Vec<_>>(),
                font,
                &PxRect::new(
                    if color.is_some() { 28.0 } else { 0.0 },
                    0.0,
                    HINT_WIDTH,
                    HINT_HEIGHT,
                )
                .scaled(scale)
                .as_d2d(),
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        Ok(())
    })
}

fn hint_origin(point: POINT, work: RECT, scale: f32) -> POINT {
    let axis = |p: i32, lo: i32, hi: i32, length: f32| {
        let size = (length * scale).round() as i32;
        let gap = (10.0 * scale).round() as i32;
        let start = if p + gap + size <= hi {
            p + gap
        } else {
            p - gap - size
        };
        start.clamp(lo, (hi - size).max(lo))
    };
    POINT {
        x: axis(point.x, work.left, work.right, HINT_WIDTH),
        y: axis(point.y, work.top, work.bottom, HINT_HEIGHT),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entrance_crosses_rest_position_before_settling() {
        let start = entrance(0., 1.);
        assert!(start.offset <= -64 && start.radius > 0);
        let crossing = entrance(0.1325, 1.);
        assert!(crossing.active && crossing.offset == 0);
        let bounce = entrance(0.177, 1.);
        assert!((1..=3).contains(&bounce.offset));
        assert_eq!(bounce.radius, 0);
        assert_eq!(entrance(0.265, 1.), Motion::default());
    }

    #[test]
    fn blur_preserves_premultiplied_edges_and_column_isolation() {
        let mut pixels = [0; 24];
        pixels[8..12].copy_from_slice(&[30, 60, 90, 255]);
        vertical_blur(&mut pixels, 2, 1);
        for &row in pixels.as_chunks::<8>().0 {
            assert_eq!(row, [10, 20, 30, 85, 0, 0, 0, 0]);
        }
    }

    #[test]
    fn hint_flips_inside_negative_monitor_edges() {
        let bounds = RECT {
            left: -1600,
            top: -900,
            right: 0,
            bottom: 0,
        };
        let origin = hint_origin(POINT { x: -1, y: -1 }, bounds, 2.);
        assert!(origin.x + 232 < -1 && origin.y + 68 < -1);
        let origin = hint_origin(POINT { x: -1600, y: -900 }, bounds, 2.);
        assert_eq!((origin.x, origin.y), (-1580, -880));
    }

    #[test]
    fn icon_variants_share_alpha() {
        let bytes = variants(&ICONS, 48).unwrap();
        let (white, black) = bytes.split_at(ICONS.len() * 48 * 48 * 4);
        assert_eq!(white.len(), black.len());
        for (&a, &b) in white
            .as_chunks::<4>()
            .0
            .iter()
            .zip(black.as_chunks::<4>().0)
        {
            assert_eq!(a, [a[3]; 4]);
            assert_eq!(b, [0, 0, 0, a[3]]);
        }
    }

    #[test]
    fn toolbar_geometry_centers_and_fits_at_common_dpi_scales() {
        for (width, dpi) in [(1920, 96), (1280, 144), (800, 192), (480, 96)] {
            let work = RECT {
                left: -width / 2,
                top: 20,
                right: width / 2,
                bottom: 900,
            };
            let (scale, origin, size) = toolbar_geometry(work, dpi);
            assert!(scale > 0.0);
            assert!(size.cx <= width - 16);
            assert_eq!(origin.x, work.left + (width - size.cx) / 2);
            assert_eq!(
                size.cy,
                ((TOOLBAR_HEIGHT + 2.0 * PAD) * scale).round().max(1.0) as i32
            );
            for action in ACTIONS {
                let area = button_rect(action).scaled(scale);
                assert!(area.left >= 0.0 && area.right <= size.cx as f32);
                assert!(area.top >= 0.0 && area.bottom <= size.cy as f32);
            }
        }
    }
}

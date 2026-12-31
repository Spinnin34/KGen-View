use windows::{
    Win32::{
        Foundation::{POINT, RECT, SIZE},
        Graphics::{
            Direct2D::{
                Common::{D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT},
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
                D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, ID2D1Bitmap, ID2D1DCRenderTarget,
                ID2D1SolidColorBrush,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT,
                DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory,
                IDWriteFactory, IDWriteTextFormat,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
    },
    core::{PCWSTR, Result, w},
};

use crate::{
    i18n::Language,
    platform::playback::{Chapter, MediaDetails, Phase, PlaybackStatus, Preferences},
    platform::video_preview::{Frame as PreviewFrame, MAX_HEIGHT, MAX_WIDTH},
};

use super::{layout::PxRect, theme::rgb};

mod edge;
mod icons;
pub use icons::Icon;
use icons::VideoIcons;
mod layer;
mod menu;
pub use edge::{EdgeLayout, EdgeZone, ProgressLine, VolumeHit, VolumeLayout, VolumePainter};
pub use layer::{
    Layer, LayerKind, WM_PANEL_INPUT, WM_VIDEO_MENU_INPUT, WM_VOLUME_INPUT,
    set_video_cursor_hidden, video_cursor_hidden,
};
pub(crate) use layer::{WM_CAPTURE_TOOLBAR_INPUT, WM_CAPTURE_TOOLBAR_LEAVE};
pub use menu::{MenuCommand, MenuHit, MenuPage, MenuRow, VideoMenu};

const ACCENT: D2D1_COLOR_F = rgb(0xffffff);
const HOT_ACCENT: D2D1_COLOR_F = rgb(0xffffff);
const INK: D2D1_COLOR_F = rgb(0xf4f4f4);
const MUTED: D2D1_COLOR_F = rgb(0xb4b4b8);
/// Marks of the part that repeats.
const SECTION: D2D1_COLOR_F = rgb(0xffc857);
const TRACK: D2D1_COLOR_F = rgb(0x494950);
const PANEL: D2D1_COLOR_F = D2D1_COLOR_F {
    a: 0.96,
    ..rgb(0x050505)
};
const HOVER: D2D1_COLOR_F = rgb(0x36363d);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Play,
    Volume,
    Fullscreen,
    More,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Button(Action),
    Seek,
}

#[derive(Clone, PartialEq)]
pub struct PanelLayout {
    pub offset: POINT,
    pub size: SIZE,
    scale: f32,
    body: PxRect,
    play_surface: PxRect,
    buttons: Vec<(Action, PxRect)>,
    seek: PxRect,
}

/// Scales a thumbnail into the available space without distorting it, or hides it when the
/// window is too short for a useful image.
fn thumbnail_size(
    (width, height): (u32, u32),
    max_width: f32,
    max_height: f32,
    scale: f32,
) -> Option<(f32, f32)> {
    if width == 0 || height == 0 || max_width <= 0.0 || max_height <= 16.0 * scale {
        return None;
    }
    let (width, height) = (width as f32, height as f32);
    let factor = (max_width / width).min(max_height / height);
    Some((width * factor, height * factor))
}

impl PanelLayout {
    pub fn new(client: RECT, dpi_scale: f32) -> Option<Self> {
        let width = client.right - client.left;
        let height = client.bottom - client.top;
        if width < 100 || height < 60 {
            return None;
        }
        let scale = dpi_scale
            .min(height as f32 / 76.0)
            .min(width as f32 / 230.0);
        let inset = horizontal_inset(width, scale);
        let preview_space = ((MAX_HEIGHT as f32 + 34.0) * scale)
            .min((height as f32 - 48.0 * scale).max(22.0 * scale));
        let size = SIZE {
            cx: width - 2 * inset,
            cy: (preview_space + 34.0 * scale).round() as i32,
        };
        let width = size.cx as f32;
        let offset = POINT {
            x: client.left + inset,
            y: client.bottom - size.cy - (10.0 * scale).round() as i32,
        };
        let top = preview_space;
        let bottom = size.cy as f32;
        let play_surface = PxRect::new(0.0, top, 54.0 * scale, bottom);
        let body = PxRect::new(61.0 * scale, top, width, bottom);
        let button_width = 32.0 * scale;
        let buttons_left = width - 3.0 * button_width - 3.0 * scale;
        let seek = PxRect::new(
            body.left + 10.0 * scale,
            top,
            buttons_left - 8.0 * scale,
            bottom,
        );
        let buttons = vec![
            (Action::Play, play_surface),
            (
                Action::Volume,
                PxRect::new(buttons_left, top, buttons_left + button_width, bottom),
            ),
            (
                Action::More,
                PxRect::new(
                    buttons_left + button_width,
                    top,
                    buttons_left + 2.0 * button_width,
                    bottom,
                ),
            ),
            (
                Action::Fullscreen,
                PxRect::new(
                    buttons_left + 2.0 * button_width,
                    top,
                    buttons_left + 3.0 * button_width,
                    bottom,
                ),
            ),
        ];
        Some(Self {
            offset,
            size,
            scale,
            body,
            play_surface,
            buttons,
            seek,
        })
    }

    pub fn hit(&self, point: POINT) -> Option<Hit> {
        self.buttons
            .iter()
            .find_map(|(button, area)| area.contains(point).then_some(Hit::Button(*button)))
            .or_else(|| self.seek.contains(point).then_some(Hit::Seek))
    }

    pub fn fraction(&self, x: i32) -> f32 {
        let rect = self.seek;
        ((x as f32 - rect.left) / (rect.right - rect.left).max(1.0)).clamp(0.0, 1.0)
    }

    pub fn seek_fraction(&self, x: i32, duration_ms: i64, chapters: &[Chapter]) -> f32 {
        let fraction = self.fraction(x);
        self.chapter_near(fraction, duration_ms, chapters)
            .map_or(fraction, |chapter| {
                time_fraction(chapter.start_ms, duration_ms)
            })
    }

    fn chapter_near<'a>(
        &self,
        fraction: f32,
        duration_ms: i64,
        chapters: &'a [Chapter],
    ) -> Option<&'a Chapter> {
        if duration_ms <= 0 {
            return None;
        }
        let target = (duration_ms as f64 * f64::from(fraction)).round() as i64;
        let next = chapters.partition_point(|chapter| chapter.start_ms < target);
        let tolerance = 5.5 * self.scale / (self.seek.right - self.seek.left);
        [
            next.checked_sub(1).and_then(|index| chapters.get(index)),
            chapters.get(next),
        ]
        .into_iter()
        .flatten()
        .filter(|chapter| chapter.start_ms < duration_ms)
        .min_by_key(|chapter| chapter.start_ms.abs_diff(target))
        .filter(|chapter| {
            (time_fraction(chapter.start_ms, duration_ms) - fraction).abs() <= tolerance
        })
    }

    pub fn timeline_key(&self, status: PlaybackStatus, drag: Option<f32>) -> (i32, i64) {
        let elapsed = timeline_elapsed(status, drag);
        (
            (self.playhead_x(status, drag) * 4.0).round() as i32,
            elapsed / 1000,
        )
    }

    fn playhead_x(&self, status: PlaybackStatus, drag: Option<f32>) -> f32 {
        let fraction = drag.or_else(|| progress(status)).unwrap_or(0.0);
        self.seek.left + (self.seek.right - self.seek.left) * fraction
    }

    pub fn contains(&self, point: POINT) -> bool {
        self.body.contains(point) || self.play_surface.contains(point)
    }

    pub fn body_top(&self) -> i32 {
        self.offset.y + self.body.top.round() as i32
    }

    pub fn focus(
        &self,
        previous: Option<Action>,
        reverse: bool,
        model: &Model<'_>,
    ) -> Option<Action> {
        let actions: Vec<_> = self
            .buttons
            .iter()
            .map(|(button, _)| *button)
            .filter(|button| model.enabled(*button))
            .collect();
        let len = actions.len();
        let index =
            previous.and_then(|previous| actions.iter().position(|button| *button == previous));
        let index = match (index, reverse) {
            (None, false) => 0,
            (None, true) => len.saturating_sub(1),
            (Some(index), false) => (index + 1) % len,
            (Some(index), true) => (index + len - 1) % len,
        };
        actions.get(index).copied()
    }
}

pub const RATES: [f32; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Seeking,
    Buffering,
}

pub struct Model<'a> {
    pub status: PlaybackStatus,
    pub preferences: Preferences,
    pub language: Language,
    pub fullscreen: bool,
    /// The small window over the others.
    pub mini: bool,
    pub volume_open: bool,
    pub update_available: bool,
    pub hover: Option<Hit>,
    pub pressed: Option<Hit>,
    pub seek_hover: Option<f32>,
    pub seek_emphasis: f32,
    pub preview_frame: Option<&'a PreviewFrame>,
    pub focus: Option<Action>,
    pub drag: Option<f32>,
    pub activity: Option<Activity>,
    pub notice: Option<&'a str>,
    /// A short answer to the last action.
    pub hint: Option<&'a str>,
    /// Start and end of the part that repeats.
    pub section: (Option<i64>, Option<i64>),
    pub media: Option<&'a MediaDetails>,
}

impl Model<'_> {
    pub fn enabled(&self, action: Action) -> bool {
        match action {
            Action::Play => !matches!(self.status.phase, Phase::Opening),
            _ => true,
        }
    }

    pub fn label(&self, action: Action) -> &'static str {
        let labels = match action {
            Action::Play => match self.status.phase {
                Phase::Playing => ("Pausar", "Pause"),
                Phase::Ended => ("Repetir", "Replay"),
                Phase::Failed | Phase::MissingEngine => ("Volver a intentar", "Retry"),
                _ => ("Reproducir", "Play"),
            },
            Action::Volume => ("Volumen", "Volume"),
            Action::Fullscreen if self.mini => ("Volver a la ventana", "Back to the window"),
            Action::Fullscreen if self.fullscreen => {
                ("Salir de pantalla completa", "Exit full screen")
            }
            Action::Fullscreen => ("Pantalla completa", "Full screen"),
            Action::More => ("Configuración", "Settings"),
        };
        self.translate(labels)
    }

    fn translate(&self, labels: (&'static str, &'static str)) -> &'static str {
        match self.language {
            Language::Spanish => labels.0,
            Language::English => labels.1,
        }
    }

    fn icon(&self, action: Action) -> Icon {
        match action {
            Action::Play if self.status.phase == Phase::Playing => Icon::Pause,
            Action::Play => Icon::Play,
            Action::Volume => speaker_icon(self.preferences),
            Action::Fullscreen if self.fullscreen => Icon::Collapse,
            Action::Fullscreen => Icon::Expand,
            Action::More => Icon::Settings,
        }
    }

    fn message(&self) -> Option<&str> {
        self.notice.or_else(|| {
            let labels = match self.status.phase {
                Phase::Opening if self.status.dimensions.is_none() => {
                    ("Abriendo vídeo…", "Opening video…")
                }
                Phase::MissingEngine => (
                    "Instala KGen View o extrae el ZIP portátil para reproducir vídeos.",
                    "Install KGen View or extract the portable ZIP to play video.",
                ),
                Phase::Failed => (
                    "No se ha podido reproducir el vídeo.",
                    "Could not play this video.",
                ),
                _ => return None,
            };
            Some(self.translate(labels))
        })
    }
}

pub fn rate_label(rate: f32, language: Language) -> String {
    let value = rate.to_string();
    let value = if language == Language::Spanish {
        value.replace('.', ",")
    } else {
        value
    };
    format!("{value}×")
}

pub struct Painter {
    scale: f32,
    icons: VideoIcons,
    label: IDWriteTextFormat,
    brush: ID2D1SolidColorBrush,
    thumbnail: Option<(i64, usize, ID2D1Bitmap)>,
}

fn speaker_icon(preferences: Preferences) -> Icon {
    if preferences.muted || preferences.volume == 0 {
        Icon::Mute
    } else {
        Icon::Speaker
    }
}

pub(crate) fn text_format(
    factory: &IDWriteFactory,
    name: PCWSTR,
    size: f32,
    align: DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let format = factory.CreateTextFormat(
            name,
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!(""),
        )?;
        format.SetTextAlignment(align)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(format)
    }
}

impl Painter {
    fn new(target: &ID2D1DCRenderTarget, scale: f32) -> Result<Self> {
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = |name, size, align| text_format(&factory, name, size * scale, align);
            Ok(Self {
                scale,
                icons: VideoIcons::new(target, scale, 19.0)?,
                label: format(w!("Segoe UI"), 11.0, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                brush: target.CreateSolidColorBrush(&rgb(0xf1f1f6), None)?,
                thumbnail: None,
            })
        }
    }

    pub fn draw(
        painter: &mut Option<Self>,
        target: &ID2D1DCRenderTarget,
        layout: &PanelLayout,
        model: &Model<'_>,
    ) -> Result<()> {
        if painter
            .as_ref()
            .is_none_or(|value| value.scale != layout.scale)
        {
            *painter = Some(Self::new(target, layout.scale)?);
        }
        let painter = painter.as_mut().unwrap();
        unsafe { painter.scene(target, layout, model) };
        Ok(())
    }

    unsafe fn scene(
        &mut self,
        target: &ID2D1DCRenderTarget,
        layout: &PanelLayout,
        model: &Model<'_>,
    ) {
        let scale = layout.scale;
        let brush = &self.brush;
        surface(target, brush, layout.play_surface, scale);
        surface(target, brush, layout.body, scale);
        let draw_chars = |chars: &[u16], area: PxRect, format: &IDWriteTextFormat, color| unsafe {
            brush.SetColor(color);
            target.DrawText(
                chars,
                format,
                &area.as_d2d(),
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        };
        let label = |value: &str, area, format, color| {
            draw_chars(
                &value.encode_utf16().collect::<Vec<_>>(),
                area,
                format,
                color,
            )
        };
        let chapters = model
            .media
            .map_or(&[][..], |media| media.chapters.as_slice());
        if let Some(message) = model.message() {
            label(message, layout.seek, &self.label, &INK);
        } else {
            let preview = model
                .drag
                .or(model.seek_hover)
                .filter(|_| model.status.seekable);
            let activity = model.activity.map(|activity| {
                model.translate(match activity {
                    Activity::Seeking => ("Buscando…", "Seeking…"),
                    Activity::Buffering => ("Cargando…", "Buffering…"),
                })
            });
            let badge_text = activity.or(model.hint);
            if let Some(activity) = badge_text
                && preview.is_none()
            {
                let center = layout.body.right * 0.5;
                let half_width =
                    ((activity.chars().count() as f32 * 3.2 + 8.0) * scale).min(center);
                let badge = PxRect::new(
                    center - half_width,
                    (layout.seek.top - 24.0 * scale).max(0.0),
                    center + half_width,
                    layout.seek.top - 2.0 * scale,
                );
                unsafe {
                    brush.SetColor(&PANEL);
                    target.FillRoundedRectangle(&badge.as_rounded(5.0 * scale), brush);
                }
                label(activity, badge, &self.label, &INK);
            }
            let seek = layout.seek;
            let y = (seek.top + seek.bottom) * 0.5;
            let x = layout.playhead_x(model.status, model.drag);
            let preview_x = preview.map(|fraction| seek.left + (seek.right - seek.left) * fraction);
            let half = (1.7 + 1.5 * model.seek_emphasis.clamp(0.0, 1.0)) * scale;
            let rail = PxRect::new(seek.left, y - half, seek.right, y + half);
            unsafe {
                brush.SetColor(&TRACK);
                target.FillRoundedRectangle(&rail.as_rounded(half), brush);
                if x > rail.left {
                    let played = PxRect { right: x, ..rail };
                    brush.SetColor(if activity.is_some() {
                        &HOT_ACCENT
                    } else {
                        &ACCENT
                    });
                    target.FillRoundedRectangle(
                        &played.as_rounded(half.min((x - rail.left) * 0.5)),
                        brush,
                    );
                }
                brush.SetColor(&rgb(0xd1c7c2));
                let mut last_x = seek.left;
                for chapter in chapters.iter().filter(|chapter| {
                    chapter.start_ms > 0 && chapter.start_ms < model.status.duration_ms
                }) {
                    let marker = seek.left
                        + (seek.right - seek.left)
                            * time_fraction(chapter.start_ms, model.status.duration_ms);
                    if marker - last_x >= 3.5 * scale {
                        let tick = PxRect::new(
                            marker - 0.5 * scale,
                            y - 4.8 * scale,
                            marker + 0.5 * scale,
                            y + 4.8 * scale,
                        );
                        target.FillRectangle(&tick.as_d2d(), brush);
                        last_x = marker;
                    }
                }
            }
            if model.status.duration_ms > 0 {
                let place = |moment: i64| {
                    seek.left
                        + (seek.right - seek.left) * time_fraction(moment, model.status.duration_ms)
                };
                let (start, end) = model.section;
                unsafe {
                    brush.SetColor(&SECTION);
                    if let Some((start, end)) = start.zip(end) {
                        let part =
                            PxRect::new(place(start), y - half, place(end), y - half + 1.4 * scale);
                        target.FillRectangle(&part.as_d2d(), brush);
                    }
                    for x in [start, end].into_iter().flatten().map(place) {
                        let mark = PxRect::new(
                            x - 1.2 * scale,
                            y - 7.0 * scale,
                            x + 1.2 * scale,
                            y + 7.0 * scale,
                        );
                        target.FillRoundedRectangle(&mark.as_rounded(1.2 * scale), brush);
                    }
                }
            }
            if let Some((fraction, cursor)) = preview.zip(preview_x) {
                let milliseconds = timeline_elapsed(model.status, Some(fraction));
                let timecode = time_label(milliseconds);
                let chapter = layout
                    .chapter_near(fraction, model.status.duration_ms, chapters)
                    .map(|chapter| chapter.name.as_str())
                    .filter(|name| !name.is_empty());
                // Keep the last decoded frame and update the timestamp immediately.
                let frame = model.preview_frame;
                // The card wraps the image, whose proportions depend on each video.
                let image_size = frame.and_then(|frame| {
                    thumbnail_size(
                        (frame.width, frame.height),
                        (layout.size.cx as f32 - 4.0 * scale).min(MAX_WIDTH as f32 * scale),
                        (seek.top - 30.0 * scale).min(MAX_HEIGHT as f32 * scale),
                        scale,
                    )
                });
                let image_height = image_size.map_or(0.0, |(_, height)| height + 4.0 * scale);
                let caption = chapter
                    .filter(|_| image_size.is_some())
                    .map_or(timecode.clone(), |name| format!("{timecode}  {name}"));
                let caption_width = if caption == timecode {
                    64.0 * scale
                } else {
                    // Leave room for a chapter name even below a narrow vertical video.
                    (caption.chars().count() as f32 * 6.4 + 16.0).clamp(64.0, 196.0) * scale
                };
                let width = image_size
                    .map_or(0.0, |(width, _)| width + 4.0 * scale)
                    .max(caption_width)
                    .min(layout.size.cx as f32);
                let left =
                    (cursor - width * 0.5).clamp(0.0, (layout.size.cx as f32 - width).max(0.0));
                let bottom = seek.top - 4.0 * scale;
                let badge = PxRect::new(
                    left,
                    bottom - image_height - 22.0 * scale,
                    left + width,
                    bottom,
                );
                unsafe {
                    let rounded = badge.as_rounded(5.0 * scale);
                    brush.SetColor(&rgb(0x101010));
                    target.FillRoundedRectangle(&rounded, brush);
                }
                if let Some(frame) = frame
                    && let Some((w, h)) = image_size
                {
                    let key = (frame.position_ms, frame.pixels.as_ptr() as usize);
                    if self
                        .thumbnail
                        .as_ref()
                        .is_none_or(|(time, ptr, _)| (*time, *ptr) != key)
                    {
                        let properties = D2D1_BITMAP_PROPERTIES {
                            pixelFormat: D2D1_PIXEL_FORMAT {
                                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                alphaMode: D2D1_ALPHA_MODE_IGNORE,
                            },
                            dpiX: 96.0,
                            dpiY: 96.0,
                        };
                        self.thumbnail = unsafe {
                            target.CreateBitmap(
                                D2D_SIZE_U {
                                    width: frame.width,
                                    height: frame.height,
                                },
                                Some(frame.pixels.as_ptr().cast()),
                                frame.width * 4,
                                &properties,
                            )
                        }
                        .ok()
                        .map(|bitmap| (key.0, key.1, bitmap));
                    }
                    if let Some((_, _, bitmap)) = &self.thumbnail {
                        let image = PxRect::new(
                            left + (width - w) * 0.5,
                            badge.top + (image_height - h) * 0.5,
                            left + (width + w) * 0.5,
                            badge.top + (image_height + h) * 0.5,
                        );
                        unsafe {
                            target.DrawBitmap(
                                bitmap,
                                Some(&image.as_d2d()),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            )
                        };
                    }
                }
                if image_size.is_some() {
                    unsafe {
                        brush.SetColor(&rgb(0x74767b));
                        target.DrawRoundedRectangle(
                            &badge.inset(0.5 * scale).as_rounded(5.0 * scale),
                            brush,
                            scale,
                            None,
                        );
                    }
                }
                label(
                    &caption,
                    PxRect {
                        top: bottom - 22.0 * scale,
                        ..badge
                    },
                    &self.label,
                    &INK,
                );
            }
        }
        for (button, rect) in &layout.buttons {
            let rect = rect.inset(scale);
            let enabled = model.enabled(*button);
            let highlighted =
                model.hover == Some(Hit::Button(*button)) || model.focus == Some(*button);
            let pressed = model.pressed == Some(Hit::Button(*button)) && highlighted;
            unsafe {
                let size = (rect.right - rect.left).min(rect.bottom - rect.top) * 0.5;
                let x = (rect.left + rect.right) * 0.5;
                let y = (rect.top + rect.bottom) * 0.5;
                let square = PxRect::new(x - size, y - size, x + size, y + size);
                let button_shape = if *button == Action::Play {
                    rect.as_rounded(5.0 * scale)
                } else {
                    square.as_rounded((5.0 * scale).min(size))
                };
                let hover_background =
                    !matches!(*button, Action::Volume | Action::More | Action::Fullscreen);
                if enabled
                    && (pressed
                        || (hover_background
                            && (highlighted || (*button == Action::Volume && model.volume_open))))
                {
                    let background = if pressed { rgb(0x555555) } else { HOVER };
                    brush.SetColor(&background);
                    target.FillRoundedRectangle(&button_shape, brush);
                }
                if model.focus == Some(*button) {
                    brush.SetColor(&INK);
                    target.DrawRoundedRectangle(&button_shape, brush, 1.0, None);
                }
            }
            self.icons.draw(
                target,
                model.icon(*button),
                rect,
                if enabled { 1.0 } else { 0.45 },
            );
            if *button == Action::More && model.update_available {
                unsafe {
                    brush.SetColor(&INK);
                    target.FillEllipse(
                        &dot(
                            rect.right - 5.0 * scale,
                            rect.top + 6.0 * scale,
                            2.0 * scale,
                        ),
                        brush,
                    );
                }
            }
        }
        if model.seek_hover.is_none()
            && model.drag.is_none()
            && model.activity.is_none()
            && model.hint.is_none()
            && let Some(action) = match model.hover {
                Some(Hit::Button(action)) => Some(action),
                _ => model.focus,
            }
            && let Some((_, rect)) = layout.buttons.iter().find(|(button, _)| *button == action)
        {
            let text = model.label(action);
            let width =
                ((text.chars().count() as f32 * 6.0 + 16.0) * scale).min(layout.size.cx as f32);
            let left =
                ((rect.left + rect.right - width) * 0.5).clamp(0.0, layout.size.cx as f32 - width);
            let bottom = layout.body.top - 2.0 * scale;
            let badge = PxRect::new(left, (bottom - 22.0 * scale).max(0.0), left + width, bottom);
            unsafe {
                brush.SetColor(&PANEL);
                target.FillRoundedRectangle(&badge.as_rounded(4.0 * scale), brush);
            }
            label(text, badge, &self.label, &INK);
        }
    }
}

fn horizontal_inset(width: i32, scale: f32) -> i32 {
    (width as f32 * 0.022)
        .clamp(8.0 * scale, 24.0 * scale)
        .round() as i32
}

fn surface(target: &ID2D1DCRenderTarget, brush: &ID2D1SolidColorBrush, bounds: PxRect, scale: f32) {
    let bounds = bounds.inset(0.5);
    let rounded = bounds.as_rounded(7.0 * scale);
    unsafe {
        brush.SetColor(&PANEL);
        target.FillRoundedRectangle(&rounded, brush);
    }
}

fn dot(x: f32, y: f32, radius: f32) -> D2D1_ELLIPSE {
    let mut ellipse = D2D1_ELLIPSE {
        radiusX: radius,
        radiusY: radius,
        ..Default::default()
    };
    ellipse.point.X = x;
    ellipse.point.Y = y;
    ellipse
}

fn timeline_elapsed(status: PlaybackStatus, drag: Option<f32>) -> i64 {
    let elapsed = drag.map_or(status.elapsed_ms, |fraction| {
        (status.duration_ms as f64 * f64::from(fraction)).round() as i64
    });
    elapsed.clamp(
        0,
        if status.duration_ms > 0 {
            status.duration_ms
        } else {
            i64::MAX
        },
    )
}

fn progress(status: PlaybackStatus) -> Option<f32> {
    (status.duration_ms > 0).then(|| time_fraction(status.elapsed_ms, status.duration_ms))
}

fn time_fraction(elapsed_ms: i64, duration_ms: i64) -> f32 {
    (elapsed_ms as f64 / duration_ms as f64).clamp(0.0, 1.0) as f32
}

pub fn time_label(ms: i64) -> String {
    let seconds = ms / 1000;
    let minutes = seconds / 60;
    if minutes < 60 {
        format!("{minutes}:{:02}", seconds % 60)
    } else {
        format!("{}:{:02}:{:02}", minutes / 60, minutes % 60, seconds % 60)
    }
}

/// Reads a moment such as `12:35`, `1:02:03`, `90` or `4:05.5`, in milliseconds.
pub fn parse_time(text: &str) -> Option<i64> {
    let text = text.trim().replace(',', ".");
    let parts: Vec<&str> = text.split(':').collect();
    let (seconds, higher) = parts.split_last()?;
    if higher.len() > 2 || seconds.starts_with(['+', '-']) {
        return None;
    }
    let seconds: f64 = seconds.parse().ok()?;
    if !(0.0..1e7).contains(&seconds) || (!higher.is_empty() && seconds >= 60.0) {
        return None;
    }
    let mut minutes = 0i64;
    for (index, part) in higher.iter().enumerate() {
        let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        let value = part.parse::<i64>().ok().filter(|_| digits)?;
        if value > 100_000 || (index > 0 && value >= 60) {
            return None;
        }
        minutes = minutes * 60 + value;
    }
    Some(minutes * 60_000 + (seconds * 1000.0).round() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_are_read_as_people_write_them() {
        for (text, expected) in [
            ("12:35", 755_000),
            (" 1:02:03 ", 3_723_000),
            ("90", 90_000),
            ("4:05,5", 245_500),
            ("75:00", 4_500_000),
        ] {
            assert_eq!(parse_time(text), Some(expected), "{text}");
        }
        for text in [
            "", "a", "1:60", "-5", "1:2:3:4", "1:75:00", ":30", "nan", "inf",
        ] {
            assert_eq!(parse_time(text), None, "{text}");
        }
    }

    #[test]
    fn thumbnails_fit_the_available_space_without_distortion() {
        for (width, height) in [(192, 108), (81, 144), (192, 144), (144, 144), (192, 81)] {
            for (max_width, max_height) in [(192.0, 144.0), (120.0, 144.0), (384.0, 60.0)] {
                let (w, h) = thumbnail_size((width, height), max_width, max_height, 1.0).unwrap();
                assert!(w <= max_width + 0.01 && h <= max_height + 0.01);
                assert!((w / h - width as f32 / height as f32).abs() < 0.01);
            }
        }
        assert_eq!(thumbnail_size((192, 108), 192.0, 10.0, 1.0), None);
        assert_eq!(thumbnail_size((0, 108), 192.0, 144.0, 1.0), None);
    }
}

use super::{ID2D1Bitmap, ID2D1DCRenderTarget, PxRect, Result};
use crate::ui::screenshot::{atlas, draw_cell, variants};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Play,
    Pause,
    Speaker,
    Mute,
    Settings,
    Expand,
    Collapse,
    Close,
    Back,
    Check,
    Chevron,
    Minus,
    Plus,
    Up,
    Down,
    Subtitles,
    Picture,
    Chapters,
    List,
    Mini,
    Folder,
    Info,
}

const SOURCES: [&[u8]; Icon::Info as usize + 1] = [
    include_bytes!("../../../resources/capture-icons/play-button.svg"),
    include_bytes!("../../../resources/capture-icons/pause.svg"),
    include_bytes!("../../../resources/capture-icons/speaker.svg"),
    include_bytes!("../../../resources/capture-icons/speaker-off.svg"),
    include_bytes!("../../../resources/video-icons/settings.svg"),
    include_bytes!("../../../resources/video-icons/expand.svg"),
    include_bytes!("../../../resources/video-icons/collapse.svg"),
    include_bytes!("../../../resources/video-icons/close.svg"),
    include_bytes!("../../../resources/video-icons/back.svg"),
    include_bytes!("../../../resources/capture-icons/check.svg"),
    include_bytes!("../../../resources/video-icons/chevron.svg"),
    include_bytes!("../../../resources/video-icons/minus.svg"),
    include_bytes!("../../../resources/video-icons/plus.svg"),
    include_bytes!("../../../resources/video-icons/up.svg"),
    include_bytes!("../../../resources/video-icons/down.svg"),
    include_bytes!("../../../resources/video-icons/subtitles.svg"),
    include_bytes!("../../../resources/video-icons/picture.svg"),
    include_bytes!("../../../resources/video-icons/chapters.svg"),
    include_bytes!("../../../resources/video-icons/list.svg"),
    include_bytes!("../../../resources/video-icons/mini.svg"),
    include_bytes!("../../../resources/video-icons/folder.svg"),
    include_bytes!("../../../resources/video-icons/info.svg"),
];

pub(super) struct VideoIcons {
    bitmap: ID2D1Bitmap,
    size: f32,
}

impl VideoIcons {
    pub(super) fn new(target: &ID2D1DCRenderTarget, scale: f32, size: f32) -> Result<Self> {
        let pixels = (size * scale).round().clamp(1.0, 512.0) as u32;
        Ok(Self {
            bitmap: atlas(pixels, &variants(&SOURCES, pixels)?, target)?,
            size: pixels as f32,
        })
    }

    pub(super) fn draw(
        &self,
        target: &ID2D1DCRenderTarget,
        icon: Icon,
        rect: PxRect,
        opacity: f32,
    ) {
        let x = ((rect.left + rect.right - self.size) * 0.5).round();
        let y = ((rect.top + rect.bottom - self.size) * 0.5).round();
        let area = PxRect::new(x, y, x + self.size, y + self.size);
        draw_cell(target, &self.bitmap, icon as u32, false, area, opacity);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_icons_have_solid_fills_and_transparent_corners() -> Result<()> {
        for size in [15, 19, 24, 38] {
            let bytes = variants(&SOURCES, size)?;
            let side = size as usize;
            let stride = SOURCES.len() * side * 4;
            for i in 0..SOURCES.len() {
                let mut solid = 0;
                for row in bytes.chunks_exact(stride).take(side) {
                    let cell = &row[i * side * 4..(i + 1) * side * 4];
                    solid += cell
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .filter(|pixel| pixel[3] > 220)
                        .count();
                }
                assert!(solid > side * side / 16, "icon {i} at {size}px");
                assert_eq!(bytes[i * side * 4 + 3], 0);
            }
        }
        Ok(())
    }
}

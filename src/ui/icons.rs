//! Bitmap atlas generated at compile time from the user's original toolbar PNGs.
//! It is uploaded once to Direct2D and reused for every repaint.

use windows::Win32::Graphics::{
    Direct2D::{
        Common::{D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, ID2D1Bitmap,
        ID2D1HwndRenderTarget,
    },
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
};

use super::layout::PxRect;

const ICON_SIZE: u32 = 48;
const ICON_COUNT: u32 = 11;
const ATLAS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/toolbar-atlas.bgra"));

#[derive(Clone, Copy)]
pub enum Icon {
    Open = 0,
    Save = 1,
    Previous = 2,
    Next = 3,
    Info = 4,
    Copy = 5,
    CopyUrl = 6,
    RotateLeft = 7,
    RotateRight = 8,
    Fullscreen = 9,
    Download = 10,
}

pub unsafe fn create_atlas(target: &ID2D1HwndRenderTarget) -> windows::core::Result<ID2D1Bitmap> {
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
                width: ICON_SIZE * ICON_COUNT,
                height: ICON_SIZE,
            },
            Some(ATLAS.as_ptr().cast()),
            ICON_SIZE * ICON_COUNT * 4,
            &properties,
        )
    }
}

pub unsafe fn draw(
    target: &ID2D1HwndRenderTarget,
    icon: Icon,
    bounds: PxRect,
    atlas: &ID2D1Bitmap,
) {
    let available = (bounds.right - bounds.left).min(bounds.bottom - bounds.top);
    let size = (available - 5.0).max(16.0);
    let left = (bounds.left + bounds.right - size) * 0.5;
    let top = (bounds.top + bounds.bottom - size) * 0.5;
    let source_left = icon as u32 * ICON_SIZE;
    unsafe {
        target.DrawBitmap(
            atlas,
            Some(&D2D_RECT_F {
                left,
                top,
                right: left + size,
                bottom: top + size,
            }),
            1.0,
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
            Some(&D2D_RECT_F {
                left: source_left as f32,
                top: 0.0,
                right: (source_left + ICON_SIZE) as f32,
                bottom: ICON_SIZE as f32,
            }),
        )
    };
}

/// Line icons in a 20-DIP square, shared by the reader and capture controls.
pub(crate) enum LineIcon {
    Width,
    Page,
    Pipette,
    Monitor,
    Folder,
}
impl LineIcon {
    pub(crate) fn draw(
        self,
        target: &windows::Win32::Graphics::Direct2D::ID2D1RenderTarget,
        brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
        area: PxRect,
        scale: f32,
    ) {
        let ox = (area.left + area.right) * 0.5 - 10.0 * scale;
        let oy = (area.top + area.bottom) * 0.5 - 10.0 * scale;
        let point = |(x, y): (i32, i32)| {
            let mut p = windows::Win32::Graphics::Direct2D::D2D1_ELLIPSE::default().point;
            p.X = ox + x as f32 * scale;
            p.Y = oy + y as f32 * scale;
            p
        };
        let stroke = |vertices: &[(i32, i32)]| {
            for pair in vertices.windows(2) {
                unsafe {
                    target.DrawLine(point(pair[0]), point(pair[1]), brush, 1.5 * scale, None);
                }
            }
        };
        match self {
            Self::Width => {
                stroke(&[(1, 3), (1, 17)]);
                stroke(&[(19, 3), (19, 17)]);
                stroke(&[(4, 10), (16, 10)]);
                stroke(&[(7, 6), (4, 10), (7, 14)]);
                stroke(&[(13, 6), (16, 10), (13, 14)]);
            }
            Self::Page => {
                stroke(&[(4, 19), (4, 1), (12, 1), (16, 5), (16, 19), (4, 19)]);
                stroke(&[(11, 1), (11, 6), (16, 6)]);
                stroke(&[(7, 10), (13, 10)]);
                stroke(&[(7, 14), (12, 14)]);
            }
            Self::Pipette => {
                stroke(&[(10, 7), (3, 14), (2, 18), (6, 17), (13, 10)]);
                stroke(&[(8, 5), (15, 12)]);
                stroke(&[(11, 7), (16, 2), (18, 2), (19, 4), (13, 10)]);
            }
            Self::Monitor => {
                stroke(&[(1, 15), (1, 3), (19, 3), (19, 15), (1, 15)]);
                stroke(&[(10, 15), (10, 18)]);
                stroke(&[(5, 18), (15, 18)]);
            }
            Self::Folder => {
                stroke(&[(1, 17), (1, 3), (8, 3), (10, 5), (19, 5), (19, 17), (1, 17)]);
                stroke(&[(1, 8), (19, 8)]);
            }
        }
    }
}

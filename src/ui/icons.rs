//! SVG controls are rasterized once per target and display scale.
use windows::Win32::Graphics::{
    Direct2D::{
        Common::{D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, ID2D1Bitmap,
        ID2D1HwndRenderTarget,
    },
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
};

use super::layout::PxRect;

const TOOLBAR: [&[u8]; 13] = [
    include_bytes!("../../resources/toolbar/open.svg"),
    include_bytes!("../../resources/toolbar/save.svg"),
    include_bytes!("../../resources/toolbar/previous.svg"),
    include_bytes!("../../resources/toolbar/next.svg"),
    include_bytes!("../../resources/toolbar/info.svg"),
    include_bytes!("../../resources/toolbar/copy.svg"),
    include_bytes!("../../resources/toolbar/copy-url.svg"),
    include_bytes!("../../resources/toolbar/rotate-left.svg"),
    include_bytes!("../../resources/toolbar/rotate-right.svg"),
    include_bytes!("../../resources/toolbar/fullscreen.svg"),
    include_bytes!("../../resources/toolbar/download.svg"),
    include_bytes!("../../resources/toolbar/shines.svg"),
    include_bytes!("../../resources/toolbar/trash.svg"),
];

pub(super) fn cell_size(scale: f32) -> u32 {
    (48.0 * scale).ceil().clamp(48.0, 512.0) as u32
}

pub(super) fn render_icons(sources: &[&[u8]], size: u32) -> windows::core::Result<Vec<u8>> {
    use resvg::{
        tiny_skia::{Pixmap, Transform},
        usvg,
    };
    use windows::{
        Win32::Foundation::{E_FAIL, E_OUTOFMEMORY},
        core::Error,
    };
    let mut pixels =
        Pixmap::new(size * sources.len() as u32, size).ok_or_else(|| Error::from(E_OUTOFMEMORY))?;
    let options = usvg::Options::default();
    for (index, source) in sources.iter().enumerate() {
        let tree = usvg::Tree::from_data(source, &options)
            .map_err(|e| Error::new(E_FAIL, e.to_string()))?;
        let scale = size as f32 / tree.size().width();
        let transform =
            Transform::from_scale(scale, scale).post_translate(index as f32 * size as f32, 0.);
        resvg::render(&tree, transform, &mut pixels.as_mut());
    }
    let mut bytes = pixels.take();
    for pixel in bytes.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Ok(bytes)
}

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
    Shines,
    Trash,
}

pub unsafe fn create_atlas(
    size: u32,
    target: &ID2D1HwndRenderTarget,
    beta: bool,
) -> windows::core::Result<ID2D1Bitmap> {
    let bytes = if beta {
        // Recolor the vector fills before rasterization to preserve antialiased edges.
        const COLORS: [&str; TOOLBAR.len()] = [
            "a7c957", "6a994e", "386641", "386641", "dce8b4", "b08968", "a7c957", "6a994e",
            "6a994e", "dce8b4", "386641", "a7c957", "b08968",
        ];
        let icons: Vec<_> = TOOLBAR
            .iter()
            .zip(COLORS)
            .map(|(source, color)| {
                let mut svg = String::from_utf8_lossy(source).into_owned();
                if let Some((_, tail)) = svg.split_once("fill=\"#")
                    && let Some(original) = tail.get(..6)
                {
                    if svg.contains("stroke=\"#416940") {
                        svg = svg
                            .replace("#b8ff85", "#dce8b4")
                            .replace("#416940", "#386641");
                    } else {
                        svg = svg.replacen(original, color, 1);
                    }
                }
                svg
            })
            .collect();
        let sources: Vec<_> = icons.iter().map(|svg| svg.as_bytes()).collect();
        render_icons(&sources, size)?
    } else {
        render_icons(&TOOLBAR, size)?
    };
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
                width: size * TOOLBAR.len() as u32,
                height: size,
            },
            Some(bytes.as_ptr().cast()),
            size * TOOLBAR.len() as u32 * 4,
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
    let cell = unsafe { atlas.GetPixelSize() }.height;
    let source_left = icon as u32 * cell;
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
                right: (source_left + cell) as f32,
                bottom: cell as f32,
            }),
        )
    };
}

/// Line icons in a 20-DIP square, for the PDF reader.
pub(crate) enum LineIcon {
    Width,
    Page,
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
            Self::Folder => {
                stroke(&[(1, 17), (1, 3), (8, 3), (10, 5), (19, 5), (19, 17), (1, 17)]);
                stroke(&[(1, 8), (19, 8)]);
            }
        }
    }
}

#[test]
fn toolbar_preserves_original_silhouettes() {
    let bytes = render_icons(&TOOLBAR, 128).unwrap();
    for (index, name) in [
        "open",
        "save",
        "previous",
        "next",
        "info",
        "copy",
        "copy-url",
        "rotate-left",
        "rotate-right",
        "fullscreen",
        "download",
        "shines",
        "trash",
    ]
    .iter()
    .enumerate()
    {
        if *name == "download" {
            continue;
        }
        let original = image::open(format!("resources/toolbar/{name}.png"))
            .unwrap()
            .into_rgba8();
        let error: u32 = original
            .enumerate_pixels()
            .map(|(x, y, pixel)| {
                let offset = (y as usize * TOOLBAR.len() * 128 + index * 128 + x as usize) * 4;
                u32::from(bytes[offset + 3].abs_diff(pixel[3]))
            })
            .sum();
        assert!(error < 128 * 128 * 3, "{name}: {error}");
    }
}

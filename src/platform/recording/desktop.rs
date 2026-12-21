//! Reads one monitor through DXGI desktop duplication, draws the pointer and
//! converts the result to the encoder's format. Every step stays on the GPU.
use std::mem::ManuallyDrop;

use windows::{
    Win32::{
        Foundation::{E_FAIL, HMODULE, RECT},
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_ALPHA_MODE_PREMULTIPLIED,
                    D2D1_COMPOSITE_MODE, D2D1_COMPOSITE_MODE_MASK_INVERT,
                    D2D1_COMPOSITE_MODE_SOURCE_OVER, D2D1_PIXEL_FORMAT,
                },
                D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1,
                D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1CreateDevice, ID2D1Bitmap1,
                ID2D1DeviceContext,
            },
            Direct3D::{
                D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
                D3D_FEATURE_LEVEL_11_0,
            },
            Direct3D11::*,
            Dxgi::{Common::*, *},
            Gdi::HMONITOR,
        },
    },
    core::{Error, Interface, Result},
};

use super::writer::Frame;

fn size(rect: RECT) -> (u32, u32) {
    (
        (rect.right - rect.left).max(0) as u32,
        (rect.bottom - rect.top).max(0) as u32,
    )
}

struct Screen {
    output: IDXGIOutput1,
    adapter: IDXGIAdapter1,
    bounds: RECT,
}

fn screens() -> Result<Vec<(HMONITOR, Screen)>> {
    let mut found = Vec::new();
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        for index in 0..32 {
            let Ok(adapter) = factory.EnumAdapters1(index) else {
                break;
            };
            for index in 0..32 {
                let Ok(output) = adapter.EnumOutputs(index) else {
                    break;
                };
                let description = output.GetDesc()?;
                if description.AttachedToDesktop.as_bool() {
                    found.push((
                        description.Monitor,
                        Screen {
                            output: output.cast()?,
                            adapter: adapter.clone(),
                            bounds: description.DesktopCoordinates,
                        },
                    ));
                }
            }
        }
    }
    Ok(found)
}

fn find_screen(monitor: HMONITOR) -> Result<Screen> {
    screens()?
        .into_iter()
        .find(|(handle, _)| *handle == monitor)
        .map(|(_, screen)| screen)
        .ok_or_else(|| Error::new(E_FAIL, "La pantalla ya no está disponible."))
}

/// The recorded area inside a monitor, with the even size that 4:2:0 needs.
pub(super) fn fit_area(bounds: RECT, region: Option<RECT>) -> RECT {
    const SMALLEST: i32 = 160;
    let (width, height) = (bounds.right - bounds.left, bounds.bottom - bounds.top);
    let axis = |from: i32, to: i32, length: i32| {
        let size = ((to - from).clamp(SMALLEST.min(length), length)) & !1;
        let start = from.clamp(0, length - size);
        (start, start + size)
    };
    let region = region.map_or(
        RECT {
            right: width,
            bottom: height,
            ..Default::default()
        },
        |area| RECT {
            left: area.left - bounds.left,
            top: area.top - bounds.top,
            right: area.right - bounds.left,
            bottom: area.bottom - bounds.top,
        },
    );
    let (left, right) = axis(region.left, region.right, width);
    let (top, bottom) = axis(region.top, region.bottom, height);
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

/// Centers `source` in `target` without changing its proportions.
fn letterbox(source: (u32, u32), target: (u32, u32)) -> RECT {
    let scale = (f64::from(target.0) / f64::from(source.0.max(1)))
        .min(f64::from(target.1) / f64::from(source.1.max(1)));
    let width = ((f64::from(source.0) * scale).round() as i32).min(target.0 as i32);
    let height = ((f64::from(source.1) * scale).round() as i32).min(target.1 as i32);
    let left = (target.0 as i32 - width) / 2;
    let top = (target.1 as i32 - height) / 2;
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

#[derive(Default)]
struct Pointer {
    visible: bool,
    x: i32,
    y: i32,
    size: (u32, u32),
    normal: Option<ID2D1Bitmap1>,
    inverted: Option<ID2D1Bitmap1>,
}

impl Pointer {
    /// Where the pointer covers the recorded area, if it is shown there.
    fn place(&self, area: RECT) -> Option<RECT> {
        if !self.visible || (self.normal.is_none() && self.inverted.is_none()) {
            return None;
        }
        cover(area, (self.x, self.y), self.size)
    }
}

/// Part of `area`, in its own coordinates, that an image at desktop `position` covers.
fn cover(area: RECT, (x, y): (i32, i32), (width, height): (u32, u32)) -> Option<RECT> {
    let (limit_x, limit_y) = size(area);
    let (left, top) = (x - area.left, y - area.top);
    let place = RECT {
        left: left.max(0),
        top: top.max(0),
        right: left.saturating_add(width as i32).min(limit_x as i32),
        bottom: top.saturating_add(height as i32).min(limit_y as i32),
    };
    (place.left < place.right && place.top < place.bottom).then_some(place)
}

struct Shape {
    width: u32,
    height: u32,
    /// Premultiplied pixels drawn over the desktop.
    normal: Vec<u8>,
    /// Pixels that invert the desktop below, such as a text cursor.
    inverted: Option<Vec<u8>>,
}

fn decode_shape(info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO, data: &[u8]) -> Option<Shape> {
    let mono = info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
    let masked = info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;
    let width = info.Width as usize;
    let height = info.Height as usize / if mono { 2 } else { 1 };
    let pitch = info.Pitch as usize;
    let row = if mono { width.div_ceil(8) } else { width * 4 };
    if width == 0
        || height == 0
        || width > 1024
        || height > 1024
        || pitch < row
        || data.len() < pitch * info.Height as usize
    {
        return None;
    }
    let mut normal = vec![0u8; width * height * 4];
    let mut inverted = vec![0u8; normal.len()];
    for y in 0..height {
        for x in 0..width {
            let at = (y * width + x) * 4;
            if mono {
                let bit = |row: usize| data[row * pitch + x / 8] >> (7 - x % 8) & 1;
                match (bit(y), bit(y + height)) {
                    (0, color) => {
                        normal[at..at + 3].fill(color * 255);
                        normal[at + 3] = 255;
                    }
                    (_, 1) => inverted[at..at + 4].fill(255),
                    _ => {}
                }
                continue;
            }
            let source = &data[y * pitch + x * 4..][..4];
            if masked {
                if source[3] == 0 {
                    normal[at..at + 3].copy_from_slice(&source[..3]);
                    normal[at + 3] = 255;
                } else if source[..3] != [0, 0, 0] {
                    inverted[at..at + 3].copy_from_slice(&source[..3]);
                    inverted[at + 3] = 255;
                }
            } else {
                let alpha = u32::from(source[3]);
                for channel in 0..3 {
                    normal[at + channel] = ((u32::from(source[channel]) * alpha + 127) / 255) as u8;
                }
                normal[at + 3] = source[3];
            }
        }
    }
    let inverted = inverted.iter().any(|value| *value != 0).then_some(inverted);
    Some(Shape {
        width: width as u32,
        height: height as u32,
        normal,
        inverted,
    })
}

fn pixel_format(
    alpha: windows::Win32::Graphics::Direct2D::Common::D2D1_ALPHA_MODE,
) -> D2D1_PIXEL_FORMAT {
    D2D1_PIXEL_FORMAT {
        format: DXGI_FORMAT_B8G8R8A8_UNORM,
        alphaMode: alpha,
    }
}

/// Textures and the converter for one monitor mode.
struct Canvas {
    area: RECT,
    raw_size: (u32, u32),
    rotation: DXGI_MODE_ROTATION,
    /// Unrotated copy, only for turned monitors.
    raw: Option<ID2D1Bitmap1>,
    raw_texture: Option<ID3D11Texture2D>,
    clean: ID3D11Texture2D,
    clean_target: ID2D1Bitmap1,
    clean_input: ID3D11VideoProcessorInputView,
    /// The desktop with the pointer. Only kept up to date while one is drawn.
    composed: ID3D11Texture2D,
    composed_target: ID2D1Bitmap1,
    composed_input: ID3D11VideoProcessorInputView,
    /// Pointer area in `composed`, or none to encode `clean` directly.
    drawn: Option<RECT>,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
}

struct Reader {
    size: (u32, u32),
    scaled: ID3D11Texture2D,
    target: ID2D1Bitmap1,
    staging: ID3D11Texture2D,
}

pub(super) struct Desktop {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext1,
    draw: ID2D1DeviceContext,
    monitor: HMONITOR,
    region: Option<RECT>,
    show_pointer: bool,
    duplication: Option<IDXGIOutputDuplication>,
    canvas: Option<Canvas>,
    /// Small copy that the processor can read, only for GIF.
    reader: Option<Reader>,
    pointer: Pointer,
    shape_buffer: Vec<u8>,
    primed: bool,
    desktop_changed: bool,
    pointer_changed: bool,
}

impl Desktop {
    pub(super) fn open(
        monitor: HMONITOR,
        region: Option<RECT>,
        show_pointer: bool,
    ) -> Result<Self> {
        let screen = find_screen(monitor)?;
        unsafe {
            let adapter: IDXGIAdapter = screen.adapter.cast()?;
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                Some(&adapter),
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[
                    D3D_FEATURE_LEVEL_11_0,
                    D3D_FEATURE_LEVEL_10_1,
                    D3D_FEATURE_LEVEL_10_0,
                ]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device: ID3D11Device = device.ok_or_else(Error::empty)?;
            let context: ID3D11DeviceContext = context.ok_or_else(Error::empty)?;
            // The encoder uses the same device from its own threads.
            let _ = device
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let dxgi: IDXGIDevice = device.cast()?;
            // Keeps a steady rate while a game saturates the GPU.
            let _ = dxgi.SetGPUThreadPriority(5);
            let draw = D2D1CreateDevice(&dxgi, None)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            Ok(Self {
                video_device: device.cast()?,
                video_context: context.cast()?,
                device,
                context,
                draw,
                monitor,
                region,
                show_pointer,
                duplication: None,
                canvas: None,
                reader: None,
                pointer: Pointer::default(),
                shape_buffer: Vec::new(),
                primed: false,
                desktop_changed: false,
                pointer_changed: false,
            })
        }
    }

    pub(super) fn device(&self) -> &ID3D11Device {
        &self.device
    }

    /// Size of the recorded area in desktop pixels.
    pub(super) fn area_size(&self) -> (u32, u32) {
        self.canvas
            .as_ref()
            .map_or((0, 0), |canvas| size(canvas.area))
    }

    pub(super) fn is_connected(&self) -> bool {
        self.duplication.is_some()
    }

    /// Whether a desktop image is available to encode.
    pub(super) fn is_ready(&self) -> bool {
        self.primed
    }

    pub(super) fn changed(&self) -> bool {
        self.desktop_changed
            || (self.pointer_changed
                && self.canvas.as_ref().is_some_and(|canvas| {
                    canvas.drawn.is_some() || self.pointer.place(canvas.area).is_some()
                }))
    }

    /// Starts, or starts again after a mode change, the secure desktop or a
    /// full-screen switch. The last image stays until a new one arrives.
    pub(super) fn connect(
        &mut self,
        output_size: impl FnOnce((u32, u32)) -> (u32, u32),
    ) -> Result<()> {
        self.duplication = None;
        let screen = find_screen(self.monitor)?;
        let duplication = unsafe { screen.output.DuplicateOutput(&self.device)? };
        let description = unsafe { duplication.GetDesc() };
        let raw_size = (description.ModeDesc.Width, description.ModeDesc.Height);
        let area = fit_area(screen.bounds, self.region);
        let reusable = self.canvas.as_ref().is_some_and(|canvas| {
            canvas.area == area
                && canvas.raw_size == raw_size
                && canvas.rotation == description.Rotation
        });
        if !reusable {
            self.primed = false;
            self.canvas = Some(self.canvas(
                area,
                raw_size,
                description.Rotation,
                output_size(size(area)),
            )?);
        }
        self.duplication = Some(duplication);
        Ok(())
    }

    /// Simulates a mode change in tests.
    #[cfg(test)]
    pub(super) fn forget(&mut self) {
        (self.duplication, self.canvas, self.primed) = (None, None, false);
    }

    fn texture(&self, (width, height): (u32, u32)) -> Result<(ID3D11Texture2D, ID2D1Bitmap1)> {
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: pixel_format(D2D1_ALPHA_MODE_IGNORE),
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
            colorContext: ManuallyDrop::new(None),
        };
        unsafe {
            let mut texture = None;
            self.device
                .CreateTexture2D(&description, None, Some(&mut texture))?;
            let texture = texture.ok_or_else(Error::empty)?;
            let surface: IDXGISurface = texture.cast()?;
            let bitmap = self
                .draw
                .CreateBitmapFromDxgiSurface(&surface, Some(&properties))?;
            Ok((texture, bitmap))
        }
    }

    fn canvas(
        &self,
        area: RECT,
        raw_size: (u32, u32),
        rotation: DXGI_MODE_ROTATION,
        output: (u32, u32),
    ) -> Result<Canvas> {
        let turned = !matches!(
            rotation,
            DXGI_MODE_ROTATION_UNSPECIFIED | DXGI_MODE_ROTATION_IDENTITY
        );
        let (raw_texture, raw) = if turned {
            let (texture, bitmap) = self.texture(raw_size)?;
            (Some(texture), Some(bitmap))
        } else {
            (None, None)
        };
        let (width, height) = size(area);
        let (clean, clean_target) = self.texture((width, height))?;
        let (composed, composed_target) = self.texture((width, height))?;
        let rate = DXGI_RATIONAL {
            Numerator: 60,
            Denominator: 1,
        };
        let content = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: width,
            InputHeight: height,
            OutputFrameRate: rate,
            OutputWidth: output.0,
            OutputHeight: output.1,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        unsafe {
            let enumerator = self.video_device.CreateVideoProcessorEnumerator(&content)?;
            let processor = self.video_device.CreateVideoProcessor(&enumerator, 0)?;
            let description = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let input = |texture: &ID3D11Texture2D| {
                let mut view = None;
                self.video_device.CreateVideoProcessorInputView(
                    texture,
                    &enumerator,
                    &description,
                    Some(&mut view),
                )?;
                view.ok_or_else(Error::empty)
            };
            let (clean_input, composed_input) = (input(&clean)?, input(&composed)?);
            let context = &self.video_context;
            // Drivers may otherwise sharpen or denoise the desktop.
            context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
            context.VideoProcessorSetStreamColorSpace1(
                &processor,
                0,
                DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
            );
            context.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            let target = letterbox((width, height), output);
            context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&target));
            let black = D3D11_VIDEO_COLOR {
                Anonymous: D3D11_VIDEO_COLOR_0 {
                    YCbCr: D3D11_VIDEO_COLOR_YCbCrA {
                        Y: 0.0625,
                        Cb: 0.5,
                        Cr: 0.5,
                        A: 1.0,
                    },
                },
            };
            context.VideoProcessorSetOutputBackgroundColor(&processor, true, &black);
            Ok(Canvas {
                area,
                raw_size,
                rotation,
                raw,
                raw_texture,
                clean,
                clean_target,
                clean_input,
                composed,
                composed_target,
                composed_input,
                drawn: None,
                enumerator,
                processor,
            })
        }
    }

    /// Takes the newest desktop image, if it changed. An error means that the
    /// duplication was lost and `connect` is needed.
    pub(super) fn poll(&mut self, wait_ms: u32) -> Result<()> {
        let Some(duplication) = self.duplication.clone() else {
            return Ok(());
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        match unsafe { duplication.AcquireNextFrame(wait_ms, &mut info, &mut resource) } {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(()),
            Err(error) => {
                self.duplication = None;
                return Err(error);
            }
        }
        let result = self.take(&duplication, &info, resource);
        let released = unsafe { duplication.ReleaseFrame() };
        if let Err(error) = result.and(released) {
            self.duplication = None;
            return Err(error);
        }
        Ok(())
    }

    fn take(
        &mut self,
        duplication: &IDXGIOutputDuplication,
        info: &DXGI_OUTDUPL_FRAME_INFO,
        resource: Option<IDXGIResource>,
    ) -> Result<()> {
        if info.LastMouseUpdateTime != 0 && self.show_pointer {
            let position = info.PointerPosition;
            self.pointer.visible = position.Visible.as_bool();
            if self.pointer.visible {
                (self.pointer.x, self.pointer.y) = (position.Position.x, position.Position.y);
            }
            self.pointer_changed = true;
        }
        if info.PointerShapeBufferSize > 0 && self.show_pointer {
            self.read_shape(duplication, info.PointerShapeBufferSize)?;
            self.pointer_changed = true;
        }
        // A pointer-only update does not carry a desktop image.
        if info.LastPresentTime != 0 || (info.AccumulatedFrames > 0 && !self.primed) {
            let texture: ID3D11Texture2D = resource.ok_or_else(Error::empty)?.cast()?;
            self.copy(&texture)?;
            self.primed = true;
            self.desktop_changed = true;
        }
        Ok(())
    }

    fn read_shape(&mut self, duplication: &IDXGIOutputDuplication, length: u32) -> Result<()> {
        self.shape_buffer.resize(length as usize, 0);
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        let mut required = 0;
        unsafe {
            duplication.GetFramePointerShape(
                length,
                self.shape_buffer.as_mut_ptr().cast(),
                &mut required,
                &mut info,
            )?;
        }
        (self.pointer.normal, self.pointer.inverted) = (None, None);
        if let Some(shape) = decode_shape(&info, &self.shape_buffer) {
            let bitmap = |pixels: &[u8]| unsafe {
                self.draw.CreateBitmap(
                    D2D_SIZE_U {
                        width: shape.width,
                        height: shape.height,
                    },
                    Some(pixels.as_ptr().cast()),
                    shape.width * 4,
                    &D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: pixel_format(D2D1_ALPHA_MODE_PREMULTIPLIED),
                        dpiX: 96.0,
                        dpiY: 96.0,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                        colorContext: ManuallyDrop::new(None),
                    },
                )
            };
            let normal = bitmap(&shape.normal)?;
            let inverted = shape.inverted.as_deref().map(bitmap).transpose()?;
            (self.pointer.normal, self.pointer.inverted) = (Some(normal), inverted);
            self.pointer.size = (shape.width, shape.height);
        }
        Ok(())
    }

    fn copy(&self, texture: &ID3D11Texture2D) -> Result<()> {
        let Some(canvas) = &self.canvas else {
            return Ok(());
        };
        let (Some(raw_texture), Some(raw)) = (&canvas.raw_texture, &canvas.raw) else {
            let area = D3D11_BOX {
                left: canvas.area.left as u32,
                top: canvas.area.top as u32,
                front: 0,
                right: canvas.area.right as u32,
                bottom: canvas.area.bottom as u32,
                back: 1,
            };
            unsafe {
                self.context.CopySubresourceRegion(
                    &canvas.clean,
                    0,
                    0,
                    0,
                    0,
                    texture,
                    0,
                    Some(&area),
                );
            }
            return Ok(());
        };
        let (width, height) = (canvas.raw_size.0 as f32, canvas.raw_size.1 as f32);
        // Column-wise: desktop = raw.x * (a, b) + raw.y * (c, d) + offset.
        let [a, b, c, d, x, y] = match canvas.rotation {
            DXGI_MODE_ROTATION_ROTATE90 => [0.0, 1.0, -1.0, 0.0, height, 0.0],
            DXGI_MODE_ROTATION_ROTATE180 => [-1.0, 0.0, 0.0, -1.0, width, height],
            _ => [0.0, -1.0, 1.0, 0.0, 0.0, width],
        };
        unsafe { self.context.CopyResource(raw_texture, texture) };
        self.paint(
            &canvas.clean_target,
            &[(raw, D2D1_COMPOSITE_MODE_SOURCE_OVER)],
            [
                a,
                b,
                c,
                d,
                x - canvas.area.left as f32,
                y - canvas.area.top as f32,
            ],
        )
    }

    fn transform(&self, [a, b, c, d, x, y]: [f32; 6]) {
        let mut transform = Default::default();
        unsafe {
            self.draw.GetTransform(&mut transform);
            (transform.M11, transform.M12) = (a, b);
            (transform.M21, transform.M22) = (c, d);
            (transform.M31, transform.M32) = (x, y);
            self.draw.SetTransform(&transform);
        }
    }

    fn paint(
        &self,
        target: &ID2D1Bitmap1,
        layers: &[(&ID2D1Bitmap1, D2D1_COMPOSITE_MODE)],
        transform: [f32; 6],
    ) -> Result<()> {
        unsafe {
            self.draw.SetTarget(target);
            self.draw.BeginDraw();
            self.transform(transform);
            for (bitmap, mode) in layers {
                self.draw.DrawImage(
                    *bitmap,
                    None,
                    None,
                    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    *mode,
                );
            }
            let result = self.draw.EndDraw(None, None);
            self.draw.SetTarget(None);
            result
        }
    }

    /// Puts the pointer over the desktop. A hidden pointer, as in most games,
    /// costs nothing, and a pointer that only moves repaints just its old area
    /// instead of copying the whole screen again.
    fn compose(&mut self) -> Result<()> {
        let desktop_changed = std::mem::take(&mut self.desktop_changed);
        let pointer_changed = std::mem::take(&mut self.pointer_changed);
        let Some(canvas) = &self.canvas else {
            return Ok(());
        };
        let place = self.pointer.place(canvas.area);
        if place.is_some() {
            match canvas.drawn {
                Some(_) if !desktop_changed && !pointer_changed => return Ok(()),
                Some(previous) if !desktop_changed => unsafe {
                    let area = D3D11_BOX {
                        left: previous.left as u32,
                        top: previous.top as u32,
                        front: 0,
                        right: previous.right as u32,
                        bottom: previous.bottom as u32,
                        back: 1,
                    };
                    self.context.CopySubresourceRegion(
                        &canvas.composed,
                        0,
                        previous.left as u32,
                        previous.top as u32,
                        0,
                        &canvas.clean,
                        0,
                        Some(&area),
                    );
                },
                _ => unsafe { self.context.CopyResource(&canvas.composed, &canvas.clean) },
            }
            let pointer = &self.pointer;
            let layers: Vec<_> = [
                (pointer.normal.as_ref(), D2D1_COMPOSITE_MODE_SOURCE_OVER),
                (pointer.inverted.as_ref(), D2D1_COMPOSITE_MODE_MASK_INVERT),
            ]
            .into_iter()
            .filter_map(|(bitmap, mode)| Some((bitmap?, mode)))
            .collect();
            let x = (pointer.x - canvas.area.left) as f32;
            let y = (pointer.y - canvas.area.top) as f32;
            self.paint(&canvas.composed_target, &layers, [1.0, 0.0, 0.0, 1.0, x, y])?;
        }
        if let Some(canvas) = &mut self.canvas {
            canvas.drawn = place;
        }
        Ok(())
    }

    fn reader(&self, output: (u32, u32)) -> Result<Reader> {
        let (scaled, target) = self.texture(output)?;
        let mut description = D3D11_TEXTURE2D_DESC::default();
        let mut staging = None;
        unsafe {
            scaled.GetDesc(&mut description);
            description.Usage = D3D11_USAGE_STAGING;
            description.BindFlags = 0;
            description.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            self.device
                .CreateTexture2D(&description, None, Some(&mut staging))?;
        }
        Ok(Reader {
            size: output,
            scaled,
            target,
            staging: staging.ok_or_else(Error::empty)?,
        })
    }

    /// Returns the current image as opaque RGBA pixels of that size.
    pub(super) fn read(&mut self, output: (u32, u32)) -> Result<Vec<u8>> {
        if self.desktop_changed || self.pointer_changed {
            self.compose()?;
        }
        if self
            .reader
            .as_ref()
            .is_none_or(|reader| reader.size != output)
        {
            self.reader = Some(self.reader(output)?);
        }
        let canvas = self.canvas.as_ref().ok_or_else(Error::empty)?;
        let reader = self.reader.as_ref().ok_or_else(Error::empty)?;
        let source = if canvas.drawn.is_some() {
            &canvas.composed_target
        } else {
            &canvas.clean_target
        };
        let place = letterbox(size(canvas.area), output);
        let place = D2D_RECT_F {
            left: place.left as f32,
            top: place.top as f32,
            right: place.right as f32,
            bottom: place.bottom as f32,
        };
        unsafe {
            self.draw.SetTarget(&reader.target);
            self.draw.BeginDraw();
            self.transform([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
            self.draw.Clear(None);
            self.draw.DrawBitmap(
                source,
                Some(&place),
                1.0,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
            let drawn = self.draw.EndDraw(None, None);
            self.draw.SetTarget(None);
            drawn?;
            self.context.CopyResource(&reader.staging, &reader.scaled);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&reader.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let row = output.0 as usize * 4;
            let mut pixels = Vec::with_capacity(row * output.1 as usize);
            for y in 0..output.1 as usize {
                // The mapped texture has `RowPitch` bytes, at least `row`, per line.
                let line = std::slice::from_raw_parts(
                    mapped
                        .pData
                        .cast::<u8>()
                        .cast_const()
                        .add(y * mapped.RowPitch as usize),
                    row,
                );
                pixels.extend(
                    line.as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|[b, g, r, _]| [*r, *g, *b, 255]),
                );
            }
            self.context.Unmap(&reader.staging, 0);
            Ok(pixels)
        }
    }

    /// Writes the current image into an encoder texture.
    pub(super) fn render(&mut self, frame: &Frame) -> Result<()> {
        if self.desktop_changed || self.pointer_changed {
            self.compose()?;
        }
        let canvas = self.canvas.as_ref().ok_or_else(Error::empty)?;
        let mut description = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        let mut texture = D3D11_TEXTURE2D_DESC::default();
        unsafe { frame.texture.GetDesc(&mut texture) };
        if texture.ArraySize > 1 {
            description.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2DARRAY;
            description.Anonymous.Texture2DArray = D3D11_TEX2D_ARRAY_VPOV {
                MipSlice: 0,
                FirstArraySlice: frame.slice,
                ArraySize: 1,
            };
        }
        unsafe {
            let mut view = None;
            self.video_device.CreateVideoProcessorOutputView(
                &frame.texture,
                &canvas.enumerator,
                &description,
                Some(&mut view),
            )?;
            let mut streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(Some(if canvas.drawn.is_some() {
                    canvas.composed_input.clone()
                } else {
                    canvas.clean_input.clone()
                })),
                ..Default::default()
            }];
            let result =
                self.video_context
                    .VideoProcessorBlt(&canvas.processor, view.as_ref(), 0, &streams);
            ManuallyDrop::drop(&mut streams[0].pInputSurface);
            result
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONITOR: RECT = RECT {
        left: -1920,
        top: 0,
        right: 0,
        bottom: 1080,
    };

    #[test]
    fn area_is_even_and_stays_inside_the_monitor() {
        assert_eq!(size(fit_area(MONITOR, None)), (1920, 1080));
        let area = fit_area(
            MONITOR,
            Some(RECT {
                left: -1001,
                top: 11,
                right: -400,
                bottom: 512,
            }),
        );
        assert_eq!((area.left, area.top), (919, 11));
        assert_eq!(size(area), (600, 500));
        let tiny = fit_area(
            MONITOR,
            Some(RECT {
                left: -3,
                top: 1078,
                right: 0,
                bottom: 1080,
            }),
        );
        assert_eq!(size(tiny), (160, 160));
        assert_eq!((tiny.right, tiny.bottom), (1920, 1080));
        let odd = RECT {
            right: 1367,
            bottom: 769,
            ..Default::default()
        };
        assert_eq!(size(fit_area(odd, None)), (1366, 768));
    }

    #[test]
    fn letterbox_keeps_proportions_after_a_mode_change() {
        let full = letterbox((2560, 1440), (1920, 1080));
        assert_eq!(
            (full.left, full.top, full.right, full.bottom),
            (0, 0, 1920, 1080)
        );
        let tall = letterbox((1080, 1920), (1920, 1080));
        assert_eq!(size(tall), (608, 1080));
        assert_eq!(tall.left, 656);
    }

    #[test]
    fn pointer_area_is_clipped_to_the_recorded_area() {
        let area = RECT {
            left: 100,
            top: 50,
            right: 500,
            bottom: 350,
        };
        let inside = cover(area, (120, 60), (32, 32)).unwrap();
        assert_eq!(
            (inside.left, inside.top, inside.right, inside.bottom),
            (20, 10, 52, 42)
        );
        let edge = cover(area, (90, 340), (32, 32)).unwrap();
        assert_eq!(
            (edge.left, edge.top, edge.right, edge.bottom),
            (0, 290, 22, 300)
        );
        assert!(cover(area, (500, 60), (32, 32)).is_none());
        assert!(cover(area, (40, 60), (32, 32)).is_none());
        assert!(cover(area, (120, 60), (0, 0)).is_none());
    }

    #[test]
    fn pointer_shapes_split_opaque_transparent_and_inverted_pixels() {
        // Mask bits 0 and 1, then the color bits: black, white, clear, inverted.
        let mono = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32,
            Width: 4,
            Height: 2,
            Pitch: 1,
            ..Default::default()
        };
        let shape = decode_shape(&mono, &[0b0011_0000, 0b0101_0000]).unwrap();
        assert_eq!((shape.width, shape.height), (4, 1));
        assert_eq!(shape.normal[..8], [0, 0, 0, 255, 255, 255, 255, 255]);
        assert_eq!(shape.normal[8..], [0; 8]);
        let inverted = shape.inverted.unwrap();
        assert_eq!(inverted[..12], [0; 12]);
        assert_eq!(inverted[12..], [255; 4]);

        let color = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32,
            Width: 1,
            Height: 1,
            Pitch: 4,
            ..Default::default()
        };
        let shape = decode_shape(&color, &[255, 100, 0, 128]).unwrap();
        assert_eq!(shape.normal, [128, 50, 0, 128]);
        assert!(shape.inverted.is_none());
        assert!(decode_shape(&color, &[0; 3]).is_none());
    }
}

use windows::Win32::Graphics::{
    Direct3D::{
        D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_11_0,
    },
    Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
        D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    },
    Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION, DXGI_MODE_ROTATION_IDENTITY,
        DXGI_MODE_ROTATION_ROTATE90, DXGI_MODE_ROTATION_ROTATE180, DXGI_MODE_ROTATION_ROTATE270,
        DXGI_MODE_ROTATION_UNSPECIFIED,
    },
    Dxgi::{
        CreateDXGIFactory1, DXGI_ERROR_NOT_FOUND, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter,
        IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput1, IDXGIOutputDuplication,
        IDXGIResource,
    },
};
use windows::{Win32::Foundation::RECT, core::Interface};

use super::{dimensions, intersect};

pub(super) fn capture(desktop: RECT, destination: &mut [u8]) -> Result<(), String> {
    let (width, height) = dimensions(desktop);
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or("El escritorio supera el límite de memoria de captura.")?;
    if destination.len() != expected {
        return Err("El búfer de captura no coincide con el escritorio.".into());
    }
    destination.fill(0);

    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }
        .map_err(|error| format!("No se pudo iniciar DXGI: {error}"))?;
    let mut captured_outputs = 0usize;
    for adapter_index in 0..32 {
        let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(format!("No se pudo enumerar los adaptadores DXGI: {error}")),
        };
        let outputs = attached_outputs(&adapter, desktop)?;
        if outputs.is_empty() {
            continue;
        }
        let (device, context) = create_device(&adapter)?;
        for (output, bounds) in outputs {
            capture_output(&device, &context, &output, bounds, desktop, destination)?;
            captured_outputs += 1;
        }
    }
    if captured_outputs == 0 {
        return Err("DXGI no encontró pantallas disponibles para capturar.".into());
    }
    Ok(())
}

fn attached_outputs(
    adapter: &IDXGIAdapter1,
    desktop: RECT,
) -> Result<Vec<(IDXGIOutput, RECT)>, String> {
    let mut outputs = Vec::new();
    for output_index in 0..32 {
        let output = match unsafe { adapter.EnumOutputs(output_index) } {
            Ok(output) => output,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(format!("No se pudo enumerar las salidas DXGI: {error}")),
        };
        let description = unsafe { output.GetDesc() }
            .map_err(|error| format!("No se pudo leer la geometría de una pantalla: {error}"))?;
        let overlap = dimensions(intersect(description.DesktopCoordinates, desktop));
        if description.AttachedToDesktop.as_bool() && overlap.0 > 0 && overlap.1 > 0 {
            outputs.push((output, description.DesktopCoordinates));
        }
    }
    Ok(outputs)
}

fn create_device(adapter: &IDXGIAdapter1) -> Result<(ID3D11Device, ID3D11DeviceContext), String> {
    let adapter: IDXGIAdapter = adapter
        .cast()
        .map_err(|error| format!("No se pudo usar el adaptador DXGI para Direct3D: {error}"))?;
    let mut device = None;
    let mut context = None;
    let levels = [
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    unsafe {
        D3D11CreateDevice(
            Some(&adapter),
            D3D_DRIVER_TYPE_UNKNOWN,
            Default::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }
    .map_err(|error| {
        format!("No se pudo crear el dispositivo Direct3D para la pantalla: {error}")
    })?;
    let device = device.ok_or("Direct3D no devolvió un dispositivo.")?;
    let context = context.ok_or("Direct3D no devolvió un contexto de captura.")?;
    Ok((device, context))
}

fn capture_output(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    output: &IDXGIOutput,
    bounds: RECT,
    desktop: RECT,
    destination: &mut [u8],
) -> Result<(), String> {
    let output: IDXGIOutput1 = output
        .cast()
        .map_err(|error| format!("La salida no admite duplicación DXGI: {error}"))?;
    let duplication = unsafe { output.DuplicateOutput(device) }
        .map_err(|error| format!("No se pudo duplicar la pantalla con DXGI: {error}"))?;
    let frame = AcquiredFrame::acquire(&duplication)?;
    let resource = frame
        .resource
        .as_ref()
        .ok_or("DXGI no devolvió la imagen de la pantalla.")?;
    let texture: ID3D11Texture2D = resource
        .cast()
        .map_err(|error| format!("DXGI devolvió una textura incompatible: {error}"))?;
    let mut source_desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut source_desc) };
    if source_desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
        || source_desc.Width == 0
        || source_desc.Height == 0
    {
        return Err("DXGI devolvió una textura de pantalla no compatible.".into());
    }
    let mut staging_desc = source_desc;
    staging_desc.Usage = D3D11_USAGE_STAGING;
    staging_desc.BindFlags = 0;
    staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    staging_desc.MiscFlags = 0;
    let mut staging = None;
    unsafe { device.CreateTexture2D(&staging_desc, None, Some(&mut staging)) }
        .map_err(|error| format!("No se pudo preparar la lectura de la pantalla: {error}"))?;
    let staging = staging.ok_or("Direct3D no creó la textura de lectura.")?;
    unsafe { context.CopyResource(&staging, &texture) };

    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    unsafe { context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
        .map_err(|error| format!("No se pudo leer la imagen de DXGI: {error}"))?;
    let mapped_guard = MappedTexture {
        context,
        texture: &staging,
    };
    if mapped.pData.is_null() {
        return Err("DXGI devolvió una imagen vacía.".into());
    }
    let source_len = (mapped.RowPitch as usize)
        .checked_mul(source_desc.Height as usize)
        .ok_or("La imagen de DXGI supera el límite de memoria.")?;
    // The D3D11 map remains valid until `mapped_guard` unmaps the staging texture.
    let source = unsafe { std::slice::from_raw_parts(mapped.pData.cast::<u8>(), source_len) };
    let duplication_desc = unsafe { duplication.GetDesc() };
    copy_rotated_pixels(
        source,
        mapped.RowPitch as usize,
        source_desc.Width as usize,
        source_desc.Height as usize,
        destination,
        desktop,
        bounds,
        duplication_desc.Rotation,
    )?;
    drop(mapped_guard);
    Ok(())
}

struct AcquiredFrame<'a> {
    duplication: &'a IDXGIOutputDuplication,
    resource: Option<IDXGIResource>,
}

impl<'a> AcquiredFrame<'a> {
    fn acquire(duplication: &'a IDXGIOutputDuplication) -> Result<Self, String> {
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        unsafe { duplication.AcquireNextFrame(250, &mut info, &mut resource) }
            .map_err(|error| format!("DXGI no pudo obtener la imagen de la pantalla: {error}"))?;
        if info.AccumulatedFrames == 0 {
            // A pointer-only update does not establish a desktop image.
            let _ = unsafe { duplication.ReleaseFrame() };
            return Err("DXGI no proporcionó un fotograma del escritorio.".into());
        }
        Ok(Self {
            duplication,
            resource,
        })
    }
}

impl Drop for AcquiredFrame<'_> {
    fn drop(&mut self) {
        let _ = unsafe { self.duplication.ReleaseFrame() };
    }
}

struct MappedTexture<'a> {
    context: &'a ID3D11DeviceContext,
    texture: &'a ID3D11Texture2D,
}

impl Drop for MappedTexture<'_> {
    fn drop(&mut self) {
        unsafe { self.context.Unmap(self.texture, 0) };
    }
}

fn copy_rotated_pixels(
    source: &[u8],
    source_stride: usize,
    source_width: usize,
    source_height: usize,
    destination: &mut [u8],
    desktop: RECT,
    output: RECT,
    rotation: DXGI_MODE_ROTATION,
) -> Result<(), String> {
    let (desktop_width, desktop_height) = dimensions(desktop);
    let (output_width, output_height) = dimensions(output);
    let desktop_width = desktop_width as usize;
    let desktop_height = desktop_height as usize;
    let output_width = output_width as usize;
    let output_height = output_height as usize;
    let min_source_stride = source_width
        .checked_mul(4)
        .ok_or("La fila de DXGI supera el límite de memoria.")?;
    let source_len = source_stride
        .checked_mul(source_height)
        .ok_or("La imagen de DXGI supera el límite de memoria.")?;
    if destination.len() != desktop_width * desktop_height * 4
        || source_stride < min_source_stride
        || source.len() < source_len
    {
        return Err("DXGI devolvió dimensiones de pantalla incoherentes.".into());
    }
    match rotation {
        DXGI_MODE_ROTATION_UNSPECIFIED | DXGI_MODE_ROTATION_IDENTITY => {
            if source_width != output_width || source_height != output_height {
                return Err(
                    "La orientación de la pantalla DXGI no coincide con sus coordenadas.".into(),
                );
            }
        }
        DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270 => {
            if source_width != output_height || source_height != output_width {
                return Err(
                    "La orientación girada de la pantalla DXGI no coincide con sus coordenadas."
                        .into(),
                );
            }
        }
        DXGI_MODE_ROTATION_ROTATE180 => {
            if source_width != output_width || source_height != output_height {
                return Err(
                    "La orientación de la pantalla DXGI no coincide con sus coordenadas.".into(),
                );
            }
        }
        _ => return Err("DXGI devolvió una orientación de pantalla no compatible.".into()),
    }

    let clipped = intersect(desktop, output);
    if matches!(
        rotation,
        DXGI_MODE_ROTATION_UNSPECIFIED | DXGI_MODE_ROTATION_IDENTITY
    ) {
        let row_bytes = (clipped.right - clipped.left) as usize * 4;
        for screen_y in clipped.top..clipped.bottom {
            let source_offset = (screen_y - output.top) as usize * source_stride
                + (clipped.left - output.left) as usize * 4;
            let destination_offset = ((screen_y - desktop.top) as usize * desktop_width
                + (clipped.left - desktop.left) as usize)
                * 4;
            destination[destination_offset..destination_offset + row_bytes]
                .copy_from_slice(&source[source_offset..source_offset + row_bytes]);
        }
        return Ok(());
    }
    for screen_y in clipped.top..clipped.bottom {
        for screen_x in clipped.left..clipped.right {
            let x = (screen_x - output.left) as usize;
            let y = (screen_y - output.top) as usize;
            let (source_x, source_y) = source_coordinate(
                x,
                y,
                output_width,
                output_height,
                source_width,
                source_height,
                rotation,
            )?;
            let source_offset = source_y * source_stride + source_x * 4;
            let destination_offset = ((screen_y - desktop.top) as usize * desktop_width
                + (screen_x - desktop.left) as usize)
                * 4;
            destination[destination_offset..destination_offset + 3]
                .copy_from_slice(&source[source_offset..source_offset + 3]);
            destination[destination_offset + 3] = 255;
        }
    }
    Ok(())
}

fn source_coordinate(
    x: usize,
    y: usize,
    output_width: usize,
    output_height: usize,
    source_width: usize,
    source_height: usize,
    rotation: DXGI_MODE_ROTATION,
) -> Result<(usize, usize), String> {
    let point = match rotation {
        DXGI_MODE_ROTATION_UNSPECIFIED | DXGI_MODE_ROTATION_IDENTITY => Some((x, y)),
        DXGI_MODE_ROTATION_ROTATE90 => source_height
            .checked_sub(1 + x)
            .map(|source_y| (y, source_y)),
        DXGI_MODE_ROTATION_ROTATE180 => source_width
            .checked_sub(1 + x)
            .zip(source_height.checked_sub(1 + y)),
        DXGI_MODE_ROTATION_ROTATE270 => source_width
            .checked_sub(1 + y)
            .map(|source_x| (source_x, x)),
        _ => return Err("DXGI devolvió una orientación de pantalla no compatible.".into()),
    };
    let (source_x, source_y) =
        point.ok_or("DXGI devolvió coordenadas giradas fuera de la pantalla.")?;
    if x >= output_width
        || y >= output_height
        || source_x >= source_width
        || source_y >= source_height
    {
        return Err("DXGI devolvió coordenadas de pantalla fuera de sus límites.".into());
    }
    Ok((source_x, source_y))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tagged_pixels(width: usize, height: usize) -> Vec<u8> {
        let mut pixels = vec![0; width * height * 4];
        for y in 0..height {
            for x in 0..width {
                let offset = (y * width + x) * 4;
                pixels[offset] = (y * 10 + x) as u8;
                pixels[offset + 3] = 255;
            }
        }
        pixels
    }

    #[test]
    fn copies_monitor_pixels_using_negative_desktop_coordinates() {
        let source = tagged_pixels(2, 2);
        let desktop = RECT {
            left: -2,
            top: 0,
            right: 2,
            bottom: 2,
        };
        let monitor = RECT {
            left: -2,
            top: 0,
            right: 0,
            bottom: 2,
        };
        let mut destination = vec![0; 4 * 2 * 4];
        copy_rotated_pixels(
            &source,
            2 * 4,
            2,
            2,
            &mut destination,
            desktop,
            monitor,
            DXGI_MODE_ROTATION_IDENTITY,
        )
        .unwrap();
        let values = destination
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[0])
            .collect::<Vec<_>>();
        assert_eq!(values, [0, 1, 0, 0, 10, 11, 0, 0]);
    }

    #[test]
    fn maps_rotated_monitor_coordinates_back_to_the_dxgi_surface() {
        let source = tagged_pixels(3, 2);
        let desktop = RECT {
            left: 0,
            top: 0,
            right: 2,
            bottom: 3,
        };
        let mut destination = vec![0; 2 * 3 * 4];
        copy_rotated_pixels(
            &source,
            3 * 4,
            3,
            2,
            &mut destination,
            desktop,
            desktop,
            DXGI_MODE_ROTATION_ROTATE90,
        )
        .unwrap();
        let values = destination
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[0])
            .collect::<Vec<_>>();
        assert_eq!(values, [10, 0, 11, 1, 12, 2]);
    }
}

use super::{DecodeRequest, Frame, ImageDocument, ImageError, ImageResult};
use std::{
    fs,
    io::Cursor,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::Command,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Engine {
    pub model: &'static str,
    pub scale: u32,
    pub tile: u32,
    pub tta: bool,
}

impl Engine {
    pub fn dimensions(self, (w, h): (u32, u32)) -> Option<(u32, u32)> {
        let size = (w.checked_mul(self.scale)?, h.checked_mul(self.scale)?);
        (super::editable_size(size) && u64::from(size.0) * u64::from(size.1) <= 32_000_000)
            .then_some(size)
    }
}

struct Workspace(PathBuf);
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn prepare(engine: Engine) -> ImageResult<Workspace> {
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA no disponible")?)
        .join("KGenView")
        .join("RealESRGAN");
    fs::create_dir_all(&root)?;
    let dir = root.join(format!(
        "job-{}-{}",
        std::process::id(),
        windows::core::GUID::new()?.to_u128()
    ));
    fs::create_dir(&dir)?;
    let work = Workspace(dir);
    let package =
        crate::platform::updater::engine_package(&root.join("20220424.zip")).map_err(ImageError)?;
    let invalid = |e| ImageError(format!("Real-ESRGAN ZIP: {e}"));
    let mut zip = zip::ZipArchive::new(Cursor::new(package)).map_err(invalid)?;
    fs::create_dir(work.0.join("models"))?;
    let model = if engine.model == "realesr-animevideov3" {
        format!("{}-x{}", engine.model, engine.scale)
    } else {
        engine.model.to_owned()
    };
    for name in [
        "realesrgan-ncnn-vulkan.exe",
        "vcomp140.dll",
        "vcomp140d.dll",
        &format!("models/{model}.bin"),
        &format!("models/{model}.param"),
    ] {
        let mut entry = zip.by_name(name).map_err(invalid)?;
        std::io::copy(&mut entry, &mut fs::File::create_new(work.0.join(name))?)?;
    }
    Ok(work)
}

pub(super) fn run(frame: &Frame, engine: Engine, cancel: &impl Fn() -> bool) -> ImageResult<Frame> {
    let size = engine
        .dimensions((frame.width, frame.height))
        .ok_or("Real-ESRGAN: máximo 32 MP.")?;
    let work = prepare(engine)?;
    if cancel() {
        return Err("Carga cancelada.".into());
    }
    {
        let mut rgba = crate::resources::PixelBuffer::zeroed(frame.byte_len())?;
        for (src, dst) in frame
            .pixels
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rgba.try_make_mut()?.as_chunks_mut::<4>().0)
        {
            let channel = |v: u8| {
                ((u32::from(v) * 255 + u32::from(src[3]) / 2) / u32::from(src[3].max(1))).min(255)
                    as u8
            };
            dst.copy_from_slice(&[channel(src[2]), channel(src[1]), channel(src[0]), src[3]]);
        }
        image::save_buffer(
            work.0.join("input.png"),
            &rgba,
            frame.width,
            frame.height,
            image::ColorType::Rgba8,
        )
        .map_err(|e| ImageError(format!("Real-ESRGAN PNG: {e}")))?;
    }
    let mut cmd = Command::new(work.0.join("realesrgan-ncnn-vulkan.exe"));
    cmd.current_dir(&work.0).creation_flags(0x08000000).args([
        "-i",
        "input.png",
        "-o",
        "output.png",
        "-n",
        engine.model,
        "-s",
        &engine.scale.to_string(),
        "-t",
        &engine.tile.to_string(),
        "-j",
        "1:1:1",
    ]);
    if engine.tta {
        cmd.arg("-x");
    }
    let mut child = cmd.spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() || !work.0.join("output.png").is_file() {
                return Err("Real-ESRGAN: comprueba Vulkan y la memoria de la GPU.".into());
            }
            break;
        }
        if cancel() || start.elapsed() > Duration::from_secs(900) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Real-ESRGAN: cancelado o tiempo agotado.".into());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let doc = ImageDocument::decode_request(
        &work.0.join("output.png"),
        cancel,
        None,
        &DecodeRequest::original(0),
    )?;
    let mut result = doc.current_frame().clone();
    if (result.width, result.height) != size {
        return Err("Real-ESRGAN: dimensiones inesperadas.".into());
    }
    result.delay_ms = frame.delay_ms;
    Ok(result)
}

#[cfg(test)]
#[test]
#[ignore = "Downloads the official package and requires a Vulkan GPU"]
fn real_esrgan_smoke() -> ImageResult<()> {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let frame = Frame {
        width: 64,
        height: 64,
        delay_ms: 50,
        pixels: crate::resources::PixelBuffer::from_vec([40, 90, 160, 255].repeat(4096))?,
    };
    let output = run(
        &frame,
        Engine {
            model: "realesr-animevideov3",
            scale: 2,
            tile: 64,
            tta: false,
        },
        &|| false,
    )?;
    assert_eq!(
        (output.width, output.height, output.delay_ms),
        (128, 128, 50)
    );
    unsafe { CoUninitialize() };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn intermediate_limit_precedes_download() {
        let engine = Engine {
            model: "realesrgan-x4plus",
            scale: 4,
            tile: 64,
            tta: false,
        };
        assert_eq!(engine.dimensions((1000, 500)), Some((4000, 2000)));
        assert_eq!(engine.dimensions((4000, 3000)), None);
        assert_eq!(engine.dimensions((u32::MAX, 1)), None);
    }
}

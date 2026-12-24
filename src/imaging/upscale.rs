use super::{DecodeRequest, Frame, ImageDocument, ImageError, ImageResult};
use std::{
    fs,
    io::Cursor,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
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

/// File, name and purpose in Spanish and English.
pub(crate) const MODELS: [(&str, &str, &str, &str); 16] = [
    (
        "KGen-Portrait_x4",
        "Portrait",
        "Retratos · detalle de piel",
        "Portraits · skin detail",
    ),
    (
        "KGen-AnimeRefined_x4",
        "Anime Refined",
        "Anime · líneas definidas",
        "Anime · defined lines",
    ),
    (
        "KGen-AnimeCleanEdge_x4",
        "Anime Clean Edge",
        "Anime · reduce ruido y conserva líneas",
        "Anime · denoise while preserving lines",
    ),
    (
        "KGen-Photo_x4",
        "Photo",
        "Fotos · texturas nítidas",
        "Photos · crisp textures",
    ),
    (
        "KGen-PhotoCleanEdge_x4",
        "Photo Clean Edge",
        "Fotos · reduce ruido y conserva bordes",
        "Photos · denoise while preserving edges",
    ),
    (
        "KGen-Fusion_x4",
        "Fusion",
        "Texturas con más detalle",
        "Detailed textures",
    ),
    (
        "Paragon-Nano_x2",
        "Paragon Nano",
        "Ampliación rápida",
        "Fast enlargement",
    ),
    (
        "KGen-AnimeLite_x4",
        "Anime Lite",
        "Anime con bajo consumo",
        "Low memory anime",
    ),
    (
        "KGen-AnimeDetail_x4",
        "Anime Detail",
        "Contornos marcados",
        "Sharp outlines",
    ),
    (
        "realesr-animevideov3.onnx",
        "Anime Video",
        "Fotogramas de animación",
        "Animation frames",
    ),
    (
        "realesr-general-wdn-x4v3.onnx",
        "General WDN",
        "Reducción de ruido suave",
        "Light noise removal",
    ),
    (
        "realesr-general-x4v3.onnx",
        "General v3",
        "Imágenes con ruido",
        "Noisy images",
    ),
    (
        "RealESRGAN_x4plus.onnx",
        "RealESRGAN Plus",
        "Fotos con textura",
        "Textured photos",
    ),
    (
        "RealESRGAN_x4plus_anime_6B.onnx",
        "Anime 6B",
        "Ilustración clásica",
        "Classic illustration",
    ),
    (
        "RealESRNet_x4plus.onnx",
        "RealESRNet",
        "Restauración conservadora",
        "Conservative restoration",
    ),
    (
        "SPAN-JPEG_x4.onnx",
        "SPAN JPEG",
        "Fotos comprimidas",
        "Compressed photos",
    ),
];

struct Workspace(PathBuf);
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const CATALOG: &str = include_str!("esgan.json");
fn cached_asset(
    root: &std::path::Path,
    tag: &str,
    data: &serde_json::Value,
    name: &str,
) -> PathBuf {
    static PREVIOUS: std::sync::OnceLock<serde_json::Value> = std::sync::OnceLock::new();
    let old = PREVIOUS
        .get_or_init(|| serde_json::from_str(include_str!("esgan-0.1.0.json")).unwrap_or_default());
    let rel = if name.ends_with(".onnx") {
        PathBuf::from("fp16").join(name)
    } else {
        PathBuf::from(name)
    };
    let current = root.join(tag).join(&rel);
    let prior = root.join("v0.1.0").join(rel);
    if !current.is_file()
        && old["files"][name].is_object()
        && old["files"][name] == data["files"][name]
        && prior.is_file()
    {
        prior
    } else {
        current
    }
}
fn cache_root() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("KGenESGAN"))
}
pub(crate) fn install_status(model: &str) -> u8 {
    let model = model.trim_end_matches(".onnx");
    let Some(root) = cache_root() else { return 0 };
    let Ok(data) = serde_json::from_str::<serde_json::Value>(CATALOG) else {
        return 0;
    };
    let Some(tag) = data["version"].as_str() else {
        return 0;
    };
    let path = root.join(tag);
    if ["kgen.exe", "DirectML.dll", &format!("{model}.onnx")]
        .iter()
        .all(|f| cached_asset(&root, tag, &data, f).is_file())
    {
        2
    } else if root.read_dir().is_ok_and(|dirs| {
        dirs.flatten().any(|entry| {
            entry.path() != path
                && entry
                    .path()
                    .join("fp16")
                    .join(format!("{model}.onnx"))
                    .is_file()
        })
    }) {
        3
    } else if root.exists() {
        1
    } else {
        0
    }
}
pub(crate) fn install_all(cancel: &impl Fn() -> bool) -> ImageResult<()> {
    let catalog: serde_json::Value =
        serde_json::from_str(CATALOG).map_err(|e| ImageError(e.to_string()))?;
    let mut runtime = true;
    for name in catalog["files"]
        .as_object()
        .ok_or("Catálogo no válido")?
        .keys()
    {
        if cancel() {
            return Err("Descarga cancelada".into());
        }
        if let Some(model) = name.strip_suffix(".onnx") {
            install(model, None, runtime)?;
            runtime = false;
        }
    }
    Ok(())
}
pub(crate) fn install(
    model: &str,
    work: Option<&std::path::Path>,
    runtime: bool,
) -> ImageResult<()> {
    let data: serde_json::Value =
        serde_json::from_str(CATALOG).map_err(|e| ImageError(e.to_string()))?;
    let tag = data["version"].as_str().ok_or("Versión no disponible")?;
    let cache = cache_root().ok_or("LOCALAPPDATA no disponible")?;
    let root = cache.join(tag);
    fs::create_dir_all(root.join("fp16"))?;
    if let Some(work) = work {
        fs::create_dir(work.join("fp16"))?;
    }
    for name in ["kgen.exe", "DirectML.dll", &format!("{model}.onnx")] {
        if !runtime && !name.ends_with(".onnx") {
            continue;
        }
        let entry = &data["files"][name];
        let size = entry["size"]
            .as_u64()
            .filter(|v| (1..=100_000_000).contains(v))
            .ok_or("Tamaño incorrecto")?;
        let hash = entry["sha256"].as_str().ok_or("Falta SHA-256")?;
        let url = format!("https://github.com/Spinnin34/KGen-ESGAN/releases/download/{tag}/{name}");
        let rel = if name.ends_with(".onnx") {
            PathBuf::from("fp16").join(name)
        } else {
            PathBuf::from(name)
        };
        let bytes = crate::platform::updater::verified_asset(
            &cached_asset(&cache, tag, &data, name),
            &url,
            size,
            hash,
        )
        .map_err(ImageError)?;
        if let Some(work) = work {
            fs::write(work.join(rel), bytes)?;
        }
    }
    Ok(())
}
impl Engine {
    pub(crate) fn esgan(self) -> bool {
        self.model.ends_with(".onnx")
            || self.model.starts_with("KGen-")
            || self.model == "Paragon-Nano_x2"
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
    if engine.esgan() {
        install(engine.model.trim_end_matches(".onnx"), Some(&work.0), true)?;
        return Ok(work);
    }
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
    let mut cmd = Command::new(work.0.join(if engine.esgan() {
        "kgen.exe"
    } else {
        "realesrgan-ncnn-vulkan.exe"
    }));
    // The output of the MCP server and of the console belongs to them.
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.current_dir(&work.0).creation_flags(0x08000000).args([
        "-i",
        "input.png",
        "-o",
        "output.png",
        "-n",
        engine.model.trim_end_matches(".onnx"),
        "-s",
        &engine.scale.to_string(),
        "-t",
        &engine.tile.to_string(),
    ]);
    if engine.esgan() {
        cmd.args(["--fast", "--alpha", "bicubic"]);
    } else {
        cmd.args(["-j", "1:1:1"]);
        if engine.tta {
            cmd.arg("-x");
        }
    }
    let mut child = cmd.spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            if !status.success() || !work.0.join("output.png").is_file() {
                return Err(
                    "No se pudo ampliar la imagen. Prueba un bloque menor o el motor local.".into(),
                );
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

#[cfg(test)]
#[test]
#[ignore = "Downloads the optional model and verifies local inference"]
fn esgan_install_check() -> ImageResult<()> {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let frame = Frame {
        width: 64,
        height: 64,
        delay_ms: 50,
        pixels: crate::resources::PixelBuffer::from_vec([40, 90, 160, 255].repeat(4096))?,
    };
    for model in [
        "KGen-Portrait_x4",
        "KGen-PhotoCleanEdge_x4",
        "KGen-AnimeCleanEdge_x4",
    ] {
        let output = run(
            &frame,
            Engine {
                model,
                scale: 4,
                tile: 64,
                tta: false,
            },
            &|| false,
        )?;
        assert_eq!(
            (output.width, output.height, output.delay_ms),
            (256, 256, 50),
            "Unexpected output for {model}"
        );
    }
    unsafe { CoUninitialize() };
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "Downloads the complete optional catalog"]
fn download_catalog_check() -> ImageResult<()> {
    install_all(&|| false)?;
    let catalog: serde_json::Value = serde_json::from_str(CATALOG).unwrap();
    for file in catalog["files"]
        .as_object()
        .unwrap()
        .keys()
        .filter(|x| x.ends_with(".onnx"))
    {
        assert_eq!(install_status(file), 2);
    }
    Ok(())
}

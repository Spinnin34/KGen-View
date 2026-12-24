//! Models of the AI enlargement.
use super::*;
use crate::imaging::upscale::{self, MODELS};

const EXTRA: (&str, &str) = ("RealESRGAN_x2plus.onnx", "Textured photos at double size");

pub(super) const TOOLS: &[Tool] = &[
    tool(
        "ai_models",
        Effect::Reads,
        || object(&[], vec![]),
        |_, _| Ok(json!({"models": list_models()}).into()),
        "Models for enlarging pictures, what each one is for and whether it is installed.",
    ),
    tool(
        "ai_model_install",
        Effect::Creates,
        || {
            object(
                &["model"],
                vec![("model", text("Name of 'ai_models', or \"all\"."))],
            )
        },
        install,
        "Download a model from the GitHub releases of KGen-ESGAN and check its SHA-256, so it is ready without Internet.",
    ),
];

fn entries() -> impl Iterator<Item = (&'static str, &'static str)> {
    MODELS
        .iter()
        .map(|(file, _, _, about)| (*file, *about))
        .chain([EXTRA])
}

fn list_models() -> Vec<Value> {
    entries()
        .map(|(file, about)| {
            json!({
                "model": file.trim_end_matches(".onnx"),
                "good_for": about,
                "scale": if file.contains("x2") { 2 } else { 4 },
                "state": match upscale::install_status(file) {
                    2 => "installed",
                    3 => "older version installed",
                    _ => "not installed",
                },
            })
        })
        .collect()
}

/// File of a model from the name that a person writes.
pub(super) fn known(name: &str) -> Result<&'static str, String> {
    let plain = |name: &str| {
        name.trim_end_matches(".onnx")
            .trim_end_matches("_x4")
            .trim_end_matches("_x2")
            .to_lowercase()
            .replace(['-', '_', ' '], "")
    };
    let wanted = plain(name);
    entries()
        .find(|(file, _)| {
            let file = plain(file);
            file == wanted || file.strip_prefix("kgen") == Some(&wanted)
        })
        .map(|(file, _)| file)
        .ok_or_else(|| {
            let names: Vec<_> = entries()
                .map(|(file, _)| file.trim_end_matches(".onnx"))
                .collect();
            format!("There is no model '{name}'. Models: {}.", names.join(", "))
        })
}

fn install(args: &Args, context: &Context) -> Result<Reply, String> {
    let name = args.required("model")?;
    let wanted: Vec<_> = if name.eq_ignore_ascii_case("all") {
        entries().map(|(file, _)| file).collect()
    } else {
        vec![known(name)?]
    };
    for (index, file) in wanted.iter().enumerate() {
        context.check()?;
        (context.progress)(index as f64, wanted.len() as f64, file);
        upscale::install(file.trim_end_matches(".onnx"), None, index == 0)
            .map_err(|error| error.to_string())?;
    }
    Ok(json!({"installed": wanted.len(), "models": list_models()}).into())
}

#[cfg(test)]
#[test]
fn models_are_found_by_any_name() {
    assert_eq!(known("KGen-Photo_x4"), Ok("KGen-Photo_x4"));
    assert_eq!(known("photo"), Ok("KGen-Photo_x4"));
    assert_eq!(known("Paragon Nano"), Ok("Paragon-Nano_x2"));
    assert_eq!(known("RealESRGAN_x4plus"), Ok("RealESRGAN_x4plus.onnx"));
    assert!(known("other").is_err());
}

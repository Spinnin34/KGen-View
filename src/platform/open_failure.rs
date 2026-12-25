//! Says in plain words why a file could not be opened.
use std::{fs::File, io::ErrorKind, path::Path};

use crate::i18n::Language;

const ERROR_SHARING_VIOLATION: i32 = 32;
const ERROR_LOCK_VIOLATION: i32 = 33;

/// Looks at the file again to find the cause. `error` is the answer when the
/// file itself seems to be fine. It reads the disk, so it is not for the
/// thread of the window.
pub fn explain(path: &Path, error: &str, language: Language) -> String {
    let cause = match std::fs::metadata(path) {
        Err(error) => io_cause(&error),
        Ok(data) if data.is_dir() => Some((
            "Es una carpeta. Abre una de las imágenes que contiene.",
            "This is a folder. Open one of the images inside it.",
        )),
        Ok(data) if data.len() == 0 => Some((
            "El archivo está vacío (0 bytes).",
            "The file is empty (0 bytes).",
        )),
        Ok(_) => File::open(path).err().and_then(|error| io_cause(&error)),
    };
    if let Some((spanish, english)) = cause {
        return language.pick(spanish, english).into();
    }
    // The codes of the image codecs say nothing to a person.
    let technical = ["0x8898", "end of file", "ormat error", "image format"]
        .iter()
        .any(|part| error.contains(part));
    if technical {
        let message = language.pick(
            "El archivo está dañado o su formato no es compatible.",
            "The file is damaged or its format is not supported.",
        );
        return format!("{message}\n\n{error}");
    }
    error.into()
}

fn io_cause(error: &std::io::Error) -> Option<(&'static str, &'static str)> {
    if matches!(
        error.raw_os_error(),
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
    ) {
        return Some((
            "Otro programa está usando el archivo. Ciérralo y vuelve a intentarlo.",
            "Another program is using the file. Close it and try again.",
        ));
    }
    match error.kind() {
        ErrorKind::NotFound => Some((
            "El archivo ya no existe o se ha movido.",
            "The file no longer exists or was moved.",
        )),
        ErrorKind::PermissionDenied => Some((
            "Windows no permite leer este archivo. Revisa sus permisos.",
            "Windows does not allow reading this file. Check its permissions.",
        )),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn each_problem_has_its_own_explanation() {
        let folder = std::env::temp_dir().join(format!("kgen-open-failure-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let empty = folder.join("empty ñ 图.png");
        let used = folder.join("used.png");
        std::fs::write(&empty, b"").unwrap();
        std::fs::write(&used, b"data").unwrap();
        let explain = |path: &Path, error| explain(path, error, Language::Spanish);

        assert!(explain(&folder.join("missing.png"), "x").contains("ya no existe"));
        assert!(explain(&folder, "x").contains("carpeta"));
        assert!(explain(&empty, "x").contains("vacío"));
        assert_eq!(explain(&used, "Demasiado grande."), "Demasiado grande.");
        assert!(explain(&used, "Error (0x88982F50)").starts_with("El archivo está dañado"));
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&used)
            .unwrap();
        assert!(explain(&used, "x").contains("Otro programa"));

        drop(lock);
        std::fs::remove_dir_all(folder).unwrap();
    }
}

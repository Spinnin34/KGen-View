//! Final name of a file chosen in the Windows save dialog.
use std::path::{Path, PathBuf};

use windows::{
    Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW},
    },
    core::{PCWSTR, w},
};

use crate::{i18n::Language, platform::text::wide};

/// Replaces a known media extension and keeps any other dotted suffix, so
/// "report.v2" saved as PNG becomes "report.v2.png".
fn with_extension(path: &Path, extension: &str) -> PathBuf {
    if crate::catalog::is_supported(path) {
        return path.with_extension(extension);
    }
    let mut name = path.as_os_str().to_owned();
    name.push(".");
    name.push(extension);
    PathBuf::from(name)
}

/// The dialog only asked about the name that was typed. When the format changes
/// that name, ask again before replacing a different file.
pub fn complete(
    owner: HWND,
    path: PathBuf,
    extension: &str,
    language: Language,
) -> Option<PathBuf> {
    let path = with_extension(&path, extension);
    if !path.exists() {
        return Some(path);
    }
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let question = wide(&if language == Language::Spanish {
        format!("{name} ya existe.\n¿Quieres reemplazarlo?")
    } else {
        format!("{name} already exists.\nDo you want to replace it?")
    });
    let answer = unsafe {
        MessageBoxW(
            Some(owner),
            PCWSTR(question.as_ptr()),
            w!("KGen View"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        )
    };
    (answer == IDYES).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_media_extensions_are_replaced() {
        for (typed, expected) in [
            ("C:/a/photo.jpg", "C:/a/photo.png"),
            ("C:/a/photo", "C:/a/photo.png"),
            ("C:/a/report.v2", "C:/a/report.v2.png"),
        ] {
            assert_eq!(with_extension(Path::new(typed), "png"), Path::new(expected));
        }
    }
}

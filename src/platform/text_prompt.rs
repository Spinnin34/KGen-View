use windows::Win32::Foundation::HWND;

use crate::settings::Settings;

/// Asks for one line of text with the viewer's language and theme.
pub fn prompt(owner: HWND, title: &str, initial: &str) -> Option<String> {
    crate::platform::image_tools::prompt::prompt(
        owner,
        Settings::saved_language(),
        Settings::saved_dark(),
        title,
        initial,
        false,
    )
}

/// Asks for a password. The letters are not shown.
pub fn secret(owner: HWND, title: &str) -> Option<String> {
    crate::platform::image_tools::prompt::prompt(
        owner,
        Settings::saved_language(),
        Settings::saved_dark(),
        title,
        "",
        true,
    )
}

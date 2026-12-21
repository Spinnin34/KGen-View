//! Desktop background through the shell, which also covers several monitors.
use std::path::{Path, PathBuf};

use windows::{
    Win32::{
        System::Com::{CLSCTX_ALL, CoCreateInstance},
        UI::Shell::{
            DESKTOP_WALLPAPER_POSITION, DWPOS_CENTER, DWPOS_FILL, DWPOS_FIT, DesktopWallpaper,
            IDesktopWallpaper,
        },
    },
    core::{HSTRING, PCWSTR},
};

const PREFIX: &str = "wallpaper-";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WallpaperMode {
    #[default]
    Fill,
    Fit,
    Center,
}

impl WallpaperMode {
    pub const ALL: [Self; 3] = [Self::Fill, Self::Fit, Self::Center];

    fn position(self) -> DESKTOP_WALLPAPER_POSITION {
        match self {
            Self::Fill => DWPOS_FILL,
            Self::Fit => DWPOS_FIT,
            Self::Center => DWPOS_CENTER,
        }
    }
}

/// Folder of the copies. The desktop needs a file that outlives the original,
/// which may be inside a ZIP or change later.
fn folder() -> Result<PathBuf, String> {
    let root = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA no disponible")?;
    Ok(PathBuf::from(root).join("KGenView"))
}

/// New name on every use: Windows ignores a file that it already shows.
pub fn new_path() -> Result<PathBuf, String> {
    let folder = folder()?;
    std::fs::create_dir_all(&folder).map_err(|error| error.to_string())?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_millis());
    Ok(folder.join(format!("{PREFIX}{stamp}.png")))
}

/// Requires COM on the calling thread.
pub fn set(path: &Path, mode: WallpaperMode) -> Result<(), String> {
    let apply = || -> windows::core::Result<()> {
        unsafe {
            let desktop: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
            desktop.SetPosition(mode.position())?;
            desktop.SetWallpaper(PCWSTR::null(), &HSTRING::from(path))
        }
    };
    apply().map_err(|error| format!("No se pudo cambiar el fondo de pantalla: {error}"))?;
    remove_old_copies(path);
    Ok(())
}

fn remove_old_copies(current: &Path) {
    let Some(entries) = current
        .parent()
        .and_then(|folder| std::fs::read_dir(folder).ok())
    else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        let ours = path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with(PREFIX) && name.ends_with(".png"));
        if ours && path != current {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_previous_copies_are_removed() {
        let folder = std::env::temp_dir().join(format!("kgen-wallpaper-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["wallpaper-1.png", "wallpaper-2.png", "notes.txt"] {
            std::fs::write(folder.join(name), []).unwrap();
        }
        remove_old_copies(&folder.join("wallpaper-2.png"));
        let mut left: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        std::fs::remove_dir_all(folder).unwrap();
        assert_eq!(left, ["notes.txt", "wallpaper-2.png"]);
    }

    /// Writes back the current values, so the desktop does not change.
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn shell_accepts_the_current_background() -> windows::core::Result<()> {
        use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            let desktop: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
            desktop.SetPosition(desktop.GetPosition()?)
        }
    }
}

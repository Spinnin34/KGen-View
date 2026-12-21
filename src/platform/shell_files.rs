//! Changes to files that Explorer can undo.
use std::path::{Path, PathBuf};

use windows::{
    Win32::{
        Foundation::{E_FAIL, ERROR_CANCELLED, HWND},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::Shell::{
            FOF_NOCONFIRMATION, FOF_NOCONFIRMMKDIR, FOF_RENAMEONCOLLISION, FOF_SILENT,
            FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FOS_FORCEFILESYSTEM,
            FOS_PICKFOLDERS, FileOpenDialog, FileOperation, IFileOpenDialog, IFileOperation,
            IShellItem, SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
        },
    },
    core::{Error, HSTRING, PCWSTR, Result},
};

fn shell_item(path: &Path) -> Result<IShellItem> {
    let mut wide = super::explorer::shell_path_units(path);
    wide.push(0);
    unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }
}

fn operation(owner: HWND) -> Result<IFileOperation> {
    unsafe {
        let operation: IFileOperation =
            CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        operation.SetOwnerWindow(owner)?;
        Ok(operation)
    }
}

/// Sends the files to the Recycle Bin. Returns false when the user cancels.
/// The calling thread must be a single-threaded apartment.
pub fn recycle(paths: &[PathBuf], owner: HWND) -> Result<bool> {
    let operation = operation(owner)?;
    unsafe {
        operation.SetOperationFlags(
            FOFX_RECYCLEONDELETE
                | FOFX_ADDUNDORECORD
                | FOF_WANTNUKEWARNING
                | FOF_NOCONFIRMATION
                | FOF_SILENT,
        )?;
        for path in paths {
            operation.DeleteItem(&shell_item(path)?, None)?;
        }
        operation.PerformOperations()?;
        Ok(!operation.GetAnyOperationsAborted()?.as_bool())
    }
}

/// Moves the files to a folder. Existing names get a number, like in Explorer.
pub fn move_to(paths: &[PathBuf], folder: &Path, owner: HWND) -> Result<bool> {
    let operation = operation(owner)?;
    let folder = shell_item(folder)?;
    unsafe {
        operation
            .SetOperationFlags(FOFX_ADDUNDORECORD | FOF_RENAMEONCOLLISION | FOF_NOCONFIRMMKDIR)?;
        for path in paths {
            operation.MoveItem(&shell_item(path)?, &folder, None, None)?;
        }
        operation.PerformOperations()?;
        Ok(!operation.GetAnyOperationsAborted()?.as_bool())
    }
}

/// Asks for a folder. Returns nothing when the user cancels.
pub fn pick_folder(owner: HWND, title: Option<&str>) -> Result<Option<PathBuf>> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
        if let Some(title) = title {
            dialog.SetTitle(&HSTRING::from(title))?;
        }
        if let Err(error) = dialog.Show(Some(owner)) {
            if error.code() == ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(error);
        }
        let raw = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
        let value = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        value
            .map(|path| Some(path.into()))
            .map_err(|error| Error::new(E_FAIL, error.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};

    #[test]
    #[ignore = "Uses the Windows shell"]
    fn moving_keeps_files_with_the_same_name() {
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let root = std::env::temp_dir().join(format!("kgen-move-{}", std::process::id()));
        let target = root.join("target");
        std::fs::create_dir_all(&target).unwrap();
        for (path, text) in [
            (root.join("a.txt"), "new"),
            (root.join("b.txt"), "b"),
            (target.join("a.txt"), "old"),
        ] {
            std::fs::write(path, text).unwrap();
        }
        let files = [root.join("a.txt"), root.join("b.txt")];
        assert!(move_to(&files, &target, HWND::default()).unwrap());
        assert!(files.iter().all(|path| !path.exists()));
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 3);
        assert_eq!(
            std::fs::read_to_string(target.join("a.txt")).unwrap(),
            "old"
        );
        std::fs::remove_dir_all(root).unwrap();
        if initialized {
            unsafe { CoUninitialize() };
        }
    }
}

//! Match the media source to an existing player. Never execute a path from media metadata.
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_SUCCESS, HWND, LPARAM},
        Storage::Packaging::Appx::GetApplicationUserModelId,
        System::{
            Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance},
            Threading::{
                OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
            },
        },
        UI::{
            Shell::{AO_NONE, ApplicationActivationManager, IApplicationActivationManager},
            WindowsAndMessaging::{
                EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsIconic,
                IsWindowVisible, SW_RESTORE, SetForegroundWindow, ShowWindowAsync,
            },
        },
    },
    core::{BOOL, HSTRING, PCWSTR, PWSTR, Result},
};

// Chromium profiles add a per-user suffix to the browser's ID.
pub(super) fn browser(id: &str) -> bool {
    id.contains(".userdata.")
        || [
            "chrome",
            "chromium",
            "msedge",
            "microsoftedge",
            "microsoft.microsoftedge",
            "edge",
            "firefox",
            "mozilla.firefox",
            "brave",
            "opera",
            "vivaldi",
            "helium",
            "floorp",
            "librewolf",
            "waterfox",
            "zen",
            "arc",
            "whale",
            "yandex",
            "thorium",
            "duckduckgo",
        ]
        .iter()
        .any(|name| id.starts_with(name))
        || (id.len() == 16 && id.bytes().all(|c| c.is_ascii_hexdigit()))
}

fn matches_executable(source: &str, path: &str) -> bool {
    let name = path.rsplit('\\').next().unwrap_or_default();
    let stem = name.strip_suffix(".exe").unwrap_or(name);
    if stem.is_empty() {
        return false;
    }
    source == path
        || source == name
        || source == stem
        || source
            .strip_prefix(stem)
            .is_some_and(|tail| tail.starts_with('.'))
        || (stem == "msedge" && source.starts_with("microsoft.microsoftedge"))
}

struct Search<'a> {
    id: &'a str,
    found: Option<HWND>,
}

// EnumWindows invokes this synchronously with the Search borrowed by open().
unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> BOOL {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || GetWindow(hwnd, GW_OWNER).is_ok() {
            return true.into();
        }
        let search = &mut *(param.0 as *mut Search<'_>);
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return true.into();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let matched = if search.id.contains('!') {
            GetApplicationUserModelId(process, &mut len, Some(PWSTR(buf.as_mut_ptr())))
                == ERROR_SUCCESS
                && String::from_utf16_lossy(&buf[..len.saturating_sub(1) as usize])
                    .eq_ignore_ascii_case(search.id)
        } else {
            QueryFullProcessImageNameW(
                process,
                Default::default(),
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
            .is_ok()
                && matches_executable(
                    search.id,
                    &String::from_utf16_lossy(&buf[..len as usize]).to_lowercase(),
                )
        };
        let _ = CloseHandle(process);
        if matched {
            search.found = Some(hwnd);
        }
        (!matched).into()
    }
}

pub(super) fn open(id: &HSTRING) -> Result<bool> {
    let source = id.to_string().to_lowercase();
    let mut search = Search {
        id: &source,
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(visit), LPARAM((&raw mut search) as isize));
        if let Some(hwnd) = search.found {
            if IsIconic(hwnd).as_bool() {
                let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            }
            if SetForegroundWindow(hwnd).as_bool() {
                return Ok(true);
            }
        }
        // Packaged players can keep a session alive after their window closes.
        if source.contains('!') {
            let manager: IApplicationActivationManager =
                CoCreateInstance(&ApplicationActivationManager, None, CLSCTX_LOCAL_SERVER)?;
            manager.ActivateApplication(id, PCWSTR::null(), AO_NONE)?;
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_player_matching_uses_full_names() {
        assert!(matches_executable("spotify.exe", r"c:\players\spotify.exe"));
        assert!(matches_executable(
            "helium.userdata.profile2",
            r"c:\helium.exe"
        ));
        assert!(!matches_executable("spotifyhelper", r"c:\spotify.exe"));
    }
}

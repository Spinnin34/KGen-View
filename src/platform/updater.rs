use std::{
    cmp::Reverse,
    ffi::{OsStr, OsString, c_void},
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::Value;
use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, HWND, LPARAM, NTSTATUS, WPARAM},
        Networking::WinHttp::{
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE,
            WINHTTP_OPTION_CONNECT_RETRIES, WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS,
            WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT, WINHTTP_OPTION_REDIRECT_POLICY,
            WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP, WINHTTP_OPTION_URL,
            WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle,
            WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
            WinHttpQueryOption, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
            WinHttpSetOption, WinHttpSetTimeouts,
        },
        Security::Cryptography::{
            BCRYPT_ALG_HANDLE, BCRYPT_HASH_HANDLE, BCRYPT_OBJECT_LENGTH,
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM,
            BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
            BCryptGetProperty, BCryptHashData, BCryptOpenAlgorithmProvider,
        },
        Storage::FileSystem::FILE_SHARE_READ,
        System::{
            Recovery::{REGISTER_APPLICATION_RESTART_FLAGS, RegisterApplicationRestart},
            Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW},
        },
        UI::WindowsAndMessaging::{PostMessageW, SendNotifyMessageW, WM_APP},
    },
    core::PCWSTR,
};

use crate::{
    i18n::Language,
    mailbox::Mailbox,
    platform::{
        text::wide,
        update_window::{Report, UpdateWindow},
    },
};

const REPOSITORY: &str = "Spinnin34/KGen-View";
const RELEASES_FEED: &str = "https://github.com/Spinnin34/KGen-View/releases.atom";
const RELEASES_API: &str = "https://api.github.com/repos/Spinnin34/KGen-View/releases?per_page=20";
const MAX_RELEASES_BYTES: u64 = 2 * 1024 * 1024;
const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_INSTALLER_BYTES: u64 = 256 * 1024 * 1024;
const INSTALLER_NAME: &str = "KGenView-Setup-x64.exe";
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
pub const WM_UPDATE_EVENT: u32 = WM_APP + 9;

#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub version: String,
    pub release_url: String,
    installer_url: String,
    installer_sha256: String,
    installer_size: u64,
}

impl UpdateInfo {
    pub fn display_version(&self) -> String {
        if let Some(ReleaseOrder::Beta(run, _)) =
            self.release_url.rsplit('/').next().and_then(release_order)
        {
            format!("{} beta {run}", self.version)
        } else {
            self.version.clone()
        }
    }
}

/// The version of this program, with the number of its beta.
pub fn current_version() -> String {
    let version = env!("CARGO_PKG_VERSION");
    match option_env!("KGEN_RELEASE_TAG").and_then(release_order) {
        Some(ReleaseOrder::Beta(run, _)) => format!("{version} beta {run}"),
        _ => version.to_owned(),
    }
}

pub enum UpdateEvent {
    CheckComplete(Result<Option<UpdateInfo>, String>),
    /// Without an installer the user cancelled the download.
    DownloadComplete(Result<Option<VerifiedInstaller>, String>),
}

pub fn is_installed_copy() -> bool {
    let Some(registered_path) = installed_executable() else {
        return false;
    };
    let Ok(current_path) = std::env::current_exe() else {
        return false;
    };
    normalized_path(&registered_path) == normalized_path(&current_path)
}

pub fn start_check(
    hwnd: HWND,
    alive: Arc<AtomicBool>,
    events: Arc<Mailbox<UpdateEvent>>,
) -> Result<(), String> {
    let target = hwnd.0 as usize;
    thread::Builder::new()
        .name("kgen-update-check".into())
        .spawn(move || {
            remove_old_downloads();
            publish_event(
                target,
                &alive,
                &events,
                UpdateEvent::CheckComplete(check_for_update()),
            )
        })
        .map(|_| ())
        .map_err(|error| format!("No se pudo iniciar la comprobación de actualizaciones: {error}"))
}

pub fn register_restart(path: Option<&Path>, archive_member: Option<(&Path, &str)>) {
    if !is_installed_copy() {
        return;
    }

    let arguments = restart_arguments(path, archive_member);
    let mut encoded = encode_restart_arguments(&arguments);
    if encoded.is_none()
        && let Some((archive_path, _)) = archive_member
    {
        let fallback = [archive_path.as_os_str().to_os_string()];
        encoded = encode_restart_arguments(&fallback);
    }
    let Some(encoded) = encoded else {
        return;
    };
    let command_line = if encoded.len() == 1 {
        PCWSTR::null()
    } else {
        PCWSTR(encoded.as_ptr())
    };
    unsafe {
        let _ = RegisterApplicationRestart(command_line, REGISTER_APPLICATION_RESTART_FLAGS(0));
    }
}

/// Windows must not open the program again when it has no window.
pub fn forget_restart() {
    unsafe {
        let _ = windows::Win32::System::Recovery::UnregisterApplicationRestart();
    }
}

fn restart_arguments(path: Option<&Path>, archive_member: Option<(&Path, &str)>) -> Vec<OsString> {
    let mut arguments = Vec::new();
    if let Some((archive_path, member_name)) = archive_member {
        arguments.push(OsString::from("--open-archive-member"));
        arguments.push(archive_path.as_os_str().to_os_string());
        arguments.push(OsString::from(member_name));
    } else if let Some(path) = path {
        arguments.push(path.as_os_str().to_os_string());
    }
    arguments
}

pub struct VerifiedInstaller {
    path: Option<PathBuf>,
    lock: Option<File>,
    /// Dropping it without an installer closes the card.
    window: Option<UpdateWindow>,
}

impl Drop for VerifiedInstaller {
    fn drop(&mut self) {
        drop(self.lock.take());
        if let Some(path) = &self.path {
            let _ = fs::remove_file(path);
        }
    }
}

pub struct InstallOnExit {
    installer: VerifiedInstaller,
    reopen: String,
    arguments: Vec<OsString>,
}

impl VerifiedInstaller {
    pub fn reopen(
        self,
        path: Option<&Path>,
        member: Option<(&Path, &str)>,
    ) -> Result<InstallOnExit, String> {
        let arguments = restart_arguments(path, member);
        let reopen = encode_setup_arguments(&arguments)?;
        Ok(InstallOnExit {
            installer: self,
            reopen,
            arguments,
        })
    }
}

impl InstallOnExit {
    pub fn launch(mut self) -> Result<(), String> {
        let executable = self.installer.path.as_ref().expect("verified installer");
        let mut window = self.installer.window.take();
        // The card shows the progress. Without it, the installer does.
        let silent = if window.as_mut().is_some_and(UpdateWindow::is_open) {
            "/VERYSILENT"
        } else {
            "/SILENT"
        };
        let launch = Command::new(executable)
            .args([
                silent,
                "/SP-",
                "/CLOSEAPPLICATIONS",
                "/RESTARTAPPLICATIONS",
                "/NORESTART",
            ])
            .arg(format!("/KGENPARENTPID={}", std::process::id()))
            .arg(format!("/KGENREOPEN={}", self.reopen))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        let installer = match launch {
            Ok(installer) => installer,
            Err(error) => {
                if let Ok(viewer) = std::env::current_exe() {
                    let _ = Command::new(viewer).args(&self.arguments).spawn();
                }
                return Err(format!(
                    "Windows no pudo iniciar el instalador de KGen View: {error}"
                ));
            }
        };
        if let Some(window) = &mut window {
            window.installing(installer.id());
        }
        self.installer.path = None;
        Ok(())
    }
}

fn encode_setup_arguments(arguments: &[OsString]) -> Result<String, String> {
    use std::fmt::Write as _;
    let mut wide = Vec::new();
    for argument in arguments {
        if !wide.is_empty() {
            wide.push(b' ' as u16);
        }
        quote_windows_argument(argument, &mut wide);
    }
    let command = String::from_utf16(&wide)
        .map_err(|_| "La ruta de reapertura contiene caracteres no válidos.".to_owned())?;
    if command.len() > 14_000 {
        return Err("La ruta de reapertura supera el límite del instalador.".into());
    }
    let mut encoded = String::with_capacity(command.len() * 2);
    for byte in command.bytes() {
        write!(encoded, "{byte:02x}").expect("writing to a String");
    }
    Ok(encoded)
}

fn encode_restart_arguments(arguments: &[OsString]) -> Option<Vec<u16>> {
    let mut encoded = Vec::new();
    for argument in arguments {
        if !encoded.is_empty() {
            encoded.push(b' ' as u16);
        }
        quote_windows_argument(argument, &mut encoded);
        if encoded.len() > 1023 {
            return None;
        }
    }
    encoded.push(0);
    Some(encoded)
}

fn quote_windows_argument(argument: &OsStr, output: &mut Vec<u16>) {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;

    output.push(QUOTE);
    let mut backslashes = 0usize;
    for unit in argument.encode_wide() {
        if unit == BACKSLASH {
            backslashes = backslashes.saturating_add(1);
            continue;
        }
        if unit == QUOTE {
            output.extend(std::iter::repeat_n(
                BACKSLASH,
                backslashes.saturating_mul(2) + 1,
            ));
        } else {
            output.extend(std::iter::repeat_n(BACKSLASH, backslashes));
        }
        output.push(unit);
        backslashes = 0;
    }
    output.extend(std::iter::repeat_n(
        BACKSLASH,
        backslashes.saturating_mul(2),
    ));
    output.push(QUOTE);
}

pub fn start_download(
    hwnd: HWND,
    alive: Arc<AtomicBool>,
    events: Arc<Mailbox<UpdateEvent>>,
    update: UpdateInfo,
    language: Language,
) -> Result<(), String> {
    let target = hwnd.0 as usize;
    thread::Builder::new()
        .name("kgen-update-download".into())
        .spawn(move || {
            let result = download_and_verify(&update, target, language);
            publish_event(
                target,
                &alive,
                &events,
                UpdateEvent::DownloadComplete(result),
            );
        })
        .map(|_| ())
        .map_err(|error| format!("No se pudo iniciar la descarga: {error}"))
}

fn publish_event(
    target: usize,
    alive: &AtomicBool,
    events: &Mailbox<UpdateEvent>,
    event: UpdateEvent,
) {
    if !alive.load(Ordering::Acquire) || !events.publish(event) {
        return;
    }
    unsafe {
        let hwnd = HWND(target as *mut c_void);
        if PostMessageW(Some(hwnd), WM_UPDATE_EVENT, WPARAM(0), LPARAM(0)).is_err()
            && alive.load(Ordering::Acquire)
        {
            let _ = SendNotifyMessageW(hwnd, WM_UPDATE_EVENT, WPARAM(0), LPARAM(0));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ReleaseOrder {
    Stable([u64; 3]),
    Beta(u64, u64),
}

fn version_parts(value: &str) -> Option<[u64; 3]> {
    let mut parts = value.split('.');
    let version = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    parts.next().is_none().then_some(version)
}

fn release_order(tag: &str) -> Option<ReleaseOrder> {
    if !valid_release_tag(tag) {
        return None;
    }
    if let Some(version) = tag.strip_prefix('v') {
        return version_parts(version).map(ReleaseOrder::Stable);
    }
    let mut parts = tag.strip_prefix("beta-")?.split('-');
    let run = parts.next()?.parse().ok()?;
    let attempt = parts.next()?.parse().ok()?;
    let short = parts.next()?;
    (run > 0
        && attempt > 0
        && short.len() == 12
        && short.bytes().all(|byte| byte.is_ascii_hexdigit())
        && parts.next().is_none())
    .then_some(ReleaseOrder::Beta(run, attempt))
}

fn feed_tags(bytes: &[u8]) -> Result<Vec<String>, String> {
    const ATOM: &str = "http://www.w3.org/2005/Atom";
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    let document = roxmltree::Document::parse(text)
        .map_err(|error| format!("El feed de GitHub no es válido: {error}"))?;
    let root = document.root_element();
    if !root.has_tag_name((ATOM, "feed")) {
        return Err("GitHub no devolvió un feed de versiones.".into());
    }
    let prefix = format!("https://github.com/{REPOSITORY}/releases/tag/");
    Ok(root
        .children()
        .filter(|node| node.has_tag_name((ATOM, "entry")))
        .flat_map(|node| node.children())
        .filter(|node| {
            node.has_tag_name((ATOM, "link")) && node.attribute("rel") == Some("alternate")
        })
        .filter_map(|node| node.attribute("href")?.strip_prefix(&prefix))
        .filter(|tag| release_order(tag).is_some())
        .map(str::to_owned)
        .collect())
}

fn api_tags(bytes: &[u8]) -> Result<Vec<String>, String> {
    let releases: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("GitHub devolvió una lista de versiones no válida: {error}"))?;
    let releases = releases
        .as_array()
        .ok_or("GitHub no devolvió una lista de versiones.")?;
    Ok(releases
        .iter()
        .filter_map(|release| {
            if release.get("draft")?.as_bool()? || release.get("published_at")?.as_str()?.is_empty()
            {
                return None;
            }
            let tag = release.get("tag_name")?.as_str()?;
            let beta = matches!(release_order(tag)?, ReleaseOrder::Beta(_, _));
            (release.get("prerelease")?.as_bool()? == beta).then(|| tag.to_owned())
        })
        .collect())
}

fn nonempty_catalog(tags: Vec<String>) -> Result<Vec<String>, String> {
    if tags.is_empty() {
        Err("GitHub no devolvió versiones de KGen View compatibles.".into())
    } else {
        Ok(tags)
    }
}

fn check_for_update() -> Result<Option<UpdateInfo>, String> {
    let deadline = Instant::now() + CHECK_TIMEOUT;
    // The public feed avoids the REST API's unauthenticated quota. Request the
    // canonical manifest for the selected tag, never URLs embedded in notes.
    let tags = get_https(RELEASES_FEED, MAX_RELEASES_BYTES, deadline)
        .and_then(|feed| feed_tags(&feed))
        .and_then(nonempty_catalog)
        .or_else(|feed_error| {
            get_https(RELEASES_API, MAX_RELEASES_BYTES, deadline)
                .and_then(|api| api_tags(&api))
                .and_then(nonempty_catalog)
                .map_err(|api_error| format!("{feed_error}\n{api_error}"))
        })?;
    select_update(
        tags,
        option_env!("KGEN_RELEASE_TAG"),
        env!("KGEN_BUILD_ID"),
        env!("CARGO_PKG_VERSION"),
        |tag| {
            get_https(
                &format!("https://github.com/{REPOSITORY}/releases/download/{tag}/update.json"),
                MAX_MANIFEST_BYTES,
                deadline,
            )
        },
    )
}

fn select_update(
    tags: Vec<String>,
    current_tag: Option<&str>,
    current_build: &str,
    current_version: &str,
    mut fetch_manifest: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<Option<UpdateInfo>, String> {
    let mut releases: Vec<_> = tags
        .iter()
        .filter_map(|tag| release_order(tag).map(|order| (order, tag.as_str())))
        .collect();
    releases.sort_unstable_by_key(|&(order, _)| Reverse(order));
    releases.dedup();
    let on_beta = releases
        .first()
        .is_some_and(|(order, _)| matches!(order, ReleaseOrder::Beta(_, _)));
    let current_order = current_tag.and_then(release_order);
    let mut first_error = None;
    for (order, tag) in releases.into_iter().take(3) {
        if matches!(order, ReleaseOrder::Beta(_, _)) != on_beta
            || current_order.is_some_and(|current| order <= current)
            || (on_beta
                && tag.rsplit('-').next().is_some_and(|short| {
                    current_build
                        .get(..12)
                        .is_some_and(|current| current.eq_ignore_ascii_case(short))
                }))
        {
            break;
        }
        match fetch_manifest(tag)
            .and_then(|bytes| read_manifest(&bytes, tag, order, current_build, current_version))
        {
            Ok(Some(update)) => return Ok(Some(update)),
            Ok(None) => break,
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
    }
    first_error.map_or(Ok(None), Err)
}

fn read_manifest(
    bytes: &[u8],
    tag: &str,
    order: ReleaseOrder,
    current_build: &str,
    current_version: &str,
) -> Result<Option<UpdateInfo>, String> {
    let manifest: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("El manifiesto de actualización no es válido: {error}"))?;
    if manifest.get("schema_version").and_then(Value::as_u64) != Some(1) {
        return Err("El manifiesto usa una versión no compatible.".into());
    }
    let version = required_string(&manifest, "version")?;
    let build_id = required_string(&manifest, "build_id")?;
    let channel = required_string(&manifest, "channel")?;
    let installer_url = required_string(&manifest, "installer_url")?;
    let installer_sha256 = required_string(&manifest, "installer_sha256")?.to_ascii_lowercase();
    let installer_size = manifest
        .get("installer_size")
        .and_then(Value::as_u64)
        .filter(|size| (1..=MAX_INSTALLER_BYTES).contains(size))
        .ok_or("El tamaño del instalador no es válido.")?;
    if build_id.len() != 40 || !build_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("El identificador de compilación no es válido.".into());
    }
    let numeric_version =
        version_parts(&version).ok_or("La versión del manifiesto no es válida.")?;
    let tag_matches = match order {
        ReleaseOrder::Beta(_, _) => {
            channel == "beta"
                && tag
                    .rsplit('-')
                    .next()
                    .is_some_and(|short| build_id[..12].eq_ignore_ascii_case(short))
        }
        ReleaseOrder::Stable(tag_version) => channel == "stable" && tag_version == numeric_version,
    };
    if !tag_matches {
        return Err("El manifiesto no coincide con la etiqueta de GitHub.".into());
    }
    if installer_sha256.len() != 64
        || !installer_sha256
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err("La huella SHA-256 del instalador no es válida.".into());
    }
    let expected_installer_url =
        format!("https://github.com/{REPOSITORY}/releases/download/{tag}/{INSTALLER_NAME}");
    if installer_url != expected_installer_url {
        return Err("GitHub indicó una URL de instalador inesperada.".into());
    }
    if build_id.eq_ignore_ascii_case(current_build)
        || version_parts(current_version).is_some_and(|current| numeric_version < current)
    {
        return Ok(None);
    }
    Ok(Some(UpdateInfo {
        version,
        release_url: format!("https://github.com/{REPOSITORY}/releases/tag/{tag}"),
        installer_url,
        installer_sha256,
        installer_size,
    }))
}

fn required_string(value: &Value, key: &str) -> Result<String, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| format!("Falta el campo {key} en el manifiesto."))
}

fn valid_release_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 128
        && tag
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn download_and_verify(
    update: &UpdateInfo,
    viewer: usize,
    language: Language,
) -> Result<Option<VerifiedInstaller>, String> {
    if !is_installed_copy() {
        return Err(
            "La actualización automática solo está disponible en la copia instalada.".into(),
        );
    }
    let destination = new_download_path("");
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&destination)
        .map_err(|error| format!("No se pudo preparar el archivo temporal: {error}"))?;
    let mut installer = VerifiedInstaller {
        path: Some(destination.clone()),
        lock: None,
        window: UpdateWindow::open(new_download_path("-window"), viewer, language)
            .inspect_err(|error| eprintln!("KGen View update window: {error}"))
            .ok(),
    };
    let mut file = file;
    let started = Instant::now();
    let mut received = 0;
    let mut cancelled = false;
    let downloaded = stream_https(
        &update.installer_url,
        update.installer_size.min(MAX_INSTALLER_BYTES),
        Instant::now() + DOWNLOAD_TIMEOUT,
        |chunk| {
            file.write_all(chunk)
                .map_err(|error| format!("No se pudo guardar el instalador: {error}"))?;
            received += chunk.len() as u64;
            match installer.window.as_mut().map(|window| {
                // The second half belongs to `linger`.
                window.downloaded(received as f64 / update.installer_size as f64 / 2.0)
            }) {
                Some(Report::Cancelled) => {
                    cancelled = true;
                    return Err("Se canceló la descarga.".into());
                }
                Some(Report::Lost) => installer.window = None,
                Some(Report::Shown) | None => {}
            }
            Ok(())
        },
    );
    if cancelled {
        return Ok(None);
    }
    let downloaded = downloaded?;
    if downloaded != update.installer_size {
        return Err("La descarga está incompleta; el instalador no se ejecutará.".into());
    }
    file.flush()
        .and_then(|()| file.sync_all())
        .map_err(|error| format!("No se pudo finalizar el archivo descargado: {error}"))?;
    drop(file);

    // Lock the verified file against writes and replacement until CreateProcess opens it.
    let mut locked = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .open(&destination)
        .map_err(|error| format!("No se pudo abrir la descarga para verificarla: {error}"))?;
    verify_installer(&mut locked, update.installer_size, &update.installer_sha256)?;
    installer.lock = Some(locked);
    Ok(linger(&mut installer, started.elapsed()).then_some(installer))
}

/// The card shows the download at half its speed, so that a quick one can be
/// followed. The installer script does the same with its part. Returns false
/// when the user cancels meanwhile.
fn linger(installer: &mut VerifiedInstaller, download: Duration) -> bool {
    let start = Instant::now();
    while let Some(window) = &mut installer.window {
        let part = (start.elapsed().as_secs_f64() / download.as_secs_f64().max(0.001)).min(1.0);
        match window.downloaded(0.5 + part / 2.0) {
            Report::Cancelled => return false,
            Report::Lost => installer.window = None,
            Report::Shown if part >= 1.0 => break,
            Report::Shown => thread::sleep(Duration::from_millis(30)),
        }
    }
    true
}

fn verify_installer(file: &mut File, size: u64, expected_hash: &str) -> Result<(), String> {
    let mut hasher = Sha256::new()?;
    let mut buffer = [0; 64 * 1024];
    let mut stream = file.take(size.saturating_add(1));
    let mut read = 0;
    loop {
        let count = stream
            .read(&mut buffer)
            .map_err(|error| format!("No se pudo verificar el instalador: {error}"))?;
        if count == 0 {
            break;
        }
        read += count as u64;
        hasher.update(&buffer[..count])?;
    }
    if read != size {
        return Err("El tamaño del instalador no coincide con el manifiesto.".into());
    }
    if !hasher.finish()?.eq_ignore_ascii_case(expected_hash) {
        return Err("La verificación SHA-256 falló; el instalador no se ejecutará.".into());
    }
    Ok(())
}

const DOWNLOAD_PREFIX: &str = "KGenView-update-";

fn new_download_path(suffix: &str) -> PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "{DOWNLOAD_PREFIX}{}-{timestamp}{suffix}.exe",
        std::process::id()
    ))
}

/// When a file of an earlier update was made. The name carries the date because
/// a copy keeps the one of the original file.
fn download_time(name: &str) -> Option<Duration> {
    let name = name.strip_prefix(DOWNLOAD_PREFIX)?.strip_suffix(".exe")?;
    let (process, timestamp) = name
        .strip_suffix("-window")
        .unwrap_or(name)
        .split_once('-')?;
    process.parse::<u32>().ok()?;
    timestamp.parse().ok().map(Duration::from_nanos)
}

/// Neither the installer nor the card can delete themselves while they run.
/// The files of the last day may belong to an update in another window.
fn remove_old_downloads() {
    let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return;
    };
    let Ok(entries) = fs::read_dir(std::env::temp_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        if entry
            .file_name()
            .to_str()
            .and_then(download_time)
            .is_some_and(|made| now.saturating_sub(made) > Duration::from_secs(24 * 60 * 60))
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

pub(crate) fn engine_package(cached: &Path) -> Result<Vec<u8>, String> {
    const URL: &str = "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesrgan-ncnn-vulkan-20220424-windows.zip";
    const SIZE: u64 = 45_474_481;
    const HASH: &str = "abc02804e17982a3be33675e4d471e91ea374e65b70167abc09e31acb412802d";
    verified_asset(cached, URL, SIZE, HASH)
}
pub(crate) fn verified_asset(
    cached: &Path,
    url: &str,
    size: u64,
    hash: &str,
) -> Result<Vec<u8>, String> {
    let verify = |data: &[u8]| -> Result<bool, String> {
        let mut sha = Sha256::new()?;
        sha.update(data)?;
        Ok(data.len() as u64 == size && sha.finish()? == hash)
    };
    if let Ok(file) = File::open(cached) {
        let mut data = Vec::new();
        if file.take(size + 1).read_to_end(&mut data).is_ok() && verify(&data)? {
            return Ok(data);
        }
    }
    let data = get_https(
        url,
        size,
        Instant::now() + std::time::Duration::from_secs(180),
    )?;
    if !verify(&data)? {
        return Err("IA: tamaño o SHA-256 incorrecto.".into());
    }
    let temp = cached.with_extension(format!(
        "{}.tmp",
        windows::core::GUID::new()
            .map_err(|e| e.to_string())?
            .to_u128()
    ));
    std::fs::write(&temp, &data)
        .and_then(|_| std::fs::rename(&temp, cached))
        .map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            format!("Real-ESRGAN: {e}")
        })?;
    Ok(data)
}

fn get_https(url: &str, limit: u64, deadline: Instant) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    stream_https(url, limit, deadline, |chunk| {
        body.extend_from_slice(chunk);
        Ok(())
    })?;
    Ok(body)
}

fn stream_https(
    url: &str,
    max_bytes: u64,
    deadline: Instant,
    mut on_chunk: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<u64, String> {
    let remaining = deadline
        .saturating_duration_since(Instant::now())
        .as_millis();
    if remaining == 0 {
        return Err("Se agotó el tiempo de espera de GitHub.".into());
    }
    let receive_ms = remaining.min(8_000) as i32;
    let (host, path) = parse_github_url(url)?;
    let agent = wide(concat!("KGenView/", env!("CARGO_PKG_VERSION")));
    let host_wide = wide(&host);
    let verb = wide("GET");
    let path_wide = wide(&path);
    let session = InternetHandle(unsafe {
        WinHttpOpen(
            PCWSTR(agent.as_ptr()),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        )
    });
    if session.0.is_null() {
        return Err("No se pudo iniciar la conexión HTTPS con GitHub.".into());
    }
    unsafe {
        WinHttpSetTimeouts(
            session.0,
            receive_ms.min(3_000),
            receive_ms.min(4_000),
            receive_ms,
            receive_ms,
        )
    }
    .map_err(|error| format!("No se pudieron configurar los tiempos de espera: {error}"))?;
    // One TCP connect attempt per request. A failed check is retried by the viewer.
    unsafe {
        WinHttpSetOption(
            Some(session.0),
            WINHTTP_OPTION_CONNECT_RETRIES,
            Some(&1u32.to_ne_bytes()),
        )
    }
    .map_err(|error| error.to_string())?;
    let connection =
        InternetHandle(unsafe { WinHttpConnect(session.0, PCWSTR(host_wide.as_ptr()), 443, 0) });
    if connection.0.is_null() {
        return Err("No se pudo conectar con GitHub.".into());
    }
    let request = InternetHandle(unsafe {
        WinHttpOpenRequest(
            connection.0,
            PCWSTR(verb.as_ptr()),
            PCWSTR(path_wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        )
    });
    if request.0.is_null() {
        return Err("No se pudo preparar la solicitud a GitHub.".into());
    }
    let redirect_policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP.to_ne_bytes();
    let response_timeout = (receive_ms as u32).to_ne_bytes();
    let headers: Vec<u16> = "Cache-Control: no-cache\r\n".encode_utf16().collect();
    unsafe {
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&redirect_policy),
        )
        .map_err(|error| format!("No se pudo asegurar la redirección HTTPS: {error}"))?;
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS,
            Some(&3u32.to_ne_bytes()),
        )
        .map_err(|error| error.to_string())?;
        WinHttpSetOption(
            Some(request.0),
            WINHTTP_OPTION_RECEIVE_RESPONSE_TIMEOUT,
            Some(&response_timeout),
        )
        .map_err(|error| format!("No se pudo configurar la espera de la respuesta: {error}"))?;
        WinHttpSendRequest(request.0, Some(&headers), None, 0, 0, 0)
            .map_err(|error| format!("GitHub no aceptó la solicitud: {error}"))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())
            .map_err(|error| format!("GitHub no devolvió una respuesta: {error}"))?;
    }
    let mut status_code = 0u32;
    let mut status_bytes = std::mem::size_of::<u32>() as u32;
    let mut header_index = 0u32;
    unsafe {
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&mut status_code as *mut u32).cast()),
            &mut status_bytes,
            &mut header_index,
        )
    }
    .map_err(|error| format!("No se pudo leer el estado de GitHub: {error}"))?;
    if !(200..300).contains(&status_code) {
        return Err(format!("GitHub respondió con HTTP {status_code}."));
    }
    validate_response_host(request.0)?;

    let mut downloaded = 0u64;
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        if Instant::now() >= deadline {
            return Err("Se agotó el tiempo de espera de GitHub.".into());
        }
        let mut read = 0u32;
        unsafe {
            WinHttpReadData(
                request.0,
                buffer.as_mut_ptr().cast(),
                buffer.len() as u32,
                &mut read,
            )
        }
        .map_err(|error| format!("La descarga desde GitHub falló: {error}"))?;
        if read == 0 {
            break;
        }
        downloaded = downloaded
            .checked_add(read as u64)
            .filter(|size| *size <= max_bytes)
            .ok_or_else(|| "La respuesta de GitHub supera el tamaño permitido.".to_string())?;
        on_chunk(&buffer[..read as usize])?;
    }
    Ok(downloaded)
}

fn validate_response_host(request: *mut c_void) -> Result<(), String> {
    let mut buffer = [0u16; 4096];
    let mut bytes = size_of_val(&buffer) as u32;
    unsafe {
        WinHttpQueryOption(
            request,
            WINHTTP_OPTION_URL,
            Some(buffer.as_mut_ptr().cast()),
            &mut bytes,
        )
    }
    .map_err(|error| format!("No se pudo comprobar el destino de GitHub: {error}"))?;
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    let url = String::from_utf16(&buffer[..end]).map_err(|error| error.to_string())?;
    let (host, _) = split_https_url(&url)?;
    if matches!(
        host,
        "github.com"
            | "api.github.com"
            | "release-assets.githubusercontent.com"
            | "objects.githubusercontent.com"
    ) {
        Ok(())
    } else {
        Err("GitHub redirigió la descarga a un servidor no permitido.".into())
    }
}

fn parse_github_url(url: &str) -> Result<(String, String), String> {
    let (host, path) = split_https_url(url)?;
    if !matches!(host, "api.github.com" | "github.com") || path.is_empty() {
        return Err("Se rechazó una URL fuera de los servidores permitidos de GitHub.".into());
    }
    Ok((host.to_string(), format!("/{path}")))
}

fn split_https_url(url: &str) -> Result<(&str, &str), String> {
    url.strip_prefix("https://")
        .ok_or_else(|| "Se rechazó una URL que no usa HTTPS.".to_string())?
        .split_once('/')
        .ok_or_else(|| "La URL de GitHub no tiene una ruta válida.".to_string())
}

pub(super) fn installed_executable() -> Option<PathBuf> {
    let key = wide("Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\KGenView.exe");
    let mut size = 0u32;
    let first = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if first != ERROR_SUCCESS || size < 2 {
        return None;
    }
    let mut value = vec![0u16; (size as usize).div_ceil(2)];
    let second = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR::null(),
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if second != ERROR_SUCCESS {
        return None;
    }
    let end = value
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(value.len());
    Some(PathBuf::from(String::from_utf16_lossy(&value[..end])))
}

fn normalized_path(path: &Path) -> String {
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    path.to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase()
}

struct InternetHandle(*mut c_void);

impl Drop for InternetHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

struct Sha256 {
    algorithm: BCRYPT_ALG_HANDLE,
    hash: BCRYPT_HASH_HANDLE,
    _object: Vec<u8>,
}

impl Sha256 {
    fn new() -> Result<Self, String> {
        let mut algorithm = BCRYPT_ALG_HANDLE::default();
        let status = unsafe {
            BCryptOpenAlgorithmProvider(
                &mut algorithm,
                BCRYPT_SHA256_ALGORITHM,
                PCWSTR::null(),
                BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
            )
        };
        ensure_nt_success(status, "iniciar SHA-256")?;

        let mut object_length_bytes = [0u8; 4];
        let mut result_length = 0u32;
        let status = unsafe {
            BCryptGetProperty(
                algorithm.into(),
                BCRYPT_OBJECT_LENGTH,
                Some(&mut object_length_bytes),
                &mut result_length,
                0,
            )
        };
        if let Err(error) = ensure_nt_success(status, "preparar SHA-256") {
            unsafe {
                let _ = BCryptCloseAlgorithmProvider(algorithm, 0);
            }
            return Err(error);
        }
        let object_length = u32::from_ne_bytes(object_length_bytes) as usize;
        if object_length == 0 || object_length > 1024 * 1024 {
            unsafe {
                let _ = BCryptCloseAlgorithmProvider(algorithm, 0);
            }
            return Err("Windows devolvió un tamaño SHA-256 no válido.".into());
        }
        let mut object = vec![0u8; object_length];
        let mut hash = BCRYPT_HASH_HANDLE::default();
        let status = unsafe { BCryptCreateHash(algorithm, &mut hash, Some(&mut object), None, 0) };
        if let Err(error) = ensure_nt_success(status, "crear hash SHA-256") {
            unsafe {
                let _ = BCryptCloseAlgorithmProvider(algorithm, 0);
            }
            return Err(error);
        }
        Ok(Self {
            algorithm,
            hash,
            _object: object,
        })
    }

    fn update(&mut self, bytes: &[u8]) -> Result<(), String> {
        let status = unsafe { BCryptHashData(self.hash, bytes, 0) };
        ensure_nt_success(status, "calcular SHA-256")
    }

    fn finish(self) -> Result<String, String> {
        let mut digest = [0u8; 32];
        let status = unsafe { BCryptFinishHash(self.hash, &mut digest, 0) };
        ensure_nt_success(status, "finalizar SHA-256")?;
        Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
    }
}

impl Drop for Sha256 {
    fn drop(&mut self) {
        unsafe {
            if !self.hash.0.is_null() {
                let _ = BCryptDestroyHash(self.hash);
            }
            if !self.algorithm.0.is_null() {
                let _ = BCryptCloseAlgorithmProvider(self.algorithm, 0);
            }
        }
    }
}

fn ensure_nt_success(status: NTSTATUS, operation: &str) -> Result<(), String> {
    if status.0 < 0 {
        Err(format!(
            "Windows no pudo {operation} (NTSTATUS 0x{:08X}).",
            status.0 as u32
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(tag: &str, installer_url: &str) -> Vec<u8> {
        let short = tag.rsplit('-').next().unwrap();
        serde_json::json!({
            "schema_version": 1,
            "version": "1.2.0",
            "build_id": format!("{short}{}", "0".repeat(28)),
            "channel": "beta",
            "installer_url": installer_url,
            "installer_size": 1024,
            "installer_sha256": "a".repeat(64),
        })
        .to_string()
        .into_bytes()
    }

    #[test]
    fn only_files_of_earlier_updates_are_cleaned() {
        let made = Some(Duration::from_nanos(1_766_000_000_000_000_000));
        for (name, expected) in [
            ("KGenView-update-12-1766000000000000000.exe", made),
            ("KGenView-update-12-1766000000000000000-window.exe", made),
            ("KGenView-update-notes.exe", None),
            ("KGenView-update-12-1766000000000000000.txt", None),
            ("Other-12-1766000000000000000.exe", None),
        ] {
            assert_eq!(download_time(name), expected, "{name}");
        }
    }

    #[test]
    fn atom_uses_only_release_links_from_the_kgen_repository() {
        let feed = br#"<feed xmlns="http://www.w3.org/2005/Atom">
            <entry><link rel="alternate" href="https://github.com/Spinnin34/KGen-View/releases/tag/beta-8-1-123456789abc"/></entry>
            <entry><link rel="alternate" href="https://github.com/Spinnin34/other/releases/tag/beta-9-1-123456789abc"/></entry>
            <entry><link rel="alternate" href="https://github.com/Spinnin34/KGen-View/releases/tag/beta-99-1-xyz"/></entry>
            <entry><link rel="alternate" href="https://github.com/Spinnin34/KGen-View/releases/tag/v1.2.0"/></entry>
        </feed>"#;
        assert_eq!(
            feed_tags(feed).unwrap(),
            ["beta-8-1-123456789abc", "v1.2.0"]
        );
    }

    #[test]
    fn incomplete_new_beta_does_not_hide_the_previous_valid_update() {
        let tags = ["beta-19-1-bbbbbbbbbbbb", "v1.2.0", "beta-20-1-aaaaaaaaaaaa"];
        let update = select_update(tags.map(str::to_owned).to_vec(), None, "local", "1.2.0", |tag| {
            if tag.starts_with("beta-20-") {
                Err("manifest is missing".into())
            } else {
                Ok(manifest(tag, &format!("https://github.com/{REPOSITORY}/releases/download/{tag}/{INSTALLER_NAME}")))
            }
        }).unwrap().unwrap();
        assert_eq!(update.display_version(), "1.2.0 beta 19");
    }

    #[test]
    fn installed_beta_does_not_offer_an_older_build() {
        let tags = vec!["beta-19-1-bbbbbbbbbbbb".to_owned(), "v1.2.0".to_owned()];
        assert!(
            select_update(
                tags,
                Some("beta-20-2-aaaaaaaaaaaa"),
                "local",
                "1.2.0",
                |_| {
                    panic!("older builds must be skipped without downloading their manifests");
                }
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn installer_url_must_match_the_release_and_repository() {
        let tag = "beta-20-1-aaaaaaaaaaaa";
        assert!(
            read_manifest(
                &manifest(
                    tag,
                    "https://github.com/another/project/releases/download/a/setup.exe"
                ),
                tag,
                ReleaseOrder::Beta(20, 1),
                "local",
                "1.2.0",
            )
            .is_err()
        );
    }
}

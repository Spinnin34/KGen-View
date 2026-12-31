use std::{
    collections::HashSet,
    ffi::{OsString, c_void},
    fs,
    mem::size_of,
    os::windows::{ffi::OsStringExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime},
};

use windows::{
    Win32::{
        Foundation::{FILETIME, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SYSTEMTIME, WPARAM},
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT,
                },
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
                D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
                D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1CreateFactory,
                ID2D1Bitmap, ID2D1Factory, ID2D1HwndRenderTarget,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::{
                BeginPaint, ClientToScreen, EndPaint, GetMonitorInfoW, InvalidateRect,
                MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow, PAINTSTRUCT,
                ScreenToClient, UpdateWindow,
            },
        },
        System::{
            Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
            LibraryLoader::GetModuleHandleW,
            Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
        },
        UI::{
            Controls::Dialogs::{
                GetOpenFileNameW, GetSaveFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST,
                OFN_HIDEREADONLY, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST,
                OPENFILENAMEW, PD_PAGENUMS, PD_RETURNDC, PRINTDLGW, PrintDlgW,
            },
            Input::KeyboardAndMouse::{
                GetKeyState, ReleaseCapture, SetCapture, VK_ADD, VK_CONTROL, VK_DELETE, VK_END,
                VK_ESCAPE, VK_F5, VK_F9, VK_F11, VK_HOME, VK_LEFT, VK_NEXT, VK_OEM_MINUS,
                VK_OEM_PLUS, VK_PRIOR, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_SUBTRACT,
            },
            Shell::{
                DragAcceptFiles, DragFinish, DragQueryFileW, Folder2, IShellFolderViewDual,
                ShellExecuteW,
            },
            WindowsAndMessaging::{
                CREATESTRUCTW, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW,
                DefWindowProcW, DestroyWindow, DispatchMessageW, GWL_STYLE, GWLP_USERDATA,
                GetClientRect, GetForegroundWindow, GetMessageW, GetWindowLongPtrW,
                GetWindowPlacement, GetWindowRect, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW,
                IDI_APPLICATION, IsIconic, IsWindow, IsZoomed, KillTimer, LoadCursorW, LoadIconW,
                MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MB_YESNOCANCEL,
                MSG, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW, SW_RESTORE,
                SW_SHOWNORMAL, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
                SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetTimer, SetWindowLongPtrW,
                SetWindowPlacement, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage,
                WINDOW_EX_STYLE, WINDOW_STYLE, WINDOWPLACEMENT, WM_APP, WM_CLOSE, WM_COMMAND,
                WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_DRAWITEM, WM_DROPFILES, WM_ERASEBKGND,
                WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP,
                WM_MEASUREITEM, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCCREATE, WM_NCDESTROY, WM_PAINT,
                WM_SETTINGCHANGE, WM_SIZE, WM_TIMER, WNDCLASSEXW, WS_CLIPCHILDREN,
                WS_OVERLAPPEDWINDOW, WS_POPUP, WS_VISIBLE,
            },
        },
    },
    core::{Error as WinError, Interface, PCWSTR, PWSTR, w},
};

use crate::{
    catalog::{FolderCatalog, MediaKind, SortKey},
    commands as cmd,
    i18n::{Language, Text, tr},
    imaging::{DecodeRequest, DocumentId, ExifBlock, FastPreview, ImageDocument, ImageError},
    mailbox::Mailbox,
    pdf::PdfService,
    platform::{
        clipboard::{copy_text, read_text},
        image_tools::{PropertiesData, PropertiesEdit},
        menu::ThemedMenu,
        remote::{self, RemoteCatalog, RemotePayload},
        text::{format_bytes, nul_pos, wide, wide_with_nuls},
        theme::apply_window_theme,
        updater::{self, UpdateEvent, UpdateInfo},
    },
    settings::{CaptureSettings, Settings, ThemeMode},
    ui::{Chrome, layout::ChromeLayout, status::StatusModel, theme::Palette},
};

mod archive;
mod aux_render;
mod duplicates;
pub(crate) use duplicates::duplicate_groups;
mod file_service;
mod folder_watch;
mod history;
mod loader;
mod playlist;
mod tag_service;
mod thumbnails;
use archive::ArchiveSession;
use file_service::{FileResult, FileService, FileTask};
use folder_watch::FolderWatcher;
use loader::{CatalogService, DecodeService, DecodeTarget};

pub(crate) fn benchmark_archive(
    path: &Path,
    member_name: Option<&str>,
    original: bool,
) -> Result<(ImageDocument, usize, u64, Duration, Duration, Duration), String> {
    let started = Instant::now();
    let archive = ArchiveSession::open(path, &|| false, Language::English)
        .map_err(|error| error.to_string())?;
    let index_duration = started.elapsed();
    let member = match member_name {
        Some(name) => archive.member_ref_by_name(name),
        None => archive.first_member(),
    }
    .ok_or_else(|| "No se encontr\u{00f3} el miembro solicitado en el ZIP.".to_owned())?;
    let member_count = archive.member_count();
    let lease = member.lease();
    let extract_started = Instant::now();
    member
        .extract(&|| false, Language::English)
        .map_err(|error| error.to_string())?;
    let extraction_duration = extract_started.elapsed();
    let member_bytes = fs::metadata(member.path())
        .map_err(|error| error.to_string())?
        .len();
    let request = if original {
        DecodeRequest::original(0)
    } else {
        DecodeRequest::preview((1920, 1080))
    };
    let decode_started = Instant::now();
    let mut document = ImageDocument::decode_request(member.path(), &|| false, None, &request)
        .map_err(|error| error.to_string())?;
    let decode_duration = decode_started.elapsed();
    document.source_lease = Some(lease as Arc<dyn crate::imaging::SourceLease>);
    Ok((
        document,
        member_count,
        member_bytes,
        index_duration,
        extraction_duration,
        decode_duration,
    ))
}

pub(crate) const VIEWER_WINDOW_CLASS: PCWSTR = w!("KGenView.MainWindow");
const WM_LOAD_DONE: u32 = WM_APP + 1;
const WM_PREFETCH_DONE: u32 = WM_APP + 2;
const WM_FAST_PREVIEW_DONE: u32 = WM_APP + 3;
const WM_CATALOG_DONE: u32 = WM_APP + 4;
const WM_VIEW_DONE: u32 = WM_APP + 5;
const WM_FILE_DONE: u32 = WM_APP + 6;
const WM_FOLDER_CHANGED: u32 = WM_APP + 7;
const WM_MCP_REQUEST: u32 = WM_APP + 8;
const WM_UPDATE_DONE: u32 = updater::WM_UPDATE_EVENT;
const WM_REMOTE_DONE: u32 = WM_APP + 10;
const WM_PDF_DONE: u32 = WM_APP + 19;
const WM_REMOTE_CATALOG_DONE: u32 = WM_APP + 16;
const WM_OPEN_APPLICATION_MENU: u32 = WM_APP + 17;
const MENU_AT_CURSOR: usize = usize::MAX - 1;
const PDF_MENU: usize = usize::MAX - 2;
const TIMER_RESIZE: usize = 71;
const TIMER_VIEW: usize = 5;
const WM_THUMBNAILS: u32 = WM_APP + 21;
const WM_AUX_RENDER: u32 = WM_APP + 22;
const WM_TAGS: u32 = WM_APP + 23;
const WM_DUPLICATES: u32 = WM_APP + 24;
const WM_SLIDES: u32 = WM_APP + 25;
const WM_BACKGROUND_DONE: u32 = WM_APP + 26;
const WM_CONVERSION_CLOSED: u32 = crate::platform::conversion_dialog::WM_CONVERSION_CLOSED;
const TIMER_ANIMATION: usize = 1;
const TIMER_SLIDESHOW: usize = 2;
const TIMER_FOLDER_REFRESH: usize = 3;
const TIMER_STARTUP_WINDOW: usize = 4;
const TIMER_AUTO_ADVANCE: usize = 6;
const TIMER_WHEEL_NAVIGATION: usize = 7;
const TIMER_VIDEO_PREFERENCES: usize = 8;
const TIMER_UPDATE_CHECK: usize = 9;
const TIMER_REMOTE_ORIGINAL: usize = 10;
const TIMER_MOTION: usize = 1742;
const TIMER_FADE: usize = 72;
const TIMER_REDRAW: usize = 73;
const REMOTE_ORIGINAL_DELAY_MS: u32 = 420;
const FOLDER_REFRESH_INTERVAL_MS: u32 = 5_000;
const STARTUP_WINDOW_DELAY_MS: u32 = 700;
const WHEEL_NAVIGATION_COALESCE_MS: u32 = 24;
const UPDATE_CHECK_INTERVAL_MS: u32 = 5 * 60 * 1_000;
const UPDATE_CHECK_RETRY_MS: u32 = 30_000;
#[derive(Clone, Copy, Debug)]
enum ZoomMode {
    Fit,
    FitWidth,
    Actual,
    Custom,
}

struct LoadPayload {
    generation: u64,
    path: PathBuf,
    result: Result<ImageDocument, ImageError>,
    archive: Option<ArchiveSession>,
}

struct FastPreviewPayload {
    generation: u64,
    path: PathBuf,
    preview: FastPreview,
    queued_at: Instant,
}

struct PrefetchPayload {
    generation: u64,
    epoch: u64,
    path: PathBuf,
    result: Result<ImageDocument, ImageError>,
}

struct CatalogPayload {
    generation: u64,
    path: PathBuf,
    catalog: FolderCatalog,
}

struct ViewPayload {
    generation: u64,
    request_id: u64,
    result: Result<ImageDocument, ImageError>,
}

/// The list of the open image while another file is being opened.
struct OpenFallback {
    catalog: FolderCatalog,
    filter: implementation::Filter,
    active_archive: Option<usize>,
    archive_cursor: Option<usize>,
    catalog_stamp: Option<SystemTime>,
}

type ViewKey = (u64, u64, usize, (u32, u32, u32, u32), (u32, u32));

struct Overview {
    id: crate::imaging::DocumentId,
    revision: u64,
    page: usize,
    epoch: u64,
    size: (u32, u32),
    tiles: Vec<BitmapTile>,
}

struct BitmapTile {
    bitmap: ID2D1Bitmap,
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    memory: Arc<crate::resources::Reservation>,
}

struct FastPreviewBitmap {
    bitmap: ID2D1Bitmap,
    width: u32,
    height: u32,
    _memory: crate::resources::Reservation,
}

enum PendingAction {
    Load(PathBuf),
    Remote(String),
    AcceptRemoteResult,
    DownloadUpdate,
    Install(updater::VerifiedInstaller),
    Close,
    Exit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UpdateCheck {
    Automatic,
    Manual,
    Install,
}

struct AppState {
    hwnd: HWND,
    settings: Settings,
    document: Option<ImageDocument>,
    fast_preview: Option<FastPreviewPayload>,
    fast_preview_bitmap: Option<FastPreviewBitmap>,
    video: Option<Box<implementation::VideoView>>,
    playlist: playlist::Playlist,
    pdf: Option<implementation::PdfView>,
    export_formats: Option<Vec<crate::imaging::ExportFormat>>,
    selected_export_format: usize,
    active_path: Option<PathBuf>,
    loading_path: Option<PathBuf>,
    pending_wheel_path: Option<PathBuf>,
    catalog: FolderCatalog,
    cache: Vec<(PathBuf, ImageDocument)>,
    cache_bytes: usize,
    pending_catalog: Option<(u64, PathBuf)>,
    deferred_load_error: Option<ImageError>,
    catalog_stamp: Option<SystemTime>,
    generation: u64,
    prefetch_enabled: bool,
    navigation_direction: isize,
    alive: Arc<AtomicBool>,
    loader: DecodeService,
    pdf_service: PdfService,
    file_service: FileService,
    resize_window: HWND,
    resize_source: Option<(DocumentId, u64)>,
    resize_finished: Option<Instant>,
    resize_started: Option<Instant>,
    file_busy: bool,
    histogram_window: HWND,
    histogram_target: Option<HWND>,
    canvas_window: HWND,
    canvas_document: Option<DocumentId>,
    properties_window: HWND,
    properties_document: Option<DocumentId>,
    canvas_edit_dialog: HWND,
    canvas_last_revision: Option<u64>,
    canvas_picking: bool,
    picker: Option<implementation::Picker>,
    hovered_color: Option<(POINT, [u8; 3])>,
    loupe: Option<implementation::Loupe>,
    loupe_factor: f32,
    loupe_request: u64,
    adjust_window: HWND,
    /// Color changes drawn over the decoded pixels, not stored as an edit yet.
    adjust_preview: Option<crate::imaging::ColorAdjust>,
    pending_action: Option<PendingAction>,
    pending_remote_result: Option<RemotePayload>,
    pending_properties: Option<PropertiesEdit>,
    catalog_loader: CatalogService,
    folder_watcher: FolderWatcher,
    folder_dirty: bool,
    /// A renamed image keeps its place until the list of files changes.
    keep_catalog_order: bool,
    folder_watch_supported: bool,
    folder_watch_retry_delay_ms: u32,
    folder_watch_retry_at: Option<Instant>,
    d2d_factory: ID2D1Factory,
    target: Option<ID2D1HwndRenderTarget>,
    bitmaps: Vec<BitmapTile>,
    bitmap_size: (u32, u32),
    /// Changes with every render target, whose bitmaps cannot be reused.
    target_epoch: u64,
    /// Frames in a row that Direct2D could not show.
    failed_frames: u32,
    gallery: implementation::Gallery,
    library: implementation::Library,
    aux: aux_render::AuxRenderer,
    compare: Option<implementation::Compare>,
    compare_curtain: bool,
    compare_request: u64,
    startup_window_pending: bool,
    first_visible: Option<Instant>,
    first_visible_recorded: bool,
    first_visible_cache_hit: bool,
    fast_preview_started: Option<Instant>,
    final_preview_started: Option<Instant>,
    final_preview_generation: Option<u64>,
    bitmap_dirty: bool,
    view_request: u64,
    view_pending: bool,
    requested_page: usize,
    view_key: Option<ViewKey>,
    remote_result: Arc<Mailbox<RemotePayload>>,
    remote_manifest_result: Arc<Mailbox<RemotePayload>>,
    remote_catalog: Option<RemoteCatalog>,
    remote_catalog_generation: u64,
    remote_opening: bool,
    remote_open_cancel: Option<Arc<AtomicBool>>,
    remote_download_busy: bool,
    remote_preview_only: bool,
    pending_remote_command: Option<(usize, usize)>,
    update_events: Arc<Mailbox<UpdateEvent>>,
    update_available: Option<UpdateInfo>,
    update_check: Option<UpdateCheck>,
    update_last_check: Option<Instant>,
    update_retry_ms: u32,
    update_download_busy: bool,
    install_on_exit: Option<updater::InstallOnExit>,
    chrome: Chrome,
    status_model: StatusModel,
    active_menu: Option<ThemedMenu>,
    conversion_window: HWND,
    zoom_mode: ZoomMode,
    history: history::History,
    session_view: Option<history::SavedView>,
    motion_pending: bool,
    zoom_motion: Option<(Motion, Option<(f32, f32)>)>,
    overview: Option<Overview>,
    zoom: f32,
    center: (f32, f32),
    selection_start: Option<POINT>,
    selection_end: Option<POINT>,
    crop_selection: Option<(u32, u32, u32, u32)>,
    middle_start: Option<POINT>,
    fullscreen: bool,
    saved_rect: RECT,
    saved_style: WINDOW_STYLE,
    /// Size of a maximized window once it is no longer maximized.
    saved_placement: Option<WINDOWPLACEMENT>,
    background: implementation::Background,
    slideshow: bool,
    slides: implementation::Slideshow,
    comic: implementation::Comic,
    auto_advance: bool,
    animation_playing: bool,
    failed_paths: HashSet<PathBuf>,
    load_started: Option<Instant>,
    load_time_ms: u128,
    archive_sessions: Vec<ArchiveSession>,
    active_archive: Option<usize>,
    archive_cursor: Option<usize>,
    open_fallback: Option<OpenFallback>,
    /// The first file that could not be opened since the last image, and why.
    skipped_file: Option<(String, String)>,
    /// Says for a while that the open image is not the requested one.
    skip_notice: Option<(Instant, String)>,
    assistant: Option<implementation::Assistant>,
}

#[derive(Clone, Copy)]
struct Motion {
    start: Instant,
    from: f32,
    to: f32,
    seconds: f32,
}

impl Motion {
    fn new(from: f32, to: f32, seconds: f32) -> Self {
        Self {
            start: Instant::now(),
            from,
            to,
            seconds,
        }
    }
    fn sample(self) -> (f32, bool) {
        self.at(self.start.elapsed().as_secs_f32())
    }
    fn at(self, seconds: f32) -> (f32, bool) {
        let t = (seconds / self.seconds).min(1.0);
        (self.to + (self.from - self.to) * (1.0 - t).powi(3), t < 1.0)
    }
}

#[test]
fn motion_eases_out_and_stops_exactly() {
    let m = Motion::new(0., 80., 1.);
    assert_eq!(m.at(0.), (0., true));
    assert_eq!(m.at(0.5), (70., true));
    assert_eq!(m.at(1.2), (80., false));
}

mod implementation;

pub(crate) use implementation::{command_names, run_for_assistant};
pub use implementation::{fatal_error, run};

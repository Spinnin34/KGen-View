//! LibVLC is loaded on the playback thread when the first video opens.
use std::{
    ffi::{CStr, CString, c_char, c_int, c_void},
    os::windows::ffi::OsStrExt,
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{FreeLibrary, HMODULE, HWND, LPARAM, WPARAM},
        System::LibraryLoader::{
            GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
            LoadLibraryExW,
        },
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
    core::{PCSTR, PCWSTR},
};

use crate::mailbox::Mailbox;

mod look;
mod seek;
mod source;
pub use look::{Aspect, Framing, Look, SubtitleStyle};
use seek::{Output, Seek, Seeks};
pub use source::{checked_link, is_video_link, link, link_name};

pub const WM_PLAYBACK: u32 = WM_APP + 11;
pub const WM_PLAYBACK_CLOSED: u32 = WM_APP + 12;
pub const MAX_VOLUME: i32 = 200;
pub const MEDIA_ITEM_LIMIT: usize = 256;
const REFRESH_INTERVAL: Duration = Duration::from_millis(80);
const OPEN_REFRESH_INTERVAL: Duration = Duration::from_millis(16);
/// The end of a repeated part has to be noticed soon.
const SECTION_REFRESH_INTERVAL: Duration = Duration::from_millis(25);
const OPEN_REFRESH_LIMIT: Duration = Duration::from_secs(1);
/// A paused or finished video only changes after a request, which wakes the thread.
const REST_REFRESH_INTERVAL: Duration = Duration::from_millis(500);
const REST_AFTER: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Opening,
    Playing,
    Paused,
    Ended,
    MissingEngine,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaybackStatus {
    pub phase: Phase,
    pub elapsed_ms: i64,
    pub duration_ms: i64,
    pub seekable: bool,
    pub video_ready: bool,
    pub buffering: bool,
    pub completed_seek: u64,
    pub dimensions: Option<(u32, u32)>,
    pub audio_track: i32,
    pub subtitle_track: i32,
}

impl PlaybackStatus {
    pub fn new(phase: Phase) -> Self {
        Self {
            phase,
            elapsed_ms: 0,
            duration_ms: 0,
            seekable: false,
            video_ready: false,
            buffering: false,
            completed_seek: 0,
            dimensions: None,
            audio_track: -1,
            subtitle_track: -1,
        }
    }
}

#[derive(Debug)]
pub struct Track {
    pub id: i32,
    pub name: String,
}

#[derive(Debug)]
pub struct Chapter {
    pub start_ms: i64,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoInfo {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    pub frames_per_second: Option<f64>,
    /// Bits per second. Zero when the file does not say it.
    pub bitrate: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AudioInfo {
    pub codec: String,
    pub channels: u32,
    pub rate: u32,
    pub bitrate: u32,
}

#[derive(Debug, Default)]
pub struct MediaDetails {
    pub audio: Vec<Track>,
    pub subtitles: Vec<Track>,
    pub chapters: Vec<Chapter>,
    pub video_info: Option<VideoInfo>,
    /// The audio that plays, or the first one.
    pub audio_info: Option<AudioInfo>,
}

type PlaybackUpdate = (u64, PlaybackStatus, Option<Arc<MediaDetails>>);

pub enum Control {
    TogglePause,
    NextFrame,
    AudioTrack(i32),
    SubtitleTrack(i32),
    Audio {
        volume: i32,
        muted: bool,
    },
    Loop(bool),
    Rate(f32),
    /// Speed while a button is held. The preference does not change.
    Boost(Option<f32>),
    /// Repeats the part between two moments.
    Section(Option<(i64, i64)>),
    AddSubtitles(String),
    /// Positive values show the subtitles later.
    SubtitleDelay(i64),
    Framing(Framing),
}

/// What a video needs before it starts.
#[derive(Clone, Copy, Default)]
pub struct Start {
    pub position_ms: i64,
    pub look: Look,
    pub framing: Framing,
}

#[derive(Clone, Copy)]
pub struct Preferences {
    pub volume: i32,
    pub muted: bool,
    pub looping: bool,
    pub rate: f32,
    /// -2 keeps LibVLC's automatic track selection, -1 disables subtitles.
    pub subtitle_track: i32,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            volume: 100,
            muted: false,
            looping: false,
            rate: 1.0,
            subtitle_track: -2,
        }
    }
}

fn refresh_interval(
    busy: bool,
    section: bool,
    status: Option<PlaybackStatus>,
    unchanged: Duration,
) -> Duration {
    if busy {
        OPEN_REFRESH_INTERVAL
    } else if section && status.is_some_and(|status| status.phase == Phase::Playing) {
        SECTION_REFRESH_INTERVAL
    } else if unchanged >= REST_AFTER
        && status.is_some_and(|status| {
            matches!(status.phase, Phase::Paused | Phase::Ended) && !status.buffering
        })
    {
        REST_REFRESH_INTERVAL
    } else {
        REFRESH_INTERVAL
    }
}

enum Request {
    Open {
        generation: u64,
        path: String,
        preferences: Preferences,
        start: Start,
        queued_at: Instant,
    },
    /// Creates the engine again where the video was.
    Look {
        generation: u64,
        look: Look,
        position_ms: i64,
    },
    Input(u64, Control),
    Seek,
    Stop(u64),
    Close,
}

pub struct Playback {
    commands: Sender<Request>,
    latest_generation: Arc<AtomicU64>,
    status: Arc<Mailbox<PlaybackUpdate>>,
    seek_request: Arc<Mutex<Option<(u64, Seek)>>>,
}

impl Playback {
    pub fn start(owner: HWND, surface: HWND) -> std::io::Result<Self> {
        let (commands, receiver) = mpsc::channel();
        let status = Arc::new(Mailbox::default());
        let latest_generation = Arc::new(AtomicU64::new(0));
        let inbox = status.clone();
        let latest = latest_generation.clone();
        let seek_request = Arc::new(Mutex::new(None::<(u64, Seek)>));
        let seeks = seek_request.clone();
        let owner = owner.0 as usize;
        let surface = surface.0 as usize;
        thread::Builder::new()
            .name("video-playback".into())
            .spawn(move || {
                let owner = HWND(owner as *mut c_void);
                let surface = HWND(surface as *mut c_void);
                let mut player: Option<Player> = None;
                // The engine starts while the window prepares its controls. An error
                // comes again, and is shown, when the video opens.
                let mut prepared = Player::create(surface, Look::default(), false).ok();
                let mut generation = 0;
                let mut previous = None;
                let mut audio_pending = false;
                let mut details = None;
                let mut opening_until = None;
                let mut changed_at = Instant::now();
                loop {
                    let request = if let Some(current) = &player {
                        let busy = current.seeks.busy()
                            || opening_until.is_some_and(|deadline| Instant::now() < deadline);
                        let interval = refresh_interval(
                            busy,
                            current.section.is_some(),
                            previous,
                            changed_at.elapsed(),
                        );
                        match receiver.recv_timeout(interval) {
                            Ok(request) => Some(request),
                            Err(RecvTimeoutError::Timeout) => None,
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    } else {
                        let Ok(request) = receiver.recv() else { break };
                        Some(request)
                    };
                    if request.is_some() {
                        changed_at = Instant::now();
                    }
                    let mut snapshot = None;
                    match request {
                        Some(Request::Open {
                            generation: requested,
                            path,
                            preferences,
                            start,
                            queued_at,
                        }) if requested == latest.load(Ordering::Acquire) => {
                            crate::diagnostics::elapsed("video_queue", queued_at.elapsed());
                            generation = requested;
                            previous = None;
                            details = None;
                            opening_until = None;
                            match Player::open(
                                player.take().or_else(|| prepared.take()),
                                surface,
                                &path,
                                preferences,
                                start,
                                false,
                            ) {
                                Ok(opened) => {
                                    player = Some(opened);
                                    audio_pending = true;
                                    opening_until = Some(Instant::now() + OPEN_REFRESH_LIMIT);
                                }
                                Err(error) => snapshot = Some(PlaybackStatus::new(error)),
                            }
                        }
                        Some(Request::Look {
                            generation: requested,
                            look,
                            position_ms,
                        }) if requested == generation
                            && requested == latest.load(Ordering::Acquire) =>
                        {
                            prepared = None;
                            if let Some(current) = player.take() {
                                match current.with_look(surface, look, position_ms) {
                                    Ok(changed) => {
                                        player = Some(changed);
                                        details = None;
                                        audio_pending = true;
                                        opening_until = Some(Instant::now() + OPEN_REFRESH_LIMIT);
                                    }
                                    Err(error) => snapshot = Some(PlaybackStatus::new(error)),
                                }
                            }
                        }
                        Some(Request::Input(requested, action))
                            if requested == generation
                                && requested == latest.load(Ordering::Acquire) =>
                        {
                            if let Some(player) = &mut player {
                                audio_pending |= player.control(action);
                            }
                        }
                        Some(Request::Seek) => {
                            let request = seeks.lock().unwrap_or_else(|e| e.into_inner()).take();
                            if let Some((requested, seek)) = request
                                && requested == generation
                                && requested == latest.load(Ordering::Acquire)
                                && let Some(current) = &mut player
                            {
                                current.seeks.queue(seek);
                            }
                        }
                        Some(Request::Stop(requested))
                            if requested == latest.load(Ordering::Acquire) =>
                        {
                            player = None;
                            prepared = None;
                            previous = None;
                            details = None;
                        }
                        Some(Request::Close) => break,
                        _ => {}
                    }
                    let mut details_changed = false;
                    if let Some(current) = &mut player {
                        let mut status = current.status();
                        current.repeat_section(&status);
                        audio_pending |= current.update_seek(&mut status);
                        if (details.is_none() || current.subtitles_changed(details.as_deref()))
                            && status.video_ready
                            && matches!(status.phase, Phase::Playing | Phase::Paused)
                        {
                            let loaded = current.media_details();
                            if details.is_none() {
                                current.restore_tracks(&loaded);
                            }
                            details = Some(Arc::new(loaded));
                            details_changed = true;
                        }
                        if current.tracks_lost
                            && status.video_ready
                            && let Some(details) = &details
                        {
                            current.tracks_lost = false;
                            current.restore_tracks(details);
                        }
                        if status.dimensions.is_some()
                            || matches!(status.phase, Phase::Ended | Phase::Failed)
                        {
                            opening_until = None;
                        }
                        if status.phase == Phase::Ended
                            && current.preferences.looping
                            && generation == latest.load(Ordering::Acquire)
                        {
                            if current.restart() {
                                audio_pending = true;
                                status.phase = Phase::Opening;
                                status.elapsed_ms = 0;
                                status.seekable = false;
                                status.buffering = false;
                            } else {
                                status.phase = Phase::Failed;
                            }
                        }
                        current.pause_restored(&mut status);
                        if audio_pending && matches!(status.phase, Phase::Playing | Phase::Paused) {
                            audio_pending = !current.apply_audio();
                        }
                        snapshot = Some(status);
                        if status.phase == Phase::Failed {
                            player = None;
                        }
                    }
                    if let Some(status) = snapshot
                        && (details_changed || previous != Some(status))
                        && generation == latest.load(Ordering::Acquire)
                        && inbox.publish((generation, status, details.clone()))
                    {
                        previous = Some(status);
                        changed_at = Instant::now();
                        unsafe {
                            let _ = PostMessageW(Some(owner), WM_PLAYBACK, WPARAM(0), LPARAM(0));
                        }
                    }
                }
                // Win32 must keep the render HWND alive until LibVLC has
                // finished stopping its video output.
                drop((player, prepared));
                unsafe {
                    let _ = PostMessageW(Some(owner), WM_PLAYBACK_CLOSED, WPARAM(0), LPARAM(0));
                }
            })?;
        Ok(Self {
            commands,
            latest_generation,
            status,
            seek_request,
        })
    }

    pub fn open(&self, generation: u64, path: String, preferences: Preferences, start: Start) {
        self.latest_generation.store(generation, Ordering::Release);
        let _ = self.commands.send(Request::Open {
            generation,
            path,
            preferences,
            start,
            queued_at: Instant::now(),
        });
    }

    pub fn change_look(&self, generation: u64, look: Look, position_ms: i64) {
        let _ = self.commands.send(Request::Look {
            generation,
            look,
            position_ms,
        });
    }

    pub fn control(&self, generation: u64, control: Control) {
        let _ = self.commands.send(Request::Input(generation, control));
    }

    pub fn seek(&self, generation: u64, id: u64, position_ms: i64, requested_at: Instant) {
        let replaced = self
            .seek_request
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .replace((
                generation,
                Seek {
                    id,
                    position_ms,
                    requested_at,
                },
            ));
        if replaced.is_none() {
            let _ = self.commands.send(Request::Seek);
        }
    }

    pub fn stop(&self, generation: u64) {
        self.latest_generation.store(generation, Ordering::Release);
        let _ = self.commands.send(Request::Stop(generation));
    }

    pub fn take(&self) -> Option<PlaybackUpdate> {
        self.status.take()
    }

    pub fn close(&self) {
        self.latest_generation.fetch_add(1, Ordering::AcqRel);
        let _ = self.commands.send(Request::Close);
    }
}

struct Library(HMODULE);

impl Drop for Library {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.0);
        }
    }
}

// Signatures from the LibVLC 3 C API. All pointers are used on the playback
// thread and released before the DLL handle.
macro_rules! libvlc_api {
    ($($name:ident: fn($($arg:ty),*) $(-> $result:ty)?),+ $(,)?) => {
        struct Api {
            $($name: unsafe extern "C" fn($($arg),*) $(-> $result)?,)+
            _library: Library,
        }

        impl Api {
            fn load() -> Option<Self> {
                let _span = crate::diagnostics::Span::new("video_libvlc_load");
                let path = std::env::current_exe().ok()?.parent()?.join("vlc").join("libvlc.dll");
                let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
                let library = Library(unsafe {
                    LoadLibraryExW(
                        PCWSTR(path.as_ptr()),
                        None,
                        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
                    ).inspect_err(|error| report_failure("load LibVLC", error.code().0)).ok()?
                });
                Some(Self {
                    $($name: unsafe {
                        let symbol = std::ffi::CStr::from_bytes_with_nul(
                            concat!(stringify!($name), "\0").as_bytes()
                        ).ok()?;
                        std::mem::transmute::<
                            unsafe extern "system" fn() -> isize,
                            unsafe extern "C" fn($($arg),*) $(-> $result)?
                        >(GetProcAddress(library.0, PCSTR(symbol.as_ptr().cast())).or_else(|| {
                            report_failure(stringify!($name), 0);
                            None
                        })?)
                    },)+
                    _library: library,
                })
            }
        }
    };
}

type Handle = *mut c_void;
type EventCallback = unsafe extern "C" fn(*const BufferEvent, Handle);

libvlc_api! {
    libvlc_new: fn(c_int, *const *const c_char) -> Handle,
    libvlc_release: fn(Handle),
    libvlc_media_new_path: fn(Handle, *const c_char) -> Handle,
    libvlc_media_new_location: fn(Handle, *const c_char) -> Handle,
    libvlc_media_add_option: fn(Handle, *const c_char),
    libvlc_media_slaves_add: fn(Handle, c_int, u32, *const c_char) -> c_int,
    libvlc_media_get_codec_description: fn(c_int, u32) -> *const c_char,
    libvlc_media_release: fn(Handle),
    libvlc_media_get_stats: fn(Handle, *mut MediaStats) -> c_int,
    libvlc_media_tracks_get: fn(Handle, *mut *mut *const MediaTrack) -> u32,
    libvlc_media_tracks_release: fn(*mut *const MediaTrack, u32),
    libvlc_media_player_new: fn(Handle) -> Handle,
    libvlc_media_player_release: fn(Handle),
    libvlc_media_player_set_media: fn(Handle, Handle),
    libvlc_media_player_event_manager: fn(Handle) -> Handle,
    libvlc_event_attach: fn(Handle, c_int, EventCallback, Handle) -> c_int,
    libvlc_media_player_set_hwnd: fn(Handle, Handle),
    libvlc_video_set_mouse_input: fn(Handle, u32),
    libvlc_video_set_key_input: fn(Handle, u32),
    libvlc_media_player_play: fn(Handle) -> c_int,
    libvlc_media_player_stop: fn(Handle),
    libvlc_media_player_pause: fn(Handle),
    libvlc_media_player_next_frame: fn(Handle),
    libvlc_media_player_get_state: fn(Handle) -> c_int,
    libvlc_media_player_get_time: fn(Handle) -> i64,
    libvlc_media_player_get_length: fn(Handle) -> i64,
    libvlc_media_player_set_time: fn(Handle, i64),
    libvlc_media_player_set_rate: fn(Handle, f32) -> c_int,
    libvlc_media_player_is_seekable: fn(Handle) -> c_int,
    libvlc_media_player_has_vout: fn(Handle) -> u32,
    libvlc_video_get_track: fn(Handle) -> c_int,
    libvlc_audio_set_volume: fn(Handle, c_int) -> c_int,
    libvlc_audio_set_mute: fn(Handle, c_int),
    libvlc_audio_get_track: fn(Handle) -> c_int,
    libvlc_audio_set_track: fn(Handle, c_int) -> c_int,
    libvlc_audio_get_track_description: fn(Handle) -> *mut TrackDescription,
    libvlc_media_player_add_slave: fn(Handle, c_int, *const c_char, bool) -> c_int,
    libvlc_video_set_aspect_ratio: fn(Handle, *const c_char),
    libvlc_video_set_crop_geometry: fn(Handle, *const c_char),
    libvlc_video_set_spu_delay: fn(Handle, i64) -> c_int,
    libvlc_video_get_spu_count: fn(Handle) -> c_int,
    libvlc_video_get_spu: fn(Handle) -> c_int,
    libvlc_video_set_spu: fn(Handle, c_int) -> c_int,
    libvlc_video_get_spu_description: fn(Handle) -> *mut TrackDescription,
    libvlc_track_description_list_release: fn(*mut TrackDescription),
    libvlc_media_player_get_full_chapter_descriptions: fn(Handle, c_int, *mut *mut *mut ChapterDescription) -> c_int,
    libvlc_chapter_descriptions_release: fn(*mut *mut ChapterDescription, u32),
}

const SUBTITLE_SLAVE: c_int = 0;
const SELECTED_SLAVE: u32 = 4;
const AUDIO_TRACK: c_int = 0;
const VIDEO_TRACK: c_int = 1;
const BUFFERING_EVENT: c_int = 0x103;

// Prefix of libvlc_event_t through the buffering payload of its union.
#[repr(C)]
struct BufferEvent {
    _kind: c_int,
    _object: Handle,
    percent: f32,
}

unsafe extern "C" fn buffer_changed(event: *const BufferEvent, data: Handle) {
    let percent = unsafe { (*event).percent };
    let state = unsafe { &*data.cast::<AtomicU64>() };
    // The low bit records buffering; the other bits count decoder resets.
    // LibVLC serializes callbacks from this event manager.
    let epoch = state.load(Ordering::Relaxed) & !1;
    let epoch = if percent == 0.0 {
        epoch.wrapping_add(2)
    } else {
        epoch
    };
    state.store(epoch | u64::from(percent < 100.0), Ordering::Release);
}

#[derive(Default)]
#[repr(C)]
struct MediaStats {
    _read_bytes: c_int,
    _input_bitrate: f32,
    _demux_read_bytes: c_int,
    _demux_bitrate: f32,
    _demux_corrupted: c_int,
    _demux_discontinuity: c_int,
    _decoded_video: c_int,
    _decoded_audio: c_int,
    displayed_pictures: c_int,
    _lost_pictures: c_int,
    _played_abuffers: c_int,
    _lost_abuffers: c_int,
    _sent_packets: c_int,
    _sent_bytes: c_int,
    _send_bitrate: f32,
}

#[repr(C)]
struct TrackDescription {
    id: c_int,
    name: *const c_char,
    next: *const TrackDescription,
}

#[repr(C)]
struct ChapterDescription {
    start_ms: i64,
    _duration_ms: i64,
    name: *const c_char,
}

unsafe fn media_name(name: *const c_char) -> String {
    if name.is_null() {
        return String::new();
    }
    let bytes = unsafe { CStr::from_ptr(name) }.to_bytes();
    String::from_utf8_lossy(&bytes[..bytes.len().min(640)])
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(160)
        .collect()
}

// Prefixes of the C structs in the LibVLC 3 media API. The details union
// is read as a video or audio pointer only for tracks flagged as such.
#[repr(C)]
struct MediaTrack {
    codec: u32,
    _original_codec: u32,
    id: c_int,
    kind: c_int,
    _profile: c_int,
    _level: c_int,
    details: *const c_void,
    bitrate: u32,
}

#[repr(C)]
struct AudioTrack {
    channels: u32,
    rate: u32,
}

#[repr(C)]
struct VideoTrack {
    height: u32,
    width: u32,
    sample_aspect_num: u32,
    sample_aspect_den: u32,
    frame_rate_num: u32,
    frame_rate_den: u32,
    orientation: c_int,
}

impl MediaTrack {
    fn video(&self) -> Option<&VideoTrack> {
        // The kind says which structure the pointer has.
        (self.kind == VIDEO_TRACK)
            .then(|| unsafe { self.details.cast::<VideoTrack>().as_ref() })
            .flatten()
    }

    fn audio(&self) -> Option<&AudioTrack> {
        (self.kind == AUDIO_TRACK)
            .then(|| unsafe { self.details.cast::<AudioTrack>().as_ref() })
            .flatten()
    }
}

impl VideoTrack {
    fn frames_per_second(&self) -> Option<f64> {
        let rate = f64::from(self.frame_rate_num) / f64::from(self.frame_rate_den);
        (1.0..=1000.0).contains(&rate).then_some(rate)
    }

    fn display_dimensions(&self) -> Option<(u32, u32)> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let width = match (self.sample_aspect_num, self.sample_aspect_den) {
            (0, _) | (_, 0) => self.width,
            (num, den) => {
                let den = u64::from(den);
                let pixels = (u64::from(self.width) * u64::from(num) + den / 2) / den;
                pixels.clamp(1, u64::from(u32::MAX)) as u32
            }
        };
        // Transposed orientations exchange the two display axes.
        Some(if (4..=7).contains(&self.orientation) {
            (self.height, width)
        } else {
            (width, self.height)
        })
    }
}

struct Player {
    api: Api,
    instance: Handle,
    player: Handle,
    media: Handle,
    preferences: Preferences,
    path: String,
    look: Look,
    framing: Framing,
    /// Moment where the present media starts.
    start_ms: i64,
    /// Files with subtitles that the user added.
    external: Vec<String>,
    /// Subtitle entries of the video itself.
    embedded: Option<usize>,
    subtitle_delay_ms: i64,
    audio_track: Option<i32>,
    section: Option<(i64, i64)>,
    boost: Option<f32>,
    /// The video was paused before the engine started again.
    pause_at_start: bool,
    /// The media started again and the choices have to be repeated.
    tracks_lost: bool,
    end_ms: i64,
    had_output: bool,
    was_seekable: bool,
    dimensions: Option<(u32, u32)>,
    buffer: Option<Box<AtomicU64>>,
    seeks: Seeks,
    playback_started: Option<Instant>,
    first_frame_started: Option<Instant>,
}

impl Player {
    fn create(surface: HWND, look: Look, headless: bool) -> Result<Self, Phase> {
        let api = Api::load().ok_or(Phase::MissingEngine)?;
        let _span = crate::diagnostics::Span::new("video_instance_create");
        let look_options = look.options();
        let mut options = vec![
            c"--ignore-config".as_ptr(),
            c"--no-video-title-show".as_ptr(),
            c"--no-osd".as_ptr(),
            c"--no-sub-autodetect-file".as_ptr(),
            // Keep local file caching low so video opens in milliseconds while
            // still absorbing minor I/O jitter.
            c"--file-caching=150".as_ptr(),
        ];
        options.extend(look_options.iter().map(|option| option.as_ptr()));
        if headless {
            options.push(c"--vout=dummy".as_ptr());
            options.push(c"--aout=dummy".as_ptr());
        }
        unsafe {
            let instance = (api.libvlc_new)(options.len() as c_int, options.as_ptr());
            if instance.is_null() {
                report_failure("initialize LibVLC", 0);
                return Err(Phase::MissingEngine);
            }
            let player = (api.libvlc_media_player_new)(instance);
            if player.is_null() {
                report_failure("create LibVLC player", 0);
                (api.libvlc_release)(instance);
                return Err(Phase::Failed);
            }
            if !headless {
                (api.libvlc_media_player_set_hwnd)(player, surface.0);
                (api.libvlc_video_set_mouse_input)(player, 0);
                (api.libvlc_video_set_key_input)(player, 0);
            }
            let mut buffer = Box::new(AtomicU64::new(0));
            let buffer = ((api.libvlc_event_attach)(
                (api.libvlc_media_player_event_manager)(player),
                BUFFERING_EVENT,
                buffer_changed,
                std::ptr::from_mut(buffer.as_mut()).cast(),
            ) == 0)
                .then_some(buffer);
            Ok(Self {
                api,
                instance,
                player,
                media: std::ptr::null_mut(),
                preferences: Preferences::default(),
                path: String::new(),
                look,
                framing: Framing::default(),
                start_ms: 0,
                external: Vec::new(),
                embedded: None,
                subtitle_delay_ms: 0,
                audio_track: None,
                section: None,
                boost: None,
                pause_at_start: false,
                tracks_lost: false,
                end_ms: 0,
                had_output: false,
                was_seekable: false,
                dimensions: None,
                buffer,
                seeks: Seeks::default(),
                playback_started: None,
                first_frame_started: None,
            })
        }
    }

    fn open(
        previous: Option<Self>,
        surface: HWND,
        path: &str,
        preferences: Preferences,
        start: Start,
        headless: bool,
    ) -> Result<Self, Phase> {
        let mut current = match previous.filter(|player| player.look == start.look) {
            Some(player) => {
                unsafe { (player.api.libvlc_media_player_stop)(player.player) };
                player
            }
            None => Self::create(surface, start.look, headless)?,
        };
        let _span = crate::diagnostics::Span::new("video_media_open");
        current.preferences = Preferences {
            volume: preferences.volume.clamp(0, MAX_VOLUME),
            ..preferences
        };
        current.path = path.to_owned();
        current.framing = start.framing;
        current.external.clear();
        current.embedded = None;
        current.subtitle_delay_ms = 0;
        current.audio_track = None;
        current.section = None;
        current.boost = None;
        current.pause_at_start = false;
        current.end_ms = 0;
        current.had_output = false;
        current.was_seekable = false;
        current.dimensions = None;
        current.seeks = Seeks::default();
        current.playback_started = None;
        current.first_frame_started = None;
        current.begin(start.position_ms, headless)?;
        Ok(current)
    }

    /// Creates the engine again with another look, in the same moment.
    fn with_look(mut self, surface: HWND, look: Look, position_ms: i64) -> Result<Self, Phase> {
        let state = unsafe { (self.api.libvlc_media_player_get_state)(self.player) };
        let paused = self.pause_at_start || state == 4;
        let ended = matches!(state, 5 | 6);
        let turned = self.look.swaps_sides() != look.swaps_sides();
        let path = std::mem::take(&mut self.path);
        let external = std::mem::take(&mut self.external);
        let (preferences, framing, seeks) = (
            self.preferences,
            self.framing,
            std::mem::take(&mut self.seeks),
        );
        let (embedded, delay, audio, section) = (
            self.embedded,
            self.subtitle_delay_ms,
            self.audio_track,
            self.section,
        );
        let (end_ms, was_seekable) = (self.end_ms, self.was_seekable);
        let dimensions = self.dimensions.map(|(width, height)| {
            if turned {
                (height, width)
            } else {
                (width, height)
            }
        });
        // Two engines cannot draw in the same window.
        drop(self);
        let mut current = Self::create(surface, look, false)?;
        current.preferences = preferences;
        current.framing = framing;
        current.path = path;
        current.external = external;
        current.embedded = embedded;
        current.subtitle_delay_ms = delay;
        current.audio_track = audio;
        current.section = section;
        current.pause_at_start = paused || ended;
        current.end_ms = end_ms;
        current.was_seekable = was_seekable;
        current.dimensions = dimensions;
        current.seeks = seeks;
        current.seeks.finish();
        // The very end would finish the video again.
        let last = (end_ms - 500).max(0);
        current.begin(position_ms.clamp(0, last), false)?;
        Ok(current)
    }

    /// Loads the media and starts it at a moment.
    fn begin(&mut self, position_ms: i64, headless: bool) -> Result<(), Phase> {
        self.reset_buffer();
        self.start_ms = position_ms.max(0);
        let path = CString::new(self.path.as_str()).map_err(|_| Phase::Failed)?;
        let api = &self.api;
        unsafe {
            let media = if link(Path::new(&self.path)).is_some() {
                (api.libvlc_media_new_location)(self.instance, path.as_ptr())
            } else {
                (api.libvlc_media_new_path)(self.instance, path.as_ptr())
            };
            if media.is_null() {
                report_failure("create LibVLC media", 0);
                return Err(Phase::Failed);
            }
            if self.start_ms > 0
                && let Ok(option) =
                    CString::new(format!(":start-time={:.3}", self.start_ms as f64 / 1000.0))
            {
                (api.libvlc_media_add_option)(media, option.as_ptr());
            }
            for file in &self.external {
                if let Ok(uri) = CString::new(source::file_uri(file)) {
                    (api.libvlc_media_slaves_add)(
                        media,
                        SUBTITLE_SLAVE,
                        SELECTED_SLAVE,
                        uri.as_ptr(),
                    );
                }
            }
            (api.libvlc_media_player_set_media)(self.player, media);
            let old_media = std::mem::replace(&mut self.media, media);
            if !old_media.is_null() {
                (api.libvlc_media_release)(old_media);
            }
            // The framing depends on the size of each video.
            (api.libvlc_video_set_aspect_ratio)(self.player, std::ptr::null());
            (api.libvlc_video_set_crop_geometry)(self.player, std::ptr::null());
            (api.libvlc_media_player_set_rate)(self.player, self.rate());
            let playback_started = Instant::now();
            self.playback_started = Some(playback_started);
            self.first_frame_started =
                (!headless && crate::diagnostics::enabled()).then_some(playback_started);
            if (api.libvlc_media_player_play)(self.player) != 0 {
                report_failure("start LibVLC playback", 0);
                return Err(Phase::Failed);
            }
        }
        self.apply_audio();
        if self.dimensions.is_some() {
            self.apply_framing();
        }
        Ok(())
    }

    fn rate(&self) -> f32 {
        self.boost.unwrap_or(self.preferences.rate)
    }

    /// Goes back to the first moment when the repeated part ends.
    fn repeat_section(&mut self, status: &PlaybackStatus) {
        let Some((from, to)) = self.section else {
            return;
        };
        let finished = match status.phase {
            Phase::Playing => status.elapsed_ms >= to,
            Phase::Ended => true,
            _ => false,
        };
        if finished && status.seekable && !self.seeks.busy() {
            // The viewer did not ask for this one, so it repeats the last number.
            self.seeks.queue(Seek {
                id: self.seeks.completed,
                position_ms: from,
                requested_at: Instant::now(),
            });
        }
    }

    fn subtitles_changed(&self, details: Option<&MediaDetails>) -> bool {
        let count = unsafe { (self.api.libvlc_video_get_spu_count)(self.player) };
        details.is_some_and(|details| {
            usize::try_from(count)
                .is_ok_and(|count| count > details.subtitles.len() && count <= MEDIA_ITEM_LIMIT)
        })
    }

    /// LibVLC forgets the choices every time that a media starts.
    fn restore_tracks(&mut self, details: &MediaDetails) {
        let selected = self.preferences.subtitle_track;
        if selected == -1 || details.subtitles.iter().any(|track| track.id == selected) {
            self.control(Control::SubtitleTrack(selected));
        }
        if let Some(track) = self.audio_track {
            unsafe { (self.api.libvlc_audio_set_track)(self.player, track) };
        }
        if self.subtitle_delay_ms != 0 {
            self.control(Control::SubtitleDelay(self.subtitle_delay_ms));
        }
    }

    fn pause_restored(&mut self, status: &mut PlaybackStatus) {
        if !self.pause_at_start {
            return;
        }
        if status.phase == Phase::Playing {
            let mut stats = MediaStats::default();
            let shown = unsafe { (self.api.libvlc_media_get_stats)(self.media, &mut stats) } != 0
                && stats.displayed_pictures > 0;
            let waited = self
                .playback_started
                .is_some_and(|started| started.elapsed() >= OPEN_REFRESH_LIMIT);
            if shown || waited {
                unsafe { (self.api.libvlc_media_player_pause)(self.player) };
                self.pause_at_start = false;
            }
        }
        // It never stopped being paused for the viewer.
        if matches!(status.phase, Phase::Playing | Phase::Opening) {
            status.phase = Phase::Paused;
            status.elapsed_ms = self.start_ms;
        }
    }

    fn apply_framing(&self) {
        let crop = self.video_track(|track| {
            let shown = track.display_dimensions()?;
            let stored = if (4..=7).contains(&track.orientation) {
                (track.height, track.width)
            } else {
                (track.width, track.height)
            };
            let turn = |(width, height): (u32, u32)| {
                if self.look.swaps_sides() {
                    (height, width)
                } else {
                    (width, height)
                }
            };
            self.framing.crop(turn(stored), turn(shown))
        });
        let geometry = crop.and_then(|crop| {
            CString::new(format!(
                "{}x{}+{}+{}",
                crop.size.0, crop.size.1, crop.origin.0, crop.origin.1
            ))
            .ok()
        });
        let ratio = crop.and_then(|crop| {
            CString::new(format!("{}:10000", (crop.ratio * 10_000.0) as u32)).ok()
        });
        let pointer =
            |text: &Option<CString>| text.as_ref().map_or(std::ptr::null(), |text| text.as_ptr());
        unsafe {
            (self.api.libvlc_video_set_crop_geometry)(self.player, pointer(&geometry));
            (self.api.libvlc_video_set_aspect_ratio)(self.player, pointer(&ratio));
        }
    }

    fn status(&mut self) -> PlaybackStatus {
        let api = &self.api;
        let player = self.player;
        unsafe {
            let elapsed = (api.libvlc_media_player_get_time)(player).max(0);
            let video_ready = (api.libvlc_media_player_has_vout)(player) != 0;
            if video_ready && let Some(started) = self.first_frame_started {
                let mut stats = MediaStats::default();
                if (api.libvlc_media_get_stats)(self.media, &mut stats) != 0
                    && stats.displayed_pictures > 0
                {
                    self.first_frame_started = None;
                    crate::diagnostics::elapsed("video_first_frame", started.elapsed());
                }
            }
            if video_ready && self.dimensions.is_none() {
                self.dimensions = self.video_dimensions();
                if self.dimensions.is_some() && !self.framing.is_default() {
                    self.apply_framing();
                }
            }
            let duration = (api.libvlc_media_player_get_length)(player);
            if duration > 0 {
                self.end_ms = duration;
            }
            self.had_output |= video_ready || elapsed > 0;
            let phase = match (api.libvlc_media_player_get_state)(player) {
                3 => Phase::Playing,
                4 => Phase::Paused,
                5 | 6 if self.had_output => Phase::Ended,
                // Some demuxers report end-of-file after finding no playable stream.
                5..=7 => Phase::Failed,
                _ => Phase::Opening,
            };
            if phase == Phase::Failed {
                report_failure("decode video", 0);
            }
            let seekable = (api.libvlc_media_player_is_seekable)(player) != 0 && self.end_ms > 0;
            self.was_seekable |= seekable;
            PlaybackStatus {
                phase,
                elapsed_ms: if phase == Phase::Ended {
                    self.end_ms
                } else if elapsed == 0 && !self.seeks.busy() && phase == Phase::Opening {
                    self.start_ms
                } else {
                    elapsed
                },
                duration_ms: self.end_ms,
                seekable: seekable
                    || (self.was_seekable
                        && (phase == Phase::Ended
                            || (phase == Phase::Opening && self.seeks.has_pending()))),
                video_ready,
                buffering: matches!(phase, Phase::Playing | Phase::Paused)
                    && self.buffer_state().is_some_and(|state| state & 1 != 0),
                completed_seek: self.seeks.completed,
                dimensions: self.dimensions,
                audio_track: (api.libvlc_audio_get_track)(player),
                subtitle_track: (api.libvlc_video_get_spu)(player),
            }
        }
    }

    fn video_dimensions(&self) -> Option<(u32, u32)> {
        let (width, height) = self.video_track(VideoTrack::display_dimensions)?;
        Some(if self.look.swaps_sides() {
            (height, width)
        } else {
            (width, height)
        })
    }

    fn video_track<T>(&self, read: impl FnOnce(&VideoTrack) -> Option<T>) -> Option<T> {
        let selected = unsafe { (self.api.libvlc_video_get_track)(self.player) };
        self.with_tracks(|tracks| {
            selected_track(tracks, VIDEO_TRACK, selected)
                .and_then(MediaTrack::video)
                .and_then(read)
        })
    }

    fn with_tracks<T>(&self, read: impl FnOnce(&[*const MediaTrack]) -> Option<T>) -> Option<T> {
        let mut tracks = std::ptr::null_mut();
        unsafe {
            let count = (self.api.libvlc_media_tracks_get)(self.media, &mut tracks);
            if tracks.is_null() {
                return None;
            }
            let result = read(std::slice::from_raw_parts(tracks, count as usize));
            (self.api.libvlc_media_tracks_release)(tracks, count);
            result
        }
    }

    fn stream_info(&self) -> (Option<VideoInfo>, Option<AudioInfo>) {
        let api = &self.api;
        let codec = |track: &MediaTrack| unsafe {
            media_name((api.libvlc_media_get_codec_description)(
                track.kind,
                track.codec,
            ))
        };
        let (video, audio) = unsafe {
            (
                (api.libvlc_video_get_track)(self.player),
                (api.libvlc_audio_get_track)(self.player),
            )
        };
        self.with_tracks(|tracks| {
            let video = selected_track(tracks, VIDEO_TRACK, video).and_then(|track| {
                let details = track.video()?;
                Some(VideoInfo {
                    codec: codec(track),
                    width: details.width,
                    height: details.height,
                    frames_per_second: details.frames_per_second(),
                    bitrate: track.bitrate,
                })
            });
            let audio = selected_track(tracks, AUDIO_TRACK, audio).and_then(|track| {
                let details = track.audio()?;
                Some(AudioInfo {
                    codec: codec(track),
                    channels: details.channels,
                    rate: details.rate,
                    bitrate: track.bitrate,
                })
            });
            Some((video, audio))
        })
        .unwrap_or_default()
    }

    fn media_details(&mut self) -> MediaDetails {
        let (video_info, audio_info) = self.stream_info();
        let api = &self.api;
        let player = self.player;
        let tracks = |head: *mut TrackDescription| {
            let mut tracks = Vec::new();
            let mut link = head.cast_const();
            unsafe {
                while let Some(track) = link.as_ref().filter(|_| tracks.len() < MEDIA_ITEM_LIMIT) {
                    tracks.push(Track {
                        id: track.id,
                        name: media_name(track.name),
                    });
                    link = track.next;
                }
                if !head.is_null() {
                    (api.libvlc_track_description_list_release)(head);
                }
            }
            tracks
        };
        let mut chapters = Vec::new();
        unsafe {
            let mut descriptions = std::ptr::null_mut();
            let count = (api.libvlc_media_player_get_full_chapter_descriptions)(
                player,
                -1,
                &mut descriptions,
            );
            if count > 0 && !descriptions.is_null() {
                let limit = (count as usize).min(MEDIA_ITEM_LIMIT);
                for &description in std::slice::from_raw_parts(descriptions, limit) {
                    if let Some(chapter) =
                        description.as_ref().filter(|chapter| chapter.start_ms >= 0)
                    {
                        chapters.push(Chapter {
                            start_ms: chapter.start_ms,
                            name: media_name(chapter.name),
                        });
                    }
                }
                (api.libvlc_chapter_descriptions_release)(descriptions, count as u32);
            }
            chapters.sort_by_key(|chapter| chapter.start_ms);
            chapters.dedup_by_key(|chapter| chapter.start_ms);
            let mut subtitles = tracks((api.libvlc_video_get_spu_description)(player));
            // The files that were added go after the subtitles of the video.
            let embedded = *self.embedded.get_or_insert(subtitles.len());
            for (track, file) in subtitles
                .iter_mut()
                .filter(|track| track.id >= 0)
                .skip(embedded.saturating_sub(1))
                .zip(&self.external)
            {
                if let Some(name) = Path::new(file).file_name() {
                    track.name = name.to_string_lossy().into_owned();
                }
            }
            MediaDetails {
                audio: tracks((api.libvlc_audio_get_track_description)(player)),
                subtitles,
                chapters,
                video_info,
                audio_info,
            }
        }
    }

    fn apply_audio(&self) -> bool {
        unsafe {
            let muted = self.preferences.muted || self.seeks.holds_audio();
            (self.api.libvlc_audio_set_mute)(self.player, i32::from(muted));
            (self.api.libvlc_audio_set_volume)(self.player, self.preferences.volume) == 0
        }
    }

    fn buffer_state(&self) -> Option<u64> {
        self.buffer
            .as_ref()
            .map(|state| state.load(Ordering::Acquire))
    }

    fn decoded_video_frames(&self) -> Option<c_int> {
        let mut stats = MediaStats::default();
        (unsafe { (self.api.libvlc_media_get_stats)(self.media, &mut stats) } != 0)
            .then_some(stats._decoded_video)
    }

    fn reset_buffer(&self) {
        if let Some(state) = &self.buffer {
            state.store(0, Ordering::Release);
        }
    }

    fn update_seek(&mut self, status: &mut PlaybackStatus) -> bool {
        if !self.seeks.busy() {
            return false;
        }
        let now = Instant::now();
        let held_audio = self.seeks.holds_audio();
        self.seeks.expire_pending(now);
        let mut restarted = false;
        match status.phase {
            Phase::Playing | Phase::Paused if status.seekable => {
                let buffer = self.buffer_state();
                let mut stats = MediaStats::default();
                let displayed = (status.video_ready
                    && unsafe { (self.api.libvlc_media_get_stats)(self.media, &mut stats) } != 0)
                    .then_some(stats.displayed_pictures);
                let output = Output {
                    buffering: buffer.is_some_and(|state| state & 1 != 0),
                    buffer_epoch: buffer.map(|state| state >> 1),
                    displayed,
                };
                self.seeks.observe(
                    now,
                    output,
                    status.elapsed_ms,
                    status.phase == Phase::Paused,
                );
                if let Some(seek) = self.seeks.dispatch(now, output) {
                    if self.seeks.holds_audio() {
                        unsafe { (self.api.libvlc_audio_set_mute)(self.player, 1) };
                    }
                    crate::diagnostics::elapsed(
                        "video_seek_dispatch",
                        now.duration_since(seek.requested_at),
                    );
                    unsafe {
                        (self.api.libvlc_media_player_set_time)(self.player, seek.position_ms)
                    };
                }
            }
            Phase::Ended => {
                // A seek at the final timestamp can itself end playback.
                self.seeks.finish_active();
                if self.seeks.has_pending() && status.seekable && self.restart() {
                    status.phase = Phase::Opening;
                    status.buffering = false;
                    restarted = true;
                } else {
                    self.seeks.finish();
                }
            }
            Phase::Failed | Phase::MissingEngine => self.seeks.finish(),
            _ => {}
        }
        status.completed_seek = self.seeks.completed;
        restarted || held_audio != self.seeks.holds_audio()
    }

    fn restart(&mut self) -> bool {
        unsafe { (self.api.libvlc_media_player_stop)(self.player) };
        if self.begin(0, false).is_err() {
            return false;
        }
        self.tracks_lost = true;
        true
    }

    fn control(&mut self, action: Control) -> bool {
        let api = &self.api;
        let player = self.player;
        unsafe {
            match action {
                Control::TogglePause => match (api.libvlc_media_player_get_state)(player) {
                    5 | 6 => return self.restart(),
                    3 | 4 => (api.libvlc_media_player_pause)(player),
                    _ => {}
                },
                Control::NextFrame => {
                    if !self.seeks.busy() {
                        (api.libvlc_media_player_next_frame)(player);
                    }
                }
                Control::AudioTrack(id) => {
                    let changed = (api.libvlc_audio_set_track)(player, id) == 0;
                    if changed {
                        self.audio_track = Some(id);
                    }
                    return changed && id >= 0;
                }
                Control::SubtitleTrack(id) => {
                    if (api.libvlc_video_set_spu)(player, id) == 0 {
                        self.preferences.subtitle_track = id;
                    }
                }
                Control::Audio { volume, muted } => {
                    self.preferences.volume = volume.clamp(0, MAX_VOLUME);
                    self.preferences.muted = muted;
                    return !self.apply_audio();
                }
                Control::Loop(looping) => self.preferences.looping = looping,
                Control::Rate(rate) => {
                    if (api.libvlc_media_player_set_rate)(player, rate) == 0 {
                        self.preferences.rate = rate;
                    }
                }
                Control::Boost(rate) => {
                    self.boost = rate;
                    let _ = (api.libvlc_media_player_set_rate)(player, self.rate());
                }
                Control::Section(section) => self.section = section,
                Control::AddSubtitles(file) => {
                    let Ok(uri) = CString::new(source::file_uri(&file)) else {
                        return false;
                    };
                    if (api.libvlc_media_player_add_slave)(
                        player,
                        SUBTITLE_SLAVE,
                        uri.as_ptr(),
                        true,
                    ) == 0
                    {
                        self.external.push(file);
                        self.preferences.subtitle_track = -2;
                    }
                }
                Control::SubtitleDelay(delay_ms) => {
                    self.subtitle_delay_ms = delay_ms;
                    let _ = (api.libvlc_video_set_spu_delay)(player, delay_ms * 1000);
                }
                Control::Framing(framing) => {
                    self.framing = framing;
                    self.apply_framing();
                }
            }
        }
        false
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            (self.api.libvlc_media_player_stop)(self.player);
            (self.api.libvlc_media_player_release)(self.player);
            if !self.media.is_null() {
                (self.api.libvlc_media_release)(self.media);
            }
            (self.api.libvlc_release)(self.instance);
        }
    }
}

fn selected_track(
    tracks: &[*const MediaTrack],
    kind: c_int,
    selected: c_int,
) -> Option<&MediaTrack> {
    // LibVLC owns the tracks until the list that holds them is released.
    let mut same = tracks
        .iter()
        .filter_map(|&track| unsafe { track.as_ref() })
        .filter(|track| track.kind == kind);
    same.clone()
        .find(|track| track.id == selected)
        .or_else(|| same.next())
}

/// Runs a fresh, headless LibVLC playback and reports startup to the first
/// decoded video frame. The dummy outputs keep the probe away from the user's
/// desktop and audio devices.
pub fn benchmark_video(path: &Path) -> Result<(), String> {
    let path = path
        .to_str()
        .ok_or_else(|| "La ruta del vídeo no se puede convertir a UTF-8.".to_owned())?;
    let started = Instant::now();
    let mut player = Player::open(
        None,
        HWND::default(),
        path,
        Preferences::default(),
        Start::default(),
        true,
    )
    .map_err(|phase| format!("LibVLC no pudo abrir el vídeo: {phase:?}."))?;
    let playback_started = player.playback_started.unwrap_or_else(Instant::now);
    let mut video_output_ready_ms = None;
    loop {
        let status = player.status();
        if status.video_ready && video_output_ready_ms.is_none() {
            video_output_ready_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
        }
        if player
            .decoded_video_frames()
            .is_some_and(|frames| frames > 0)
        {
            let output_ready = video_output_ready_ms
                .map(|milliseconds: f64| format!("{milliseconds:.3}"))
                .unwrap_or_else(|| "null".to_owned());
            let completed_at = Instant::now();
            let memory = crate::diagnostics::process_memory_snapshot()?;
            println!(
                "{{\"startup_to_first_decoded_frame_ms\":{:.3},\"play_to_first_decoded_frame_ms\":{:.3},\"video_output_ready_ms\":{output_ready},\"private_bytes\":{},\"peak_private_bytes\":{},\"peak_working_set_bytes\":{}}}",
                completed_at.duration_since(started).as_secs_f64() * 1000.0,
                completed_at.duration_since(playback_started).as_secs_f64() * 1000.0,
                memory.private_bytes,
                memory.peak_private_bytes,
                memory.peak_working_set_bytes,
            );
            // This probe is a one-shot subprocess. Releasing LibVLC's dummy
            // output while its native worker is draining can fault on Windows;
            // the operating system reclaims these process-local handles at exit.
            std::mem::forget(player);
            return Ok(());
        }
        if matches!(status.phase, Phase::Failed | Phase::Ended) {
            return Err(format!(
                "El vídeo terminó antes de decodificar un fotograma ({:?}).",
                status.phase
            ));
        }
        if started.elapsed() >= Duration::from_secs(15) {
            return Err("La prueba no obtuvo un fotograma en 15 segundos.".into());
        }
        thread::sleep(Duration::from_millis(8));
    }
}

pub fn report_failure(operation: &str, code: i32) {
    if crate::diagnostics::enabled() {
        eprintln!("KGen View playback: {operation} failed ({code})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_resting_video_is_polled_slowly() {
        let status = |phase| Some(PlaybackStatus::new(phase));
        let (soon, later) = (Duration::from_millis(80), REST_AFTER);
        for phase in [Phase::Paused, Phase::Ended] {
            assert_eq!(
                refresh_interval(false, false, status(phase), later),
                REST_REFRESH_INTERVAL
            );
            assert_eq!(
                refresh_interval(false, false, status(phase), soon),
                REFRESH_INTERVAL
            );
            assert_eq!(
                refresh_interval(true, true, status(phase), later),
                OPEN_REFRESH_INTERVAL
            );
        }
        for phase in [Phase::Opening, Phase::Playing] {
            assert_eq!(
                refresh_interval(false, false, status(phase), later),
                REFRESH_INTERVAL
            );
        }
        assert_eq!(refresh_interval(false, true, None, later), REFRESH_INTERVAL);
    }

    #[test]
    fn display_size_accounts_for_sample_aspect_and_rotation() {
        let mut track = VideoTrack {
            width: 720,
            height: 576,
            sample_aspect_num: 16,
            sample_aspect_den: 15,
            frame_rate_num: 0,
            frame_rate_den: 0,
            orientation: 0,
        };
        assert_eq!(track.display_dimensions(), Some((768, 576)));
        track.orientation = 6;
        assert_eq!(track.display_dimensions(), Some((576, 768)));
    }
}

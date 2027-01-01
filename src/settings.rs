use std::os::windows::ffi::OsStrExt;

use windows::{
    Win32::{
        Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS},
        System::Registry::{
            HKEY_CURRENT_USER, REG_DWORD, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
            RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
        },
    },
    core::PCWSTR,
};

use crate::{
    catalog::{SortKey, SortOrder},
    i18n::Language,
    platform::{playback::SubtitleStyle, wallpaper::WallpaperMode},
    ui::color_text::ColorFormat,
};

const KEY: &str = "Software\\KGenView";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const CAPTURE_STARTUP: &str = "KGenViewCapture";
const CAPTURE_STARTUP_ARGUMENT: &str = "--capture-background";
const VIEWER_STARTUP: &str = "KGenView";
const DEFAULT_IMAGE_API_URL: &str = "https://work.karmancos.space/api/v1/kgen/catalogs/";
pub const VIEWER_STARTUP_ARGUMENT: &str = "--startup-viewer";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

/// What happens with the zoom and position when another image opens.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ViewMemory {
    #[default]
    None,
    /// Each image opens as it was left, also in the next session.
    Image,
    /// The next image keeps the zoom and position of the previous one.
    Session,
}

impl ViewMemory {
    pub const ALL: [Self; 3] = [Self::None, Self::Image, Self::Session];
}

/// How the PDF reader was left. The numbers belong to the reader.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PdfPreferences {
    pub zoom: u32,
    pub facing: bool,
    pub cover: bool,
    /// Color of the marker.
    pub marker: u32,
    /// What the marker does: highlight, underline, strike or color the letters.
    pub mark_style: u32,
    pub colors: u32,
    pub side: u32,
    pub side_width: u32,
}

/// Where the window was left. The area is the one without maximizing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WindowPlace {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

impl WindowPlace {
    /// One value, so that two windows that close together never mix theirs.
    fn to_text(self) -> String {
        format!(
            "{},{},{},{},{}",
            self.left,
            self.top,
            self.width,
            self.height,
            u8::from(self.maximized)
        )
    }

    fn parse(text: &str) -> Option<Self> {
        let numbers: Vec<i32> = text
            .split(',')
            .map(|number| number.parse().ok())
            .collect::<Option<_>>()?;
        let [left, top, width, height, maximized] = numbers[..] else {
            return None;
        };
        let place = -100_000..=100_000;
        let size = 100..=100_000;
        (place.contains(&left)
            && place.contains(&top)
            && size.contains(&width)
            && size.contains(&height))
        .then_some(Self {
            left,
            top,
            width,
            height,
            maximized: maximized != 0,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub language: Language,
    pub theme: ThemeMode,
    pub beta_icons: bool,
    pub filmstrip: bool,
    pub always_on_top: bool,
    pub slideshow_ms: u32,
    pub auto_advance_ms: u32,
    pub confirm_delete: bool,
    pub image_api_url: String,
    pub image_api_key: String,
    pub video_volume: i32,
    pub video_muted: bool,
    pub video_sounds: bool,
    pub video_looping: bool,
    pub video_auto_next: bool,
    pub video_rate_percent: u32,
    pub video_subtitle_track: i32,
    /// Continue each video where it was left.
    pub video_resume: bool,
    pub video_subtitle_style: SubtitleStyle,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptureHotkey {
    pub key: u32,
    /// RegisterHotKey modifier bits: Alt=1, Control=2, Shift=4, Windows=8.
    pub modifiers: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptureSettings {
    /// The resident process, which serves both shortcuts.
    pub enabled: bool,
    pub screenshots: bool,
    pub recordings: bool,
    pub start_with_windows: bool,
    pub hotkey: CaptureHotkey,
    pub frozen: bool,
}

impl CaptureSettings {
    const SCREENSHOTS: &str = "CaptureScreenshots";
    const RECORDINGS: &str = "CaptureRecordings";

    pub fn load() -> Self {
        let defaults = CaptureHotkey::default();
        let key = read_dword("CaptureHotkeyKey");
        let modifiers = read_dword("CaptureHotkeyModifiers");
        let enabled = read_dword("CaptureEnabled").is_some_and(|value| value != 0);
        Self {
            enabled,
            screenshots: read_dword(Self::SCREENSHOTS) != Some(0),
            recordings: read_dword(Self::RECORDINGS) != Some(0),
            start_with_windows: starts_capture(enabled, read_dword("CaptureStartup")),
            hotkey: CaptureHotkey {
                key: key
                    .filter(|value| (1..=0xff).contains(value))
                    .unwrap_or(defaults.key),
                modifiers: modifiers.unwrap_or(defaults.modifiers) & 0x0f,
            },
            frozen: Self::freeze_captures(),
        }
    }

    // Capture preferences are shared with the resident process and other viewer
    // windows. Only explicit capture commands write these values.
    // Turning them off keeps the choice of starting with Windows for the next time.
    pub fn set_enabled(enabled: bool) {
        write_dword("CaptureEnabled", u32::from(enabled));
        if enabled {
            Self::set_shortcuts(true, true);
        }
        let starts = starts_capture(enabled, read_dword("CaptureStartup"));
        let _ = set_startup_entry(CAPTURE_STARTUP, starts, CAPTURE_STARTUP_ARGUMENT);
    }

    /// Writes the entry of Windows again when it is missing or opens another
    /// copy. Only the installed program may call it.
    pub fn repair_startup() -> Result<(), String> {
        if !Self::load().start_with_windows {
            return Ok(());
        }
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let expected = startup_command(executable.as_os_str(), CAPTURE_STARTUP_ARGUMENT)?;
        let current = read_string_at(RUN_KEY, CAPTURE_STARTUP);
        if current.is_some_and(|current| wide(&current) == expected) {
            return Ok(());
        }
        set_startup_entry(CAPTURE_STARTUP, true, CAPTURE_STARTUP_ARGUMENT)
    }

    fn set_shortcuts(screenshots: bool, recordings: bool) {
        write_dword(Self::SCREENSHOTS, u32::from(screenshots));
        write_dword(Self::RECORDINGS, u32::from(recordings));
    }

    /// The choice of the first installation. What is active also starts with
    /// Windows, so that its shortcut always answers.
    pub fn choose(screenshots: bool, recordings: bool) -> Result<(), String> {
        let enabled = screenshots || recordings;
        Self::set_enabled(enabled);
        if enabled {
            Self::set_shortcuts(screenshots, recordings);
            write_dword("CaptureStartup", 1);
            set_startup_entry(CAPTURE_STARTUP, true, CAPTURE_STARTUP_ARGUMENT)?;
        }
        Ok(())
    }

    pub fn set_start_with_windows(enabled: bool) {
        write_dword("CaptureStartup", u32::from(enabled));
        let _ = set_startup_entry(CAPTURE_STARTUP, enabled, CAPTURE_STARTUP_ARGUMENT);
    }

    /// Choosing a shortcut also turns it on.
    pub fn set_hotkey(hotkey: CaptureHotkey) {
        write_dword(Self::SCREENSHOTS, 1);
        write_dword("CaptureHotkeyKey", hotkey.key);
        write_dword("CaptureHotkeyModifiers", hotkey.modifiers);
    }

    pub fn freeze_captures() -> bool {
        read_dword("CaptureFreeze").is_some_and(|value| value != 0)
    }

    pub fn set_freeze_captures(frozen: bool) {
        write_dword("CaptureFreeze", u32::from(frozen));
    }

    pub fn toggle_freeze_captures() -> bool {
        let frozen = next_capture_freeze_state(Self::freeze_captures());
        Self::set_freeze_captures(frozen);
        frozen
    }
}

/// Screen recorder preferences. Like the capture ones, they are written at once
/// and shared by the viewer and the resident process.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecordingSettings {
    pub quality: usize,
    pub resolution: usize,
    pub fps: u32,
    pub hevc: bool,
    /// A short silent GIF instead of a video.
    pub gif: bool,
    pub cursor: bool,
    pub microphone: bool,
    pub system_audio: bool,
}

impl RecordingSettings {
    pub const FRAME_RATES: [u32; 3] = [30, 60, 120];
    /// Longest short side of the video. Zero keeps the original size.
    pub const HEIGHTS: [u32; 4] = [0, 1440, 1080, 720];
    /// H.264 bits per 1000 pixels: compact, balanced, high and maximum.
    const DENSITY: [u64; 4] = [45, 80, 130, 240];
    /// GIF files grow fast, so clips are small, slow and short.
    pub const GIF_FPS: u32 = 15;
    pub const GIF_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);
    const GIF_SIDE: u32 = 960;
    const MICROPHONE: &str = "RecordingMicrophone";
    const SYSTEM_AUDIO: &str = "RecordingSystemAudio";

    pub fn load() -> Self {
        let index = |name, length: usize, default| {
            read_dword(name)
                .map(|value| value as usize)
                .filter(|value| *value < length)
                .unwrap_or(default)
        };
        let enabled = |name, default| read_dword(name).map_or(default, |value| value != 0);
        Self {
            quality: index("RecordingQuality", Self::DENSITY.len(), 1),
            resolution: index("RecordingResolution", Self::HEIGHTS.len(), 0),
            fps: read_dword("RecordingFps")
                .filter(|value| Self::FRAME_RATES.contains(value))
                .unwrap_or(60),
            hevc: enabled("RecordingHevc", false),
            gif: enabled("RecordingGif", false),
            cursor: enabled("RecordingCursor", true),
            microphone: enabled(Self::MICROPHONE, true),
            system_audio: enabled(Self::SYSTEM_AUDIO, true),
        }
    }

    pub fn save(&self) {
        write_dword("RecordingQuality", self.quality as u32);
        write_dword("RecordingResolution", self.resolution as u32);
        write_dword("RecordingFps", self.fps);
        write_dword("RecordingHevc", u32::from(self.hevc));
        write_dword("RecordingGif", u32::from(self.gif));
        write_dword("RecordingCursor", u32::from(self.cursor));
        Self::set_microphone(self.microphone);
        Self::set_system_audio(self.system_audio);
    }

    pub fn set_microphone(enabled: bool) {
        write_dword(Self::MICROPHONE, u32::from(enabled));
    }

    pub fn set_system_audio(enabled: bool) {
        write_dword(Self::SYSTEM_AUDIO, u32::from(enabled));
    }

    /// Settings that a processor can encode next to a game. Only used when the
    /// PC has no hardware encoder: the image keeps its sharpness, but the video
    /// has at most 30 frames per second and a short side of 1080 pixels.
    pub fn for_software_encoder(mut self) -> Self {
        const SOFTWARE_FPS: u32 = 30;
        const SOFTWARE_HEIGHT: usize = 2;
        self.fps = self.fps.min(SOFTWARE_FPS);
        // Higher indices of `HEIGHTS` are smaller videos.
        self.resolution = self.resolution.max(SOFTWARE_HEIGHT);
        self
    }

    pub fn extension(&self) -> &'static str {
        if self.gif { "gif" } else { "mp4" }
    }

    /// Size of a GIF, also within the chosen resolution.
    pub fn gif_size(&self, area: (u32, u32)) -> (u32, u32) {
        let (width, height) = self.output_size(area);
        let scale = (f64::from(Self::GIF_SIDE) / f64::from(width.max(height))).min(1.0);
        let side = |value: u32| ((f64::from(value) * scale / 2.0).round() as u32 * 2).max(2);
        (side(width), side(height))
    }

    /// Size of the video. Never enlarges and respects the limits of the encoders.
    pub fn output_size(&self, (width, height): (u32, u32)) -> (u32, u32) {
        let (long, short) = (width.max(height).max(1), width.min(height).max(1));
        let (max_long, max_short) = if self.hevc {
            (8192, 4320)
        } else {
            (4096, 2304)
        };
        let mut scale = (f64::from(max_long) / f64::from(long))
            .min(f64::from(max_short) / f64::from(short))
            .min(1.0);
        let limit = Self::HEIGHTS[self.resolution.min(Self::HEIGHTS.len() - 1)];
        if limit != 0 {
            scale = scale.min(f64::from(limit) / f64::from(short));
        }
        let even = |value: u32| ((f64::from(value) * scale / 2.0).round() as u32 * 2).max(2);
        (even(width), even(height))
    }

    /// Average bits per second. Static screens use far less than this.
    pub fn bitrate(&self, width: u32, height: u32) -> u32 {
        Self::encoder_bitrate(self.quality, self.fps, self.hevc, width, height)
    }

    pub(crate) fn encoder_bitrate(
        quality: usize,
        fps: u32,
        hevc: bool,
        width: u32,
        height: u32,
    ) -> u32 {
        // Consecutive frames differ less above 60 fps.
        let rate = u64::from(fps.min(60) + fps.saturating_sub(60) / 2);
        // At 30 fps each picture carries more motion. Give it 50% more
        // bits than a picture at 60 fps, except in compact mode.
        let rate = if quality > 0 && fps == 30 { 45 } else { rate };
        let pixels = u64::from(width) * u64::from(height) * rate;
        let mut bits = pixels * Self::DENSITY[quality.min(Self::DENSITY.len() - 1)] / 1000;
        if hevc {
            bits = bits * 13 / 20;
        }
        bits.clamp(1_500_000, 120_000_000) as u32
    }
}

fn next_capture_freeze_state(current: bool) -> bool {
    !current
}

impl Default for CaptureHotkey {
    fn default() -> Self {
        Self {
            key: 0x53,       // VK_S
            modifiers: 0x0c, // Shift + Windows
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::detect(),
            theme: ThemeMode::System,
            beta_icons: false,
            filmstrip: false,
            always_on_top: false,
            slideshow_ms: 3000,
            auto_advance_ms: 1000,
            confirm_delete: true,
            image_api_url: DEFAULT_IMAGE_API_URL.to_owned(),
            image_api_key: String::new(),
            video_volume: 100,
            video_muted: false,
            video_sounds: false,
            video_looping: false,
            video_auto_next: false,
            video_rate_percent: 100,
            video_subtitle_track: -2,
            video_resume: true,
            video_subtitle_style: SubtitleStyle::default(),
        }
    }
}

impl Settings {
    /// Exports leave out camera data and location unless the user keeps them.
    pub fn pdf_preferences() -> PdfPreferences {
        let number = |name| read_dword(name).unwrap_or(0);
        PdfPreferences {
            zoom: number("PdfZoom"),
            facing: number("PdfFacing") != 0,
            cover: number("PdfCover") != 0,
            colors: number("PdfColors"),
            marker: number("PdfMarker"),
            mark_style: number("PdfMarkStyle"),
            side: number("PdfSide"),
            side_width: read_dword("PdfSideWidth").unwrap_or(236),
        }
    }

    pub fn set_pdf_preferences(value: PdfPreferences) {
        // Most changes of the view do not touch any preference.
        if value == Self::pdf_preferences() {
            return;
        }
        write_dword("PdfZoom", value.zoom);
        write_dword("PdfFacing", u32::from(value.facing));
        write_dword("PdfCover", u32::from(value.cover));
        write_dword("PdfColors", value.colors);
        write_dword("PdfMarker", value.marker);
        write_dword("PdfMarkStyle", value.mark_style);
        write_dword("PdfSide", value.side);
        write_dword("PdfSideWidth", value.side_width);
    }

    /// The window takes the size of each file. Otherwise it keeps its own, also
    /// for the next session. Every open window follows the change.
    pub fn fits_window() -> bool {
        read_dword("AutoResize") != Some(0)
    }

    pub fn set_fits_window(enabled: bool) {
        write_dword("AutoResize", u32::from(enabled));
    }

    pub fn window_place() -> Option<WindowPlace> {
        WindowPlace::parse(&read_string("WindowPlace")?)
    }

    pub fn set_window_place(place: WindowPlace) {
        write_string("WindowPlace", &place.to_text());
    }

    pub fn strip_metadata() -> bool {
        read_dword("StripMetadata") != Some(0)
    }

    pub fn set_strip_metadata(enabled: bool) {
        write_dword("StripMetadata", u32::from(enabled));
    }

    /// The low byte is the key and the next bit the direction.
    pub fn sort_order() -> SortOrder {
        let value = read_dword("SortOrder").unwrap_or(0);
        SortOrder {
            key: SortKey::ALL
                .get((value & 0xff) as usize)
                .copied()
                .unwrap_or_default(),
            descending: value & 0x100 != 0,
            seed: 0,
        }
    }

    pub fn set_sort_order(key: SortKey, descending: bool) {
        write_dword("SortOrder", key as u32 | u32::from(descending) << 8);
    }

    pub fn slideshow_fade() -> bool {
        read_dword("SlideshowFade") != Some(0)
    }

    pub fn set_slideshow_fade(enabled: bool) {
        write_dword("SlideshowFade", u32::from(enabled));
    }

    pub fn slideshow_random() -> bool {
        read_dword("SlideshowRandom") == Some(1)
    }

    pub fn set_slideshow_random(enabled: bool) {
        write_dword("SlideshowRandom", u32::from(enabled));
    }

    pub fn slideshow_subfolders() -> bool {
        read_dword("SlideshowSubfolders") == Some(1)
    }

    pub fn set_slideshow_subfolders(enabled: bool) {
        write_dword("SlideshowSubfolders", u32::from(enabled));
    }

    pub fn comic_spread() -> bool {
        read_dword("ComicSpread") == Some(1)
    }

    pub fn set_comic_spread(enabled: bool) {
        write_dword("ComicSpread", u32::from(enabled));
    }

    pub fn comic_right_to_left() -> bool {
        read_dword("ComicRightToLeft") == Some(1)
    }

    pub fn set_comic_right_to_left(enabled: bool) {
        write_dword("ComicRightToLeft", u32::from(enabled));
    }

    pub fn color_format() -> ColorFormat {
        read_dword("ColorFormat")
            .and_then(|value| ColorFormat::ALL.get(value as usize).copied())
            .unwrap_or_default()
    }

    pub fn set_color_format(format: ColorFormat) {
        write_dword("ColorFormat", format as u32);
    }

    pub fn view_memory() -> ViewMemory {
        read_dword("ViewMemory")
            .and_then(|value| ViewMemory::ALL.get(value as usize).copied())
            .unwrap_or_default()
    }

    pub fn set_view_memory(memory: ViewMemory) {
        write_dword("ViewMemory", memory as u32);
    }

    pub fn wallpaper_mode() -> WallpaperMode {
        read_dword("WallpaperMode")
            .and_then(|value| WallpaperMode::ALL.get(value as usize).copied())
            .unwrap_or_default()
    }

    pub fn set_wallpaper_mode(mode: WallpaperMode) {
        write_dword("WallpaperMode", mode as u32);
    }

    pub fn music_only() -> bool {
        read_dword("MusicOnly") != Some(0)
    }

    pub fn set_music_only(enabled: bool) {
        write_dword("MusicOnly", u32::from(enabled));
    }

    pub fn music_corner() -> bool {
        read_dword("MusicCorner") == Some(1)
    }

    pub fn set_music_corner(enabled: bool) {
        write_dword("MusicCorner", u32::from(enabled));
    }

    pub fn music_overlay() -> bool {
        read_dword("MusicOverlay") == Some(1)
    }

    pub fn set_music_overlay(enabled: bool) {
        write_dword("MusicOverlay", u32::from(enabled));
    }

    pub fn viewer_starts_with_windows() -> bool {
        read_string_at(RUN_KEY, VIEWER_STARTUP).is_some_and(|value| !value.is_empty())
    }

    pub fn set_viewer_startup(enabled: bool) -> Result<(), String> {
        set_startup_entry(VIEWER_STARTUP, enabled, VIEWER_STARTUP_ARGUMENT)
    }

    /// The build that ran last, to know what an update changed.
    pub fn last_build() -> Option<String> {
        read_string("LastBuild")
    }

    pub fn set_last_build(build: &str) {
        write_string("LastBuild", build);
    }

    /// Every viewer saves its settings when it closes.
    pub fn used_before() -> bool {
        read_dword("Language").is_some()
    }

    pub fn saved_language() -> Language {
        match read_dword("Language") {
            Some(1) => Language::English,
            Some(0) => Language::Spanish,
            _ => Language::detect(),
        }
    }

    fn saved_theme() -> ThemeMode {
        match read_dword("Theme") {
            Some(1) => ThemeMode::Light,
            Some(2) => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }

    /// The theme in use, for windows that have no settings of their own.
    pub fn saved_dark() -> bool {
        Self {
            theme: Self::saved_theme(),
            ..Self::default()
        }
        .is_dark()
    }

    pub fn load() -> Self {
        delete_value("ImgBbApiKey");
        let video_rate_percent = read_dword("VideoRatePercent")
            .filter(|value| matches!(*value, 50 | 75 | 100 | 125 | 150 | 200))
            .unwrap_or(100);
        let image_api_url = read_string("ImageApiUrl")
            .filter(|value| value.len() <= 4096)
            .unwrap_or_else(|| DEFAULT_IMAGE_API_URL.to_owned());
        let image_api_key = read_string("ImageApiKey")
            .filter(|value| {
                value.len() <= 256 && value.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
            })
            .unwrap_or_default();
        Self {
            language: Self::saved_language(),
            theme: Self::saved_theme(),
            beta_icons: read_dword("BetaIcons").is_some_and(|v| v != 0),
            filmstrip: read_dword("Filmstrip").is_some_and(|v| v != 0),
            always_on_top: read_dword("AlwaysOnTop").map(|v| v != 0).unwrap_or(false),
            slideshow_ms: read_dword("SlideshowMs").unwrap_or(3000).clamp(500, 60_000),
            auto_advance_ms: read_dword("AutoAdvanceMs")
                .unwrap_or(1000)
                .clamp(100, 60_000),
            confirm_delete: read_dword("ConfirmDelete").map(|v| v != 0).unwrap_or(true),
            image_api_url,
            image_api_key,
            video_volume: read_dword("VideoVolume").unwrap_or(100).min(200) as i32,
            video_muted: read_dword("VideoMuted").is_some_and(|value| value != 0),
            video_sounds: read_dword("VideoSounds").is_some_and(|value| value != 0),
            video_auto_next: read_dword("VideoAutoNext").is_some_and(|v| v != 0),
            video_looping: read_dword("VideoLooping").is_some_and(|value| value != 0),
            video_rate_percent,
            video_resume: read_dword("VideoResume") != Some(0),
            video_subtitle_style: read_subtitle_style(),
            video_subtitle_track: read_dword("VideoSubtitleTrack")
                .map(|value| value as i32)
                .filter(|value| *value >= -2)
                .unwrap_or(-2),
        }
    }

    pub fn save(&self) {
        write_dword(
            "Language",
            if self.language == Language::English {
                1
            } else {
                0
            },
        );
        write_dword(
            "Theme",
            match self.theme {
                ThemeMode::System => 0,
                ThemeMode::Light => 1,
                ThemeMode::Dark => 2,
            },
        );
        write_dword("BetaIcons", self.beta_icons as u32);
        write_dword("Filmstrip", self.filmstrip as u32);
        write_dword("AlwaysOnTop", self.always_on_top as u32);
        write_dword("SlideshowMs", self.slideshow_ms);
        write_dword("AutoAdvanceMs", self.auto_advance_ms);
        write_dword("ConfirmDelete", self.confirm_delete as u32);
        write_string("ImageApiUrl", &self.image_api_url);
        write_string("ImageApiKey", &self.image_api_key);
        self.save_video_preferences();
    }

    pub fn save_video_preferences(&self) {
        write_dword("VideoVolume", self.video_volume.clamp(0, 200) as u32);
        write_dword("VideoMuted", self.video_muted as u32);
        write_dword("VideoSounds", self.video_sounds as u32);
        write_dword("VideoAutoNext", self.video_auto_next as u32);
        write_dword("VideoLooping", self.video_looping as u32);
        write_dword("VideoRatePercent", self.video_rate_percent);
        write_dword("VideoSubtitleTrack", self.video_subtitle_track as u32);
        write_dword("VideoResume", self.video_resume as u32);
        let style = self.video_subtitle_style;
        write_dword("VideoSubtitleSize", style.size_percent);
        write_dword("VideoSubtitleColor", style.color);
        write_dword("VideoSubtitleBackground", style.background);
        write_dword("VideoSubtitleRaise", style.raise);
    }

    pub fn is_dark(&self) -> bool {
        match self.theme {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => system_uses_dark_mode(),
        }
    }

    pub fn cycle_theme(&mut self) {
        self.theme = match self.theme {
            ThemeMode::System => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::System,
        };
        self.save();
    }
}

fn read_subtitle_style() -> SubtitleStyle {
    let default = SubtitleStyle::default();
    SubtitleStyle {
        size_percent: read_dword("VideoSubtitleSize").unwrap_or(default.size_percent),
        color: read_dword("VideoSubtitleColor").unwrap_or(default.color),
        background: read_dword("VideoSubtitleBackground").unwrap_or(default.background),
        raise: read_dword("VideoSubtitleRaise").unwrap_or(default.raise),
    }
    .checked()
}

/// What is active starts with Windows unless the user said otherwise.
fn starts_capture(enabled: bool, saved: Option<u32>) -> bool {
    enabled && saved != Some(0)
}

fn set_startup_entry(value_name: &str, enabled: bool, argument: &str) -> Result<(), String> {
    let key = wide(RUN_KEY);
    let name = wide(value_name);
    let result = if enabled {
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        let command = startup_command(executable.as_os_str(), argument)?;
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(command.as_ptr().cast()),
                (command.len() * 2) as u32,
            )
        }
    } else {
        unsafe {
            RegDeleteKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
            )
        }
    };
    if result == ERROR_SUCCESS || (!enabled && result == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(windows::core::Error::from_hresult(result.to_hresult()).to_string())
    }
}

fn startup_command(executable: &std::ffi::OsStr, argument: &str) -> Result<Vec<u16>, String> {
    let mut command = vec![b'"' as u16];
    command.extend(executable.encode_wide());
    command.extend("\" ".encode_utf16());
    command.extend(argument.encode_utf16());
    if command.len() > 260 {
        return Err("La ruta supera el límite de inicio automático de Windows.".into());
    }
    command.push(0);
    Ok(command)
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(Some(0)).collect()
}

fn read_dword(name: &str) -> Option<u32> {
    read_dword_at(KEY, name)
}

fn read_dword_at(key: &str, name: &str) -> Option<u32> {
    let key = wide(key);
    let name = wide(name);
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (result == ERROR_SUCCESS).then_some(value)
}

fn write_dword(name: &str, value: u32) {
    let key = wide(KEY);
    let name = wide(name);
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_DWORD.0,
            Some((&value as *const u32).cast()),
            std::mem::size_of::<u32>() as u32,
        );
    }
}

fn delete_value(name: &str) {
    let key = wide(KEY);
    let name = wide(name);
    unsafe {
        let _ = RegDeleteKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
        );
    }
}

pub(crate) fn read_string(name: &str) -> Option<String> {
    read_string_at(KEY, name)
}

fn read_string_at(key: &str, name: &str) -> Option<String> {
    let key = wide(key);
    let name = wide(name);
    let mut size = 0u32;
    let first = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if first != ERROR_SUCCESS || size < 2 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(2)];
    let second = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if second != ERROR_SUCCESS {
        return None;
    }
    let end = buffer
        .iter()
        .position(|value| *value == 0)
        .unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

pub(crate) fn write_string(name: &str, value: &str) {
    let key = wide(KEY);
    let name = wide(name);
    let value = wide(value);
    unsafe {
        let _ = RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            (value.len() * 2) as u32,
        );
    }
}

fn system_uses_dark_mode() -> bool {
    read_dword_at(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
        "AppsUseLightTheme",
    )
    .map(|value| value == 0)
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn window_place_survives_the_registry_and_rejects_nonsense() {
        let place = WindowPlace {
            left: -1920,
            top: 40,
            width: 1280,
            height: 720,
            maximized: true,
        };
        assert_eq!(WindowPlace::parse(&place.to_text()), Some(place));
        for text in [
            "",
            "1,2,3,4",
            "0,0,0,0,0",
            "0,0,x,600,0",
            "0,0,800,2000000,0",
        ] {
            assert_eq!(WindowPlace::parse(text), None);
        }
    }

    #[test]
    fn active_captures_start_with_windows_unless_the_user_refused() {
        assert!(starts_capture(true, None));
        assert!(starts_capture(true, Some(1)));
        assert!(!starts_capture(true, Some(0)));
        assert!(!starts_capture(false, Some(1)));
    }

    #[test]
    fn freeze_preference_switches_between_live_and_frozen() {
        assert!(next_capture_freeze_state(false));
        assert!(!next_capture_freeze_state(true));
    }

    #[test]
    fn recording_size_and_bitrate_follow_the_selected_quality() {
        let mut settings = RecordingSettings {
            quality: 1,
            resolution: 0,
            fps: 60,
            hevc: false,
            gif: false,
            cursor: true,
            microphone: true,
            system_audio: true,
        };
        assert_eq!(settings.output_size((1920, 1080)), (1920, 1080));
        assert_eq!(settings.output_size((5120, 1440)), (4096, 1152));
        assert_eq!(settings.bitrate(1920, 1080), 9_953_280);
        settings.resolution = 3;
        assert_eq!(settings.output_size((1920, 1080)), (1280, 720));
        assert_eq!(settings.output_size((1080, 1920)), (720, 1280));
        assert_eq!(settings.output_size((640, 360)), (640, 360));
        assert_eq!(settings.gif_size((640, 360)), (640, 360));
        assert_eq!(settings.gif_size((1080, 1920)), (540, 960));
        settings.hevc = true;
        settings.resolution = 0;
        assert_eq!(settings.output_size((5120, 1440)), (5120, 1440));
        assert!(settings.bitrate(1920, 1080) < 9_953_280);
        settings.quality = 3;
        assert_eq!(settings.bitrate(8192, 4320), 120_000_000);
    }

    #[test]
    fn slower_video_preserves_detail_and_h264_gets_its_own_budget() {
        let bits =
            |quality, hevc| RecordingSettings::encoder_bitrate(quality, 30, hevc, 1920, 1080);
        assert_eq!(bits(0, false), 2_799_360);
        assert_eq!(bits(1, false), 7_464_960);
        assert_eq!(bits(1, true), 4_852_224);
    }

    #[test]
    fn software_encoding_caps_rate_and_size_but_keeps_smaller_choices() {
        let settings = RecordingSettings {
            quality: 2,
            resolution: 0,
            fps: 120,
            hevc: false,
            gif: false,
            cursor: true,
            microphone: true,
            system_audio: true,
        };
        let light = settings.for_software_encoder();
        assert_eq!((light.fps, light.quality), (30, 2));
        assert_eq!(light.output_size((2560, 1440)), (1920, 1080));
        assert_eq!(light.output_size((1366, 768)), (1366, 768));
        let small = RecordingSettings {
            resolution: 3,
            fps: 30,
            ..settings
        }
        .for_software_encoder();
        assert_eq!((small.resolution, small.fps), (3, 30));
    }

    #[test]
    fn viewer_startup_quotes_the_executable_and_keeps_its_own_argument() {
        let path = OsStr::new("C:\\Usuarios\\Ángela\\KGen View\\KGenView.exe");
        let command = startup_command(path, VIEWER_STARTUP_ARGUMENT).unwrap();
        assert_eq!(command.last(), Some(&0));
        assert_eq!(
            String::from_utf16(&command[..command.len() - 1]).unwrap(),
            format!("\"{}\" --startup-viewer", path.to_string_lossy()),
        );
        assert!(startup_command(OsStr::new(&"a".repeat(270)), VIEWER_STARTUP_ARGUMENT).is_err());
    }
}

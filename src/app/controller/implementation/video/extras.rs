//! Places in the video, picture, subtitles, links and list.
use super::super::super::history::Item;
use super::*;
use crate::platform::{
    media_keys::{MediaKey, MediaKeys, NowPlaying},
    playback::{Aspect, Framing, Look, SubtitleStyle, checked_link, link, link_name},
};

pub(in super::super) const TIMER_VIDEO_LOOK: usize = 1743;
/// Several quick changes of the subtitles start the engine only once.
const LOOK_DELAY_MS: u32 = 220;
const HINT_TIME: Duration = Duration::from_millis(1800);
const LONG_HINT_TIME: Duration = Duration::from_millis(4500);
const HOLD_TIME: Duration = Duration::from_millis(350);
const PLACE_INTERVAL: Duration = Duration::from_secs(20);
const MIN_SECTION_MS: i64 = 500;
/// The engine must not reach the end, where the video stops.
const SECTION_TAIL_MS: i64 = 250;
pub(super) const SUBTITLE_DELAY_STEP_MS: i64 = 100;
const MAX_SUBTITLE_DELAY_MS: i64 = 600_000;
const SUBTITLE_EXTENSIONS: [&str; 5] = ["srt", "ass", "ssa", "vtt", "sub"];

/// The left button on the picture. Holding it plays faster.
pub(super) struct CanvasPress {
    point: POINT,
    at: Instant,
    boosting: bool,
}

impl CanvasPress {
    pub(super) fn boosting(&self) -> bool {
        self.boosting
    }
}

pub(super) fn is_subtitle(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        SUBTITLE_EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// Where a video continues. The start and the credits do not count.
fn place_to_keep(elapsed_ms: i64, duration_ms: i64) -> Option<i64> {
    let ending = (duration_ms / 25).clamp(5_000, 120_000);
    (duration_ms >= 60_000 && elapsed_ms >= 10_000 && elapsed_ms < duration_ms - ending)
        .then_some(elapsed_ms)
}

/// The next state of the part that repeats: start, end and off.
fn next_section(
    (start, end): (Option<i64>, Option<i64>),
    position: i64,
    duration: i64,
) -> (Option<i64>, Option<i64>) {
    let last = (duration - SECTION_TAIL_MS).max(0);
    let position = position.clamp(0, last);
    match (start, end) {
        (Some(_), Some(_)) => (None, None),
        (Some(start), None) if position >= start + MIN_SECTION_MS => (Some(start), Some(position)),
        _ => (Some(position.min((last - MIN_SECTION_MS).max(0))), None),
    }
}

pub(super) fn aspect_label(aspect: Aspect, language: Language) -> &'static str {
    match aspect {
        Aspect::Original => "Original",
        Aspect::Fill => language.pick("Rellenar", "Fill"),
        Aspect::Wide => "16:9",
        Aspect::Classic => "4:3",
        Aspect::Cinema => "21:9",
    }
}

pub(super) fn delay_label(delay_ms: i64, language: Language) -> String {
    let value = format!("{:+.1} s", delay_ms as f64 / 1000.0);
    let value = if delay_ms == 0 { "0.0 s".into() } else { value };
    if language == Language::Spanish {
        value.replace('.', ",")
    } else {
        value
    }
}

impl VideoView {
    /// The speed at this moment, also while a button is held.
    pub(super) fn rate(&self) -> f32 {
        if self.press.as_ref().is_some_and(|press| press.boosting) {
            boosted(self.preferences.rate)
        } else {
            self.preferences.rate
        }
    }

    pub(super) fn hint_at(&self, now: Instant) -> Option<&str> {
        self.hint
            .as_ref()
            .filter(|(_, until)| now < *until)
            .map(|(text, _)| text.as_str())
    }

    /// Duration of a frame. Videos that do not say it use the most common one.
    fn frame_ms(&self) -> f64 {
        let rate = self
            .media
            .as_ref()
            .and_then(|media| media.video_info.as_ref()?.frames_per_second)
            .unwrap_or(25.0);
        1000.0 / rate
    }
}

fn boosted(rate: f32) -> f32 {
    if rate >= 2.0 { 3.0 } else { 2.0 }
}

impl AppState {
    pub(super) fn video_hint(&mut self, text: impl Into<String>) {
        self.video_hint_for(text, HINT_TIME);
    }

    fn video_hint_for(&mut self, text: impl Into<String>, time: Duration) {
        if let Some(view) = self.video.as_deref_mut().filter(|view| view.active) {
            view.hint = Some((text.into(), Instant::now() + time));
            self.reveal_video_panel();
        }
    }

    // Places.

    /// Where this video was left, when the user wants to continue there.
    pub(super) fn video_place(&self, path: &Path) -> Option<i64> {
        if !self.settings.video_resume || link(path).is_some() {
            return None;
        }
        self.history.position(&Item::new(path, None)?)
    }

    pub(super) fn resume_hint(&mut self, position: i64) {
        let text = self.lang().pick(
            "Continúa en {} · Pulsa 0 para ir al principio",
            "Continues at {} · Press 0 to start again",
        );
        self.video_hint_for(text.replace("{}", &time_label(position)), LONG_HINT_TIME);
    }

    pub(in super::super) fn remember_video_place(&mut self) {
        if !self.settings.video_resume {
            return;
        }
        let Some(view) = self.video.as_deref_mut().filter(|view| view.active) else {
            return;
        };
        view.place_saved = Instant::now();
        let status = view.display_status(view.place_saved);
        if !status.video_ready && status.phase != Phase::Ended {
            return;
        }
        let Some(item) = self
            .active_path
            .as_deref()
            .filter(|path| link(path).is_none())
            .and_then(|path| Item::new(path, None))
        else {
            return;
        };
        let place = place_to_keep(status.elapsed_ms, status.duration_ms)
            .filter(|_| status.phase != Phase::Ended);
        if place.is_some() || self.history.position(&item).is_some() {
            self.history.set_position(item, place);
            self.history.save();
        }
    }

    pub(super) fn refresh_video_place(&mut self) {
        if self.video().is_some_and(|view| {
            view.status.phase == Phase::Playing && view.place_saved.elapsed() >= PLACE_INTERVAL
        }) {
            self.remember_video_place();
        }
    }

    pub(in super::super) fn video_go_to(&mut self) {
        let Some(view) = self.video().filter(|view| view.status.seekable) else {
            return;
        };
        let position = view.display_status(Instant::now()).elapsed_ms;
        let title = self.lang().pick(
            "Ir a un momento (por ejemplo, 12:35)",
            "Go to a moment (for example, 12:35)",
        );
        let generation = self.generation;
        let text = crate::platform::text_prompt::prompt(self.hwnd, title, &time_label(position));
        // The prompt runs a message loop: the video may be another one now.
        if let Some(text) = text
            && generation == self.generation
        {
            match crate::ui::video::parse_time(&text) {
                Some(position) => self.video_seek_to(position),
                None => self.video_hint(self.lang().pick(
                    "Escribe el momento así: 12:35 o 1:02:03",
                    "Write the moment like this: 12:35 or 1:02:03",
                )),
            }
        }
    }

    pub(in super::super) fn video_section(&mut self) {
        let Some(view) = self.video().filter(|view| view.status.seekable) else {
            return;
        };
        let status = view.display_status(Instant::now());
        let section = next_section(view.section, status.elapsed_ms, status.duration_ms);
        self.set_video_section(section);
    }

    pub(super) fn set_video_section(&mut self, section: (Option<i64>, Option<i64>)) {
        let lang = self.lang();
        let hint = match section {
            (Some(start), None) => format!(
                "{} {} · {}",
                lang.pick("Inicio:", "Start:"),
                time_label(start),
                lang.pick("pulsa R en el final", "press R at the end")
            ),
            (Some(start), Some(end)) => format!(
                "{} {} – {}",
                lang.pick("Repite", "Repeats"),
                time_label(start),
                time_label(end)
            ),
            _ => lang
                .pick("El tramo ya no se repite", "The part no longer repeats")
                .into(),
        };
        if let Some(view) = self.video.as_deref_mut() {
            view.section = section;
        }
        self.send_video_control(Control::Section(section.0.zip(section.1)));
        self.video_hint(hint);
    }

    pub(in super::super) fn video_previous_frame(&mut self) {
        let Some(view) = self.video().filter(|view| {
            view.can_step_frame() && view.status.seekable && !view.playhead.seeking()
        }) else {
            return;
        };
        let position = view.display_status(Instant::now()).elapsed_ms as f64 - view.frame_ms();
        if view.status.phase == Phase::Playing {
            self.send_video_control(Control::TogglePause);
        }
        self.video_seek_to(position.round() as i64);
    }

    // Holding the button.

    pub(super) fn begin_canvas_press(&mut self, point: POINT) {
        if let Some(view) = self.video.as_deref_mut() {
            view.press = Some(CanvasPress {
                point,
                at: Instant::now(),
                boosting: false,
            });
            if let Some(panel) = &mut view.panel {
                panel.set_timer(self.hwnd, ACTIVE_INTERVAL_MS);
            }
            unsafe {
                windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.hwnd);
            }
        }
    }

    pub(super) fn canvas_press_tick(&mut self) {
        let Some(view) = self.video.as_deref_mut() else {
            return;
        };
        let rate = view.preferences.rate;
        let playing = view.status.phase == Phase::Playing;
        if let Some(press) = &mut view.press
            && !press.boosting
            && playing
            && press.at.elapsed() >= HOLD_TIME
        {
            press.boosting = true;
            view.playhead.change_rate(view.status, rate, Instant::now());
            self.send_video_control(Control::Boost(Some(boosted(rate))));
            self.render_video_panel();
        }
    }

    /// Dragging the small window moves it.
    pub(in super::super) fn canvas_press_moved(&mut self, point: POINT) {
        use windows::Win32::UI::WindowsAndMessaging::{HTCAPTION, WM_NCLBUTTONDOWN};
        let far = self
            .video()
            .and_then(|view| view.press.as_ref())
            .is_some_and(|press| {
                !press.boosting
                    && (press.point.x - point.x)
                        .abs()
                        .max((press.point.y - point.y).abs())
                        > 4
            });
        if far && self.video_is_mini() {
            self.end_canvas_press(false);
            unsafe {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
                let _ = PostMessageW(
                    Some(self.hwnd),
                    WM_NCLBUTTONDOWN,
                    WPARAM(HTCAPTION as usize),
                    LPARAM(0),
                );
            }
        }
    }

    /// A short press is a click. `clicked` is false when something interrupted it.
    pub(in super::super) fn end_canvas_press(&mut self, clicked: bool) {
        let Some(view) = self.video.as_deref_mut() else {
            return;
        };
        let rate = view.rate();
        let Some(press) = view.press.take() else {
            return;
        };
        if press.boosting {
            view.playhead.change_rate(view.status, rate, Instant::now());
            self.send_video_control(Control::Boost(None));
            self.render_video_panel();
        } else if clicked {
            self.video_pause();
        }
    }

    // Picture and subtitles.

    pub(super) fn video_framing(&mut self, aspect: Aspect, zoom_percent: u32) {
        let lang = self.lang();
        let Some(view) = self.video.as_deref_mut().filter(|view| view.active) else {
            return;
        };
        view.framing.aspect = aspect;
        view.framing.zoom_percent = zoom_percent;
        let framing = view.framing;
        self.send_video_control(Control::Framing(framing));
        self.video_hint(format!("{} · {zoom_percent} %", aspect_label(aspect, lang)));
    }

    pub(in super::super) fn video_zoom_step(&mut self, step: isize) {
        if let Some(framing) = self.video().map(|view| view.framing) {
            let zoom = neighbour(&Framing::ZOOMS, framing.zoom_percent, step);
            self.video_framing(framing.aspect, zoom.unwrap_or(framing.zoom_percent));
        }
    }

    pub(super) fn video_look(&mut self, change: impl FnOnce(Look) -> Look) {
        let Some(view) = self.video.as_deref_mut().filter(|view| view.active) else {
            return;
        };
        let look = change(view.look);
        if look == view.look {
            return;
        }
        view.look = look;
        let timer = unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_VIDEO_LOOK);
            SetTimer(Some(self.hwnd), TIMER_VIDEO_LOOK, LOOK_DELAY_MS, None)
        };
        if timer == 0 {
            self.apply_video_look();
        }
    }

    pub(in super::super) fn apply_video_look(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_VIDEO_LOOK);
        }
        if let Some(view) = self.video()
            && let Some(playback) = &view.playback
        {
            let position = view.display_status(Instant::now()).elapsed_ms;
            playback.change_look(self.generation, view.look, position);
        }
    }

    pub(super) fn video_subtitle_style(&mut self, style: SubtitleStyle) {
        self.settings.video_subtitle_style = style;
        self.settings.save_video_preferences();
        self.video_look(|look| look.with_subtitles(style));
    }

    /// Positive values show the subtitles later. Zero returns to the usual moment.
    pub(in super::super) fn video_subtitle_delay(&mut self, step_ms: i64) {
        if let Some(view) = self.video() {
            let delay = if step_ms == 0 {
                0
            } else {
                view.subtitle_delay_ms + step_ms
            };
            self.set_video_subtitle_delay(delay);
        }
    }

    pub(super) fn set_video_subtitle_delay(&mut self, delay_ms: i64) {
        let lang = self.lang();
        let Some(view) = self.video.as_deref_mut().filter(|view| view.active) else {
            return;
        };
        let delay = delay_ms.clamp(-MAX_SUBTITLE_DELAY_MS, MAX_SUBTITLE_DELAY_MS);
        view.subtitle_delay_ms = delay;
        self.send_video_control(Control::SubtitleDelay(delay));
        self.video_hint(format!(
            "{} {}",
            lang.pick("Subtítulos", "Subtitles"),
            delay_label(delay, lang)
        ));
    }

    pub(super) fn choose_video_subtitles(&mut self) {
        let patterns = SUBTITLE_EXTENSIONS
            .map(|extension| format!("*.{extension}"))
            .join(";");
        let label = self.lang().pick("Subtítulos", "Subtitles");
        let generation = self.generation;
        let files = self.choose_files(label, &patterns, false);
        if generation == self.generation {
            files.iter().for_each(|file| self.add_video_subtitles(file));
        }
    }

    pub(super) fn add_video_subtitles(&mut self, file: &Path) {
        if self.video().is_none_or(VideoView::failed) {
            return;
        }
        if let Some(view) = self.video.as_deref_mut() {
            view.preferences.subtitle_track = -2;
        }
        self.send_video_control(Control::AddSubtitles(display_path(file)));
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        self.video_hint(format!(
            "{} {name}",
            self.lang().pick("Subtítulos:", "Subtitles:")
        ));
    }

    // Links.

    pub(in super::super) fn open_video_link(&mut self) {
        let copied = crate::platform::clipboard::read_text(self.hwnd).unwrap_or_default();
        let title = self.lang().pick(
            "Abrir un vídeo o una emisión de internet",
            "Open a video or a broadcast from the internet",
        );
        let initial = checked_link(&copied).unwrap_or_default();
        let Some(text) = crate::platform::text_prompt::prompt(self.hwnd, title, initial) else {
            return;
        };
        match checked_link(&text) {
            Some(link) => self.request_leave(PendingAction::Load(PathBuf::from(link))),
            None => self.show_error(self.lang().pick(
                "El enlace debe empezar por https:// o http:// y llevar directamente al vídeo.",
                "The link has to start with https:// or http:// and lead directly to the video.",
            )),
        }
    }

    // List.

    /// Files dropped on the window.
    pub(in super::super) fn open_dropped(&mut self, paths: Vec<PathBuf>) {
        if self.video().is_some() {
            let subtitles: Vec<_> = paths.iter().filter(|path| is_subtitle(path)).collect();
            if !subtitles.is_empty() && subtitles.len() == paths.len() {
                subtitles
                    .into_iter()
                    .for_each(|file| self.add_video_subtitles(file));
                return;
            }
        }
        let videos: Vec<_> = paths
            .iter()
            .filter(|path| MediaKind::of(path) == MediaKind::Video)
            .cloned()
            .collect();
        if videos.len() > 1 {
            self.playlist.clear();
            self.add_to_playlist(videos);
            if let Some(first) = self.playlist.items().first().cloned() {
                self.open_file(first);
            }
        } else if let Some(path) = paths.into_iter().next() {
            self.open_file(path);
        }
    }

    pub(super) fn add_to_playlist(&mut self, paths: Vec<PathBuf>) -> usize {
        self.playlist.add(paths)
    }

    pub(super) fn choose_playlist_videos(&mut self) {
        let patterns = crate::catalog::VIDEO_EXTENSIONS
            .iter()
            .map(|extension| format!("*.{extension}"))
            .collect::<Vec<_>>()
            .join(";");
        let label = self.lang().pick("Vídeos", "Videos");
        let mut files = self.choose_files(label, &patterns, true);
        if files.is_empty() {
            return;
        }
        if self.playlist.is_empty()
            && let Some(current) = self.active_path.clone()
            && self.video().is_some()
        {
            files.insert(0, current);
        }
        let added = self.add_to_playlist(files);
        self.video_hint(format!(
            "{} {added}",
            self.lang().pick("Vídeos añadidos:", "Videos added:")
        ));
        self.open_video_menu_page(MenuPage::List);
    }

    pub(super) fn shuffle_playlist(&mut self) {
        let seed = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |time| time.as_nanos() as u64);
        self.playlist.shuffle(self.active_path.as_deref(), seed);
        self.video_hint(self.lang().pick("Lista mezclada", "List shuffled"));
    }

    /// The list has priority over the folder while its videos are playing.
    pub(in super::super) fn playlist_neighbour(
        &self,
        offset: isize,
        wrap: bool,
    ) -> Option<PathBuf> {
        self.video()?;
        let path = self.active_path.as_deref()?;
        self.playlist
            .neighbour(path, offset, wrap)
            .map(Path::to_path_buf)
    }

    pub(super) fn in_playlist(&self) -> bool {
        self.active_path
            .as_deref()
            .is_some_and(|path| self.playlist.position(path).is_some())
    }

    // Media keys.

    pub(super) fn show_media_keys(&mut self) {
        let neighbours = self.playlist_neighbour(1, true).is_some() || self.catalog.files.len() > 1;
        let title = self.active_path.as_deref().map(video_name);
        let Some(view) = self.video.as_deref_mut() else {
            return;
        };
        let now = title
            .filter(|_| view.active && !view.closing && !view.failed())
            .map(|title| NowPlaying {
                title,
                playing: matches!(view.status.phase, Phase::Playing | Phase::Opening),
                neighbours,
            });
        if view.media_keys.is_none() && now.is_some() && !view.media_keys_tried {
            view.media_keys_tried = true;
            view.media_keys = MediaKeys::new(self.hwnd)
                .inspect_err(|error| report_failure("connect media keys", error.code().0))
                .ok();
        }
        if let Some(keys) = &mut view.media_keys {
            keys.show(now);
        }
    }

    pub(in super::super) fn media_key(&mut self, value: usize) {
        let Some((key, phase)) = MediaKey::read(value).zip(self.video().map(|v| v.status.phase))
        else {
            return;
        };
        match key {
            MediaKey::Play if phase != Phase::Playing => self.video_pause(),
            MediaKey::Pause if phase == Phase::Playing => self.video_pause(),
            MediaKey::Play | MediaKey::Pause => {}
            MediaKey::Next => self.navigate(1),
            MediaKey::Previous => self.navigate(-1),
            MediaKey::Forward => self.video_seek_relative(10_000),
            MediaKey::Rewind => self.video_seek_relative(-10_000),
        }
    }
}

pub(super) fn video_name(path: &Path) -> String {
    link(path).map_or_else(
        || {
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        },
        |link| link_name(link).to_owned(),
    )
}

/// The value before or after in an ordered list. None at the ends.
pub(super) fn neighbour<T: Copy + PartialEq>(values: &[T], value: T, step: isize) -> Option<T> {
    let index = values.iter().position(|known| *known == value)?;
    values.get(index.checked_add_signed(step)?).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_useful_places_are_kept() {
        assert_eq!(place_to_keep(30_000, 600_000), Some(30_000));
        assert_eq!(place_to_keep(5_000, 600_000), None);
        assert_eq!(place_to_keep(580_000, 600_000), None);
        assert_eq!(place_to_keep(20_000, 40_000), None);
        assert_eq!(place_to_keep(20_000, 0), None);
    }

    #[test]
    fn the_part_goes_from_start_to_end_and_off() {
        let first = next_section((None, None), 10_000, 60_000);
        assert_eq!(first, (Some(10_000), None));
        // Going back changes the start.
        assert_eq!(next_section(first, 4_000, 60_000), (Some(4_000), None));
        let both = next_section(first, 60_000, 60_000);
        assert_eq!(both, (Some(10_000), Some(59_750)));
        assert_eq!(next_section(both, 20_000, 60_000), (None, None));
        let late = next_section((None, None), 60_000, 60_000);
        assert_eq!(next_section(late, 60_000, 60_000).1, Some(59_750));
    }

    #[test]
    fn steps_stop_at_the_ends() {
        assert_eq!(neighbour(&Framing::ZOOMS, 100, -1), None);
        assert_eq!(neighbour(&Framing::ZOOMS, 100, 1), Some(110));
        assert_eq!(delay_label(-1_500, Language::Spanish), "-1,5 s");
        assert_eq!(delay_label(0, Language::English), "0.0 s");
        assert!(is_subtitle(Path::new("a.SRT")) && !is_subtitle(Path::new("a.mp4")));
    }
}

//! The player for an assistant.
use super::*;
use crate::platform::playback::Aspect;
use crate::tools::args::Args;
use serde_json::{Value, json};

fn aspect_name(aspect: Aspect) -> &'static str {
    match aspect {
        Aspect::Original => "original",
        Aspect::Fill => "fill",
        Aspect::Wide => "16:9",
        Aspect::Classic => "4:3",
        Aspect::Cinema => "21:9",
    }
}

impl AppState {
    pub(in super::super) fn video_busy(&self) -> Option<&'static str> {
        let view = self.video()?;
        if view.status.phase == Phase::Opening {
            Some("opening the file")
        } else if view.playhead.seeking() {
            Some("moving in the video")
        } else {
            None
        }
    }

    pub(in super::super) fn assist_video(&mut self, args: &Args) -> Result<(), String> {
        let view = self.video().ok_or("There is no video open.")?;
        if view.failed() {
            return Err("The video could not be played.".into());
        }
        let playing = view.status.phase == Phase::Playing;
        let looping = view.preferences.looping;
        let (volume, muted) = (view.preferences.volume, view.preferences.muted);
        let moves = [
            "seconds",
            "percent",
            "chapter",
            "repeat_from",
            "previous_frame",
        ]
        .iter()
        .any(|name| args.get(name).is_some());
        if moves && !view.status.seekable {
            return Err("This video cannot change its position.".into());
        }
        let chapter = args
            .integer("chapter")
            .map(|chapter| {
                let chapters = view.media.as_ref().map_or(&[][..], |media| &media.chapters);
                chapters
                    .get(chapter as usize - 1)
                    .map(|chapter| chapter.start_ms)
                    .ok_or_else(|| format!("The video has {} chapters.", chapters.len()))
            })
            .transpose()?;
        let subtitles = args
            .text("subtitle_file")
            .map(PathBuf::from)
            .map(|file| {
                if extras::is_subtitle(&file) && file.is_file() {
                    Ok(file)
                } else {
                    Err("subtitle_file has to be an existing srt, ass, ssa, vtt or sub file.")
                }
            })
            .transpose()?;
        let part = match (args.number("repeat_from"), args.number("repeat_to")) {
            (None, None) => None,
            (Some(from), Some(to)) => {
                let last = view.status.duration_ms - 250;
                let (from, to) = ((from * 1000.0) as i64, ((to * 1000.0) as i64).min(last));
                if to < from + 500 {
                    return Err("The part has to last at least half a second.".into());
                }
                Some((Some(from), Some(to)))
            }
            _ => return Err("Use repeat_from and repeat_to together.".into()),
        };
        let zoom = args
            .integer("zoom")
            .map(|zoom| {
                Some(zoom)
                    .filter(|zoom| Framing::ZOOMS.contains(zoom))
                    .ok_or("The zooms are 100, 110, 125, 150, 200, 250 and 300.")
            })
            .transpose()?;
        let aspect = args.text("aspect").and_then(|name| {
            Aspect::ALL
                .into_iter()
                .find(|aspect| aspect_name(*aspect) == name)
        });
        let framing = view.framing;
        let mini = view.mini.is_some();
        let rate = args
            .number("rate")
            .map(|wanted| {
                crate::ui::video::RATES
                    .into_iter()
                    .find(|rate| (f64::from(*rate) - wanted).abs() < 0.01)
                    .ok_or("The speeds are 0.5, 0.75, 1, 1.25, 1.5 and 2.")
            })
            .transpose()?;
        if args.get("volume").is_some() || args.get("muted").is_some() {
            let volume = args.integer("volume").map_or(volume, |value| value as i32);
            let muted = args.get("muted").and_then(Value::as_bool).unwrap_or(muted);
            self.set_video_volume(volume, muted);
        }
        if args
            .get("loop")
            .and_then(Value::as_bool)
            .is_some_and(|wanted| wanted != looping)
        {
            self.video_loop();
        }
        if let Some(rate) = rate {
            self.video_rate(rate);
        }
        if let Some(track) = args.number("audio_track") {
            self.send_video_control(Control::AudioTrack(track as i32));
        }
        if let Some(track) = args.number("subtitle_track") {
            self.video_subtitle(track as i32);
        }
        if args
            .get("auto_next")
            .and_then(Value::as_bool)
            .is_some_and(|wanted| wanted != self.settings.video_auto_next)
        {
            self.activate_video_command(MenuCommand::AutoNext);
        }
        if let Some(sounds) = args.get("sounds").and_then(Value::as_bool) {
            self.settings.video_sounds = sounds;
            self.settings.save_video_preferences();
        }
        if args
            .get("playing")
            .and_then(Value::as_bool)
            .is_some_and(|wanted| wanted != playing)
        {
            self.video_pause();
        }
        if let Some(position) = chapter {
            self.video_seek_to(position);
        }
        if let Some(seconds) = args.number("seconds") {
            self.video_seek_to((seconds * 1000.0) as i64);
        }
        if let Some(percent) = args.number("percent") {
            self.video_seek_percent(percent as u32);
        }
        if let Some(file) = subtitles {
            self.add_video_subtitles(&file);
        }
        if let Some(seconds) = args.number("subtitle_delay") {
            self.set_video_subtitle_delay((seconds * 1000.0) as i64);
        }
        if aspect.is_some() || zoom.is_some() {
            self.video_framing(
                aspect.unwrap_or(framing.aspect),
                zoom.unwrap_or(framing.zoom_percent),
            );
        }
        if let Some(part) = part {
            self.set_video_section(part);
        } else if args.flag("stop_repeating_part") {
            self.set_video_section((None, None));
        }
        if args
            .get("mini")
            .and_then(Value::as_bool)
            .is_some_and(|wanted| wanted != mini)
        {
            self.toggle_mini_video();
        }
        if args.flag("previous_frame") {
            if playing {
                return Err("Pause the video first with playing: false.".into());
            }
            self.video_previous_frame();
        }
        if args.flag("next_frame") {
            if playing {
                return Err("Pause the video first with playing: false.".into());
            }
            self.video_next_frame();
        }
        Ok(())
    }

    pub(in super::super) fn video_state(&self, full: bool) -> Option<Value> {
        let view = self.video()?;
        let status = view.display_status(Instant::now());
        let seconds = |milliseconds: i64| milliseconds as f64 / 1000.0;
        let mut state = json!({
            "state": match status.phase {
                Phase::Opening => "opening",
                Phase::Playing => "playing",
                Phase::Paused => "paused",
                Phase::Ended => "ended",
                Phase::MissingEngine => "the video engine is not installed",
                Phase::Failed => "failed",
            },
            "seconds": seconds(status.elapsed_ms),
            "duration": seconds(status.duration_ms),
            "volume": view.preferences.volume,
            "muted": view.preferences.muted,
            "rate": view.preferences.rate,
            "loop": view.preferences.looping,
            "mini": view.mini.is_some(),
            "aspect": aspect_name(view.framing.aspect),
            "zoom": view.framing.zoom_percent,
            "subtitle_delay": seconds(view.subtitle_delay_ms),
        });
        if let Some((width, height)) = status.dimensions {
            state["width"] = json!(width);
            state["height"] = json!(height);
        }
        if full && let Some(media) = &view.media {
            let tracks = |tracks: &[crate::platform::playback::Track]| -> Vec<Value> {
                tracks
                    .iter()
                    .map(|track| json!({"id": track.id, "name": track.name}))
                    .collect()
            };
            let chapters: Vec<_> = media
                .chapters
                .iter()
                .map(|chapter| json!({"seconds": seconds(chapter.start_ms), "name": chapter.name}))
                .collect();
            state["audio_track"] = json!(status.audio_track);
            state["audio_tracks"] = json!(tracks(&media.audio));
            state["subtitle_track"] = json!(status.subtitle_track);
            state["subtitle_tracks"] = json!(tracks(&media.subtitles));
            state["chapters"] = json!(chapters);
        }
        Some(state)
    }
}

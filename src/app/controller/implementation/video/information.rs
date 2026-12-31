//! Technical data of the video that is open.
use super::*;
use crate::platform::{
    clipboard::copy_text,
    video_preview::{DynamicRange, dynamic_range},
};
use std::sync::OnceLock;

/// Media Foundation can need a moment to read the file, so another thread does it.
#[derive(Default)]
pub(super) struct Information {
    range: Option<Arc<OnceLock<Option<DynamicRange>>>>,
    shown: bool,
}

/// The name that people use, without the internal details of the engine.
fn short_codec(name: &str) -> String {
    let upper = name.to_uppercase();
    let known = [
        ("H264", "H.264 (AVC)"),
        ("H.264", "H.264 (AVC)"),
        ("H265", "H.265 (HEVC)"),
        ("HEVC", "H.265 (HEVC)"),
        ("AV1", "AV1"),
        ("AOMEDIA", "AV1"),
        ("VP9", "VP9"),
        ("VP8", "VP8"),
        ("MPEG AAC", "AAC"),
        ("AAC", "AAC"),
        ("OPUS", "Opus"),
    ];
    known
        .iter()
        .find(|(mark, _)| upper.contains(mark))
        .map_or_else(
            || name.split('(').next().unwrap_or(name).trim().to_owned(),
            |(_, short)| (*short).to_owned(),
        )
}

fn bitrate_label(bits: u64) -> String {
    if bits >= 1_000_000 {
        format!("{:.1} Mb/s", bits as f64 / 1e6)
    } else {
        format!("{} kb/s", bits / 1000)
    }
}

fn size_label(bytes: u64) -> String {
    let megabytes = bytes as f64 / (1024.0 * 1024.0);
    if megabytes >= 1024.0 {
        format!("{:.2} GB", megabytes / 1024.0)
    } else {
        format!("{megabytes:.1} MB")
    }
}

fn frames_label(rate: f64) -> String {
    let text = format!("{rate:.3}");
    format!("{} FPS", text.trim_end_matches('0').trim_end_matches('.'))
}

impl AppState {
    pub(super) fn begin_video_information(&mut self) {
        let Some(path) = self.active_path.clone().filter(|path| link(path).is_none()) else {
            return;
        };
        let Some(view) = self.video.as_deref_mut() else {
            return;
        };
        if view.information.range.is_none() {
            let range = Arc::new(OnceLock::new());
            let result = range.clone();
            let started = thread::Builder::new()
                .name("video-information".into())
                .spawn(move || {
                    let _ = result.set(dynamic_range(&path));
                })
                .is_ok();
            view.information.range = started.then_some(range);
        }
        view.information.shown = false;
    }

    /// Adds to the open page what the other thread found.
    pub(super) fn refresh_video_information(&mut self) {
        if let Some(view) = self.video.as_deref_mut()
            && !view.information.shown
            && view
                .information
                .range
                .as_ref()
                .is_some_and(|range| range.get().is_some())
        {
            view.information.shown = true;
            self.refresh_video_menu();
            self.render_video_panel();
        }
    }

    pub(super) fn video_information(&self) -> Vec<(&'static str, String)> {
        let (Some(view), Some(path)) = (self.video(), self.active_path.as_deref()) else {
            return Vec::new();
        };
        let lang = self.lang();
        let mut rows = vec![(lang.pick("Archivo", "File"), extras::video_name(path))];
        let duration_ms = view.status.duration_ms;
        if duration_ms > 0 {
            rows.push((lang.pick("Duración", "Duration"), time_label(duration_ms)));
        }
        let size = link(path)
            .is_none()
            .then(|| fs::metadata(path).ok())
            .flatten()
            .map(|data| data.len());
        if let Some(size) = size {
            rows.push((lang.pick("Tamaño", "Size"), size_label(size)));
        }
        let media = view.media.as_deref();
        if let Some(video) = media.and_then(|media| media.video_info.as_ref()) {
            rows.push((
                lang.pick("Códec de vídeo", "Video codec"),
                short_codec(&video.codec),
            ));
            rows.push((
                lang.pick("Resolución", "Resolution"),
                format!("{} × {}", video.width, video.height),
            ));
            if let Some(rate) = video.frames_per_second {
                rows.push((lang.pick("Fotogramas", "Frame rate"), frames_label(rate)));
            }
            if video.bitrate > 0 {
                rows.push((
                    lang.pick("Tasa de vídeo", "Video bitrate"),
                    bitrate_label(u64::from(video.bitrate)),
                ));
            }
        }
        if let Some(size) = size
            && duration_ms > 0
        {
            rows.push((
                lang.pick("Tasa media total", "Average bitrate"),
                bitrate_label(size.saturating_mul(8_000) / duration_ms as u64),
            ));
        }
        if let Some(range) = view
            .information
            .range
            .as_ref()
            .and_then(|range| *range.get()?)
        {
            rows.push((
                "HDR",
                match range {
                    DynamicRange::Standard => "No (SDR)",
                    DynamicRange::Pq => lang.pick("Sí (PQ / HDR10)", "Yes (PQ / HDR10)"),
                    DynamicRange::Hlg => lang.pick("Sí (HLG)", "Yes (HLG)"),
                }
                .into(),
            ));
        }
        if let Some(audio) = media.and_then(|media| media.audio_info.as_ref()) {
            rows.push((
                lang.pick("Códec de audio", "Audio codec"),
                short_codec(&audio.codec),
            ));
            let channels = match audio.channels {
                1 => "mono".into(),
                2 => lang.pick("estéreo", "stereo").into(),
                6 => "5.1".into(),
                8 => "7.1".into(),
                count => format!("{count} {}", lang.pick("canales", "channels")),
            };
            rows.push((
                "Audio",
                format!("{channels} · {:.1} kHz", f64::from(audio.rate) / 1000.0),
            ));
            if audio.bitrate > 0 {
                rows.push((
                    lang.pick("Tasa de audio", "Audio bitrate"),
                    bitrate_label(u64::from(audio.bitrate)),
                ));
            }
        }
        rows
    }

    pub(super) fn copy_video_information(&mut self) {
        let text: Vec<_> = self
            .video_information()
            .into_iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect();
        copy_text(self.hwnd, &text.join("\r\n"));
        self.video_hint(
            self.lang()
                .pick("Información copiada", "Information copied"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn technical_data_is_short_and_readable() {
        assert_eq!(short_codec("H264 - MPEG-4 AVC (part 10)"), "H.264 (AVC)");
        assert_eq!(short_codec("MPEG-1/2 Video (mpgv)"), "MPEG-1/2 Video");
        assert_eq!(frames_label(24000.0 / 1001.0), "23.976 FPS");
        assert_eq!(frames_label(60.0), "60 FPS");
        assert_eq!(bitrate_label(12_340_000), "12.3 Mb/s");
        assert_eq!(bitrate_label(128_000), "128 kb/s");
        assert_eq!(size_label(3 * 1024 * 1024 * 1024 / 2), "1.50 GB");
    }
}

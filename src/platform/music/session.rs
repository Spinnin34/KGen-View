//! Windows media sessions. All WinRT calls and artwork decoding run off the UI thread.
use std::{
    io::Cursor,
    sync::{
        Arc,
        mpsc::{Receiver, Sender},
    },
};
use windows::{
    Foundation::TypedEventHandler,
    Media::{
        Control::{
            GlobalSystemMediaTransportControlsSession as Session,
            GlobalSystemMediaTransportControlsSessionManager as Manager,
            GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
            GlobalSystemMediaTransportControlsSessionPlaybackInfo as Info,
            GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
        },
        MediaPlaybackType,
    },
    Storage::Streams::{Buffer, DataReader, InputStreamOptions},
    core::Result,
};

use super::{Action, Event, Track, View, player};
use crate::settings::Settings;

struct Watch {
    source: String,
    session: Session,
    playback: i64,
    media: i64,
}

impl Watch {
    fn new(session: Session, events: &Sender<Event>) -> Result<Self> {
        let tx = events.clone();
        let playback = session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
            let _ = tx.send(Event::Playback);
            Ok(())
        }))?;
        let tx = events.clone();
        let media = session
            .MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                let _ = tx.send(Event::Track);
                Ok(())
            }))
            .inspect_err(|_| {
                let _ = session.RemovePlaybackInfoChanged(playback);
            })?;
        Ok(Self {
            source: session
                .SourceAppUserModelId()
                .unwrap_or_default()
                .to_string()
                .to_lowercase(),
            session,
            playback,
            media,
        })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.session.RemovePlaybackInfoChanged(self.playback);
        let _ = self.session.RemoveMediaPropertiesChanged(self.media);
    }
}

fn allowed(source: &str, kind: Option<MediaPlaybackType>, music_only: bool) -> bool {
    // The videos of this player are not the music of another one.
    if kind == Some(MediaPlaybackType::Image) || source.contains("kgen-view") {
        return false;
    }
    if !music_only {
        return true;
    }
    kind == Some(MediaPlaybackType::Music)
        && !source.is_empty()
        && !player::browser(source)
        && ![
            "youtube",
            "twitch",
            "netflix",
            "disneyplus",
            "primevideo",
            "crunchyroll",
            "streamlabs",
        ]
        .iter()
        .any(|name| source.contains(name))
}

fn rank(
    status: Status,
    kind: Option<MediaPlaybackType>,
    current: bool,
    selected: bool,
) -> Option<u8> {
    let playing = match status {
        Status::Playing => 8,
        Status::Paused => 0,
        Status::Changing if selected => 0,
        _ => return None,
    };
    Some(
        playing
            + u8::from(kind == Some(MediaPlaybackType::Music)) * 4
            + u8::from(current) * 2
            + u8::from(selected),
    )
}

fn choose<'a>(
    watches: &'a [Watch],
    manager: &Manager,
    selected: Option<&Session>,
    music_only: bool,
) -> Option<(&'a Session, Info)> {
    let current = manager.GetCurrentSession().ok();
    watches
        .iter()
        .filter_map(|watch| {
            let session = &watch.session;
            let info = session.GetPlaybackInfo().ok()?;
            let kind = info.PlaybackType().and_then(|kind| kind.Value()).ok();
            if !allowed(&watch.source, kind, music_only) {
                return None;
            }
            let score = rank(
                info.PlaybackStatus().ok()?,
                kind,
                current.as_ref() == Some(session),
                selected == Some(session),
            )?;
            Some((score, session, info))
        })
        .max_by_key(|item| item.0)
        .map(|(_, session, info)| (session, info))
}

fn perform(session: &Session, action: Action) -> Result<bool> {
    let info = session.GetPlaybackInfo()?;
    let controls = info.Controls()?;
    match action {
        Action::Open => return player::open(&session.SourceAppUserModelId()?),
        Action::Previous => session.TrySkipPreviousAsync()?,
        Action::Next => session.TrySkipNextAsync()?,
        Action::Toggle if controls.IsPlayPauseToggleEnabled()? => {
            session.TryTogglePlayPauseAsync()?
        }
        Action::Toggle if info.PlaybackStatus()? == Status::Playing => session.TryPauseAsync()?,
        Action::Toggle => session.TryPlayAsync()?,
    }
    .join()
}

pub(super) fn listen(
    events: Sender<Event>,
    rx: Receiver<Event>,
    mut show: impl FnMut(Option<View>),
) -> Result<()> {
    let manager = Manager::RequestAsync()?.join()?;
    let tx = events.clone();
    let sessions = manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
        let _ = tx.send(Event::Sessions);
        Ok(())
    }))?;
    let tx = events.clone();
    let current = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
        let _ = tx.send(Event::Playback);
        Ok(())
    }))?;
    let mut watches = Vec::new();
    let mut selected = None;
    let mut cached: Option<Arc<Track>> = None;
    let mut music_only = Settings::music_only();
    let mut event = Event::Sessions;
    loop {
        if matches!(event, Event::Filter) {
            music_only = Settings::music_only();
        }
        if matches!(event, Event::Sessions) {
            watches.clear();
            for session in manager.GetSessions()? {
                match Watch::new(session, &events) {
                    Ok(watch) => watches.push(watch),
                    Err(error) => eprintln!("Music session unavailable: {error}"),
                }
            }
        }
        if let Event::Command(action, track) = &event
            && let Some(session) = &selected
            && cached
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, track))
        {
            match perform(session, *action) {
                Ok(true) => {}
                Ok(false) => eprintln!("Music player did not accept {action:?}"),
                Err(error) => eprintln!("Music command failed: {error}"),
            }
        }
        if let Some((session, info)) = choose(&watches, &manager, selected.as_ref(), music_only) {
            let changed = selected.as_ref() != Some(session);
            if changed || cached.is_none() || matches!(event, Event::Track) {
                selected = Some(session.clone());
                match metadata(session) {
                    Ok(track) if changed || cached.as_deref() != Some(&track) => {
                        cached = Some(Arc::new(track))
                    }
                    Ok(_) => {}
                    Err(error) => {
                        eprintln!("Music metadata unavailable: {error}");
                        if changed {
                            cached = None;
                        }
                    }
                }
            }
            if let Some(track) = &cached
                && let Ok(controls) = info.Controls()
            {
                let playing = info.PlaybackStatus().ok() == Some(Status::Playing);
                let toggle = controls.IsPlayPauseToggleEnabled().unwrap_or(false)
                    || if playing {
                        controls.IsPauseEnabled()
                    } else {
                        controls.IsPlayEnabled()
                    }
                    .unwrap_or(false);
                show(Some(View {
                    track: track.clone(),
                    playing,
                    enabled: [
                        controls.IsPreviousEnabled().unwrap_or(false),
                        toggle,
                        controls.IsNextEnabled().unwrap_or(false),
                    ],
                }));
            } else {
                show(None);
            }
        } else {
            selected = None;
            cached = None;
            show(None);
        }
        match rx.recv() {
            Ok(Event::Stop) | Err(_) => break,
            Ok(next) => event = next,
        }
    }
    let _ = manager.RemoveCurrentSessionChanged(current);
    let _ = manager.RemoveSessionsChanged(sessions);
    Ok(())
}

fn metadata(session: &Session) -> Result<Track> {
    let properties = session.TryGetMediaPropertiesAsync()?.join()?;
    let title = properties.Title()?.to_string();
    let album = properties.AlbumTitle().unwrap_or_default().to_string();
    let mut artist = properties.Artist()?.to_string();
    if artist.is_empty() {
        artist = properties.AlbumArtist().unwrap_or_default().to_string();
    }
    if artist.is_empty() {
        artist.clone_from(&album);
    }
    let title = if title.is_empty() {
        session.SourceAppUserModelId()?.to_string()
    } else {
        title
    };
    Ok(Track {
        title: title.chars().take(256).collect(),
        artist: artist.chars().take(256).collect(),
        album: if album == artist {
            String::new()
        } else {
            album.chars().take(256).collect()
        },
        cover: artwork(&properties).ok().flatten(),
    })
}

fn artwork(properties: &Properties) -> Result<Option<Vec<u8>>> {
    let stream = properties.Thumbnail()?.OpenReadAsync()?.join()?;
    let length = stream.Size()?;
    if !(1..=4 * 1024 * 1024).contains(&length) {
        return Ok(None);
    }
    let size = length as u32;
    let buffer = stream
        .ReadAsync(&Buffer::Create(size)?, size, InputStreamOptions::None)?
        .join()?;
    let mut bytes = vec![0; buffer.Length()? as usize];
    DataReader::FromBuffer(&buffer)?.ReadBytes(&mut bytes)?;
    Ok(decode_cover(&bytes))
}

pub(crate) const COVER: u32 = 320;

fn decode_cover(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    if !matches!(
        reader.format()?,
        image::ImageFormat::Png
            | image::ImageFormat::Jpeg
            | image::ImageFormat::WebP
            | image::ImageFormat::Bmp
    ) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(48 << 20);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let edge = image.width().min(image.height());
    if edge == 0 {
        return None;
    }
    let square = image.crop_imm(
        (image.width() - edge) / 2,
        (image.height() - edge) / 2,
        edge,
        edge,
    );
    let mut pixels = square.thumbnail_exact(COVER, COVER).into_rgba8();
    // Premultiplied BGRA, with antialiased corners baked once per track.
    for (x, y, pixel) in pixels.enumerate_pixels_mut() {
        let d = |v: u32| (20.0 - (v.min(COVER - 1 - v) as f32 + 0.5)).max(0.0);
        let alpha = (20.5 - d(x).hypot(d(y))).clamp(0.0, 1.0) * f32::from(pixel[3]);
        pixel[3] = alpha.round() as u8;
        pixel.0.swap(0, 2);
        for channel in &mut pixel.0[..3] {
            *channel = (f32::from(*channel) * alpha / 255.0).round() as u8;
        }
    }
    Some(pixels.into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn music_wins_over_video_and_idle_players() {
        let music = Some(MediaPlaybackType::Music);
        for id in [
            "helium.x.userdata.profile2",
            "chrome",
            "msedge.exe",
            "firefox",
            "youtube",
            "twitch",
            "308046b0af4a39cb",
        ] {
            assert!(!allowed(id, music, true));
            assert!(allowed(id, music, false));
        }
        assert!(allowed(
            "spotifyab.spotifymusic_zpdnekdrzrea0!spotify",
            music,
            true
        ));
        assert!(!allowed("unknown", None, true));
        assert!(!allowed(
            "kgen-view.exe",
            Some(MediaPlaybackType::Video),
            false
        ));
        assert!(!allowed("player", Some(MediaPlaybackType::Video), true));
        assert!(allowed("player", Some(MediaPlaybackType::Video), false));
        assert_eq!(rank(Status::Stopped, None, true, true), None);
        assert!(
            rank(Status::Playing, None, false, false)
                > rank(Status::Paused, Some(MediaPlaybackType::Music), true, true)
        );
        assert!(
            rank(
                Status::Playing,
                Some(MediaPlaybackType::Music),
                false,
                false
            ) > rank(Status::Playing, None, true, false)
        );
    }
    #[test]
    fn cover_is_square_rounded_and_premultiplied() {
        let mut bytes = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(120, 100, image::Rgba([255, 0, 0, 128]))
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let cover = decode_cover(bytes.get_ref()).unwrap();
        assert_eq!(cover.len(), (COVER * COVER * 4) as usize);
        assert_eq!(&cover[..4], &[0; 4]);
        let center = (COVER / 2 * (COVER + 1) * 4) as usize;
        assert_eq!(&cover[center..center + 4], &[0, 0, 128, 128]);
        assert!(decode_cover(b"invalid").is_none());
    }
}

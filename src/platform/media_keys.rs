//! Media keys of keyboards and headsets, and the media panel of Windows.
use windows::{
    Foundation::TypedEventHandler,
    Media::{
        MediaPlaybackStatus, MediaPlaybackType, SystemMediaTransportControls,
        SystemMediaTransportControlsButton as Button,
        SystemMediaTransportControlsButtonPressedEventArgs,
    },
    Win32::{
        Foundation::{HWND, LPARAM, WPARAM},
        System::WinRT::ISystemMediaTransportControlsInterop,
        UI::WindowsAndMessaging::{PostMessageW, WM_APP},
    },
    core::{HSTRING, Result, factory},
};

/// Its first parameter is the `Button` that was pressed.
pub const WM_MEDIA_KEY: u32 = WM_APP + 27;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaKey {
    Play,
    Pause,
    Next,
    Previous,
    Forward,
    Rewind,
}

impl MediaKey {
    pub fn read(value: usize) -> Option<Self> {
        Some(match Button(i32::try_from(value).ok()?) {
            Button::Play => Self::Play,
            Button::Pause | Button::Stop => Self::Pause,
            Button::Next => Self::Next,
            Button::Previous => Self::Previous,
            Button::FastForward => Self::Forward,
            Button::Rewind => Self::Rewind,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    pub title: String,
    pub playing: bool,
    /// There are more videos before and after.
    pub neighbours: bool,
}

pub struct MediaKeys {
    controls: SystemMediaTransportControls,
    token: i64,
    shown: Option<NowPlaying>,
}

impl MediaKeys {
    pub fn new(hwnd: HWND) -> Result<Self> {
        let interop =
            factory::<SystemMediaTransportControls, ISystemMediaTransportControlsInterop>()?;
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(hwnd)? };
        let target = hwnd.0 as usize;
        // Windows answers on a thread of its own, so the window only gets a message.
        let token =
            controls.ButtonPressed(&TypedEventHandler::new(
                move |_,
                      args: windows::core::Ref<
                    SystemMediaTransportControlsButtonPressedEventArgs,
                >| {
                    if let Some(args) = args.as_ref() {
                        let button = args.Button()?.0;
                        unsafe {
                            let _ = PostMessageW(
                                Some(HWND(target as *mut _)),
                                WM_MEDIA_KEY,
                                WPARAM(button as usize),
                                LPARAM(0),
                            );
                        }
                    }
                    Ok(())
                },
            ))?;
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsStopEnabled(true)?;
        controls.SetIsFastForwardEnabled(true)?;
        controls.SetIsRewindEnabled(true)?;
        Ok(Self {
            controls,
            token,
            shown: None,
        })
    }

    /// `None` takes the player out of the panel.
    pub fn show(&mut self, now: Option<NowPlaying>) {
        if self.shown == now {
            return;
        }
        if let Err(error) = self.update(now.as_ref()) {
            eprintln!("KGen View could not update the media controls: {error}");
        }
        self.shown = now;
    }

    fn update(&self, now: Option<&NowPlaying>) -> Result<()> {
        let Some(now) = now else {
            self.controls
                .SetPlaybackStatus(MediaPlaybackStatus::Closed)?;
            return self.controls.SetIsEnabled(false);
        };
        self.controls.SetIsEnabled(true)?;
        self.controls.SetIsNextEnabled(now.neighbours)?;
        self.controls.SetIsPreviousEnabled(now.neighbours)?;
        self.controls.SetPlaybackStatus(if now.playing {
            MediaPlaybackStatus::Playing
        } else {
            MediaPlaybackStatus::Paused
        })?;
        if self
            .shown
            .as_ref()
            .is_none_or(|shown| shown.title != now.title)
        {
            let display = self.controls.DisplayUpdater()?;
            display.SetType(MediaPlaybackType::Video)?;
            display
                .VideoProperties()?
                .SetTitle(&HSTRING::from(now.title.as_str()))?;
            display.Update()?;
        }
        Ok(())
    }
}

impl Drop for MediaKeys {
    fn drop(&mut self) {
        let _ = self.controls.RemoveButtonPressed(self.token);
        let _ = self.controls.SetIsEnabled(false);
    }
}

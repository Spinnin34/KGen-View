//! Small Win32 adapters. Keeping these details out of the application model makes
//! platform behavior independently testable and keeps `app` focused on workflow.

pub mod clipboard;
pub use image_tools::conversion_dialog;
pub mod explorer;
pub(crate) mod first_run;
pub mod image_tools;
pub mod media_keys;
pub mod menu;
pub(crate) mod music;
pub mod ocr;
pub mod open_failure;
pub mod playback;
pub mod recording;
pub mod remote;
pub mod save_path;
pub mod screenshot;
pub mod shell_files;
pub mod tags;
pub mod text;
pub mod text_prompt;
pub mod theme;
pub mod tray;
pub(crate) mod update_window;
pub mod updater;
pub mod video_preview;
pub mod wallpaper;
pub(crate) mod whats_new;

pub(crate) mod sounds;

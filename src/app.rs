//! Application facade. The implementation lives in focused modules so startup,
//! UI chrome, image workflows and Win32 adapters can evolve independently.

mod controller;

pub(crate) use controller::VIEWER_WINDOW_CLASS;
pub(crate) use controller::{benchmark_archive, duplicate_groups};
pub(crate) use controller::{command_names, run_for_assistant};
pub use controller::{fatal_error, run};

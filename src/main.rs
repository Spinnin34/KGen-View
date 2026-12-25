#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod base64;
mod catalog;
mod cli;
mod commands;
mod compose;
mod diagnostics;
mod formats;
mod i18n;
mod imaging;
mod mailbox;
mod mcp;
mod pdf;
mod platform;
mod resources;
mod settings;
mod tools;
mod ui;

fn main() -> std::process::ExitCode {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next().is_some_and(|argument| argument == "--cli") {
        let words = arguments
            .map(|word| word.to_string_lossy().into_owned())
            .collect();
        return cli::run(words);
    }
    let arguments: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    if let Some((first, rest)) = arguments.split_first()
        && first == platform::update_window::ARGUMENT
    {
        // The viewer goes on without the card when it fails.
        std::process::exit(platform::update_window::run(rest).unwrap_or(1));
    }
    if let Some((first, rest)) = arguments.split_first() {
        if first == platform::first_run::ARGUMENT {
            // The installer shows its classic pages when it fails.
            std::process::exit(platform::first_run::run(rest).unwrap_or(1));
        }
        if first == platform::first_run::SETTINGS_ARGUMENT {
            if let Err(error) = platform::first_run::save_choices(rest) {
                app::fatal_error(&error);
                return std::process::ExitCode::FAILURE;
            }
            return std::process::ExitCode::SUCCESS;
        }
    }
    if let [first, since] = arguments.as_slice()
        && first == platform::whats_new::ARGUMENT
    {
        if let Err(error) = platform::whats_new::run(since) {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
        return std::process::ExitCode::SUCCESS;
    }
    viewer();
    std::process::ExitCode::SUCCESS
}

fn viewer() {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--screenclip")
    {
        if let Err(error) = platform::screenshot::open_screenclip() {
            app::fatal_error(&error);
        }
        return;
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--capture-shortcut")
    {
        if let Err(error) = platform::screenshot::run_shortcut_helper() {
            app::fatal_error(&error);
            std::process::exit(1);
        }
        return;
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--music-overlay")
    {
        if let Err(error) = platform::music::run() {
            settings::Settings::set_music_overlay(false);
            app::fatal_error(&format!("No se pudo iniciar la barra de música: {error}"));
        }
        return;
    }
    if std::env::args_os().any(|arg| arg == "--capture-stop") {
        platform::screenshot::stop_background();
        return;
    }
    if std::env::args_os().any(|arg| arg == "--capture-background") {
        if let Err(error) = platform::screenshot::run_background() {
            if !std::env::args_os().any(|arg| arg == "--quiet") {
                app::fatal_error(&error);
            }
            std::process::exit(1);
        }
        return;
    }
    if std::env::args_os().any(|arg| arg == "--mcp") {
        if let Err(error) = mcp::run() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if let Some(result) = diagnostics::benchmark_cli() {
        if let Err(error) = result {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == settings::VIEWER_STARTUP_ARGUMENT)
        && platform::tray::activate_viewer()
    {
        return;
    }
    if let Err(error) = app::run() {
        app::fatal_error(&error.to_string());
    }
}

#[cfg(not(windows))]
compile_error!("KGen View only supports Windows.");

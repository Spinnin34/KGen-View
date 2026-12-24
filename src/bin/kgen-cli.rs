//! Console door of KGen View: it runs `KGenView.exe --cli` next to it. The viewer is a program
//! without a console, and consoles do not wait for those nor show what they write.
use std::{
    path::PathBuf,
    process::{Command, ExitCode},
};

fn viewer() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.to_owned();
    // The second name is the one of a build from the sources.
    ["KGenView.exe", "kgen-view.exe"]
        .into_iter()
        .map(|name| folder.join(name))
        .find(|path| path.is_file())
}

fn main() -> ExitCode {
    let Some(viewer) = viewer() else {
        eprintln!("KGenView.exe is not next to kgen-cli.exe.");
        return ExitCode::from(2);
    };
    let status = Command::new(&viewer)
        .arg("--cli")
        .args(std::env::args_os().skip(1))
        .status();
    match status {
        Ok(status) => ExitCode::from(
            status
                .code()
                .and_then(|code| u8::try_from(code).ok())
                .unwrap_or(1),
        ),
        Err(error) => {
            eprintln!("{}: {error}", viewer.display());
            ExitCode::from(2)
        }
    }
}

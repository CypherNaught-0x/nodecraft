//! Showing a file in the system's file manager.
use std::path::Path;

/// Opens the folder holding `path`, with the file selected where the system can. Returns as soon
/// as the file manager was asked.
pub(super) fn in_folder(path: &Path) -> std::io::Result<()> {
    let mut command = command(path);
    // Tests exercise the buttons without opening windows on the machine running them.
    if cfg!(test) {
        return Ok(());
    }
    let mut child = command.spawn()?;
    // Collected off this thread: the file manager may take its time.
    std::thread::Builder::new().name("nodecraft-reveal".into()).spawn(move || child.wait()).map(|_| ())
}

#[cfg(target_os = "macos")]
fn command(path: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("/usr/bin/open");
    command.arg("-R").arg(path);
    command
}
#[cfg(windows)]
fn command(path: &Path) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let mut command = std::process::Command::new("explorer.exe");
    // Explorer parses its own command line: the quotes belong around the path alone. Windows
    // paths can't hold a quote.
    let mut select = std::ffi::OsString::from("/select,\"");
    select.push(path);
    select.push("\"");
    command.raw_arg(select);
    command
}
#[cfg(not(any(target_os = "macos", windows)))]
fn command(path: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("xdg-open");
    command.arg(path.parent().unwrap_or(path));
    command
}

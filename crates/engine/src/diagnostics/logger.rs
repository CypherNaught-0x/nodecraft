//! One [`Diagnostics`] as the process's logger and the place panics are noted.
use super::{Diagnostics, Severity};
use std::sync::OnceLock;

static INSTALLED: OnceLock<Logger> = OnceLock::new();

struct Logger(Diagnostics);

/// Makes one [`Diagnostics`] the logger behind the `log` macros and notes every panic in it, for
/// the rest of the process; a second call returns the same one. `settings` is NodeCraft's
/// settings folder ([`crate::settings::settings_dir`]), where the log files go.
pub fn install(settings: Option<&std::path::Path>) -> Diagnostics {
    let mut first = false;
    let logger = INSTALLED.get_or_init(|| {
        first = true;
        let diagnostics = Diagnostics::default();
        if let Some(system) = system() {
            diagnostics.set_system(&system);
        }
        diagnostics.keep_files(settings);
        Logger(diagnostics)
    });
    if first {
        if log::set_logger(logger).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        } else {
            logger.0.set_unused();
        }
        note_panics(logger.0.clone());
    }
    logger.0.clone()
}

/// Notes a panic, then does what was done before: a terminal still shows it.
fn note_panics(diagnostics: Diagnostics) {
    let earlier = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        let message = panic.payload_as_str().unwrap_or("no message");
        let location = panic.location().map(|at| (at.file(), at.line()));
        diagnostics.record_panic(super::now(), message, location, std::thread::current().name());
        earlier(panic);
    }));
}

impl log::Log for Logger {
    /// NodeCraft's own messages from `info` up; other crates' only when something is wrong.
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        let ours = metadata.target().split("::").next().is_some_and(|name| name.starts_with("nodecraft"));
        metadata.level() <= if ours { log::Level::Info } else { log::Level::Warn }
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let severity = match record.level() {
            log::Level::Error => Severity::Error,
            log::Level::Warn => Severity::Warning,
            _ => Severity::Info,
        };
        let message = record.args().to_string();
        // A developer's build shows the same line in the terminal it was started from.
        #[cfg(debug_assertions)]
        {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "{} {}: {}", severity.name(), record.target(), self.0.state().redactor.redact(&message));
        }
        self.0.record(severity, record.target(), &message);
    }

    fn flush(&self) {}
}

/// The system's name and version from the file it keeps them in, such as `macOS 26.1` or
/// `Fedora Linux 43`. `None` on Windows, which has no such file.
fn system() -> Option<String> {
    let read = |path: &str| {
        use std::io::Read;
        let mut text = String::new();
        std::fs::File::open(path).ok()?.take(64 * 1024).read_to_string(&mut text).ok()?;
        Some(text)
    };
    if cfg!(target_os = "macos") {
        macos_version(&read("/System/Library/CoreServices/SystemVersion.plist")?)
    } else if cfg!(target_os = "linux") {
        linux_name(&read("/etc/os-release")?)
    } else {
        None
    }
}

pub(super) fn macos_version(plist: &str) -> Option<String> {
    let (_, after) = plist.split_once("<key>ProductVersion</key>")?;
    let (_, after) = after.split_once("<string>")?;
    let (version, _) = after.split_once("</string>")?;
    Some(format!("macOS {}", version.trim()))
}

pub(super) fn linux_name(release: &str) -> Option<String> {
    let name = release.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="))?;
    Some(name.trim().trim_matches(['"', '\'']).to_owned())
}

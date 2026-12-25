//! Resolve installed tools at native startup, before the UI frame loop, and again when the Settings
//! panel asks, on a thread of its own. Nothing from a project participates. No executable is started
//! at startup; the media worker checks capabilities.
use nodecraft_engine::settings::MediaSettings;
use nodecraft_ui_egui::app::settings_panel::tools::{Found, Program, Source, Tool, tool_version};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

const MAX_PATH_BYTES: usize = 64 * 1024;
const MAX_DIRECTORIES: usize = 256;

pub fn discover(settings: &MediaSettings) -> Result<MediaSettings, &'static str> {
    let [ffmpeg, ffprobe] = VARIABLES;
    resolve(
        settings,
        std::env::var_os(ffmpeg).as_deref(),
        std::env::var_os(ffprobe).as_deref(),
        std::env::var_os("PATH").as_deref(),
        cfg!(target_os = "macos"),
        executable,
    )
}

/// Where the environment says the tools are, which goes before the settings.
const VARIABLES: [&str; 2] = ["NODECRAFT_FFMPEG", "NODECRAFT_FFPROBE"];

/// [`discover`] for the Settings panel, which also asks each tool its version: it runs them, and may
/// take a while.
pub fn find(settings: &MediaSettings) -> Found {
    let named = VARIABLES.map(std::env::var_os);
    look(settings, named, std::env::var_os("PATH").as_deref(), cfg!(target_os = "macos"), executable, |tool, path| {
        tool_version(tool, path).inspect_err(|error| log::warn!("a media tool can't be used: {error}")).ok()
    })
}

fn look(
    settings: &MediaSettings,
    [ffmpeg, ffprobe]: [Option<OsString>; 2],
    path: Option<&OsStr>,
    macos: bool,
    mut executable: impl FnMut(&Path) -> bool,
    mut version: impl FnMut(Program, &Path) -> Option<String>,
) -> Found {
    let mut one = |tool, name, variable, named: Option<OsString>, configured: Option<&Path>| {
        let source = if named.is_some() { Source::Environment(variable) } else { Source::Settings };
        let (path, source) = match locate(name, named.as_deref(), configured, path, macos, &mut executable) {
            Ok(None) => return None,
            Ok(Some((path, true))) => (path, source),
            Ok(Some((path, false))) => (path, Source::Computer),
            // What is named is no absolute path: it is never run, and said where it was set.
            Err(_) => return Some(Tool { path: named.map(PathBuf::from).or_else(|| configured.map(Path::to_path_buf))?, source, version: None }),
        };
        Some(Tool { version: version(tool, &path), path, source })
    };
    let [ffmpeg_variable, ffprobe_variable] = VARIABLES;
    Found {
        ffmpeg: one(Program::Ffmpeg, "ffmpeg", ffmpeg_variable, ffmpeg, settings.ffmpeg.as_deref()),
        ffprobe: one(Program::Ffprobe, "ffprobe", ffprobe_variable, ffprobe, settings.ffprobe.as_deref()),
    }
}

fn resolve(
    settings: &MediaSettings,
    ffmpeg: Option<&OsStr>,
    ffprobe: Option<&OsStr>,
    path: Option<&OsStr>,
    macos: bool,
    mut executable: impl FnMut(&Path) -> bool,
) -> Result<MediaSettings, &'static str> {
    let mut choose = |name: &str, override_path: Option<&OsStr>, configured: Option<&Path>| {
        Ok::<_, &'static str>(locate(name, override_path, configured, path, macos, &mut executable)?.map(|(path, _)| path))
    };
    Ok(MediaSettings { ffmpeg: choose("ffmpeg", ffmpeg, settings.ffmpeg.as_deref())?, ffprobe: choose("ffprobe", ffprobe, settings.ffprobe.as_deref())? })
}

/// Where `name` is, and whether somebody named that place.
fn locate(
    name: &str,
    override_path: Option<&OsStr>,
    configured: Option<&Path>,
    path: Option<&OsStr>,
    macos: bool,
    executable: &mut dyn FnMut(&Path) -> bool,
) -> Result<Option<(PathBuf, bool)>, &'static str> {
    // An invalid explicit choice must not silently run a different executable from PATH.
    if let Some(selected) = override_path.map(Path::new).or(configured) {
        if !selected.is_absolute() || selected.as_os_str().as_encoded_bytes().len() > MAX_PATH_BYTES {
            return Err("FFmpeg overrides and [media] settings must name absolute paths; fix NODECRAFT_FFMPEG / NODECRAFT_FFPROBE or the settings");
        }
        return Ok(Some((selected.to_path_buf(), true)));
    }
    let filename = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    if let Some(path) = path {
        if path.as_encoded_bytes().len() > MAX_PATH_BYTES {
            return Err("PATH is too long to search for FFmpeg; set absolute [media] paths or NODECRAFT_FFMPEG and NODECRAFT_FFPROBE");
        }
        for (index, directory) in std::env::split_paths(path).enumerate() {
            if index >= MAX_DIRECTORIES {
                return Err("PATH has too many entries to search for FFmpeg; set absolute [media] paths or NODECRAFT_FFMPEG and NODECRAFT_FFPROBE");
            }
            // Relative and empty PATH entries could resolve inside an untrusted project folder.
            if !directory.is_absolute() {
                continue;
            }
            let candidate = directory.join(&filename);
            if executable(&candidate) {
                return Ok(Some((candidate, false)));
            }
        }
    }
    // Finder/Dock launches usually omit Homebrew from launchd's PATH. These fixed absolute
    // locations are searched only after PATH, never after an explicit tool choice.
    if macos {
        for directory in ["/opt/homebrew/bin", "/usr/local/bin"] {
            let candidate = Path::new(directory).join(&filename);
            if executable(&candidate) {
                return Ok(Some((candidate, false)));
            }
        }
    }
    Ok(None)
}

fn executable(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

#[cfg(test)]
mod tests;

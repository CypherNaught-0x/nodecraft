//! What an install of NodeCraft Dev is made of, and where, on each system.
use std::path::{Component, Path, PathBuf};

/// The names of `build_info::Channel::Dev` (crates/engine/src/build_info.rs; a test compares them).
pub const APP_NAME: &str = "NodeCraft Dev";
pub const APP_ID: &str = "io.github.cyphernaught0x.nodecraft.dev";
pub const SETTINGS_NAME: &str = "nodecraft-dev";

/// Tells an install of ours from anything else of that name, on Linux and Windows. Its first line is
/// [`APP_ID`]; a macOS bundle has its bundle id instead.
pub const MARKER: &str = "install.txt";
/// The folder of the marker on Linux. Not [`SETTINGS_NAME`]: `XDG_DATA_HOME` and `XDG_CONFIG_HOME`
/// may be one folder, and this one is replaced and removed as a whole.
const MARKER_FOLDER: &str = "nodecraft-dev-install";
/// The sizes in assets/app-icon/dev/hicolor.
const ICON_SIZES: [&str; 8] = ["16x16", "24x24", "32x32", "48x48", "64x64", "128x128", "256x256", "512x512"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Mac,
    Linux,
    Windows,
}

impl Os {
    pub fn current() -> Result<Self, String> {
        match std::env::consts::OS {
            "macos" => Ok(Self::Mac),
            "linux" => Ok(Self::Linux),
            "windows" => Ok(Self::Windows),
            other => Err(format!("install-dev knows macOS, Linux and Windows, not {other}")),
        }
    }
}

/// Reads a folder from the environment.
pub type Folders<'a> = &'a dyn Fn(&str) -> Option<PathBuf>;

pub struct Layout {
    pub os: Os,
    /// The folders an install goes in, as the system or `--dest` gives them.
    pub bases: Vec<PathBuf>,
    /// The files and folders an install is made of. Each is replaced or removed as a whole.
    pub items: Vec<PathBuf>,
    pub app: PathBuf,
    pub cli: PathBuf,
}

impl Layout {
    /// The current user's own folders, or everything in `dest`.
    pub fn new(os: Os, dest: Option<&Path>, folders: Folders<'_>) -> Result<Self, String> {
        let known = |name: &str| folders(name).filter(|path| path.is_absolute());
        let need = |name: &str| known(name).ok_or_else(|| format!("{name} isn't set to a folder; pass --dest <folder>"));
        // Without a trailing slash or `.`, which would hide a symbolic link from the checks below.
        let dest: Option<PathBuf> = dest.map(|dest| dest.components().collect());
        Ok(match os {
            Os::Mac => {
                let base = dest.map_or_else(|| need("HOME").map(|home| home.join("Applications")), Ok)?;
                let bundle = base.join(format!("{APP_NAME}.app"));
                let programs = bundle.join("Contents").join("MacOS");
                Self { os, bases: vec![base], items: vec![bundle], app: programs.join(APP_NAME), cli: programs.join("nodecraft-cli") }
            }
            Os::Linux => {
                let (base, data) = match dest {
                    Some(dest) => (dest.clone(), dest.join("share")),
                    None => {
                        let base = need("HOME")?.join(".local");
                        let data = known("XDG_DATA_HOME").unwrap_or_else(|| base.join("share"));
                        (base, data)
                    }
                };
                let (app, cli) = (base.join("bin").join("nodecraft-dev"), base.join("bin").join("nodecraft-cli-dev"));
                let icons = data.join("icons").join("hicolor");
                let mut items = vec![data.join(MARKER_FOLDER), app.clone(), cli.clone(), data.join("applications").join(format!("{APP_ID}.desktop"))];
                items.extend(ICON_SIZES.iter().map(|size| icons.join(size).join("apps").join(format!("{APP_ID}.png"))));
                items.push(icons.join("scalable").join("apps").join(format!("{APP_ID}.svg")));
                Self { os, bases: vec![base, data], items, app, cli }
            }
            Os::Windows => {
                let (base, menu) = match dest {
                    Some(dest) => (dest.clone(), dest),
                    None => {
                        let menu = need("APPDATA")?.join("Microsoft").join("Windows").join("Start Menu").join("Programs");
                        (need("LOCALAPPDATA")?.join("Programs"), menu)
                    }
                };
                let folder = base.join(APP_NAME);
                let (app, cli) = (folder.join("nodecraft-dev.exe"), folder.join("nodecraft-cli-dev.exe"));
                Self { os, items: vec![folder, menu.join(format!("{APP_NAME}.lnk"))], bases: vec![base, menu], app, cli }
            }
        })
    }

    /// Refuses a symbolic link at an item, or at any folder from its base down to it: what is written
    /// or removed there would be somewhere else.
    pub fn refuse_links(&self) -> Result<(), String> {
        for item in &self.items {
            for path in item.ancestors() {
                if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink()) {
                    return Err(format!(
                        "{} is a symbolic link; install-dev doesn't write or remove through one. Pass another --dest <folder>",
                        path.display()
                    ));
                }
                if self.bases.iter().any(|base| base == path) {
                    break;
                }
            }
        }
        Ok(())
    }

    /// Whether NodeCraft Dev is installed here. Anything else in its place is an error: it isn't ours
    /// to replace or remove.
    pub fn installed(&self) -> Result<bool, String> {
        let mut found = None;
        for item in &self.items {
            if super::swap::exists(item)? {
                found = found.or(Some(item));
            }
        }
        let Some(found) = found else { return Ok(false) };
        let ours = self.items.first().is_some_and(|main| {
            match self.os {
                Os::Mac => read(&main.join("Contents").join("Info.plist")).and_then(|plist| super::package::plist_string(&plist, "CFBundleIdentifier")),
                Os::Linux | Os::Windows => read(&main.join(MARKER)).and_then(|text| text.lines().next().map(str::to_owned)),
            }
            .as_deref()
                == Some(APP_ID)
        });
        if !ours {
            return Err(format!("{} is there and isn't an install of {APP_NAME}; move it away or pass --dest <folder>", found.display()));
        }
        self.refuse_strangers()?;
        Ok(true)
    }

    /// Refuses an install's folder that holds what the installer didn't put there, such as the
    /// settings of a portable copy: it would go with the folder. A macOS bundle has its settings
    /// beside it, not in it.
    fn refuse_strangers(&self) -> Result<(), String> {
        let (Os::Linux | Os::Windows, Some(folder)) = (self.os, self.items.first()) else { return Ok(()) };
        let failed = |e: std::io::Error| format!("look in {}: {e}", folder.display());
        for entry in std::fs::read_dir(folder).map_err(failed)? {
            let path = entry.map_err(failed)?.path();
            if path != folder.join(MARKER) && path != self.app && path != self.cli {
                return Err(format!("{} isn't part of {APP_NAME} and would be removed with its folder; move it away, then run this again", path.display()));
            }
        }
        Ok(())
    }
}

/// A small text file, if there is one.
fn read(path: &Path) -> Option<String> {
    use std::io::Read;
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(1 << 20).read_to_string(&mut text).ok()?;
    Some(text)
}

/// Where a dev build keeps its settings, for people: the folder isn't looked at.
pub fn settings_folder(os: Os, folders: Folders<'_>) -> String {
    let base = match os {
        Os::Mac => folders("HOME").map(|home| home.join("Library").join("Application Support")),
        Os::Linux => folders("XDG_CONFIG_HOME").filter(|path| path.is_absolute()).or_else(|| folders("HOME").map(|home| home.join(".config"))),
        Os::Windows => folders("APPDATA"),
    };
    base.map_or_else(|| format!("its {SETTINGS_NAME} folder"), |base| base.join(SETTINGS_NAME).display().to_string())
}

/// `path` made absolute, so that what is printed and written into shortcuts holds everywhere.
pub fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.components().any(|part| part == Component::ParentDir) {
        return Err("--dest can't hold `..`".into());
    }
    std::path::absolute(path).map_err(|e| format!("--dest {}: {e}", path.display()))
}

//! What goes into an install: the macOS bundle, the Linux files and the Windows folder, made from the
//! release's own packaging files, so that there is one copy of each to keep right.
use super::layout::{APP_ID, APP_NAME, Layout, MARKER, Os};
use super::swap::staged;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The certificate scripts/macos/dev-sign.sh uses too.
const IDENTITY_VAR: &str = "NODECRAFT_DEV_SIGN_IDENTITY";
const DEFAULT_IDENTITY: &str = "NodeCraft Dev";

/// What was built, and the checkout it was built from.
pub struct Source<'a> {
    pub root: &'a Path,
    pub app: PathBuf,
    pub cli: PathBuf,
    pub version: String,
    pub commit: String,
}

/// Makes the new copy of every item of `layout` beside where it goes.
pub fn stage(source: &Source<'_>, layout: &Layout) -> Result<(), String> {
    for item in &layout.items {
        if let Some(parent) = item.parent() {
            make(parent)?;
        }
    }
    match layout.os {
        Os::Mac => bundle(source, layout),
        Os::Linux => linux(source, layout),
        Os::Windows => windows(source, layout),
    }
}

fn make(folder: &Path) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("make {}: {e}", folder.display()))
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to).map(drop).map_err(|e| format!("copy {} to {}: {e}", from.display(), to.display()))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("write {}: {e}", path.display()))
}

fn read(path: &Path) -> Result<String, String> {
    std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))
}

/// The path in the staged copy of `item` that `path` will have in `item`.
fn inside(item: &Path, path: &Path) -> Result<PathBuf, String> {
    let rest = path.strip_prefix(item).map_err(|_| format!("{} isn't in {}", path.display(), item.display()))?;
    // Joining nothing would add a slash, and a file has none.
    Ok(if rest.as_os_str().is_empty() { staged(item) } else { staged(item).join(rest) })
}

fn main_item(layout: &Layout) -> Result<&PathBuf, String> {
    layout.items.first().ok_or_else(|| "nothing to install".into())
}

fn icons(source: &Source<'_>) -> PathBuf {
    source.root.join("assets").join("app-icon").join("dev")
}

// ---- macOS ----

fn bundle(source: &Source<'_>, layout: &Layout) -> Result<(), String> {
    let item = main_item(layout)?;
    let contents = staged(item).join("Contents");
    make(&contents.join("MacOS"))?;
    make(&contents.join("Resources"))?;
    let (app, cli) = (inside(item, &layout.app)?, inside(item, &layout.cli)?);
    copy(&source.app, &app)?;
    copy(&source.cli, &cli)?;
    copy(&icons(source).join("nodecraft.icns"), &contents.join("Resources").join("NodeCraft.icns"))?;
    let template = read(&source.root.join("packaging").join("macos").join("Info.plist.in"))?;
    write(&contents.join("Info.plist"), &info_plist(&template, &source.version, &source.commit)?)?;
    write(&contents.join("PkgInfo"), "APPL????")?;
    sign(&staged(item), &cli)
}

/// The dev bundle's Info.plist, from the release's template: its own names and bundle id, and the
/// `.ncraft` type imported rather than exported and ranked `Alternate`, so that it stays the
/// release's and a double click keeps opening that.
pub fn info_plist(template: &str, version: &str, commit: &str) -> Result<String, String> {
    let short = version.split('-').next().unwrap_or(version);
    let mut plist = template.replace("@VERSION@", version).replace("@SHORT_VERSION@", short).replace("@BUILD_SHA@", commit);
    for (key, value) in [
        ("CFBundleDisplayName", APP_NAME),
        ("CFBundleName", APP_NAME),
        ("CFBundleExecutable", APP_NAME),
        ("CFBundleIdentifier", APP_ID),
        ("LSHandlerRank", "Alternate"),
    ] {
        plist = set_string(&plist, key, value)?;
    }
    replace_once(&plist, "<key>UTExportedTypeDeclarations</key>", "<key>UTImportedTypeDeclarations</key>")
}

fn replace_once(text: &str, from: &str, to: &str) -> Result<String, String> {
    if text.matches(from).count() != 1 {
        return Err(format!("packaging/macos/Info.plist.in should hold {from} once; change xtask/src/install_dev/package.rs with it"));
    }
    Ok(text.replacen(from, to, 1))
}

/// The text before, in and after the string `key` has, if it has one.
fn string_of<'a>(plist: &'a str, key: &str) -> Option<(&'a str, &'a str, &'a str)> {
    let tag = format!("<key>{key}</key>");
    let after = plist.find(&tag)?.checked_add(tag.len())?;
    let rest = plist.get(after..)?;
    let value = rest.trim_start().strip_prefix("<string>")?;
    let start = plist.len().checked_sub(value.len())?;
    let end = start.checked_add(value.find("</string>")?)?;
    Some((plist.get(..start)?, plist.get(start..end)?, plist.get(end..)?))
}

pub fn plist_string(plist: &str, key: &str) -> Option<String> {
    string_of(plist, key).map(|(_, value, _)| value.to_owned())
}

fn set_string(plist: &str, key: &str, value: &str) -> Result<String, String> {
    // Exactly one, so that a key the template gains elsewhere isn't missed.
    replace_once(plist, &format!("<key>{key}</key>"), &format!("<key>{key}</key>"))?;
    let (before, _, after) = string_of(plist, key).ok_or_else(|| format!("{key} in packaging/macos/Info.plist.in isn't a string"))?;
    Ok(format!("{before}{value}{after}"))
}

/// Signs the bundle with the person's own certificate, so that the keychain knows the next build
/// again, or without one ad hoc.
fn sign(bundle: &Path, cli: &Path) -> Result<(), String> {
    let wanted = std::env::var(IDENTITY_VAR).ok().filter(|name| !name.is_empty()).unwrap_or_else(|| DEFAULT_IDENTITY.into());
    // Without `-v`: a certificate of one's own isn't trusted, and doesn't need to be.
    let found = Command::new("security").args(["find-identity", "-p", "codesigning"]).output();
    let has = found.is_ok_and(|out| String::from_utf8_lossy(&out.stdout).contains(&format!("\"{wanted}\"")));
    let identity = if has { wanted.as_str() } else { "-" };
    let mut signed = codesign_all(identity, bundle, cli);
    if has && let Err(error) = &signed {
        eprintln!("warning: couldn't sign with \"{wanted}\", so the app is signed ad hoc: {error}");
        signed = codesign_all("-", bundle, cli);
    } else if has {
        println!("signed with \"{wanted}\"");
    } else {
        println!("no code-signing certificate \"{wanted}\", so the app is signed ad hoc and macOS asks again for each API key after every install.");
        println!("docs/development.md, \"macOS: keychain prompts on rebuilds\", says how to make one.");
    }
    signed
}

fn codesign_all(identity: &str, bundle: &Path, cli: &Path) -> Result<(), String> {
    // Inside out: the CLI first, then the bundle with the app.
    codesign(&["--force", "--sign", identity, "--identifier", &format!("{APP_ID}-cli")], cli)?;
    codesign(&["--force", "--sign", identity], bundle)?;
    codesign(&["--verify", "--strict", "--deep"], bundle)
}

fn codesign(args: &[&str], path: &Path) -> Result<(), String> {
    let out = Command::new("codesign").args(args).arg(path).output().map_err(|e| format!("codesign: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(format!("codesign {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim())) }
}

// ---- Linux ----

fn linux(source: &Source<'_>, layout: &Layout) -> Result<(), String> {
    let marker = main_item(layout)?;
    make(&staged(marker))?;
    write(&staged(marker).join(MARKER), &marker_text())?;
    for item in layout.items.iter().skip(1) {
        let to = staged(item);
        if *item == layout.app {
            copy(&source.app, &to)?;
        } else if *item == layout.cli {
            copy(&source.cli, &to)?;
        } else if item.extension().is_some_and(|extension| extension == "desktop") {
            let release = read(&source.root.join("packaging").join("linux").join("io.github.cyphernaught0x.nodecraft.desktop"))?;
            write(&to, &desktop_entry(&release, &layout.app)?)?;
        } else {
            // An icon: `hicolor/<size>/apps/<file>`, as in the assets.
            let tail: PathBuf = item.components().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect();
            copy(&icons(source).join(tail), &to)?;
        }
    }
    Ok(())
}

pub fn marker_text() -> String {
    format!("{APP_ID}\n{APP_NAME}, installed by `cargo xtask install-dev`. `cargo xtask install-dev --uninstall` removes it.\n")
}

/// The dev build's desktop entry, from the release's: its own names, and no `MimeType`, so that it
/// never becomes what opens `.ncraft` files.
pub fn desktop_entry(release: &str, app: &Path) -> Result<String, String> {
    let path = app.to_str().filter(|path| !path.chars().any(char::is_control)).ok_or("the install folder's name can't be written in a desktop entry")?;
    let mut seen = 0_usize;
    let mut entry = String::new();
    for line in release.lines() {
        let key = line.split_once('=').map_or("", |(key, _)| key);
        let value = match key {
            "Name" => APP_NAME.into(),
            "Exec" => format!("{} %F", exec_quoted(path)),
            "TryExec" => path.replace('\\', "\\\\"),
            "Icon" | "StartupWMClass" => APP_ID.into(),
            "MimeType" | "X-AppImage-Integrate" => continue,
            _ if line.starts_with('#') => continue,
            _ => {
                entry.push_str(line);
                entry.push('\n');
                continue;
            }
        };
        seen = seen.saturating_add(1);
        entry.push_str(&format!("{key}={value}\n"));
    }
    if seen == 5 { Ok(entry) } else { Err("the release's desktop entry changed; change xtask/src/install_dev/package.rs with it".into()) }
}

/// `path` as one argument of `Exec`: quoted, then escaped as every string of a desktop entry is.
fn exec_quoted(path: &str) -> String {
    let mut quoted = String::from("\"");
    for c in path.chars() {
        match c {
            '"' | '`' | '$' | '\\' => quoted.extend(['\\', c]),
            '%' => quoted.push_str("%%"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted.replace('\\', "\\\\")
}

// ---- Windows ----

fn windows(source: &Source<'_>, layout: &Layout) -> Result<(), String> {
    let folder = main_item(layout)?;
    make(&staged(folder))?;
    write(&staged(folder).join(MARKER), &marker_text())?;
    copy(&source.app, &inside(folder, &layout.app)?)?;
    copy(&source.cli, &inside(folder, &layout.cli)?)?;
    for shortcut in layout.items.iter().skip(1) {
        // The paths go through the environment, so nothing in them is read as PowerShell.
        const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; $s = (New-Object -ComObject WScript.Shell).CreateShortcut($env:NODECRAFT_LINK); \
             $s.TargetPath = $env:NODECRAFT_TARGET; $s.WorkingDirectory = $env:NODECRAFT_FOLDER; $s.Description = 'NodeCraft Dev'; $s.Save()";
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", SCRIPT])
            .env("NODECRAFT_LINK", staged(shortcut))
            .env("NODECRAFT_TARGET", &layout.app)
            .env("NODECRAFT_FOLDER", folder)
            .output()
            .map_err(|e| format!("make the Start menu shortcut: powershell.exe: {e}"))?;
        if !out.status.success() {
            return Err(format!("make the Start menu shortcut: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
    }
    Ok(())
}

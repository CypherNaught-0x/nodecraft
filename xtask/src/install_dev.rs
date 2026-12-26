//! `cargo xtask install-dev`: builds this checkout as NodeCraft Dev (`NODECRAFT_CHANNEL=dev`,
//! crates/engine/src/build_info.rs) and installs it for the current user beside the released app
//! (docs/development.md, "Installing a dev build").
//!
//! The build is asked for its `--version` before anything is installed, so a release build is never
//! put in under the dev app's name. The new copy is made beside the old one and swapped in by
//! renaming; nothing that isn't an install of NodeCraft Dev is replaced or removed.
mod layout;
mod package;
mod swap;
#[cfg(test)]
mod tests;

use layout::{APP_ID, APP_NAME, Layout, Os};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const USAGE: &str = "usage: cargo xtask install-dev [--debug] [--open] [--dest <folder>]\n       cargo xtask install-dev --uninstall [--dest <folder>]";

#[derive(Debug, Default, PartialEq)]
struct Options {
    uninstall: bool,
    open: bool,
    debug: bool,
    dest: Option<PathBuf>,
}

fn parse(args: &[&str]) -> Result<Options, String> {
    let mut options = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match *arg {
            "--uninstall" => options.uninstall = true,
            "--open" => options.open = true,
            "--debug" => options.debug = true,
            "--dest" => {
                let folder =
                    args.next().filter(|folder| !folder.is_empty() && !folder.starts_with("--")).ok_or_else(|| format!("--dest takes a folder\n{USAGE}"))?;
                options.dest = Some(PathBuf::from(folder));
            }
            other => return Err(format!("unknown argument `{other}`\n{USAGE}")),
        }
    }
    if options.uninstall && (options.open || options.debug) {
        return Err(format!("--uninstall builds and opens nothing\n{USAGE}"));
    }
    Ok(options)
}

/// Whether these arguments build anything, for which the shared build directory is taken.
pub fn builds(args: &[&str]) -> bool {
    parse(args).is_ok_and(|options| !options.uninstall)
}

fn folder_in_env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

pub fn run(root: &Path, args: &[&str]) -> Result<(), String> {
    let options = parse(args)?;
    let dest = options.dest.as_deref().map(layout::absolute).transpose()?;
    let layout = Layout::new(Os::current()?, dest.as_deref(), &folder_in_env)?;
    if options.uninstall { uninstall(&layout) } else { install(root, &layout, &options) }
}

fn install(root: &Path, layout: &Layout, options: &Options) -> Result<(), String> {
    layout.refuse_links()?;
    let _lock = lock(layout)?;
    swap::recover(&layout.items)?;
    // Said before the build, which takes minutes, and looked at again after it.
    layout.installed()?;
    refuse_running(layout)?;

    let source = build(root, options.debug)?;
    let replaces = put_in(&source, layout)?;

    println!("\n{} {} {} at {}", if replaces { "updated" } else { "installed" }, APP_NAME, source.version, layout.app.display());
    println!("command line: {}", layout.cli.display());
    if replaces {
        println!("Programs that were already running, such as a command line serving an agent, keep the old version until they start again.");
    }
    println!("settings: {} (NodeCraft's own settings and keys aren't used)", layout::settings_folder(layout.os, &folder_in_env));
    if layout.os == Os::Linux
        && let Some(bin) = layout.app.parent()
        && !std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|folder| folder == bin))
    {
        println!("{} isn't on your PATH.", bin.display());
    }
    if options.open { open(layout) } else { Ok(()) }
}

/// Stages `source` and swaps it in; whether it replaced an install.
fn put_in(source: &package::Source<'_>, layout: &Layout) -> Result<bool, String> {
    layout.refuse_links()?;
    let replaces = layout.installed()?;
    let _staging = swap::Staging(&layout.items);
    package::stage(source, layout)?;
    refuse_running(layout)?;
    for warning in swap::swap(&layout.items, false).map_err(|error| in_use(layout, error))? {
        eprintln!("warning: {warning}");
    }
    Ok(replaces)
}

fn uninstall(layout: &Layout) -> Result<(), String> {
    layout.refuse_links()?;
    // Nothing is made where nothing is installed, not even the folder the lock is on.
    if layout.bases.iter().any(|base| base.is_dir()) {
        let _lock = if layout.bases.first().is_some_and(|base| base.is_dir()) { lock(layout)? } else { None };
        swap::recover(&layout.items)?;
        if layout.installed()? {
            refuse_running(layout)?;
            for warning in swap::swap(&layout.items, true).map_err(|error| in_use(layout, error))? {
                eprintln!("warning: {warning}");
            }
            println!("removed {APP_NAME} from {}", place(layout));
            println!("Its settings and libraries, if it was ever opened, are still in {}.", layout::settings_folder(layout.os, &folder_in_env));
            println!("API keys saved in it are still in the system's keychain, under {APP_ID}. docs/development.md says how to remove both.");
            return Ok(());
        }
    }
    println!("{APP_NAME} isn't installed in {}", place(layout));
    Ok(())
}

fn place(layout: &Layout) -> String {
    layout.bases.first().map_or_else(String::new, |base| base.display().to_string())
}

/// Holds one install or uninstall at a time in a place; made of the folder itself, so that no lock
/// file stays behind.
#[cfg(unix)]
fn lock(layout: &Layout) -> Result<Option<std::fs::File>, String> {
    let Some(base) = layout.bases.first() else { return Ok(None) };
    std::fs::create_dir_all(base).map_err(|e| format!("make {}: {e}", base.display()))?;
    let file = std::fs::File::open(base).map_err(|e| format!("open {}: {e}", base.display()))?;
    held(file, base)
}

/// Windows can't lock a folder: a file in the person's own temporary folder stands for the place.
#[cfg(not(unix))]
fn lock(layout: &Layout) -> Result<Option<std::fs::File>, String> {
    let Some(base) = layout.bases.first() else { return Ok(None) };
    let path = lock_file(base);
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("open {}: {e}", path.display()))?;
    held(file, &path)
}

/// The lock file of an install in `base`, whose name Windows compares without case.
#[cfg(any(not(unix), test))]
fn lock_file(base: &Path) -> PathBuf {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    base.to_string_lossy().to_lowercase().hash(&mut hasher);
    std::env::temp_dir().join(format!("nodecraft-install-dev-{:016x}.lock", hasher.finish()))
}

fn held(file: std::fs::File, path: &Path) -> Result<Option<std::fs::File>, String> {
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!("another install-dev is at work ({}); try again when it is done", path.display())),
        // A volume without locks: go on, as one install at a time is what almost always happens.
        Err(std::fs::TryLockError::Error(_)) => Ok(None),
    }
}

/// Refuses to change the app under a running copy: macOS would no longer let that copy read its keys,
/// and Windows doesn't allow it. On Linux a running copy keeps its own file.
fn refuse_running(layout: &Layout) -> Result<(), String> {
    let running = match layout.os {
        Os::Mac => {
            let real = layout.app.canonicalize().unwrap_or_else(|_| layout.app.clone());
            // Without `ps` nothing is known, and the swap itself is safe.
            Command::new("ps").args(["-axww", "-o", "comm="]).output().is_ok_and(|out| listed(&String::from_utf8_lossy(&out.stdout), &[&layout.app, &real]))
        }
        // Windows opens no running program for writing.
        Os::Windows => [&layout.app, &layout.cli].into_iter().any(|exe| exe.is_file() && std::fs::OpenOptions::new().write(true).open(exe).is_err()),
        Os::Linux => false,
    };
    if running { Err(format!("{APP_NAME} is running from {}; quit it, then run this again", place(layout))) } else { Ok(()) }
}

/// Whether `ps` lists one of `programs`. It has the path a program was started by, so one that isn't
/// absolute (`./NodeCraft Dev` in a terminal) may be any copy, and counts as this one. Not `lsof`,
/// which would know: it hangs where a network volume doesn't answer.
fn listed(ps: &str, programs: &[&Path]) -> bool {
    ps.lines()
        .map(|line| Path::new(line.trim()))
        .any(|started| programs.iter().any(|program| if started.is_absolute() { started == *program } else { started.file_name() == program.file_name() }))
}

fn in_use(layout: &Layout, error: String) -> String {
    if layout.os == Os::Windows { format!("{error}\nQuit {APP_NAME} and its command line if they are running, then run this again.") } else { error }
}

/// Builds both programs for the dev channel, and makes sure that is what they are.
fn build(root: &Path, debug: bool) -> Result<package::Source<'_>, String> {
    let commit = commit(root);
    match &commit {
        Some((commit, true)) => println!("building {commit}: this checkout has uncommitted changes"),
        Some((commit, false)) => println!("building {commit}"),
        None => println!("building without a commit: this isn't a git checkout"),
    }
    let commit = commit.map(|(commit, _)| commit);
    let mut cargo = crate::cargo(root);
    cargo.args(["build", "-p", "nodecraft", "-p", "nodecraft-cli", "--message-format=json-render-diagnostics"]);
    if !debug {
        cargo.arg("--release");
    }
    cargo.env("NODECRAFT_CHANNEL", "dev").env("NODECRAFT_BUILD_DATE", today()?).env("NODECRAFT_BUILD_SHA", commit.as_deref().unwrap_or_default());
    eprintln!("$ NODECRAFT_CHANNEL=dev cargo build{} -p nodecraft -p nodecraft-cli", if debug { "" } else { " --release" });
    let out = cargo.stderr(Stdio::inherit()).output().map_err(|e| {
        crate::shared_target::interrupted_child();
        format!("cargo build: {e}")
    })?;
    if cfg!(windows) && !out.status.success() || out.status.code().is_none() {
        crate::shared_target::interrupted_child();
    }
    if !out.status.success() {
        return Err(format!("cargo build: exited with {}", out.status));
    }
    let messages = String::from_utf8_lossy(&out.stdout);
    let built = |name: &str| executable(&messages, name).ok_or_else(|| format!("cargo build didn't say where {name} is"));
    let (app, cli) = (built("nodecraft")?, built("nodecraft-cli")?);
    let version = crate::version::read(&std::fs::read_to_string(root.join("Cargo.toml")).map_err(|e| format!("read Cargo.toml: {e}"))?)?;
    check(&app, "nodecraft", &version)?;
    check(&cli, "nodecraft-cli", &version)?;
    Ok(package::Source { root, app, cli, version, commit: commit.unwrap_or_else(|| "unknown".into()) })
}

/// The commit, shortened, with `-dirty` and `true` when the checkout has other changes.
fn commit(root: &Path) -> Option<(String, bool)> {
    let git = |args: &[&str]| {
        let out = Command::new("git").arg("-C").arg(root).args(args).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    let head = git(&["rev-parse", "HEAD"])?;
    let short = head.get(..9).filter(|short| short.bytes().all(|b| b.is_ascii_hexdigit()))?;
    // What can't be told counts as changed.
    let dirty = git(&["status", "--porcelain"]).is_none_or(|status| !status.is_empty());
    Some((if dirty { format!("{short}-dirty") } else { short.to_owned() }, dirty))
}

/// The program `name` in cargo's messages.
fn executable(messages: &str, name: &str) -> Option<PathBuf> {
    messages.lines().filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()).find_map(|message| {
        let ours = message.get("reason")?.as_str()? == "compiler-artifact" && message.get("target")?.get("name")?.as_str()? == name;
        ours.then(|| message.get("executable")?.as_str().map(PathBuf::from))?
    })
}

/// Runs `--version` and refuses a program that isn't this version's dev build, whatever cargo reused.
fn check(program: &Path, name: &str, version: &str) -> Result<(), String> {
    // The variable is only a precaution: `--version` opens no settings.
    let out = Command::new(program).arg("--version").env("NODECRAFT_CONFIG_DIR", "").output().map_err(|e| format!("start {}: {e}", program.display()))?;
    let said = String::from_utf8_lossy(&out.stdout);
    if out.status.success() && is_dev(&said, name, version) {
        print!("{said}");
        return Ok(());
    }
    Err(format!("{} isn't a dev build of {version}, so nothing was installed. It says: {}", program.display(), said.trim()))
}

fn is_dev(said: &str, name: &str, version: &str) -> bool {
    said.starts_with(&format!("{name} {version} ({APP_NAME}"))
}

/// Today's date in UTC, `YYYY-MM-DD`.
fn today() -> Result<String, String> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| "this machine's clock is before 1970")?;
    Ok(date(now.as_secs() / 86_400))
}

/// The date `days` after 1 January 1970 (Howard Hinnant's `civil_from_days`).
fn date(days: u64) -> String {
    let z = days.saturating_add(719_468);
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = era.saturating_mul(400) + yoe + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn open(layout: &Layout) -> Result<(), String> {
    let mut command = match (layout.os, layout.items.first()) {
        (Os::Mac, Some(bundle)) => {
            let mut command = Command::new("open");
            command.arg(bundle);
            command
        }
        _ => Command::new(&layout.app),
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("{APP_NAME} is installed, but didn't open: {e}"))
}

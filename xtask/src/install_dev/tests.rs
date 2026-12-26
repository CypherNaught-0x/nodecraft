use super::layout::{MARKER, settings_folder};
use super::package::{Source, desktop_entry, info_plist, marker_text, plist_string};
use super::swap::{Staging, aside, exists, gone, recover, staged, swap};
use super::*;
use std::fs;

const SYSTEMS: [Os; 3] = [Os::Mac, Os::Linux, Os::Windows];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn layout_in(os: Os, dest: &Path) -> Layout {
    Layout::new(os, Some(dest), &|_| None).unwrap()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// An install as far as the checks and the swap can tell, at `at(item)` for every item.
fn make_install(layout: &Layout, at: fn(&Path) -> PathBuf, text: &str) {
    for (n, item) in layout.items.iter().enumerate() {
        match (layout.os, n) {
            (Os::Mac, 0) => write(&at(item).join("Contents/Info.plist"), &format!("<key>CFBundleIdentifier</key>\n<string>{APP_ID}</string>{text}")),
            (_, 0) => write(&at(item).join(MARKER), &format!("{}{text}", marker_text())),
            _ => write(&at(item), text),
        }
    }
}

fn here(item: &Path) -> PathBuf {
    item.to_path_buf()
}

/// Every file under `dir`, with its text.
fn tree(dir: &Path) -> std::collections::BTreeMap<PathBuf, String> {
    let mut files = std::collections::BTreeMap::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() { folders.push(path) } else { drop(files.insert(path.clone(), fs::read_to_string(&path).unwrap())) }
        }
    }
    files
}

#[test]
fn arguments_are_read_and_mistakes_refused() {
    assert_eq!(parse(&[]).unwrap(), Options::default());
    let all = parse(&["--debug", "--open", "--dest", "some where"]).unwrap();
    assert_eq!(all, Options { uninstall: false, open: true, debug: true, dest: Some("some where".into()) });
    assert!(parse(&["--uninstall", "--dest", "x"]).unwrap().uninstall);
    for bad in [&["--dest"][..], &["--dest", ""], &["--dest", "--open"], &["--unknown"], &["folder"], &["--uninstall", "--open"], &["--uninstall", "--debug"]] {
        assert!(parse(bad).unwrap_err().contains("usage:"), "{bad:?}");
    }
    assert!(builds(&["--debug"]) && !builds(&["--uninstall"]) && !builds(&["--unknown"]));
    assert!(layout::absolute(Path::new("a/../b")).is_err());
    assert!(layout::absolute(Path::new("a")).unwrap().is_absolute());
}

#[test]
fn the_names_are_the_engines() {
    let source = fs::read_to_string(repo().join("crates/engine/src/build_info.rs")).unwrap();
    for name in [APP_NAME, APP_ID, layout::SETTINGS_NAME] {
        assert!(source.contains(&format!("Self::Dev => \"{name}\"")), "{name}");
    }
}

#[cfg(unix)]
#[test]
fn each_system_installs_in_the_persons_own_folders() {
    let folders = |name: &str| match name {
        "HOME" => Some(PathBuf::from("/home/me")),
        "LOCALAPPDATA" => Some("/local".into()),
        "APPDATA" => Some("/roaming".into()),
        // Relative, which the specification says to ignore.
        "XDG_DATA_HOME" => Some("data".into()),
        _ => None,
    };
    let of = |os| Layout::new(os, None, &folders).unwrap();
    assert_eq!(of(Os::Mac).items, [PathBuf::from("/home/me/Applications/NodeCraft Dev.app")]);
    let linux = of(Os::Linux);
    assert_eq!(
        (linux.app.as_path(), linux.cli.as_path()),
        (Path::new("/home/me/.local/bin/nodecraft-dev"), Path::new("/home/me/.local/bin/nodecraft-cli-dev"))
    );
    assert!(linux.items.contains(&format!("/home/me/.local/share/applications/{APP_ID}.desktop").into()));
    let windows = of(Os::Windows);
    assert_eq!(windows.items, [PathBuf::from("/local/Programs/NodeCraft Dev"), "/roaming/Microsoft/Windows/Start Menu/Programs/NodeCraft Dev.lnk".into()]);
    assert_eq!(settings_folder(Os::Mac, &folders), "/home/me/Library/Application Support/nodecraft-dev");
    assert_eq!(settings_folder(Os::Linux, &folders), "/home/me/.config/nodecraft-dev");
    for os in SYSTEMS {
        assert!(Layout::new(os, None, &|_| None).is_err());
        let there = layout_in(os, Path::new("/there"));
        assert!(there.items.iter().all(|item| item.starts_with("/there")), "--dest holds all of it: {:?}", there.items);
        assert!(there.items.iter().any(|item| there.app.starts_with(item)) && there.items.iter().any(|item| there.cli.starts_with(item)));
    }
}

#[test]
fn the_bundle_has_its_own_identity_and_leaves_the_file_type_to_the_release() {
    let template = fs::read_to_string(repo().join("packaging/macos/Info.plist.in")).unwrap();
    let plist = info_plist(&template, "1.2.3-rc.1", "abc123456-dirty").unwrap();
    let is = |key: &str, value: &str| assert_eq!(plist_string(&plist, key).as_deref(), Some(value), "{key}");
    is("CFBundleIdentifier", APP_ID);
    is("CFBundleName", APP_NAME);
    is("CFBundleDisplayName", APP_NAME);
    is("CFBundleExecutable", APP_NAME);
    is("CFBundleShortVersionString", "1.2.3");
    is("NodeCraftVersion", "1.2.3-rc.1");
    is("NodeCraftBuildCommit", "abc123456-dirty");
    is("LSHandlerRank", "Alternate");
    is("UTTypeIdentifier", "io.github.cyphernaught0x.nodecraft.project");
    assert!(plist.contains("UTImportedTypeDeclarations") && !plist.contains("UTExportedTypeDeclarations"));
    assert!(!plist.contains("@VERSION@") && !plist.contains("@SHORT_VERSION@") && !plist.contains("Owner"));

    // A template that no longer has what is changed stops the install rather than claim the type.
    for gone in ["UTExportedTypeDeclarations", "LSHandlerRank", "CFBundleIdentifier"] {
        assert!(info_plist(&template.replace(gone, "Else"), "1.0.0", "a").is_err(), "{gone}");
    }
    assert!(info_plist(&format!("{template}<key>LSHandlerRank</key>"), "1.0.0", "a").is_err(), "twice");
    assert_eq!(plist_string("<key>A</key><true/><key>B</key><string>b</string>", "A"), None);
}

#[test]
fn the_desktop_entry_is_its_own_and_opens_no_files_by_default() {
    let release = fs::read_to_string(repo().join("packaging/linux/io.github.cyphernaught0x.nodecraft.desktop")).unwrap();
    let entry = desktop_entry(&release, Path::new("/home/me/a b$c%/nodecraft-dev")).unwrap();
    let lines: Vec<&str> = entry.lines().collect();
    assert_eq!(lines.first(), Some(&"[Desktop Entry]"));
    for line in [
        "Name=NodeCraft Dev",
        r#"Exec="/home/me/a b\\$c%%/nodecraft-dev" %F"#,
        "TryExec=/home/me/a b$c%/nodecraft-dev",
        "Icon=io.github.cyphernaught0x.nodecraft.dev",
        "StartupWMClass=io.github.cyphernaught0x.nodecraft.dev",
    ] {
        assert!(lines.contains(&line), "{line} isn't in\n{entry}");
    }
    assert!(!entry.contains("MimeType") && !entry.contains("x-nodecraft"));
    assert!(desktop_entry("[Desktop Entry]\nName=NodeCraft\n", Path::new("/a")).is_err());
    assert!(desktop_entry(&release, Path::new("/a\nExec=b")).is_err());
}

#[test]
fn an_install_replaces_an_install_and_nothing_else() {
    for os in SYSTEMS {
        let dir = tempfile::tempdir().unwrap();
        let layout = layout_in(os, dir.path());
        assert!(!layout.installed().unwrap());
        make_install(&layout, here, "old");
        write(&dir.path().join("mine.txt"), "kept");
        assert!(layout.installed().unwrap());
        make_install(&layout, staged, "new");
        assert_eq!(swap(&layout.items, false), Ok(vec![]));
        let after = tree(dir.path());
        assert_eq!(after.len(), layout.items.len() + 1, "{after:?}");
        assert!(after.iter().all(|(path, text)| text.ends_with("new") || path.ends_with("mine.txt")), "{after:?}");

        assert_eq!(swap(&layout.items, true), Ok(vec![]));
        assert_eq!(tree(dir.path()).into_keys().collect::<Vec<_>>(), [dir.path().join("mine.txt")], "{os:?}");
        assert!(!layout.installed().unwrap());
    }
}

#[test]
fn a_swap_that_fails_puts_everything_back() {
    for os in SYSTEMS {
        let dir = tempfile::tempdir().unwrap();
        let layout = layout_in(os, dir.path());
        make_install(&layout, here, "old");
        let before = tree(dir.path());
        make_install(&layout, staged, "new");
        // The last item has no new copy, so all the others are in already when it fails.
        swap::remove(&staged(layout.items.last().unwrap())).unwrap();
        {
            let _staging = Staging(&layout.items);
            let error = swap(&layout.items, false).unwrap_err();
            assert!(error.contains("nothing was changed"), "{error}");
        }
        assert_eq!(tree(dir.path()), before, "{os:?}");
    }
}

#[test]
fn a_killed_run_is_cleared_up_after() {
    let dir = tempfile::tempdir().unwrap();
    let layout = layout_in(Os::Linux, dir.path());
    make_install(&layout, here, "old");
    let before = tree(dir.path());
    let (first, second) = (&layout.items[0], &layout.items[1]);
    // Killed between the two renames of the first, with the second not begun.
    fs::rename(first, aside(first)).unwrap();
    write(&staged(first).join(MARKER), "half");
    write(&staged(second), "half");
    recover(&layout.items).unwrap();
    assert_eq!(tree(dir.path()), before);
    // Killed before the old copy was removed: the new one stays.
    write(&aside(second), "older");
    recover(&layout.items).unwrap();
    assert_eq!(tree(dir.path()), before);
}

/// Killed at any point, an uninstall leaves something the next run can go on from: the whole install
/// or nothing, never a remnant that isn't recognised as ours.
#[test]
fn a_killed_uninstall_is_undone_or_finished() {
    for os in SYSTEMS {
        let count = layout_in(os, Path::new("/")).items.len();
        // `n` items set aside, then those marked as gone, then those deleted, one per step.
        for n in 0..=count * 3 {
            let dir = tempfile::tempdir().unwrap();
            let layout = layout_in(os, dir.path());
            make_install(&layout, here, "old");
            let before = tree(dir.path());
            for item in layout.items.iter().take(n) {
                fs::rename(item, aside(item)).unwrap();
            }
            for item in layout.items.iter().take(n.saturating_sub(count)) {
                fs::rename(aside(item), gone(item)).unwrap();
            }
            for item in layout.items.iter().take(n.saturating_sub(count * 2)) {
                swap::remove(&gone(item)).unwrap();
            }
            recover(&layout.items).unwrap();
            let whole = n <= count;
            assert_eq!(tree(dir.path()), if whole { before } else { Default::default() }, "{os:?} killed after {n}");
            assert_eq!(layout.installed(), Ok(whole));
            assert_eq!(swap(&layout.items, true), Ok(vec![]));
            assert!(tree(dir.path()).is_empty());
        }
    }
}

#[test]
fn an_uninstall_that_fails_late_puts_everything_back() {
    let dir = tempfile::tempdir().unwrap();
    let layout = layout_in(Os::Linux, dir.path());
    make_install(&layout, here, "old");
    let before = tree(dir.path());
    // A folder with something in it, which the last file can't be renamed to.
    let blocked = gone(layout.items.last().unwrap());
    write(&blocked.join("file"), "x");
    assert!(swap(&layout.items, true).unwrap_err().contains("nothing was changed"));
    fs::remove_dir_all(blocked).unwrap();
    assert_eq!(tree(dir.path()), before);
}

/// The old copy can't be deleted, as a locked file in it does on macOS.
#[cfg(unix)]
#[test]
fn an_uninstall_that_cannot_delete_all_does_not_come_back() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let layout = layout_in(Os::Mac, dir.path());
    make_install(&layout, here, "old");
    let locked = |item: &Path, mode| fs::set_permissions(item.join("Contents/locked"), fs::Permissions::from_mode(mode)).unwrap();
    let item = &layout.items[0];
    write(&item.join("Contents/locked/file"), "x");
    locked(item, 0o555);
    let warnings = swap(&layout.items, true).unwrap();
    if warnings.is_empty() {
        return; // root deletes it all the same
    }
    assert!(!item.exists());
    assert!(recover(&layout.items).is_err() && !item.exists(), "said again, not brought back");
    locked(&gone(item), 0o755);
    recover(&layout.items).unwrap();
    assert!(tree(dir.path()).is_empty() && !layout.installed().unwrap());
}

/// Settings are never in what an update or uninstall removes, wherever the system's folders are.
#[test]
fn settings_are_never_part_of_an_install() {
    let dir = tempfile::tempdir().unwrap();
    let one = |_: &str| Some(dir.path().to_path_buf());
    for os in SYSTEMS {
        let layout = Layout::new(os, None, &one).unwrap();
        let settings = PathBuf::from(settings_folder(os, &one));
        assert!(layout.items.iter().all(|item| !settings.starts_with(item) && !item.starts_with(&settings)), "{os:?}");
    }
    // A portable copy's, in the folder that is replaced as a whole.
    for os in [Os::Linux, Os::Windows] {
        let layout = layout_in(os, &dir.path().join(format!("{os:?}")));
        make_install(&layout, here, "old");
        write(&layout.items[0].join("config-dev/config.toml"), "mine");
        let before = tree(dir.path());
        for refused in [uninstall(&layout), put_in(&fake(dir.path()), &layout).map(drop)] {
            assert!(refused.unwrap_err().contains("config-dev isn't part of NodeCraft Dev"), "{os:?}");
        }
        assert_eq!(tree(dir.path()), before);
    }
}

#[test]
fn what_is_not_a_dev_install_is_never_replaced_or_removed() {
    for os in SYSTEMS {
        let dir = tempfile::tempdir().unwrap();
        let layout = layout_in(os, dir.path());
        // Something of that name without the marker, and the release's own bundle.
        write(&layout.items[0].join("Contents/Info.plist"), "<key>CFBundleIdentifier</key><string>io.github.cyphernaught0x.nodecraft</string>");
        let before = tree(dir.path());
        for refused in [layout.installed().map(drop), uninstall(&layout), put_in(&fake(dir.path()), &layout).map(drop)] {
            assert!(refused.unwrap_err().contains("isn't an install of NodeCraft Dev"), "{os:?}");
        }
        assert_eq!(tree(dir.path()), before);
    }
    // Only one of the files, as a program of the same name would be.
    let dir = tempfile::tempdir().unwrap();
    let layout = layout_in(Os::Linux, dir.path());
    write(&layout.app, "someone's");
    assert!(uninstall(&layout).is_err() && layout.app.exists());
}

fn fake(root: &Path) -> Source<'_> {
    Source { root, app: root.join("no-app"), cli: root.join("no-cli"), version: "1.0.0".into(), commit: "abc".into() }
}

#[cfg(unix)]
#[test]
fn symbolic_links_are_refused_wherever_they_stand() {
    use std::os::unix::fs::symlink;
    for os in SYSTEMS {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real"), dir.path().join("link"));
        make_install(&layout_in(os, &real), here, "old");
        let before = tree(&real);
        symlink(&real, &link).unwrap();
        // The folder itself, also with a slash that would follow it.
        for dest in [link.clone(), PathBuf::from(format!("{}/", link.display())), PathBuf::from(format!("{}/.", link.display()))] {
            let error = uninstall(&layout_in(os, &dest)).unwrap_err();
            assert!(error.contains("is a symbolic link"), "{error}");
        }
        // One item of an install elsewhere, dangling or not.
        for target in [layout_in(os, &real).items[0].clone(), dir.path().join("nowhere")] {
            let place = dir.path().join("place");
            let layout = layout_in(os, &place);
            fs::create_dir_all(layout.items[0].parent().unwrap()).unwrap();
            symlink(target, &layout.items[0]).unwrap();
            assert!(uninstall(&layout).is_err() && put_in(&fake(dir.path()), &layout).is_err());
            fs::remove_dir_all(place).unwrap();
        }
        assert_eq!(tree(&real), before);
    }
    // A folder on the way to an item.
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("elsewhere")).unwrap();
    symlink(dir.path().join("elsewhere"), dir.path().join("share")).unwrap();
    assert!(layout_in(Os::Linux, dir.path()).refuse_links().is_err());
}

#[test]
fn a_failure_while_staging_leaves_the_old_install_and_no_leftovers() {
    for os in SYSTEMS {
        let dir = tempfile::tempdir().unwrap();
        let layout = layout_in(os, dir.path());
        make_install(&layout, here, "old");
        let before = tree(dir.path());
        // The programs to copy aren't there.
        assert!(put_in(&fake(&repo()), &layout).is_err());
        assert_eq!(tree(dir.path()), before, "{os:?}");
        assert!(layout.items.iter().all(|item| !exists(&staged(item)).unwrap() && !exists(&aside(item)).unwrap()));
    }
}

#[test]
fn a_whole_linux_install_is_staged_replaced_and_removed() {
    let dir = tempfile::tempdir().unwrap();
    let programs = dir.path().join("built");
    write(&programs.join("nodecraft"), "app");
    write(&programs.join("nodecraft-cli"), "cli");
    let root = repo();
    let source = Source { app: programs.join("nodecraft"), cli: programs.join("nodecraft-cli"), ..fake(&root) };
    let place = dir.path().join("place");
    let layout = layout_in(Os::Linux, &place);
    assert_eq!(put_in(&source, &layout), Ok(false));
    assert!(layout.items.iter().all(|item| item.exists()), "every item, the icons included");
    assert_eq!((fs::read_to_string(&layout.app).unwrap(), fs::read_to_string(&layout.cli).unwrap()), ("app".into(), "cli".into()));
    write(&source.app, "app 2");
    assert_eq!(put_in(&source, &layout), Ok(true));
    assert_eq!(fs::read_to_string(&layout.app).unwrap(), "app 2");
    uninstall(&layout).unwrap();
    assert!(layout.items.iter().all(|item| !item.exists()));
    // Nothing to do is no error, and makes no folder.
    uninstall(&layout).unwrap();
    uninstall(&layout_in(Os::Linux, &dir.path().join("never"))).unwrap();
    assert!(!dir.path().join("never").exists());
}

#[test]
fn two_installs_in_one_place_wait_for_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let layout = layout_in(Os::Linux, dir.path());
    let held = lock(&layout).unwrap();
    assert!(lock(&layout).unwrap_err().contains("another install-dev"));
    drop(held);
    assert!(lock(&layout).is_ok());
    // Another place has its own lock, on Windows too.
    let other = tempfile::tempdir().unwrap();
    let _held = lock(&layout).unwrap();
    assert!(lock(&layout_in(Os::Linux, other.path())).is_ok());
    assert_ne!(lock_file(dir.path()), lock_file(other.path()));
    assert_eq!(lock_file(Path::new("C:/Dev")), lock_file(Path::new("c:/dev")));
}

#[test]
fn a_release_build_is_never_taken_for_a_dev_one() {
    assert!(is_dev("nodecraft 1.2.3 (NodeCraft Dev, abc123456-dirty, 2026-12-26)\n", "nodecraft", "1.2.3"));
    for (said, name) in [
        ("nodecraft 1.2.3 (abc, 2026-12-26)", "nodecraft"),
        ("nodecraft 1.2.3 (dev build)", "nodecraft"),
        ("nodecraft 1.2.4 (NodeCraft Dev)", "nodecraft"),
        ("nodecraft-cli 1.2.3 (NodeCraft Dev)", "nodecraft"),
        ("", "nodecraft"),
    ] {
        assert!(!is_dev(said, name, "1.2.3"), "{said}");
    }
}

#[test]
fn cargo_says_where_the_programs_are() {
    let messages = r#"{"reason":"compiler-artifact","target":{"name":"nodecraft-engine"},"executable":null}
not json
{"reason":"compiler-artifact","target":{"name":"nodecraft"},"executable":"/t/release/nodecraft"}
{"reason":"build-finished","success":true}"#;
    assert_eq!(executable(messages, "nodecraft"), Some("/t/release/nodecraft".into()));
    assert_eq!(executable(messages, "nodecraft-engine"), None);
    assert_eq!(executable(messages, "nodecraft-cli"), None);
}

/// Only macOS asks `ps`, and paths like its own aren't absolute on Windows.
#[cfg(unix)]
#[test]
fn a_running_copy_is_found_by_its_path_or_a_relative_one() {
    let app = Path::new("/a b/NodeCraft Dev.app/Contents/MacOS/NodeCraft Dev");
    for running in ["/a b/NodeCraft Dev.app/Contents/MacOS/NodeCraft Dev", "./NodeCraft Dev", "NodeCraft Dev", "MacOS/NodeCraft Dev"] {
        assert!(listed(&format!("/sbin/launchd\n{running}\n"), &[app]), "{running}");
    }
    assert!(!listed("/Applications/NodeCraft.app/Contents/MacOS/NodeCraft\n/other/NodeCraft Dev\n./NodeCraft\n-zsh\n\n", &[app]));
}

#[test]
fn dates_are_civil() {
    for (days, said) in [(0, "1970-01-01"), (59, "1970-03-01"), (11_016, "2000-02-29"), (20_813, "2026-12-26"), (20_818, "2026-12-31")] {
        assert_eq!(date(days), said);
    }
}

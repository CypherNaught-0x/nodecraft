use super::super::{InterfaceSize, MediaSettings, ScrollAction, Theme, open, peek_at};
use super::*;

fn window(dir: &Path) -> SettingsStore {
    open(Location::Dir(dir.to_path_buf())).0
}

fn text(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("config.toml")).unwrap()
}

/// The case the upstream store loses: a window that was opened earlier writes its old values.
#[test]
fn two_windows_keep_what_the_other_changed() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("config.toml"), "schema_version = 2\n# mine\n[appearance]\ntheme = \"dark\"\nfuture = 3\n[plugins]\nx = 1\n").unwrap();
    let (mut a, mut b) = (window(dir.path()), window(dir.path()));
    a.update(|s| {
        s.appearance.theme = Theme::Light;
        s.budgets.total_usd_cents = Some(500);
    });
    a.flush().unwrap();
    b.update(|s| s.canvas.scroll = ScrollAction::Zoom);
    b.flush().unwrap();
    let saved = peek_at(dir.path());
    assert_eq!((saved.appearance.theme, saved.canvas.scroll, saved.budgets.total_usd_cents), (Theme::Light, ScrollAction::Zoom, Some(500)));
    assert!(b.take_merged().is_some_and(|before| before.appearance.theme == Theme::Dark) && b.take_merged().is_none(), "said once, with what it was");
    assert_eq!(b.get(), &saved, "and the other window has it now too");
    let text = text(dir.path());
    assert!(["# mine", "future = 3", "[plugins]"].iter().all(|kept| text.contains(kept)), "{text}");

    // The first window hasn't looked since. It does when it's asked to, and then has nothing to save.
    assert_eq!(a.get().canvas.scroll, ScrollAction::Pan);
    a.refresh();
    assert!(a.take_merged().is_some());
    assert_eq!(a.get(), &saved);
    assert!(matches!(a.tick(Instant::now()).status, SaveStatus::Idle));
    a.refresh();
    assert!(a.take_merged().is_none(), "nothing new");
}

#[test]
fn what_both_changed_is_the_later_windows_and_lists_keep_both() {
    let dir = tempfile::tempdir().unwrap();
    let path = |n: u32| std::env::temp_dir().join(format!("public-{n}.ncraft")).to_str().unwrap().to_owned();
    let mut first = window(dir.path());
    first.update(|s| s.projects.remember(&path(1)));
    first.flush().unwrap();
    let (mut a, mut b) = (window(dir.path()), window(dir.path()));
    a.update(|s| {
        s.appearance.theme = Theme::Light;
        s.canvas.zoom_speed = 2.0;
        s.projects.remember(&path(2));
        s.projects.forget(&path(1));
        s.keys.accounts = vec!["openai".into()];
    });
    a.flush().unwrap();
    b.update(|s| {
        s.canvas.zoom_speed = 3.0;
        s.projects.remember(&path(3));
        s.keys.accounts = vec!["fal".into()];
    });
    b.flush().unwrap();
    let saved = peek_at(dir.path());
    assert_eq!((saved.appearance.theme, saved.canvas.zoom_speed), (Theme::Light, 3.0));
    assert_eq!(saved.projects.recent, [path(3), path(2)], "one was added by each, and one removed");
    assert_eq!(saved.keys.accounts, ["fal", "openai"]);
}

/// Each may have saved a key, and an older window's file has no such times: the other hears of both.
#[test]
fn when_a_key_was_changed_is_kept_from_both_windows() {
    let dir = tempfile::tempdir().unwrap();
    let (mut a, mut b) = (window(dir.path()), window(dir.path()));
    let listed = || vec!["openai".to_owned(), "fal".into(), "runway".into()];
    a.update(|s| {
        s.keys.accounts = listed();
        s.keys.note_changed("openai", 5);
        s.keys.note_changed("fal", 9);
    });
    a.flush().unwrap();
    b.update(|s| {
        s.keys.accounts = listed();
        s.keys.note_changed("runway", 6);
        s.keys.note_changed("fal", 7);
    });
    b.flush().unwrap();
    let both = [("fal".to_owned(), 9), ("openai".into(), 5), ("runway".into(), 6)];
    assert_eq!(peek_at(dir.path()).keys.changed, both.into());
    assert!(!text(dir.path()).contains("sk-"), "when, and nothing of the key");
}

/// Upstream writes what there is and leaves the rest of the file alone, so a cleared address or path
/// was back at the next start.
#[test]
fn what_is_cleared_leaves_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let program = std::env::temp_dir().join("public-ffmpeg");
    std::fs::write(dir.path().join("config.toml"), "schema_version = 2\n[media]\nfuture = 3\n[providers.base_urls]\nold = \"http://127.0.0.1:1\"\n").unwrap();
    let (mut a, mut b) = (window(dir.path()), window(dir.path()));
    a.update(|s| {
        s.media.ffmpeg = Some(program.clone());
        s.media.ffprobe = Some(program.clone());
        s.budgets.total_usd_cents = Some(500);
        s.providers.base_urls.insert("new".into(), "http://127.0.0.1:2".into());
    });
    a.flush().unwrap();
    b.refresh();
    a.update(|s| {
        s.media.ffmpeg = None;
        s.budgets.total_usd_cents = None;
        s.providers.base_urls.remove("old");
    });
    a.flush().unwrap();
    let saved = peek_at(dir.path());
    assert_eq!((&saved.media.ffmpeg, &saved.media.ffprobe, saved.budgets.total_usd_cents), (&None, &Some(program.clone()), None));
    assert_eq!(saved.providers.base_urls.keys().collect::<Vec<_>>(), ["new"]);
    assert!(text(dir.path()).contains("future = 3"), "{}", text(dir.path()));
    // The other window neither brings it back nor keeps using it.
    b.update(|s| s.canvas.zoom_speed = 2.0);
    b.flush().unwrap();
    assert_eq!(b.get().media.ffmpeg, None);
    let saved = peek_at(dir.path());
    assert_eq!((saved.media.ffmpeg, saved.canvas.zoom_speed), (None, 2.0));
}

/// A file a newer build wrote is left as it is.
#[test]
fn clearing_a_value_never_touches_a_newer_file() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = window(dir.path());
    a.update(|s| s.budgets.total_usd_cents = Some(500));
    a.flush().unwrap();
    let newer = "schema_version = 999\n[budgets]\ntotal_usd_cents = 500\n";
    std::fs::write(dir.path().join("config.toml"), newer).unwrap();
    a.update(|s| s.budgets.total_usd_cents = None);
    assert!(a.flush().is_err());
    assert_eq!(text(dir.path()), newer);
}

/// What was changed and not saved yet stays when the file is looked at, and is saved after.
#[test]
fn a_look_at_the_file_keeps_what_is_waiting() {
    let dir = tempfile::tempdir().unwrap();
    let (mut a, mut b) = (window(dir.path()), window(dir.path()));
    a.update(|s| s.canvas.zoom_speed = 2.0);
    b.update(|s| {
        s.canvas.zoom_speed = 4.0;
        s.appearance.interface_size = InterfaceSize::from_percent(120.0).unwrap();
    });
    b.flush().unwrap();
    a.refresh();
    assert_eq!((a.get().canvas.zoom_speed, a.get().appearance.interface_size.percent()), (2.0, 120));
    let pending = a.tick(Instant::now());
    assert!(matches!(pending.status, SaveStatus::Pending) && pending.next_deadline.is_some());
    assert!(matches!(a.tick(Instant::now() + Duration::from_secs(5)).status, SaveStatus::Saved));
    assert_eq!(peek_at(dir.path()).canvas.zoom_speed, 2.0);
}

/// A damaged file, one with an invalid section, a missing one or a newer build's is no reason to
/// drop what a window has.
#[test]
fn a_file_that_cannot_be_used_whole_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = window(dir.path());
    a.update(|s| {
        s.budgets.total_usd_cents = Some(100);
        s.providers.install_salt = "salt".into();
    });
    a.flush().unwrap();
    for bad in [
        "",
        "\n",
        "# mine\n",
        "not [ toml",
        "schema_version = 2\n[budgets]\ntotal_usd_cents = 900\n[appearance]\ntheme = \"purple\"\n",
        "schema_version = 99\n",
    ] {
        std::fs::write(dir.path().join("config.toml"), bad).unwrap();
        a.refresh();
        assert_eq!(a.get().budgets.total_usd_cents, Some(100), "{bad}");
        assert_eq!(a.get().providers.install_salt, "salt", "{bad}");
        assert!(a.take_merged().is_none());
    }
    std::fs::remove_file(dir.path().join("config.toml")).unwrap();
    a.refresh();
    assert_eq!(a.get().budgets.total_usd_cents, Some(100));
    a.update(|s| s.canvas.zoom_speed = 2.0);
    a.flush().unwrap();
    assert_eq!(peek_at(dir.path()).budgets.total_usd_cents, Some(100), "and the file is made again, with everything");
}

/// An empty file is one an editor or a full disk cut off: the next save writes everything again.
#[test]
fn an_emptied_file_is_filled_again_by_the_next_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = window(dir.path());
    a.update(|s| {
        s.budgets.total_usd_cents = Some(100);
        s.providers.install_salt = "salt".into();
        s.keys.accounts = vec!["fal".into()];
    });
    a.flush().unwrap();
    std::fs::write(dir.path().join("config.toml"), "\n").unwrap();
    a.update(|s| s.canvas.zoom_speed = 2.0);
    a.flush().unwrap();
    assert_eq!(&peek_at(dir.path()), a.get());
    assert_eq!((a.get().budgets.total_usd_cents, a.get().canvas.zoom_speed), (Some(100), 2.0));
}

/// Without its salt ComfyUI is off in this window, so one that is gone from the file isn't taken over.
#[test]
fn a_salt_that_left_the_file_stays_here() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = window(dir.path());
    a.update(|s| s.providers.install_salt = "salt".into());
    a.flush().unwrap();
    std::fs::write(dir.path().join("config.toml"), "schema_version = 2\n[appearance]\ntheme = \"light\"\n").unwrap();
    a.refresh();
    assert_eq!((a.get().appearance.theme, a.get().providers.install_salt.as_str()), (Theme::Light, "salt"));
    a.update(|s| s.canvas.zoom_speed = 2.0);
    a.flush().unwrap();
    assert_eq!(peek_at(dir.path()).providers.install_salt, "salt");
}

/// Both windows open a project while the list is full: neither falls out, the oldest do.
#[test]
fn a_full_list_of_recent_projects_keeps_what_each_window_opened() {
    let dir = tempfile::tempdir().unwrap();
    let path = |n: usize| std::env::temp_dir().join(format!("public-{n}.ncraft")).to_str().unwrap().to_owned();
    let paths = |numbers: &[usize]| numbers.iter().map(|n| path(*n)).collect::<Vec<_>>();
    let recent = || peek_at(dir.path()).projects.recent;
    let mut first = window(dir.path());
    first.update(|s| (1..=ProjectSettings::MAX_RECENT).rev().for_each(|n| s.projects.remember(&path(n))));
    first.flush().unwrap();
    let (mut a, mut b) = (window(dir.path()), window(dir.path()));
    a.update(|s| s.projects.remember(&path(20)));
    a.flush().unwrap();
    b.update(|s| s.projects.remember(&path(21)));
    b.flush().unwrap();
    assert_eq!(recent(), paths(&[21, 20, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]));

    // One that was in the list already and is opened again counts as opened too, and one that is
    // removed here stays away.
    a.refresh();
    a.update(|s| s.projects.remember(&path(30)));
    a.flush().unwrap();
    b.update(|s| {
        s.projects.forget(&path(1));
        s.projects.remember(&path(5));
    });
    b.flush().unwrap();
    assert_eq!(recent(), paths(&[5, 30, 21, 20, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13]));
}

/// Many windows at once, each with a change of its own: the file is whole at every moment, and
/// ends with all of them.
#[test]
fn windows_saving_at_once_lose_nothing() {
    let dir = tempfile::tempdir().unwrap();
    window(dir.path()).flush().unwrap();
    let account = |n: usize| format!("p{n}");
    let windows: Vec<_> = (0..4).map(|_| window(dir.path())).collect();
    std::thread::scope(|scope| {
        for (n, mut store) in windows.into_iter().enumerate() {
            let dir = dir.path();
            scope.spawn(move || {
                store.update(|s| s.keys.accounts.push(account(n)));
                store.flush().unwrap();
                craft_settings::document::parse(&text(dir)).unwrap();
            });
        }
    });
    let mut saved = peek_at(dir.path()).keys.accounts;
    saved.sort();
    assert_eq!(saved, (0..4).map(account).collect::<Vec<_>>());
}

/// A window that hangs while it saves doesn't keep the others from saving.
#[test]
fn a_lock_nobody_gives_back_does_not_stop_a_save() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = window(dir.path());
    let held = lock(dir.path()).unwrap();
    store.update(|s| s.media = MediaSettings { ffmpeg: Some(dir.path().join("ffmpeg")), ffprobe: None });
    store.flush().unwrap();
    drop(held);
    assert_eq!(peek_at(dir.path()).media.ffmpeg, Some(dir.path().join("ffmpeg")));
}

/// Saving the caps again repairs a file that can't be read, though none of them changed (#1239).
#[test]
fn a_repair_writes_everything_though_nothing_changed() {
    let dir = tempfile::tempdir().unwrap();
    let mut a = window(dir.path());
    a.update(|s| s.budgets.total_usd_cents = Some(100));
    a.repair().unwrap();
    let whole = text(dir.path());
    for broken in ["", "[budgets\n"] {
        std::fs::write(dir.path().join("config.toml"), broken).unwrap();
        assert!(super::super::budgets_at(dir.path()).is_err());
        a.repair().unwrap();
        assert_eq!(super::super::budgets_at(dir.path()).unwrap().total_usd_cents, Some(100), "{broken:?}");
        assert_eq!(peek_at(dir.path()), *a.get());
    }
    let before = text(dir.path());
    a.repair().unwrap();
    assert_eq!((text(dir.path()), whole.contains("total_usd_cents")), (before, true), "one that can be read stays as it is");
}

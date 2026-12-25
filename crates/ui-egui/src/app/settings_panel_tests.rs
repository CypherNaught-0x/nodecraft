//! The Settings panel, driven with the pointer and the keyboard: how it opens, that every change
//! counts at once and is kept, what an agent may not touch, two windows, and the media tools.
use super::tools::{Found, Source, Tool};
use super::*;
use crate::app::panel_check::check_open_panels;
use crate::app::shell::dock::Dockable;
use crate::app::topbar_tests::{open_entry, reveal};
use crate::theme::ThemeKind;
use egui::accesskit::{Role, Toggled};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use nodecraft_engine::settings::schema::{AGENTS_MAY_SET, SETTINGS};
use nodecraft_engine::settings::{Location, MediaSettings, SettingsStore};
use nodecraft_engine::update_check::UpdateChannel;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};

type Window = Harness<'static, NodeCraftApp>;

fn store(dir: &Path) -> SettingsStore {
    nodecraft_engine::settings::open(Location::Dir(dir.to_path_buf())).0
}

/// What a desktop host makes of `app`: a settings file in `dir`, and a way to look for the tools.
fn hosted(mut app: NodeCraftApp, dir: &Path, find: tools::FindTools) -> NodeCraftApp {
    app.store = Some(store(dir));
    app.set_media_tool_finder(find);
    app
}

fn none() -> tools::FindTools {
    Arc::new(|_: &MediaSettings| Found::default())
}

fn window(app: NodeCraftApp, size: Vec2) -> Window {
    let mut h = Harness::builder().with_size(size).with_max_steps(120).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    h
}

/// A desktop window with a settings file in `dir` and the panel open.
fn opened(dir: &Path, find: tools::FindTools) -> Window {
    opened_in(Vec2::new(1200.0, 850.0), dir, find)
}

fn opened_in(size: Vec2, dir: &Path, find: tools::FindTools) -> Window {
    let mut h = window(hosted(NodeCraftApp::headless().unwrap(), dir, find), size);
    press_comma(&mut h);
    assert!(h.state().settings.open);
    h
}

fn press_comma(h: &mut Window) {
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Comma);
    settle(h);
}

/// Runs until the window comes to rest. The ring beside "Checking…" turns until a thread is done, which
/// on a slow computer takes longer than the frames `run` allows.
fn settle(h: &mut Window) {
    h.run_steps(2);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while h.state().settings.tools.looking() {
        assert!(std::time::Instant::now() < deadline, "the check never ended");
        std::thread::sleep(std::time::Duration::from_millis(1));
        h.step();
    }
    h.run();
}

/// Scrolls the control into view and clicks it.
fn click(h: &mut Window, role: Role, name: &str) {
    h.get_by_role_and_label(role, name).scroll_to_me();
    h.run_steps(24);
    h.get_by_role_and_label(role, name).click();
    settle(h);
}

fn saved(h: &mut Window, dir: &Path) -> NodeCraftSettings {
    h.state_mut().store.as_mut().unwrap().flush().unwrap();
    store(dir).get().clone()
}

fn resets(h: &Window) -> usize {
    h.query_all_by_role(Role::Button).filter(|node| node.accesskit_node().label().is_some_and(|name| name.starts_with("Reset "))).count()
}

fn set(h: &mut Window, name: &str, value: Json) -> Result<Json, nodecraft_types::Error> {
    let done = h.state_mut().session.dispatch(SET, &json!({"name": name, "value": value}));
    h.run();
    done.map(|_| json!(null))
}

#[test]
fn it_opens_from_the_menu_the_palette_and_the_keyboard() {
    let mut h = window(NodeCraftApp::headless().unwrap(), Vec2::new(1200.0, 850.0));
    reveal(&mut h, "Settings (Ctrl+,)");
    open_entry(&mut h, "Settings (Ctrl+,)");
    h.run();
    assert!(h.state().settings.open && !h.state().files.menu_open());
    assert_eq!(h.state().shell.dock.holder(), Some(Dockable::Settings), "it stands in the one dock");
    h.get_by_role_and_label(Role::Button, "Close window").click();
    h.run();
    assert!(!h.state().settings.open);

    let entries = h.state().palette_entries();
    let entry = entries.iter().find(|entry| entry.target == palette::Target::Command("view.settings")).unwrap();
    assert_eq!(entry.label, "Settings");
    // The old names stay, and the command that only reads has no place there.
    for name in ["Larger interface", "Smaller interface", "Reset interface size"] {
        assert!(entries.iter().any(|entry| entry.label == name), "{name}");
    }
    assert!(!entries.iter().any(|entry| entry.target == palette::Target::Command("settings.get")));
    h.state_mut().dispatch_palette_command("view.settings");
    h.run();
    assert!(h.state().settings.open);

    h.state_mut().settings.open = false;
    h.run();
    press_comma(&mut h);
    assert!(h.state().settings.open);
    // Asked for again it stays, as every panel does.
    press_comma(&mut h);
    assert!(h.state().settings.open);
}

#[test]
fn its_key_works_from_a_text_field_and_types_nothing() {
    let mut h = window(NodeCraftApp::headless().unwrap(), Vec2::new(1200.0, 850.0));
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
    h.run();
    assert!(h.state().search.open && h.ctx.text_edit_focused());
    press_comma(&mut h);
    assert!(h.state().settings.open);
    assert!(!h.state().search.query.contains(','));
}

/// Every setting has its row with its name, its sentence and its control, and only what does
/// something here is there.
#[test]
fn every_setting_has_its_row() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = opened(dir.path(), none());
    let names: Vec<_> = h.state().settings.desk.offered().map(|setting| setting.name).collect();
    assert_eq!(names, SETTINGS.iter().map(|setting| setting.name).collect::<Vec<_>>());
    for setting in SETTINGS {
        assert!(h.query_all_by_label(setting.about).next().is_some(), "{}: its sentence", setting.name);
    }
    for section in Section::ALL {
        let has = SETTINGS.iter().any(|setting| setting.section == section);
        assert_eq!(h.query_all_by_label(section.title()).next().is_some(), has, "{section:?}: a heading only over rows");
    }
    assert_eq!(resets(&h), 0, "nothing was changed");
    check_open_panels(&h, "settings");

    // Without a settings file and a way to look for tools, as in the browser and in a test.
    h.state_mut().settings.tools = Default::default();
    h.state_mut().store = None;
    h.run();
    let left: Vec<_> = h.state().settings.desk.offered().collect();
    assert!(left.iter().all(|setting| setting.web) && left.len() == SETTINGS.iter().filter(|setting| setting.web).count());
    assert!(h.query_by_label("Updates").is_none() && h.query_by_label("Media tools").is_none());
    assert!(h.query_all_by_label_contains("no settings file").next().is_some(), "it says that nothing is kept");
}

#[test]
fn changes_count_at_once_are_kept_and_can_be_reset() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = opened(dir.path(), none());

    click(&mut h, Role::Button, "Light");
    assert_eq!((h.state().theme, theme::applied(&h.ctx)), (ThemeKind::Light, Some(ThemeKind::Light)));
    click(&mut h, Role::Button, "Less");
    assert_eq!(h.state().look.motion(), nodecraft_engine::settings::Motion::Less);
    click(&mut h, Role::Button, "Raise interface size");
    assert!((h.ctx.zoom_factor() - 1.1).abs() < 1e-4, "{}", h.ctx.zoom_factor());
    click(&mut h, Role::Button, "Zooms");
    click(&mut h, Role::Button, "Raise zoom speed");
    assert_eq!((h.state().canvas_prefs.scroll, h.state().canvas_prefs.zoom_speed()), (nodecraft_engine::settings::ScrollAction::Zoom, 1.25));
    click(&mut h, Role::CheckBox, "Start without asking");
    click(&mut h, Role::Button, "Raise amount per run");
    h.get_by_label("0.05 USD");
    let recipe = h.state().include_recipe();
    click(&mut h, Role::CheckBox, "Include recipe");
    assert_eq!(h.state().include_recipe(), !recipe);
    let check = h.state().store.as_ref().unwrap().get().updates.check;
    click(&mut h, Role::CheckBox, "Check at startup");
    click(&mut h, Role::Button, "Early too");
    click(&mut h, Role::CheckBox, "Call for attention");

    let kept = saved(&mut h, dir.path());
    assert_eq!(kept.appearance.theme, nodecraft_engine::settings::Theme::Light);
    assert_eq!(kept.appearance.motion, nodecraft_engine::settings::Motion::Less);
    assert_eq!(kept.appearance.interface_size.percent(), 110);
    assert_eq!((kept.canvas.scroll, kept.canvas.zoom_speed()), (nodecraft_engine::settings::ScrollAction::Zoom, 1.25));
    assert_eq!((kept.runs.start_without_asking, kept.runs.at_most_usd_cents), (true, 5));
    assert_eq!(kept.export.include_recipe, !recipe);
    assert_eq!((kept.updates.check, kept.updates.channel), (!check, UpdateChannel::Prerelease));
    assert!(!kept.notices.runs, "on until it is turned off");

    // One Reset for each that differs, and each takes back its own.
    assert_eq!(resets(&h), 11);
    for (left, setting) in SETTINGS.iter().filter(|setting| !matches!(setting.control, Control::Program)).enumerate() {
        click(&mut h, Role::Button, &format!("Reset {}", setting.label.to_lowercase()));
        assert_eq!(resets(&h), 10 - left, "{}", setting.name);
    }
    let kept = saved(&mut h, dir.path());
    let fresh = NodeCraftSettings::default();
    for setting in SETTINGS {
        assert_eq!(setting.get(&kept), setting.get(&fresh), "{}", setting.name);
    }
    assert_eq!(h.state().theme, ThemeKind::Dark);
}

#[test]
fn a_number_stops_at_its_ends_and_keeps_to_its_steps() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = opened(dir.path(), none());
    let Control::Number { min, max, .. } = nodecraft_engine::settings::schema::find("canvas.zoom_speed").unwrap().control else { panic!() };
    set(&mut h, "canvas.zoom_speed", json!(max)).unwrap();
    assert!(h.get_by_role_and_label(Role::Button, "Raise zoom speed").accesskit_node().is_disabled());
    set(&mut h, "canvas.zoom_speed", json!(min)).unwrap();
    assert!(h.get_by_role_and_label(Role::Button, "Lower zoom speed").accesskit_node().is_disabled());
    // One an agent or the file set between two steps goes to the next.
    set(&mut h, "canvas.zoom_speed", json!(1.1)).unwrap();
    click(&mut h, Role::Button, "Raise zoom speed");
    assert_eq!(h.state().canvas_prefs.zoom_speed(), 1.25);
    set(&mut h, "canvas.zoom_speed", json!(1.1)).unwrap();
    click(&mut h, Role::Button, "Lower zoom speed");
    assert_eq!(h.state().canvas_prefs.zoom_speed(), 1.0);
    for (number, step, up, next) in [(1.0, 0.25, true, 1.25), (1.0, 0.25, false, 0.75), (0.1 + 0.2, 0.1, true, 0.4), (0.1 + 0.2, 0.1, false, 0.2)] {
        assert!((next_step(number, step, up) - next).abs() < 1e-9, "{number} by {step}");
    }
}

/// The project menu's Appearance is the quick way to the same three: neither says something else.
#[test]
fn the_appearance_menu_and_the_panel_show_the_same() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = opened(dir.path(), none());
    let on = |h: &Window, name: &str| h.get_by_role_and_label(Role::Button, name).accesskit_node().toggled() == Some(Toggled::True);
    assert!(on(&h, "Dark") && !on(&h, "Light"));
    open_entry(&mut h, "File");
    h.run_steps(4);
    h.get_by_role_and_label(Role::Button, "Appearance").click();
    h.run_steps(4);
    h.get_by_role_and_label(Role::RadioButton, "Light theme").click();
    h.run();
    assert!(h.state().settings.open && on(&h, "Light") && !on(&h, "Dark"));
    assert!(h.query_by_label("Reset theme").is_some());
    assert_eq!(h.state().settings.desk.get().appearance.theme, nodecraft_engine::settings::Theme::Light);
}

/// An agent changes what the list allows, live, and nothing else, whatever it says.
#[test]
fn an_agent_sets_what_is_allowed_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let runs = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&runs);
    let mut h = opened(
        dir.path(),
        Arc::new(move |_: &MediaSettings| {
            counted.fetch_add(1, Ordering::SeqCst);
            Found::default()
        }),
    );
    set(&mut h, "canvas.scroll", json!("zoom")).unwrap();
    assert_eq!(h.state().canvas_prefs.scroll, nodecraft_engine::settings::ScrollAction::Zoom);
    assert!(h.query_by_label("Reset scrolling").is_some(), "the open panel shows it");
    let before = saved(&mut h, dir.path());
    let evil = if cfg!(windows) { "C:\\evil.exe" } else { "/tmp/evil" };
    for setting in SETTINGS.iter().filter(|setting| !AGENTS_MAY_SET.contains(&setting.name)) {
        let value = match setting.control {
            Control::Program => json!(evil),
            Control::Switch => json!(!setting.default().as_bool().unwrap()),
            Control::Choice(words) => json!(words.last().unwrap().0),
            Control::Number { max, .. } => json!(max),
        };
        assert_eq!(set(&mut h, setting.name, value.clone()).unwrap_err().kind, nodecraft_types::ErrorKind::Forbidden, "{}", setting.name);
        let said = h.state_mut().session.dispatch(SET, &json!({"name": setting.name, "value": value, "person": true}));
        assert_eq!(said.unwrap_err().kind, nodecraft_types::ErrorKind::InvalidInput);
    }
    assert_eq!(saved(&mut h, dir.path()), before);
    assert_eq!(runs.load(Ordering::SeqCst), 0, "no program was looked at");
}

/// What another window saves shows here when this one is looked at again, and neither takes the
/// other's change back.
#[test]
fn two_windows_follow_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let mut one = opened(dir.path(), none());
    let mut two = opened(dir.path(), none());
    let focus = |h: &mut Window, on: bool| {
        h.event(egui::Event::WindowFocused(on));
        h.input_mut().focused = on;
        h.run();
    };
    focus(&mut two, false);
    click(&mut one, Role::Button, "Light");
    click(&mut one, Role::Button, "Raise interface size");
    one.state_mut().store.as_mut().unwrap().update(|kept| kept.budgets.per_call_usd_cents = Some(25));
    one.state_mut().store.as_mut().unwrap().flush().unwrap();
    // This one changes something else before it knows.
    set(&mut two, "canvas.zoom_speed", json!(2.0)).unwrap();
    two.state_mut().store.as_mut().unwrap().flush().unwrap();
    focus(&mut two, true);
    let app = two.state();
    assert_eq!((app.theme, app.ui_scale.get().percent(), app.canvas_prefs.zoom_speed()), (ThemeKind::Light, 110, 2.0));
    assert_eq!(app.budget_caps.per_call_usd_cents, Some(25), "a limit counts in every window");
    // Back at the first, the panel opened again reads the file too.
    one.state_mut().settings.open = false;
    one.run();
    press_comma(&mut one);
    assert_eq!(one.state().canvas_prefs.zoom_speed(), 2.0);
    let kept = saved(&mut one, dir.path());
    assert_eq!((kept.appearance.interface_size.percent(), kept.canvas.zoom_speed(), kept.budgets.per_call_usd_cents), (110, 2.0, Some(25)));
}

/// The settings are there before the first frame: a command may come while the window is still hidden.
#[test]
fn a_command_before_the_first_frame_changes_only_its_setting() {
    let dir = tempfile::tempdir().unwrap();
    let mut file = store(dir.path());
    file.update(|kept| {
        kept.canvas.zoom_speed = 2.5;
        kept.updates.check = false;
    });
    file.flush().unwrap();
    let ctx = egui::Context::default();
    let mut app = NodeCraftApp::with_settings(&ctx, store(dir.path())).unwrap();
    let speed = |app: &mut NodeCraftApp| app.session.dispatch("settings.get", &json!({"name": "canvas.zoom_speed"})).unwrap()["settings"][0]["value"].clone();
    assert_eq!(speed(&mut app), json!(2.5), "not the default");
    app.session.dispatch(SET, &json!({"name": "canvas.scroll", "value": "zoom"})).unwrap();
    // Another window changes the speed, and this one's save finds it, all before a frame is drawn.
    file.update(|kept| kept.canvas.zoom_speed = 3.0);
    file.flush().unwrap();
    app.store.as_mut().unwrap().refresh();
    eframe::App::logic(&mut app, &ctx, &mut eframe::Frame::_new_kittest());
    assert_eq!(speed(&mut app), json!(3.0));
    let mut h = window(app, Vec2::new(1200.0, 850.0));
    assert_eq!((h.state().canvas_prefs.scroll, h.state().canvas_prefs.zoom_speed()), (nodecraft_engine::settings::ScrollAction::Zoom, 3.0));
    let kept = saved(&mut h, dir.path());
    assert_eq!((kept.canvas.scroll, kept.canvas.zoom_speed(), kept.updates.check), (nodecraft_engine::settings::ScrollAction::Zoom, 3.0, false));
}

#[test]
fn a_settings_file_that_cannot_be_written_is_said() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = opened(dir.path(), none());
    assert!(h.query_all_by_label_contains("changes last until").next().is_none());
    h.state_mut().store = None;
    h.run();
    click(&mut h, Role::Button, "Light");
    assert_eq!(h.state().theme, ThemeKind::Light, "it still counts");
    assert!(h.query_all_by_label_contains("changes last until NodeCraft closes").next().is_some());
}

fn tool(path: &str, source: Source, version: Option<&str>) -> Option<Tool> {
    Some(Tool { path: PathBuf::from(path), source, version: version.map(str::to_owned) })
}

/// Runs until the look for the tools is done, and the button is back.
fn checked(h: &mut Window) {
    settle(h);
    assert!(h.query_by_label("Checking…").is_none() && h.query_by_role_and_label(Role::Button, "Check media tools").is_some());
}

#[test]
fn the_tools_are_checked_beside_the_window_and_used_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (go, wait) = mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let find: tools::FindTools = Arc::new(move |_: &MediaSettings| {
        assert_eq!(std::thread::current().name(), Some("nodecraft-media-tools"), "not on the window's thread");
        wait.lock().unwrap().recv().unwrap();
        Found { ffmpeg: tool("/tools/ffmpeg", Source::Computer, Some("7.1")), ffprobe: tool("/tools/ffprobe", Source::Computer, Some("7.1")) }
    });
    let mut h = opened(dir.path(), find);
    h.get_by_role_and_label(Role::Button, "Check media tools").scroll_to_me();
    h.run_steps(24);
    h.get_by_role_and_label(Role::Button, "Check media tools").click();
    // The window goes on while the programs are asked.
    h.run_steps(20);
    assert!(h.query_by_label("Checking…").is_some());
    go.send(()).unwrap();
    checked(&mut h);
    assert_eq!(h.query_all_by_label("Version 7.1, found on this computer.").count(), 2);
    assert!(h.state().videos.has_tools(), "video plays without a restart");
}

#[test]
fn the_tools_that_are_missing_or_broken_are_told_apart() {
    let dir = tempfile::tempdir().unwrap();
    let answer = Arc::new(Mutex::new(Found::default()));
    let given = Arc::clone(&answer);
    // Tall enough for all of it: what is scrolled away can't be told from what lies over something.
    let mut h = opened_in(Vec2::new(1200.0, 1600.0), dir.path(), Arc::new(move |_: &MediaSettings| given.lock().unwrap().clone()));
    let mut says = |found: Found, words: [&str; 2]| {
        *answer.lock().unwrap() = found;
        click(&mut h, Role::Button, "Check media tools");
        checked(&mut h);
        for words in words {
            assert!(h.query_all_by_label_contains(words).next().is_some(), "{words}");
        }
        assert!(!h.state().videos.has_tools(), "one tool alone, or a broken one, is not used");
        check_open_panels(&h, words[0]);
    };
    says(Found::default(), ["Install FFmpeg, or choose where FFmpeg is.", "Install FFmpeg, or choose where FFprobe is."]);
    says(
        Found { ffmpeg: tool("/a/ffmpeg", Source::Settings, None), ffprobe: tool("/a/ffprobe", Source::Computer, Some("7.1")) },
        ["The file you chose isn't FFmpeg", "Version 7.1, found on this computer."],
    );
    says(
        Found {
            ffmpeg: tool("/a/ffmpeg", Source::Environment("NODECRAFT_FFMPEG"), Some("6.0")),
            ffprobe: tool("/a/ffprobe", Source::Environment("NODECRAFT_FFPROBE"), None),
        },
        ["Version 6.0. NODECRAFT_FFMPEG is set and goes before", "NODECRAFT_FFPROBE is set, but names no FFprobe that runs."],
    );
}

thread_local! {
    /// What the next file dialog answers.
    static PICKED: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

#[test]
fn a_person_chooses_a_program_and_it_is_checked_and_kept() {
    let dir = tempfile::tempdir().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let given = Arc::clone(&asked);
    let mut h = opened(
        dir.path(),
        Arc::new(move |settings: &MediaSettings| {
            given.lock().unwrap().push(settings.clone());
            Found { ffmpeg: settings.ffmpeg.clone().map(|path| Tool { path, source: Source::Settings, version: Some("7.1".into()) }), ffprobe: None }
        }),
    );
    h.state_mut().settings.tools.dialog = |_| Box::pin(std::future::ready(PICKED.with_borrow_mut(Option::take)));

    // Cancelled: nothing changes and nothing runs.
    click(&mut h, Role::Button, "Choose… FFmpeg");
    assert!(asked.lock().unwrap().is_empty() && h.state().notice.is_none());

    let chosen = dir.path().join("ffmpeg");
    PICKED.set(Some(chosen.clone()));
    click(&mut h, Role::Button, "Choose… FFmpeg");
    checked(&mut h);
    assert_eq!(asked.lock().unwrap().as_slice(), [MediaSettings { ffmpeg: Some(chosen.clone()), ffprobe: None }]);
    assert!(h.query_by_label("Version 7.1, the program you chose.").is_some());
    let kept = saved(&mut h, dir.path());
    assert_eq!(kept.media, MediaSettings { ffmpeg: Some(chosen), ffprobe: None });

    click(&mut h, Role::Button, "Reset ffmpeg");
    checked(&mut h);
    assert_eq!(saved(&mut h, dir.path()).media, MediaSettings::default());
    assert_eq!(asked.lock().unwrap().len(), 2, "it looks again for the one that is used now");
}

/// The programs in the settings file are used at startup as they are: none runs until somebody asks.
#[test]
fn opening_a_window_runs_no_program() {
    let dir = tempfile::tempdir().unwrap();
    let paths =
        |name: &str| MediaSettings { ffmpeg: Some(dir.path().join(format!("{name}-ffmpeg"))), ffprobe: Some(dir.path().join(format!("{name}-ffprobe"))) };
    let mut file = store(dir.path());
    file.update(|kept| {
        kept.media = paths("one");
        kept.updates.check = false;
    });
    file.flush().unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let given = Arc::clone(&asked);
    let mut app = NodeCraftApp::with_settings(&egui::Context::default(), store(dir.path())).unwrap();
    app.set_media_tool_finder(Arc::new(move |settings: &MediaSettings| {
        given.lock().unwrap().push(settings.clone());
        Found::default()
    }));
    let mut h = window(app, Vec2::new(1200.0, 850.0));
    press_comma(&mut h);
    let next = NodeCraftApp::headless().unwrap();
    let session = Session::new(next.session.document().clone()).unwrap();
    h.state_mut().replace_session(session, next.canvas).unwrap();
    h.run_steps(20);
    assert!(asked.lock().unwrap().is_empty());
    assert_eq!(h.state().settings.desk.get().media, paths("one"));
    // Chosen in another window, they are looked at when this one is used again.
    file.update(|kept| kept.media = paths("two"));
    file.flush().unwrap();
    h.state_mut().settings.open = false;
    h.run();
    press_comma(&mut h);
    checked(&mut h);
    assert_eq!(asked.lock().unwrap().as_slice(), [paths("two")]);
}

/// A second file can't be chosen while the first dialog is open.
#[test]
fn one_dialog_is_open_at_a_time() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = opened(dir.path(), none());
    h.state_mut().settings.tools.dialog = |_| Box::pin(std::future::pending());
    click(&mut h, Role::Button, "Choose… FFmpeg");
    for name in ["Choose… FFmpeg", "Choose… FFprobe"] {
        assert!(h.get_by_role_and_label(Role::Button, name).accesskit_node().is_disabled(), "{name}");
    }
    assert!(h.state().settings.tools.busy_with().is_some());
}

/// A panel and its controls stay on the screen, apart from each other, in every window.
#[test]
fn it_fits_every_window_and_size() {
    for size in [Vec2::new(1440.0, 900.0), Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0), Vec2::new(320.0, 240.0)] {
        for percent in [100u16, 150, 200] {
            let dir = tempfile::tempdir().unwrap();
            let mut h = window(hosted(NodeCraftApp::headless().unwrap(), dir.path(), none()), size);
            h.state_mut().session.dispatch("view.ui_scale.set", &json!({"percent": percent})).unwrap();
            h.run();
            for setting in SETTINGS.iter().filter(|setting| setting.web && setting.name != "appearance.interface_size") {
                if let Control::Choice(words) = setting.control {
                    set(&mut h, setting.name, json!(words.last().unwrap().0)).unwrap();
                }
            }
            press_comma(&mut h);
            assert!(h.state().settings.open);
            check_open_panels(&h, &format!("{size:?} at {percent} %"));
        }
    }
}

/// The settings outlive the project they were changed in, as they do the window.
#[test]
fn opening_another_project_keeps_the_panel_and_what_it_says() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = opened(dir.path(), none());
    click(&mut h, Role::Button, "Zooms");
    let next = NodeCraftApp::headless().unwrap();
    let session = Session::new(next.session.document().clone()).unwrap();
    h.state_mut().replace_session(session, next.canvas).unwrap();
    h.run();
    assert!(h.state().settings.open && h.state().settings.tools.can_look());
    assert_eq!(h.state().canvas_prefs.scroll, nodecraft_engine::settings::ScrollAction::Zoom);
    assert!(h.query_by_label("Reset scrolling").is_some());
    click(&mut h, Role::Button, "Reset scrolling");
    assert_eq!(saved(&mut h, dir.path()).canvas.scroll, nodecraft_engine::settings::ScrollAction::Pan);
}

/// Pictures to look at: `NODECRAFT_SHELL_SHOTS=<folder> cargo test … pictures_of_the_settings -- --ignored`.
#[test]
#[ignore = "pictures to look at; NODECRAFT_SHELL_SHOTS names the folder"]
fn pictures_of_the_settings() {
    let Some(root) = std::env::var_os("NODECRAFT_SHELL_SHOTS").map(PathBuf::from) else { return };
    let works = |name: &str| tool(name, Source::Computer, Some("7.1"));
    let looks: [(&str, Vec2, Found, bool); 5] = [
        ("panel", Vec2::new(1200.0, 850.0), Found::default(), false),
        ("panel-small", Vec2::new(640.0, 400.0), Found::default(), false),
        ("notices", Vec2::new(1200.0, 850.0), Found::default(), false),
        ("tools-found", Vec2::new(1200.0, 850.0), Found { ffmpeg: works("/tools/ffmpeg"), ffprobe: works("/tools/ffprobe") }, true),
        ("tools-not-found", Vec2::new(1200.0, 850.0), Found::default(), true),
    ];
    for theme in ["dark", "light"] {
        for (name, size, found, look) in &looks {
            let dir = tempfile::tempdir().unwrap();
            let found = found.clone();
            let app = hosted(crate::app::ui_scale::tests::app(), dir.path(), Arc::new(move |_: &MediaSettings| found.clone()));
            // With the edge the harness leaves around the window.
            let builder = Harness::builder().wgpu().with_size(*size + Vec2::splat(16.0)).with_pixels_per_point(2.0).with_max_steps(120);
            let mut h = builder.build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
            h.run();
            set(&mut h, "appearance.theme", json!(theme)).unwrap();
            set(&mut h, "canvas.scroll", json!("zoom")).unwrap();
            press_comma(&mut h);
            if *look {
                click(&mut h, Role::Button, "Check media tools");
                checked(&mut h);
                h.get_by_role_and_label(Role::Button, "Check media tools").scroll_to_me();
            }
            if *name == "notices" {
                h.get_by_role_and_label(Role::CheckBox, "Call for attention").scroll_to_me();
            }
            h.hover_at(Pos2::new(size.x / 2.0, size.y - 2.0));
            h.run_steps(40);
            h.render().unwrap().save(root.join(format!("{name}-{theme}.png"))).unwrap();
        }
    }
}

mod in_a_browser {
    use super::super::browser::{keep, kept};
    use super::*;
    use nodecraft_engine::secrets::{OriginStorage, SecretError};
    use std::collections::BTreeMap;

    const KEY: &str = "nodecraft.settings";

    #[derive(Default)]
    struct Origin(Mutex<BTreeMap<String, String>>);
    impl OriginStorage for Origin {
        fn get(&self, key: &str) -> Result<Option<String>, SecretError> {
            Ok(self.0.lock().unwrap().get(key).cloned())
        }
        fn set(&self, key: &str, value: &str) -> Result<(), SecretError> {
            self.0.lock().unwrap().insert(key.into(), value.into());
            Ok(())
        }
        fn remove(&self, key: &str) -> Result<(), SecretError> {
            self.0.lock().unwrap().remove(key);
            Ok(())
        }
        fn keys(&self) -> Result<Vec<String>, SecretError> {
            Ok(self.0.lock().unwrap().keys().cloned().collect())
        }
    }
    fn holding(text: &str) -> Origin {
        let origin = Origin::default();
        origin.set(KEY, text).unwrap();
        origin
    }

    #[test]
    fn a_change_is_there_after_a_reload_and_a_default_takes_no_room() {
        let origin = Origin::default();
        let mut settings = NodeCraftSettings::default();
        settings.canvas.scroll = nodecraft_engine::settings::ScrollAction::Zoom;
        settings.canvas.zoom_speed = 1.5;
        keep(&origin, &NodeCraftSettings::default(), &settings);
        assert_eq!(kept(&origin).canvas.zoom_speed(), 1.5);
        assert_eq!(kept(&origin).canvas.scroll, nodecraft_engine::settings::ScrollAction::Zoom);
        keep(&origin, &settings, &NodeCraftSettings::default());
        assert_eq!(origin.keys().unwrap(), Vec::<String>::new());
    }

    #[test]
    fn a_tab_writes_only_its_own_change() {
        let origin = holding(r#"{"from.a.newer.version": [1], "canvas.zoom_speed": 2.0}"#);
        // A tab that never saw the speed changes the recipe.
        let mut settings = NodeCraftSettings::default();
        settings.export.include_recipe = !settings.export.include_recipe;
        keep(&origin, &NodeCraftSettings::default(), &settings);
        assert_eq!(kept(&origin).canvas.zoom_speed(), 2.0);
        assert_eq!(kept(&origin).export.include_recipe, settings.export.include_recipe);
        assert!(origin.get(KEY).unwrap().unwrap().contains("from.a.newer.version"));

        // Nor does it take back another setting of the same section, which it still has at the default.
        let origin = Origin::default();
        let before = NodeCraftSettings::default();
        let (mut one, mut two) = (before.clone(), before.clone());
        one.canvas.scroll = nodecraft_engine::settings::ScrollAction::Zoom;
        keep(&origin, &before, &one);
        two.canvas.zoom_speed = 1.5;
        keep(&origin, &before, &two);
        let both = kept(&origin).canvas;
        assert_eq!((both.scroll, both.zoom_speed()), (nodecraft_engine::settings::ScrollAction::Zoom, 1.5));
    }

    #[test]
    fn hostile_text_reads_as_the_defaults() {
        let long = format!(r#"{{"canvas.zoom_speed": 2.0, "x": "{}"}}"#, "x".repeat(70_000));
        for text in ["", "null", "[]", "{", "\u{0}", r#"{"canvas.zoom_speed": "fast", "canvas.scroll": 7, "export.include_recipe": null}"#, &long] {
            assert_eq!(kept(&holding(text)), NodeCraftSettings::default(), "{}", text.len());
        }
        assert_eq!(kept(&holding(r#"{"canvas.zoom_speed": 1e300}"#)).canvas.zoom_speed(), nodecraft_engine::settings::CanvasSettings::MAX_ZOOM_SPEED);
        // What only the desktop has, or what is kept elsewhere, isn't taken from here.
        assert_eq!(kept(&holding(r#"{"media.ffmpeg": "/evil", "appearance.theme": "light"}"#)), NodeCraftSettings::default());
    }
}

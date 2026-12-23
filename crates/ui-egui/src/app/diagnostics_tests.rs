//! Copy diagnostics (rec-6): from the File menu and the palette, with real pointer and key
//! events; what is copied is what was shown, and nothing private is in it.
use super::*;
use crate::theme::ThemeKind;
use egui_kittest::{Harness, kittest::NodeT, kittest::Queryable};
use nodecraft_engine::diagnostics::Severity;

fn log_in(folder: &tempfile::TempDir) -> Diagnostics {
    let log = Diagnostics::default();
    log.keep_files(Some(folder.path()));
    log
}

fn harness(size: Vec2, kind: ThemeKind, log: Option<Diagnostics>) -> Harness<'static, NodeCraftApp> {
    let mut app = NodeCraftApp::headless().unwrap();
    app.theme = kind;
    if let Some(log) = log {
        app.set_diagnostics(log).unwrap();
        app.set_renderer("Apple M4 Pro (Metal)".into());
        app.set_media_tools(Some((std::path::Path::new("/opt/homebrew/bin/ffmpeg"), std::path::Path::new("/opt/homebrew/bin/ffprobe"))));
    }
    let mut h = Harness::builder().with_size(size).with_step_dt(1.0 / 60.0).with_max_steps(120).build_ui_state(
        move |ui, app: &mut NodeCraftApp| {
            crate::theme::apply(ui.ctx(), kind);
            app.show(ui);
        },
        app,
    );
    h.run();
    h
}

fn choose(h: &mut Harness<'static, NodeCraftApp>, entry: &str) {
    crate::app::topbar_tests::reveal(h, "File");
    h.get_by_label("File").click();
    h.run();
    // The menu scrolls in a short window.
    h.get_by_label(entry).scroll_to_me();
    h.run_steps(12);
    h.get_by_label(entry).click();
}

/// Clicks `button` and returns the text the frame put on the clipboard.
fn click_for_text(h: &mut Harness<'static, NodeCraftApp>, button: &str) -> Vec<String> {
    h.get_by_label(button).click();
    let mut copied = Vec::new();
    for _ in 0..6 {
        h.step();
        copied.extend(h.output().platform_output.commands.iter().filter_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        }));
    }
    copied
}

/// What a person can read in the window, by its accessible labels and values.
fn shown(h: &Harness<'static, NodeCraftApp>) -> String {
    let mut stack = vec![h.root()];
    let mut all = String::new();
    while let Some(node) = stack.pop() {
        let access = node.accesskit_node();
        for text in [access.label(), access.value()].into_iter().flatten() {
            all.push_str(&text);
            all.push('\n');
        }
        stack.extend(node.children());
    }
    all
}

#[test]
fn the_text_is_shown_first_and_copied_exactly_as_shown() {
    // Put together here, so that no scanner takes this file for one with a key in it.
    let key = format!("sk-{}", "a1B2c3D4".repeat(5));
    let home = "/Users/maria.k";
    for (size, kind, name) in [
        (Vec2::new(1600.0, 900.0), ThemeKind::Dark, "copy-diagnostics-dark-1600"),
        (Vec2::new(1000.0, 700.0), ThemeKind::Light, "copy-diagnostics-light-1000"),
        (Vec2::new(640.0, 400.0), ThemeKind::Dark, "copy-diagnostics-dark-640"),
    ] {
        let folder = tempfile::tempdir().unwrap();
        let log = log_in(&folder);
        log.record(Severity::Warning, "nodecraft_ui_egui::app", &format!("settings not saved, will retry: {home}/config.toml: permission denied"));
        log.record(Severity::Warning, "nodecraft_ui_egui::app::runs", &format!("the provider refused the key {key}"));
        log.record(Severity::Error, "nodecraft", "prompt: a red fox in the snow");
        let mut h = harness(size, kind, Some(log));
        let before = (h.state().session.document().clone(), h.state().session.revision());
        choose(&mut h, "Copy diagnostics…");
        h.step();
        let nothing = h.output().platform_output.commands.iter().any(|command| matches!(command, egui::OutputCommand::CopyText(_)));
        assert!(!nothing, "opening it copies nothing");
        h.run();
        assert!(!h.state().files.menu_open());
        let text = h.state().diagnostics.text.clone().expect("the panel is open");
        let window = shown(&h);
        assert!(window.contains(&text), "{window}");
        assert!(window.contains("NodeCraft doesn't send it"));
        for part in ["Graphics: Apple M4 Pro (Metal)", "FFmpeg: found in /opt/homebrew/bin", "settings not saved, will retry: <path>"] {
            assert!(text.contains(part), "{part}: {text}");
        }
        for gone in [key.as_str(), "maria", "red fox", &folder.path().display().to_string()] {
            assert!(!window.contains(gone), "{gone}: {window}");
        }
        crate::app::panel_check::check_open_panels(&h, name);
        for button in ["Copy", "Refresh", "Open log folder"] {
            let rect = h.get_by_label(button).rect();
            assert!(h.ctx.content_rect().contains_rect(rect), "{name}: {button} is out of sight at {rect:?}");
        }
        if let Some(dir) = std::env::var_os("NODECRAFT_REVIEW_EVIDENCE") {
            h.render().unwrap().save(std::path::Path::new(&dir).join(format!("{name}.png"))).unwrap();
        }
        assert_eq!(click_for_text(&mut h, "Copy"), [text]);
        assert_eq!(h.state().notice.as_deref(), Some("Diagnostics copied to the clipboard."));
        assert_eq!((h.state().session.document().clone(), h.state().session.revision()), before);
    }
}

#[test]
fn refresh_reads_new_warnings_and_closing_forgets_the_text() {
    let folder = tempfile::tempdir().unwrap();
    let log = log_in(&folder);
    let mut h = harness(Vec2::new(1000.0, 700.0), ThemeKind::Dark, Some(log.clone()));
    choose(&mut h, "Copy diagnostics…");
    h.run();
    assert!(h.state().diagnostics.text.as_deref().unwrap().contains("No warnings since NodeCraft started."));
    log.record(Severity::Warning, "nodecraft_test", "the disk is slow");
    h.run();
    assert!(!h.state().diagnostics.text.as_deref().unwrap().contains("the disk is slow"), "the text being read doesn't change by itself");
    h.get_by_label("Refresh").click();
    h.run();
    assert!(h.state().diagnostics.text.as_deref().unwrap().contains("the disk is slow"));
    h.get_by_label("Open log folder").click();
    h.run();
    assert!(h.state().notice.is_none(), "{:?}", h.state().notice);
    h.get_by_label("Close window").click();
    h.run();
    assert!(h.state().diagnostics.text.is_none());
}

#[test]
fn the_palette_shows_the_text_too() {
    let mut h = harness(Vec2::new(1000.0, 700.0), ThemeKind::Dark, None);
    let corner = Pos2::new(150.0, 120.0);
    h.state_mut().palette = Some(Palette::new(Pos2::ZERO, corner));
    h.run();
    h.event(egui::Event::Text("Copy diagnostics".into()));
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert!(h.state().palette.is_none());
    let text = h.state().diagnostics.text.as_deref().unwrap();
    assert!(text.starts_with("NodeCraft ") && text.contains("Warnings aren't collected here."), "no log is behind this window: {text}");
}

#[test]
fn without_a_log_folder_its_entry_says_why() {
    let log = Diagnostics::default();
    log.keep_files(None);
    let mut h = harness(Vec2::new(1000.0, 700.0), ThemeKind::Dark, Some(log));
    crate::app::topbar_tests::reveal(&mut h, "File");
    h.get_by_label("File").click();
    h.run();
    let entry = h.get_by_label("Open log folder");
    assert!(entry.accesskit_node().is_disabled());
    entry.hover();
    for _ in 0..90 {
        h.step();
    }
    assert!(h.query_by_label_contains("NodeCraft has no settings folder here").is_some());
}

#[test]
fn closing_the_app_ends_the_log() {
    let folder = tempfile::tempdir().unwrap();
    let log = log_in(&folder);
    let mut app = NodeCraftApp::headless().unwrap();
    app.set_diagnostics(log.clone()).unwrap();
    eframe::App::on_exit(&mut app);
    let written = std::fs::read_to_string(log.log_file().unwrap()).unwrap();
    assert!(written.ends_with("nodecraft: NodeCraft closed\n"), "{written}");
}

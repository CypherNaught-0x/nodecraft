//! Command+K opens the quick-add palette, and Keyboard shortcuts lists what every key does.
use super::*;
use egui_kittest::kittest::Queryable;

fn command_k(h: &mut egui_kittest::Harness<'static, NodeCraftApp>) {
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run();
}

fn choose(h: &mut egui_kittest::Harness<'static, NodeCraftApp>, query: &str) {
    h.event(egui::Event::Text(query.into()));
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
}

#[test]
fn a_node_can_be_added_with_the_keyboard_alone() {
    let mut h = super::tests::harness();
    h.run();
    let nodes = |h: &egui_kittest::Harness<'static, NodeCraftApp>| h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().len();
    let before = nodes(&h);
    command_k(&mut h);
    assert!(h.state().palette.is_some());
    choose(&mut h, "Generate image");
    assert!(h.state().palette.is_none());
    assert_eq!(nodes(&h), before + 1);
    let cards: Vec<Rect> = h.state().painted.values().copied().collect();
    assert!(!cards[0].intersects(cards[1]), "beside the sample card, not on it");
}

/// In a text field the key is the field's (egui deletes to the end of the line with Ctrl+K).
#[test]
fn a_text_field_keeps_the_key() {
    let mut h = super::tests::harness();
    h.run();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
    h.run();
    assert!(h.state().search.open && canvas::text_input_focused(&h.ctx));
    command_k(&mut h);
    assert!(h.state().palette.is_none());
}

#[test]
fn the_list_opens_from_the_palette_and_escape_closes_it() {
    let mut h = super::tests::harness();
    h.run();
    command_k(&mut h);
    choose(&mut h, "Keyboard shortcuts");
    assert!(h.state().shortcuts_open, "{:?}", h.state().notice);
    assert!(h.query_by_label("Rename the focused card").is_some() && h.query_by_label("F2").is_some());
    assert!(h.query_by_label("Undo").is_some() && h.query_by_label("Add a card under the pointer").is_some());
    let text = crate::shortcut::format_shortcut(&h.ctx, "Command+Z");
    assert!(h.query_by_label(&text).is_some(), "keys read as this platform writes them");
    super::panel_check::check_open_panels(&h, "Keyboard shortcuts");
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(!h.state().shortcuts_open);
}

/// The list is the commands' and kinds' own metadata: every key either of them declares is there.
#[test]
fn every_declared_key_is_listed() {
    let app = NodeCraftApp::headless().unwrap();
    let listed: Vec<String> = app.shortcut_sections().into_iter().flat_map(|section| section.rows).flat_map(|(_, keys)| keys).collect();
    for spec in app.session.registry().specs() {
        assert!(spec.shortcut.into_iter().chain(spec.alternate_shortcuts.iter().copied()).all(|key| listed.iter().any(|k| k == key)), "{}", spec.id);
    }
    for kind in app.session.kinds().descriptors() {
        assert!(kind.quick_add.iter().all(|key| listed.contains(key)), "{}", kind.id);
    }
    assert!(!app.palette_entries().iter().any(|entry| entry.target == palette::Target::Command(nodecraft_engine::shell_view_cmds::PALETTE)));
}

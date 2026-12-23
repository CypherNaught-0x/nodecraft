//! The bars' and the rail's entries: their names, icons, order and focus, and More (#956).
use super::shell::entries::{Entry, Place};
use super::*;
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

/// The Search entry's name as the harness spells it: kittest reports Linux on every host, so the
/// shortcut reads Ctrl+F even on macOS (`shortcut::format_shortcut` follows `ctx.os()`).
fn search_label() -> &'static str {
    "Search (Ctrl+F)"
}

/// Opens the panel, menu or question of one entry of the bars, by its name, the way a person
/// does. Tests about what an entry opens use this and never say where the entry sits, so an entry
/// can move without them. The caller runs the frames it needs.
pub(super) fn open_entry(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    reveal(h, label);
    h.get_by_role_and_label(Role::Button, label).click();
}

/// Brings an entry into view without clicking it: through More when the bar at the right has no
/// room for it, and else through the project menu.
pub(super) fn reveal(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    if h.query_all_by_label(label).any(|node| matches!(node.accesskit_node().role(), Role::Button | Role::Link)) {
        return;
    }
    let actions = matches!(label, "Queue" | "Share" | "Open as app") || label.starts_with("Queue (");
    let menu = if actions { "More" } else { "File" };
    // "File (storage 83% full)" while that matters.
    let Some(button) =
        h.query_all_by_role(Role::Button).find(|node| node.accesskit_node().label().is_some_and(|name| name == menu || name.starts_with(&format!("{menu} ("))))
    else {
        return;
    };
    button.click();
    h.run_steps(4);
    let rows = if actions { topbar::popup_id() } else { shell::project_menu::file_popup_id() };
    if let Some(node) = h.query_by_role_and_label(Role::Button, label)
        && !egui::AreaState::load(&h.ctx, rows).is_some_and(|menu| menu.rect().shrink(12.0).y_range().contains(node.rect().center().y))
    {
        node.scroll_to_me();
        // The list glides there.
        h.run_steps(30);
    }
}

/// The entries that stand in the bars and the rail of a wide window, in the order Tab takes.
fn expected() -> Vec<(Entry, &'static str)> {
    use Entry::*;
    vec![
        (File, "File"),
        (Add, "+ Add node"),
        (Search, search_label()),
        (Techniques, "Techniques"),
        (Elements, "Elements"),
        (Sheets, "Sheets"),
        (Comments, "Comments"),
        (Queue, "Queue"),
        (Share, "Share"),
    ]
}

/// Those the bar at the right holds, which go into More where it has no room.
const ACTIONS: [(Entry, &str); 2] = [(Entry::Queue, "Queue"), (Entry::Share, "Share")];

/// Too narrow for them beside the project bar.
const NARROW: f32 = 200.0;

fn check_icon(h: &Harness<'static, NodeCraftApp>, entry: Entry, rect: Rect) {
    let images: Vec<_> = h
        .output()
        .shapes
        .iter()
        .filter_map(|clipped| {
            let shape = &clipped.shape;
            let bounds = shape.visual_bounding_rect();
            (shape.texture_id() != egui::TextureId::default() && rect.contains_rect(bounds)).then_some((shape.texture_id(), bounds))
        })
        .collect();
    assert_eq!(images.len(), 1, "one visible image inside {entry:?}");
    let (texture_id, _) = images[0];
    let t = h.state().theme.tokens();
    let side = if Rect::from_min_size(rect.min, Vec2::splat(t.rail_height)) == rect { t.icon_rail_size } else { t.icon_size };
    let image = entry.icon().image(&h.ctx, side, t);
    let source = image.source(&h.ctx);
    let manager = h.ctx.tex_manager();
    let textures = manager.read();
    let actual = textures.meta(texture_id).unwrap();
    assert_eq!(Some(actual.name.as_str()), source.uri(), "{entry:?} draws its declared Tabler icon at egui's requested raster size");
}

fn harness(width: f32, kind: crate::theme::ThemeKind) -> Harness<'static, NodeCraftApp> {
    let mut app = NodeCraftApp::headless().unwrap();
    app.theme = kind;
    Harness::builder().with_size(Vec2::new(width, 700.0)).build_ui_state(
        move |ui, app: &mut NodeCraftApp| {
            crate::theme::apply(ui.ctx(), kind);
            app.show(ui);
        },
        app,
    )
}

#[test]
fn all_entries_are_labelled_and_ordered() {
    for kind in [crate::theme::ThemeKind::Dark, crate::theme::ThemeKind::Light] {
        let mut h = harness(1600.0, kind);
        h.run();
        let frame = h.state().shell_frame();
        let mut before = Rect::from_min_max(Pos2::ZERO, Pos2::ZERO);
        for (entry, label) in expected() {
            let rect = h.get_by_role_and_label(Role::Button, label).rect();
            let place = match entry.place(frame.room) {
                Place::Project => frame.project,
                Place::Rail => frame.rail.unwrap(),
                Place::Actions => frame.actions,
                Place::Menu(_) => panic!("{label} is in a menu"),
            };
            assert!(place.contains_rect(rect), "{label} {rect:?} in {place:?}");
            assert!(rect.left() >= before.right() || rect.top() >= before.bottom(), "{label} follows the previous entry");
            // The project bar has the app's mark and an arrow.
            if entry != Entry::File {
                check_icon(&h, entry, rect);
            }
            before = rect;
        }
    }
}

#[test]
fn overflow_preserves_icons_order_disabled_states_and_escape() {
    for kind in [crate::theme::ThemeKind::Dark, crate::theme::ThemeKind::Light] {
        let mut h = harness(NARROW, kind);
        let document = h.state().session.document().clone();
        assert!(ACTIONS.iter().all(|(_, label)| h.query_by_role_and_label(Role::Button, label).is_none()));
        assert!(h.state().viewport.contains_rect(h.get_by_role_and_label(Role::Button, "More").rect()));
        h.get_by_role_and_label(Role::Button, "More").click();
        h.run();
        let mut bottom = 0.0;
        for (entry, label) in ACTIONS {
            let node = h.get_by_role_and_label(Role::Button, label);
            let rect = node.rect();
            assert!(rect.top() >= bottom, "{label} follows the previous menu row");
            assert!(h.ctx.content_rect().contains_rect(rect));
            check_icon(&h, entry, rect);
            assert!(node.accesskit_node().is_disabled(), "unavailable {entry:?} is visibly disabled");
            bottom = rect.bottom();
        }
        h.key_press(egui::Key::Escape);
        h.run();
        assert!(!egui::Popup::is_id_open(&h.ctx, topbar::popup_id()));
        assert_eq!(h.state().session.document(), &document);
        assert!(!h.state().session.can_undo());
    }
}

/// From the project menu, which holds them in a window with no room for the rail.
#[test]
fn search_and_comments_in_the_menu_dispatch_and_keep_their_first_frame_focus() {
    for label in [search_label(), "Comments"] {
        let mut h = harness(400.0, crate::theme::ThemeKind::Dark);
        let document = h.state().session.document().clone();
        let view = h.state().view;
        assert!(h.query_by_role_and_label(Role::Button, label).is_none());
        reveal(&mut h, label);
        h.get_by_role_and_label(Role::Button, label).click();
        h.run();
        assert!(!h.state().files.menu_open());
        if label == "Comments" {
            assert!(h.state().comments.open, "notice={:?}", h.state().notice);
        } else {
            assert!(h.state().search.open, "notice={:?}", h.state().notice);
            assert_eq!(h.ctx.memory(|m| m.focused()), Some(h.state().search_input_id()));
        }
        assert_eq!(h.state().session.document(), &document);
        assert_eq!(h.state().view, view);
    }
}

#[test]
fn tab_focus_follows_the_wide_visual_order_and_skips_disabled_entries() {
    let mut h = harness(1600.0, crate::theme::ThemeKind::Dark);
    let labels: Vec<_> = expected()
        .into_iter()
        .filter_map(|(_, label)| (!h.get_by_role_and_label(Role::Button, label).accesskit_node().is_disabled()).then_some(label))
        .collect();
    for label in labels {
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(h.get_by_role_and_label(Role::Button, label).accesskit_node().is_focused(), "Tab focuses {label}");
    }
}

#[test]
fn overflow_cannot_blur_an_uncommitted_editor() {
    let mut h = harness(NARROW, crate::theme::ThemeKind::Dark);
    let document = h.state().session.document().clone();
    h.get_by_role_and_label(Role::TextInput, "Text").click();
    h.run();
    h.event(egui::Event::Text("Still editing".into()));
    h.run();
    let focus = h.ctx.memory(|m| m.focused());
    assert!(h.get_by_role_and_label(Role::Button, "More").accesskit_node().is_disabled());
    h.get_by_role_and_label(Role::Button, "More").click();
    h.run();
    assert_eq!(h.ctx.memory(|m| m.focused()), focus);
    assert!(!egui::Popup::is_id_open(&h.ctx, topbar::popup_id()));
    assert_eq!(h.state().session.document(), &document);
}

/// Tab goes through the project menu's rows in the order they stand in.
#[test]
fn keyboard_focus_follows_the_menus_visible_order() {
    let mut h = harness(1600.0, crate::theme::ThemeKind::Dark);
    reveal(&mut h, "Budgets");
    let labels: Vec<_> = ["Budgets", "API keys", "ComfyUI", "Plugins", "Tag filter", "Appearance", "Keyboard shortcuts"]
        .into_iter()
        .filter(|label| !h.get_by_role_and_label(Role::Button, label).accesskit_node().is_disabled())
        .collect();
    assert!(labels.len() >= 5, "{labels:?}");
    h.get_by_role_and_label(Role::Button, "Budgets").focus();
    h.run();
    for label in labels.into_iter().skip(1) {
        h.key_press(egui::Key::Tab);
        h.run();
        assert!(h.get_by_role_and_label(Role::Button, label).accesskit_node().is_focused(), "menu Tab focuses {label}");
    }
    assert!(!h.state().session.can_undo());
}

#[test]
fn growing_the_viewport_closes_the_overflow_without_editing() {
    let mut h = harness(NARROW, crate::theme::ThemeKind::Dark);
    let document = h.state().session.document().clone();
    reveal(&mut h, "Queue");
    assert!(egui::Popup::is_id_open(&h.ctx, topbar::popup_id()));
    h.set_size(Vec2::new(1600.0, 700.0));
    h.run();
    assert!(h.query_by_role_and_label(Role::Button, "More").is_none());
    assert!(!egui::Popup::is_id_open(&h.ctx, topbar::popup_id()));
    assert_eq!(h.state().session.document(), &document);
}

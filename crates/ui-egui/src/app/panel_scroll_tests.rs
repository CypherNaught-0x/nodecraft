//! What lies over the canvas keeps the wheel, the trackpad and a pinch: with the pointer on a panel
//! the canvas neither pans nor zooms, whether or not the panel has anything left to scroll.
use super::scroll413_tests::{notch, wheel};
use super::tests::harness;
use super::*;
use egui_kittest::Harness;
use nodecraft_engine::settings::ScrollAction;
use nodecraft_engine::shell_view_cmds::View;

type App = Harness<'static, NodeCraftApp>;

fn layers(h: &App) -> Vec<egui::LayerId> {
    h.ctx.memory(|m| m.areas().visible_layer_ids()).into_iter().filter(|layer| layer.order > egui::Order::Background).collect()
}

/// `view` open in a new project, or `None` where its services are missing.
fn opened(view: View) -> Option<(App, egui::LayerId)> {
    let mut h = harness();
    h.run();
    let before = layers(&h);
    h.state_mut().session.dispatch(view.id(), &json!({})).ok()?;
    h.run_steps(12);
    // It says why it can't open instead.
    if h.state().notice.is_some() {
        return None;
    }
    let size = |layer: &egui::LayerId| egui::AreaState::load(&h.ctx, layer.id).map_or(0.0, |area| area.rect().area());
    let panel = layers(&h).into_iter().filter(|layer| !before.contains(layer)).max_by(|a, b| size(a).total_cmp(&size(b)))?;
    Some((h, panel))
}

/// Points of `layer` that nothing else covers, its middle first.
fn exposed(h: &App, layer: egui::LayerId) -> Vec<Pos2> {
    let rect = egui::AreaState::load(&h.ctx, layer.id).unwrap().rect().intersect(h.state().viewport);
    let at = |x: f32, y: f32| Pos2::new(egui::lerp(rect.x_range(), x), egui::lerp(rect.y_range(), y));
    [at(0.5, 0.5), at(0.3, 0.06), at(0.6, 0.94)].into_iter().filter(|pos| h.ctx.layer_id_at(*pos) == Some(layer)).collect()
}

fn bare(h: &App) -> Pos2 {
    let area = h.state().viewport;
    let canvas = |pos: &Pos2| h.ctx.layer_id_at(*pos).is_none_or(|layer| layer.order == egui::Order::Background);
    (1..40).flat_map(|x| (1..40).map(move |y| (x, y))).map(|(x, y)| area.min + area.size() * Vec2::new(x as f32, y as f32) / 40.0).find(canvas).unwrap()
}

/// Sends wheel notches, a trackpad swipe and pinches at `pos`; the canvas must stay where it is.
pub(super) fn stays(h: &mut App, pos: Pos2, what: &str) {
    for action in [ScrollAction::Pan, ScrollAction::Zoom] {
        h.state_mut().canvas_prefs.scroll = action;
        let view = h.state().view;
        // Past either end of whatever the panel holds, and sideways.
        for delta in [Vec2::new(0.0, 40.0), Vec2::new(0.0, -9000.0), Vec2::new(0.0, -40.0), Vec2::new(30.0, 0.0), Vec2::new(0.0, 9000.0)] {
            h.hover_at(pos);
            h.step();
            wheel(h, egui::TouchPhase::Move, delta);
            h.run_steps(20);
            assert_eq!(h.state().view, view, "{what}: {action:?} {delta:?} at {pos:?}");
        }
        wheel(h, egui::TouchPhase::Start, Vec2::ZERO);
        for _ in 0..3 {
            wheel(h, egui::TouchPhase::Move, Vec2::new(4.0, -20.0));
        }
        wheel(h, egui::TouchPhase::End, Vec2::ZERO);
        h.run_steps(20);
        assert_eq!(h.state().view, view, "{what}: {action:?} swipe at {pos:?}");
        for pinch in [1.3, 0.7] {
            h.event(egui::Event::Zoom(pinch));
            h.run_steps(4);
            assert_eq!(h.state().view, view, "{what}: pinch at {pos:?}");
        }
    }
}

/// The same input over the canvas still moves it.
fn moves(h: &mut App, what: &str) {
    h.state_mut().canvas_prefs.scroll = ScrollAction::Pan;
    let (pos, pan) = (bare(h), h.state().view.pan);
    notch(h, pos, Vec2::new(0.0, 40.0));
    let panned = h.state().view.pan - pan;
    assert!((panned - Vec2::new(0.0, 40.0)).length() < 1.0, "{what}: panned {panned:?} at {pos:?}");
    let zoom = h.state().view.zoom;
    h.event(egui::Event::Zoom(1.2));
    h.run_steps(4);
    assert!(h.state().view.zoom > zoom, "{what}: a pinch zooms at {pos:?}");
}

/// One test for each view, so that they run side by side.
macro_rules! keeps_the_scroll {
    ($($name:ident $view:ident;)*) => {
        $(#[test]
        fn $name() {
            let (mut h, panel) = opened(View::$view).expect("it opens");
            let points = exposed(&h, panel);
            assert!(!points.is_empty(), "it shows");
            for pos in points {
                stays(&mut h, pos, View::$view.id());
            }
        })*

        /// A view added later is either tried here or can't open in this harness.
        #[test]
        fn every_view_that_opens_is_tried() {
            let tried = [$(View::$view),*];
            let missing: Vec<_> = View::ALL.iter().copied().filter(|view| !tried.contains(view) && opened(*view).is_some()).collect();
            assert!(missing.is_empty(), "{missing:?}");
        }
    };
}

keeps_the_scroll! {
    the_shortcuts_panel_keeps_the_scroll Shortcuts;
    the_canvases_panel_keeps_the_scroll Sheets;
    the_techniques_panel_keeps_the_scroll Techniques;
    the_elements_panel_keeps_the_scroll Elements;
    the_budgets_panel_keeps_the_scroll Budgets;
    the_spending_panel_keeps_the_scroll Spending;
    the_versions_panel_keeps_the_scroll Versions;
    the_keys_panel_keeps_the_scroll ApiKeys;
    the_settings_panel_keeps_the_scroll Settings;
    the_details_panel_keeps_the_scroll Details;
    the_palette_keeps_the_scroll Palette;
    the_project_menu_keeps_the_scroll ProjectMenu;
}

#[test]
fn the_canvas_beside_an_open_panel_still_scrolls() {
    let (mut h, _) = opened(View::Settings).unwrap();
    moves(&mut h, "beside Settings");
}

/// Opens what `open` opens and checks everything new that lies over the canvas.
fn stays_over(h: &mut App, what: &str, open: impl FnOnce(&mut App)) {
    // Some keep an empty area while closed.
    let room = |h: &App| -> std::collections::HashMap<egui::LayerId, f32> {
        let area = |layer: &egui::LayerId| egui::AreaState::load(&h.ctx, layer.id).map_or(0.0, |area| area.rect().area());
        layers(h).into_iter().map(|layer| (layer, area(&layer))).collect()
    };
    let before = room(h);
    open(h);
    h.run_steps(40);
    let new: Vec<_> = room(h).into_iter().filter(|(layer, now)| before.get(layer).is_none_or(|was| now > was)).map(|(layer, _)| layer).collect();
    let points: Vec<Pos2> = new.iter().flat_map(|layer| exposed(h, *layer)).collect();
    assert!(!points.is_empty(), "{what} shows");
    for pos in points {
        stays(h, pos, what);
    }
}

/// Checks every panel over the canvas in `h`.
fn panels_stay(h: &mut App, what: &str) {
    let panels = layers(h).into_iter().filter(|layer| layer.order == crate::floating::PANEL_ORDER);
    let toolbars: Vec<_> = h.state().selection.nodes().iter().map(|id| card_toolbar::area_id(*id)).collect();
    let points: Vec<Pos2> = panels.filter(|layer| !toolbars.contains(&layer.id)).flat_map(|layer| exposed(h, layer)).collect();
    assert!(!points.is_empty(), "{what} shows");
    for pos in points {
        stays(h, pos, what);
    }
}

/// Checks what covers the whole window in `h`.
fn whole_window_stays(h: &mut App, what: &str) {
    let pos = h.state().viewport.center();
    assert!(h.ctx.layer_id_at(pos).is_some_and(|layer| layer.order > egui::Order::Background), "{what} lies over the canvas");
    stays(h, pos, what);
}

#[test]
fn the_queue_keeps_the_scroll() {
    let mut h = super::runs_tests::queue();
    panels_stay(&mut h, "Queue");
}

#[test]
fn the_comfy_servers_keep_the_scroll() {
    let dir = tempfile::tempdir().unwrap();
    let mut h = super::comfy_server::tests::app(dir.path(), Default::default());
    h.state_mut().comfy_server.open = true;
    h.run_steps(12);
    panels_stay(&mut h, "ComfyUI");
}

#[test]
fn the_plugins_keep_the_scroll() {
    let mut h = {
        use nodecraft_plugin_store::{MemoryBackend, Store};
        let mut services = nodecraft_engine::commands::Services::default();
        let store = Store::open(MemoryBackend::default()).unwrap();
        nodecraft_engine::plugin_cmds::register_plugin_service(&mut services, store, crate::plugins::tests::host()).unwrap();
        let app = NodeCraftApp::with_services(services).unwrap();
        Harness::builder().with_size(Vec2::new(1000.0, 700.0)).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app)
    };
    h.state_mut().plugin_panel.open = true;
    h.run_steps(12);
    panels_stay(&mut h, "Plugins");
}

#[test]
fn a_techniques_form_keeps_the_scroll() {
    let mut h = super::app_mode_tests::opened();
    h.run_steps(12);
    whole_window_stays(&mut h, "Open as app");
}

#[test]
fn the_viewer_keeps_the_scroll() {
    let mut h = super::viewer::tests::window();
    whole_window_stays(&mut h, "Viewer");
}

#[test]
fn a_panel_out_of_the_dock_keeps_the_scroll() {
    let (mut h, panel) = opened(View::Settings).unwrap();
    let rect = egui::AreaState::load(&h.ctx, panel.id).unwrap().rect();
    let from = rect.min + Vec2::new(30.0, 24.0);
    for at in [from, from - Vec2::new(120.0, -10.0), from - Vec2::new(260.0, -30.0)] {
        h.drag_at(at);
        h.run_steps(2);
    }
    h.drop_at(from - Vec2::new(260.0, -30.0));
    h.run_steps(12);
    assert!(h.state().shell.dock.holder().is_none(), "it floats");
    let points = exposed(&h, panel);
    assert!(!points.is_empty());
    for pos in points {
        stays(&mut h, pos, "floating Settings");
    }
    moves(&mut h, "beside floating Settings");
}

#[test]
fn comments_the_tag_filter_and_search_keep_the_scroll() {
    for entry in ["Comments", "Tag filter", "Search (Ctrl+F)"] {
        let mut h = harness();
        h.run();
        stays_over(&mut h, entry, |h| super::topbar_tests::open_entry(h, entry));
    }
}

#[test]
fn the_shared_parameters_panel_keeps_the_scroll() {
    let mut h = harness();
    h.run();
    let canvas = h.state().canvas;
    h.state_mut()
        .session
        .dispatch("node.create", &json!({"canvas": canvas, "id": NodeId::from_bytes([0x5c; 16]), "kind": "source.text", "pos": {"x": 0, "y": 400}}))
        .unwrap();
    h.run();
    stays_over(&mut h, "Shared parameters", |h| {
        let ids: Vec<NodeId> = h.state().session.document().canvases().get(&canvas).unwrap().nodes().keys().copied().collect();
        assert!(ids.len() > 1);
        h.state_mut().selection.replace(ids.into_iter().collect());
    });
}

/// A card's toolbar moves with its card: a swipe that pans it under the pointer goes on.
#[test]
fn a_cards_own_toolbar_leaves_the_scroll_to_the_canvas() {
    let mut h = harness();
    h.run();
    let id = super::tests::node(h.state()).id;
    h.state_mut().selection.replace([id].into());
    h.run_steps(6);
    let bar = h.state().toolbar.expect("a selected card has a toolbar");
    let layer = egui::LayerId::new(egui::Order::Middle, card_toolbar::area_id(id));
    let at = bar.left_center() + Vec2::new(2.0, 0.0);
    assert_eq!(h.ctx.layer_id_at(at), Some(layer));
    let pan = h.state().view.pan;
    notch(&mut h, at, Vec2::new(0.0, 40.0));
    assert!((h.state().view.pan - pan - Vec2::new(0.0, 40.0)).length() < 1.0, "{:?} from {pan:?}", h.state().view.pan);
}

/// The panel under the pointer scrolls, and a swipe begun there stays its own once the pointer has
/// left it; the next one is the canvas's.
#[test]
fn a_swipe_begun_on_a_panel_never_reaches_the_canvas() {
    use egui_kittest::kittest::Queryable;
    let (mut h, panel) = opened(View::Settings).unwrap();
    h.state_mut().canvas_prefs.scroll = ScrollAction::Pan;
    let (over, off) = (exposed(&h, panel)[0], bare(&h));
    // Its row and its choice both say so.
    let row = |h: &App| h.get_all_by_label("Scrolling").next().unwrap().rect().top();
    let (view, scrolling) = (h.state().view, row(&h));
    h.hover_at(over);
    h.step();
    wheel(&mut h, egui::TouchPhase::Start, Vec2::ZERO);
    for _ in 0..3 {
        wheel(&mut h, egui::TouchPhase::Move, Vec2::new(0.0, -20.0));
        h.step();
    }
    assert!(row(&h) < scrolling - 20.0, "the panel scrolls");
    h.hover_at(off);
    for _ in 0..3 {
        wheel(&mut h, egui::TouchPhase::Move, Vec2::new(0.0, -20.0));
        h.step();
    }
    wheel(&mut h, egui::TouchPhase::End, Vec2::ZERO);
    h.run_steps(30);
    assert_eq!(h.state().view, view, "what is left of it");
    moves(&mut h, "the next one");
}

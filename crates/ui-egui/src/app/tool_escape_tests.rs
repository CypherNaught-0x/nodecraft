//! Escape and the tool panels with something drawn over them: Workflow fields, Publish as Technique,
//! Batch items, Keyboard shortcuts and the image viewer.
use super::*;
use egui_kittest::Harness;

type App = Harness<'static, NodeCraftApp>;

const WIDE: Vec2 = Vec2::new(1400.0, 900.0);
const SMALL: Vec2 = Vec2::new(640.0, 400.0);
const TOOLS: [ToolEscape; 5] = [ToolEscape::Mapping, ToolEscape::Publishing, ToolEscape::Batch, ToolEscape::Shortcuts, ToolEscape::Viewer];
const LAKE: NodeId = viewer::tests::LAKE;

fn open(app: &NodeCraftApp, tool: ToolEscape) -> bool {
    match tool {
        ToolEscape::Mapping => app.comfy_mapping.is_some(),
        ToolEscape::Publishing => app.publishing.is_some(),
        ToolEscape::Batch => app.batch_review.is_some(),
        ToolEscape::Shortcuts => app.shortcuts_open,
        ToolEscape::Viewer => app.viewer.is_some(),
    }
}

/// A window with `tool` open, floating.
fn with(tool: ToolEscape, size: Vec2) -> App {
    let batch = || {
        let (session, canvas) = batch_review_tests::project(&[(0, 0), (0, 1), (1, 0), (1, 1)], None);
        NodeCraftApp::from_session(session, canvas).unwrap()
    };
    let app = match tool {
        ToolEscape::Mapping => comfy_workflow9_tests::app(),
        ToolEscape::Viewer => viewer::tests::app(),
        _ => batch(),
    };
    let mut h = Harness::builder().with_size(size).with_max_steps(200).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
    h.run();
    let app = h.state_mut();
    match tool {
        ToolEscape::Mapping => app.open_comfy_mapping(NodeId::from_bytes([9; 16])),
        ToolEscape::Publishing => assert!(app.publish_canvas(None), "{:?}", app.notice),
        ToolEscape::Batch => app.batch_review = Some(batch_review::BatchReview::new(batch_review_tests::CARD)),
        ToolEscape::Shortcuts => app.shortcuts_open = true,
        ToolEscape::Viewer => app.view_picture(LAKE, None, None),
    }
    h.run();
    if tool == ToolEscape::Shortcuts {
        let t = *h.state().theme.tokens();
        let panel = egui::AreaState::load(&h.ctx, egui::Id::new(shortcuts::PANEL_ID)).unwrap().rect();
        let from = panel.min + Vec2::splat(t.card_padding + t.control_gap);
        h.drag_at(from);
        h.run();
        for by in [150.0, 300.0] {
            h.hover_at(from + Vec2::new(-by, 10.0));
            h.run();
        }
        h.drop_at(from + Vec2::new(-300.0, 10.0));
        h.run();
        assert!(h.state().shell.dock.holder().is_none(), "it floats");
    }
    assert!(open(h.state(), tool), "{tool:?}");
    h
}

fn escape(h: &mut App) {
    h.key_press(egui::Key::Escape);
    h.run();
}

/// Where the dock fills the window the panel in it lies over the tool. Escape doesn't close docked
/// panels, and what is below them isn't what the person means.
#[test]
fn escape_leaves_a_tool_that_a_docked_panel_covers() {
    for (tool, sheet) in TOOLS.map(|tool| (tool, false)).into_iter().chain([(ToolEscape::Shortcuts, true)]) {
        let mut h = with(tool, WIDE);
        if sheet {
            let sheet = CanvasId::from_bytes([0x5e; 16]);
            h.state_mut().session.dispatch("sheet.create", &json!({"canvas": sheet, "title": "Rows"})).unwrap();
            h.state_mut().open_canvas(sheet);
            assert!(h.state().on_sheet());
        }
        h.state_mut().keys.open = true;
        h.run();
        h.set_size(SMALL);
        h.run();
        escape(&mut h);
        assert!(open(h.state(), tool) && h.state().keys.open, "{tool:?} is still there, below API keys");
        h.state_mut().keys.open = false;
        h.run();
        escape(&mut h);
        assert!(!open(h.state(), tool), "{tool:?} is in front again");
    }
}

/// Side by side nothing is covered, and in a small window the tool opened last lies over the dock.
#[test]
fn escape_closes_a_tool_that_is_in_sight_whatever_is_docked() {
    for tool in TOOLS {
        let mut h = with(tool, WIDE);
        h.state_mut().keys.open = true;
        h.run();
        escape(&mut h);
        assert!(!open(h.state(), tool) && h.state().keys.open, "{tool:?} beside API keys");
    }
    let mut h = with(ToolEscape::Batch, SMALL);
    h.state_mut().batch_review = None;
    h.state_mut().keys.open = true;
    h.run();
    h.state_mut().batch_review = Some(batch_review::BatchReview::new(batch_review_tests::CARD));
    h.run();
    escape(&mut h);
    assert!(h.state().batch_review.is_none() && h.state().keys.open, "Batch items over API keys");
    // The shortcuts are a docked panel that Escape does close.
    h.state_mut().shortcuts_open = true;
    h.run();
    escape(&mut h);
    assert!(!h.state().shortcuts_open);
}

/// Draws `frames` while other threads ask for one at every moment, as the workers do. Something asked of
/// egui from inside one of its own closures waits for ever then.
pub(in crate::app) fn while_workers_ask(h: &mut App, frames: usize) {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Done<'a>(&'a AtomicBool);
    impl Drop for Done<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let (ctx, done) = (h.ctx.clone(), AtomicBool::new(false));
    std::thread::scope(|scope| {
        // Also when a frame below panics, or the workers would never end.
        let _done = Done(&done);
        for _ in 0..2 {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    ctx.request_repaint();
                    std::thread::yield_now();
                }
            });
        }
        h.run_steps(frames);
    });
}

/// Which tool Escape would close is worked out in every frame one is open. Asking egui something from
/// inside `ctx.memory(…)` waits for ever once a worker has asked for a frame in between. Debug builds
/// give up after ten seconds, which fails this test; one built for release would hang.
#[test]
fn a_worker_can_ask_for_a_frame_while_a_tool_is_open() {
    for tool in TOOLS {
        let mut h = with(tool, WIDE);
        while_workers_ask(&mut h, 20);
        assert!(open(h.state(), tool), "{tool:?}");
    }
}

//! The shared layout check for floating panels (#959): a panel opens inside the floating panel
//! area, and none of its own on-screen controls crosses another. Panels' own tests call
//! [`check_open_panels`] once they have opened their panel, and questions' tests (the
//! `floating::question` modals, #1116) [`check_question`].
use super::*;
use egui::accesskit::Role;
use egui_kittest::{Harness, kittest::NodeT};

/// Controls a person acts on.
fn interactive(role: Role) -> bool {
    matches!(
        role,
        Role::Button
            | Role::TextInput
            | Role::MultilineTextInput
            | Role::CheckBox
            | Role::ComboBox
            | Role::Slider
            | Role::SpinButton
            | Role::RadioButton
            | Role::Link
    )
}

/// The node's rect in points, for nodes that have bounds. AccessKit's bounding boxes are in
/// physical pixels, which differ from points at an interface size other than 100 % (#1107) or on
/// a high-density screen; `Node::rect` converts them.
fn bounds(node: &egui_kittest::Node<'_>) -> Option<Rect> {
    node.accesskit_node().bounding_box().map(|_| node.rect())
}

/// Pairs of the panel's own on-screen controls that cross; a control may share space only with
/// its own accessibility descendants. Clipping isn't checked: egui's tree doesn't mark scroll
/// areas, so content scrolled out of view can't be told from content cut off. A panel's footer is
/// below its scroll area ([`crate::floating::footer_row`]): what the body scrolls under it is hidden.
pub(super) fn overlaps(h: &Harness<'static, NodeCraftApp>, id: egui::Id, panel: Rect) -> Vec<String> {
    // The panel's window node is its area's move response, `<id>.with("move")` in egui 0.36:
    // matched by id, so a neighbouring panel or a modal can never stand in for it.
    let wanted = format!("{:?})", id.with("move").accesskit_id());
    let mut stack = vec![h.root()];
    let mut window = None;
    while let Some(node) = stack.pop() {
        if format!("{:?}", node.accesskit_node().id()).ends_with(&wanted) {
            window = Some(node);
            break;
        }
        stack.extend(node.children());
    }
    let Some(window) = window else { return vec![format!("no window node for the panel {id:?} at {panel:?}")] };
    let footer = crate::floating::footer_row(&h.ctx, id);
    let mut controls: Vec<(String, Rect, String, Vec<String>)> = Vec::new();
    let mut found = Vec::new();
    let mut stack = vec![(window, Vec::<String>::new())];
    while let Some((node, ancestors)) = stack.pop() {
        let id = format!("{:?}", node.accesskit_node().id());
        let role = node.accesskit_node().role();
        let mut below = ancestors.clone();
        below.push(id.clone());
        for child in node.children() {
            stack.push((child, below.clone()));
        }
        let Some(rect) = bounds(&node) else { continue };
        if !interactive(role) || node.accesskit_node().is_hidden() || !rect.is_positive() {
            continue;
        }
        let name = format!("{role:?} {:?}", node.accesskit_node().label().unwrap_or_default());
        // What a scroll area hides isn't on screen to cross anything.
        let hidden =
            footer.is_some_and(|row| rect.bottom() > row.min && (!(row.contains(rect.top()) && row.contains(rect.bottom())) || scrolled_away(&h.ctx, &id)));
        if panel.contains_rect(rect) && !hidden {
            controls.push((name, rect, id, ancestors));
        }
    }
    // Every panel has at least its close button: none found means nothing was checked.
    if controls.is_empty() {
        found.push(format!("no controls found in the panel {id:?} at {panel:?}"));
    }
    for (i, (a, ra, ia, pa)) in controls.iter().enumerate() {
        for (b, rb, ib, pb) in controls.iter().skip(i + 1) {
            let related = pa.contains(ib) || pb.contains(ia);
            let both = ra.intersect(*rb);
            if !related && both.is_positive() && both.area() > 4.0 {
                found.push(format!("{a} {ra:?} overlaps {b} {rb:?}"));
            }
        }
    }
    found
}

/// Whether none of the widget with the AccessKit id `id` can be reached: the body scrolled it to
/// where the footer's own controls are.
fn scrolled_away(ctx: &egui::Context, id: &str) -> bool {
    ctx.viewport(|viewport| {
        let widgets = &viewport.prev_pass.widgets;
        let mut all = widgets.layers().flat_map(|(_, widgets)| widgets.iter());
        all.find(|widget| id.ends_with(&format!("{:?})", widget.id.accesskit_id()))).is_some_and(|widget| !widget.interact_rect.is_positive())
    })
}

/// Where panel `id` belongs: in the dock when that is its, else in the floating panel area.
pub(super) fn place_of(h: &Harness<'static, NodeCraftApp>, id: egui::Id) -> Rect {
    let app = h.state();
    let docked = app.shell.dock.holder().filter(|panel| panel.id() == id).and(app.shell_frame().dock);
    docked.unwrap_or(app.floating_bounds().area)
}

/// Every floating panel open in `h` sits in the floating panel area, or in the dock if it is docked, with no crossing controls;
/// `what` names the case in a failure. Call it on a settled harness (after `run`), so no panel
/// that closed a frame ago is still listed.
pub(super) fn check_open_panels(h: &Harness<'static, NodeCraftApp>, what: &str) {
    let shown = crate::floating::shown(&h.ctx);
    assert!(!shown.is_empty(), "{what}: no floating panel is open");
    for (id, rect) in shown {
        let area = place_of(h, id);
        assert!(area.expand(1.0).contains_rect(rect), "{what}: {rect:?} leaves the panel area {area:?}");
        let crossing = overlaps(h, id, rect);
        assert!(crossing.is_empty(), "{what}:\n{}", crossing.join("\n"));
    }
}

/// A question (`floating::question`, #1116): it is open, lies on the screen, and none of its own
/// on-screen controls cross another. `what` names the case in a failure. Call it on a settled
/// harness.
pub(super) fn check_question(h: &Harness<'static, NodeCraftApp>, id: egui::Id, what: &str) {
    let Some(state) = egui::AreaState::load(&h.ctx, id) else { panic!("{what}: the question {id:?} isn't open") };
    let rect = state.rect();
    let screen = h.ctx.content_rect();
    assert!(rect.is_finite() && rect.is_positive(), "{what}: {rect:?} has no size");
    assert!(screen.expand(1.0).contains_rect(rect), "{what}: {rect:?} leaves the window {screen:?}");
    let crossing = overlaps(h, id, rect);
    assert!(crossing.is_empty(), "{what}:\n{}", crossing.join("\n"));
}

/// The answers of the open question: `main` is far right, `others` follow to its left in that order,
/// and `lost`, which loses something, is far left with room before the next one.
pub(super) fn check_answers(h: &Harness<'static, NodeCraftApp>, main: &str, others: &[&str], lost: &str) {
    use egui_kittest::kittest::Queryable;
    let dialog = h.get_by_role(Role::Dialog);
    let place = |name: &str| dialog.get_by_role_and_label(Role::Button, name).rect();
    let (edge, first, last) = (dialog.rect(), place(main), place(lost));
    assert!((edge.right() - first.right() - (last.left() - edge.left())).abs() < 1.0, "{main} {first:?} and {lost} {last:?} in {edge:?}");
    let mut left = first.left();
    for name in others {
        let rect = place(name);
        assert!(rect.right() < left && rect.center().y == first.center().y, "{name} {rect:?}");
        left = rect.left();
    }
    assert!(last.right() + 8.0 < left, "{lost} {last:?} stands apart");
}

/// A menu (the File menu, #1123): it is open, lies on the screen, and none of its own on-screen
/// controls cross another. `id` is its popup's id; `what` names the case in a failure. Call it on
/// a settled harness.
pub(super) fn check_menu(h: &Harness<'static, NodeCraftApp>, id: egui::Id, what: &str) {
    let Some(state) = egui::AreaState::load(&h.ctx, id) else { panic!("{what}: the menu {id:?} isn't open") };
    let rect = state.rect();
    let screen = h.ctx.content_rect();
    assert!(rect.is_finite() && rect.is_positive(), "{what}: {rect:?} has no size");
    assert!(screen.expand(1.0).contains_rect(rect), "{what}: {rect:?} leaves the window {screen:?}");
    let crossing = overlaps(h, id, rect);
    assert!(crossing.is_empty(), "{what}:\n{}", crossing.join("\n"));
}

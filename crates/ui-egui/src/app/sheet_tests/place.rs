//! Where a sheet's tools and rows are: all of them in reach in every window, nothing cut off or under
//! the bars, and a sheet that nobody touches asks for no frame.
use super::super::appearance::tests::assert_still;
use super::super::sheet_view::{MORE, ViewMode};
use super::look::at_work;
use super::*;
use crate::a11y_check::unnamed_controls;

type Shell = Harness<'static, NodeCraftApp>;

/// What a person can press or type in.
const CONTROLS: [Role; 6] = [Role::Button, Role::ComboBox, Role::CheckBox, Role::RadioButton, Role::TextInput, Role::SearchInput];

const WINDOWS: [(Vec2, f32); 6] = [
    (Vec2::new(1440.0, 900.0), 1.0),
    (Vec2::new(1000.0, 700.0), 1.0),
    (Vec2::new(760.0, 520.0), 1.0),
    (Vec2::new(640.0, 400.0), 1.0),
    (Vec2::new(1440.0, 900.0), 2.0),
    (Vec2::new(320.0, 200.0), 1.0),
];

/// The controls whose middle is in `band`, by name.
fn controls_in(h: &Shell, band: Rect) -> Vec<(String, Rect)> {
    let mut found = Vec::new();
    for role in CONTROLS {
        for node in h.query_all_by_role(role) {
            let rect = node.rect();
            if band.y_range().contains(rect.center().y) && band.expand(100.0).contains_rect(rect) {
                found.push((node.accesskit_node().label().unwrap_or_default(), rect));
            }
        }
    }
    found.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
    found
}

fn names(found: &[(String, Rect)]) -> Vec<String> {
    found.iter().map(|(name, _)| name.clone()).collect()
}

/// The sheet's area, and the row of tools at its top.
fn tools_row(h: &Shell) -> (Rect, Rect) {
    let t = h.state().theme.tokens();
    let area = h.state().sheet_area(h.ctx.content_rect(), t);
    (area, area.with_max_y(area.top() + t.control_height))
}

/// Every tool a sheet with `chosen` rows selected has, wherever it is.
fn expected(chosen: usize) -> Vec<String> {
    let some =
        ["Rename", "Add row", "From template", "Duplicate", "Remove", "Model…", "Settings", "References", "Run all", "Retry 1 failed", "Cancel 1", "Filter"];
    let mut all: Vec<String> = some.map(str::to_owned).to_vec();
    all.extend(match chosen {
        0 => ["Run selected".to_owned(), "Send to canvas".to_owned()],
        n => [format!("Run {n} selected"), format!("Send {n} to canvas")],
    });
    all
}

#[test]
fn every_tool_of_a_sheet_is_in_the_row_or_in_its_menu_and_none_is_cut_off() {
    let mut h = at_work(WINDOWS[0].0);
    let rows = rows_of(&h.state().session);
    for (size, scale) in WINDOWS {
        for chosen in [0, 2] {
            h.ctx.set_zoom_factor(scale);
            h.set_size(size);
            h.state_mut().selection.clear();
            for row in &rows[..chosen] {
                h.state_mut().selection.toggle(*row);
            }
            h.hover_at(Pos2::new(1.0, 1.0));
            h.run_steps(12);
            let at = format!("{size:?} at {scale}, {chosen} selected");
            let (area, band) = tools_row(&h);
            let frame = h.state().shell_frame();
            let mut row = controls_in(&h, band);
            // The rail's own buttons, all of them within it.
            row.retain(|(_, rect)| frame.rail.is_none_or(|rail| !rail.contains_rect(*rect)));
            for (n, (name, rect)) in row.iter().enumerate() {
                assert!(area.expand(0.5).contains_rect(*rect), "{at}: {name} at {rect:?} leaves {area:?}");
                for bar in [Some(frame.project), Some(frame.actions), frame.rail].into_iter().flatten() {
                    assert!(!bar.shrink(0.5).intersects(*rect), "{at}: {name} is under the bar at {bar:?}");
                }
                if let Some((other, next)) = row.get(n + 1) {
                    assert!(rect.right() <= next.left() + 0.5, "{at}: {name} runs into {other}");
                }
            }
            let main = if chosen == 0 { "Run all" } else { "Run 2 selected" };
            assert_eq!(names(&row).last().map(String::as_str), Some(main), "{at}: the one main action is at the end");

            let more = h.get_by_label(MORE).rect().center();
            click(&mut h, more);
            h.run_steps(4);
            for tool in expected(chosen) {
                // Behind the open menu the row is still there, and what is in it isn't in the menu too.
                assert_eq!(h.query_all_by_label(&tool).count(), 1, "{at}: {tool}");
            }
            let status = h.query_all_by_label("Show rows by status").count() + h.query_all_by_label("Status: All statuses").count();
            assert_eq!(status, 1, "{at}: the status filter");
            assert!(h.query_by_label("Grid").is_some(), "{at}: the grid");
            assert_eq!(unnamed_controls(&h), Vec::<String>::new(), "{at}");
            h.key_press(egui::Key::Escape);
            h.run_steps(8);
            assert!(h.query_by_label("From template").is_none(), "{at}: Escape closes the menu");
        }
    }
}

#[test]
fn what_picks_moves_and_runs_a_row_stays_beside_the_rail() {
    let mut h = at_work(WINDOWS[0].0);
    for (size, scale) in WINDOWS {
        h.ctx.set_zoom_factor(scale);
        h.set_size(size);
        h.run_steps(8);
        let (area, _) = tools_row(&h);
        let middle = area.center().max(area.min + Vec2::splat(90.0));
        let mut before = Vec::new();
        // Before and after the table is scrolled as far to the right as it goes.
        for turn in 0..2 {
            let lead: Vec<(String, Rect)> = ["Select row 1", "Up", "Down", "Run"]
                .into_iter()
                .map(|name| (name.to_owned(), h.query_all_by_label(name).map(|node| node.rect()).min_by(|a, b| a.top().total_cmp(&b.top())).unwrap()))
                .collect();
            for (name, rect) in &lead {
                assert!(rect.left() >= area.left() - 0.5 && rect.right() <= area.right(), "{size:?} at {scale}: {name} at {rect:?} in {area:?}");
                assert!(h.state().shell_frame().rail.is_none_or(|rail| !rail.shrink(0.5).intersects(*rect)), "{size:?} at {scale}: {name} under the rail");
            }
            if turn == 0 {
                before = lead;
                h.hover_at(middle);
                h.event(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(-4000.0, 0.0),
                    phase: egui::TouchPhase::Move,
                    modifiers: egui::Modifiers::NONE,
                });
                h.run_steps(30);
            } else {
                assert_eq!(names(&lead), names(&before));
                assert!(lead.iter().zip(&before).all(|(now, was)| now.1 == was.1), "{size:?} at {scale}: they stay where they are");
            }
        }
    }
}

#[test]
fn a_sheet_nobody_touches_asks_for_no_frame() {
    let mut h = on_sheet(&["a fox", "an owl"]);
    for motion in ["full", "less"] {
        h.state_mut().session.dispatch("view.motion.set", &json!({"motion": motion})).unwrap();
        h.hover_at(Pos2::new(1.0, 1.0));
        assert_still(&mut h, "the table");
        let row = rows_of(&h.state().session)[0];
        h.state_mut().selection.toggle(row);
        assert_still(&mut h, "a selected row");
        h.state_mut().sheet.settings = true;
        assert_still(&mut h, "the row's settings");
        h.state_mut().sheet.settings = false;
        let run = h.query_all_by_role_and_label(Role::Button, "Run").next().unwrap().rect().center();
        h.hover_at(run);
        assert_still(&mut h, "the pointer on a row's button");
        let more = h.get_by_label(MORE).rect().center();
        click(&mut h, more);
        assert_still(&mut h, "the menu of tools");
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        press(&mut h, Role::Button, "From template");
        assert_still(&mut h, "a template being written");
        assert_eq!(unnamed_controls(&h), Vec::<String>::new());
        h.get_by_label("Close the template").click();
        h.run_steps(4);
        assert!(h.state().sheet.template.is_none());
        h.state_mut().sheet.mode = ViewMode::Grid;
        assert_still(&mut h, "the grid of results");
        assert_eq!(unnamed_controls(&h), Vec::<String>::new());
        h.state_mut().sheet.mode = ViewMode::Table;
        h.state_mut().selection.clear();
    }
}

/// In a small window the template has the sheet to itself; the table comes back when it closes.
#[test]
fn a_template_fits_every_window() {
    let mut h = at_work(WINDOWS[0].0);
    for (size, scale) in WINDOWS {
        h.ctx.set_zoom_factor(scale);
        h.set_size(size);
        h.run_steps(8);
        press(&mut h, Role::Button, "From template");
        h.run_steps(4);
        let (area, _) = tools_row(&h);
        for (role, name) in [(Role::Button, "Close the template"), (Role::TextInput, "Template"), (Role::TextInput, "Values")] {
            let field = h.query_all_by_role_and_label(role, name).chain(h.query_all_by_role_and_label(Role::MultilineTextInput, name)).next();
            let rect = field.unwrap_or_else(|| panic!("{size:?} at {scale}: no {name}")).rect();
            assert!(rect.left() >= area.left() && rect.right() <= area.right(), "{size:?} at {scale}: {name} at {rect:?} in {area:?}");
        }
        let expand = h.get_by_role_and_label(Role::Button, "Expand into 1 rows");
        expand.scroll_to_me();
        h.run_steps(30);
        let rect = h.get_by_role_and_label(Role::Button, "Expand into 1 rows").rect();
        assert!(area.expand(0.5).contains_rect(rect), "{size:?} at {scale}: {rect:?} in {area:?}");
        h.get_by_label("Close the template").scroll_to_me();
        h.run_steps(30);
        h.get_by_label("Close the template").click();
        h.run_steps(8);
        assert!(h.query_by_label("Select row 1").is_some(), "{size:?} at {scale}");
    }
}

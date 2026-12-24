//! Typed, stacked, dismissible and announced notices (#1110).
use super::notices::{DISMISS, NoticeKind, Sent, TIMEOUT_SECS, Target, VISIBLE, Work};
use super::*;
use egui::accesskit::{Live, Role};
use egui_kittest::kittest::{NodeT, Queryable};

const ERROR: &str = "The provider refused the request: invalid size.";
const SUCCESS: &str = "Saved 2 results to the folder.";

/// Steps past a timed notice's whole timeout, with no pointer over the notices.
fn past_timeout() -> usize {
    (TIMEOUT_SECS * 60.0) as usize + 60
}

#[test]
fn an_error_and_a_success_render_with_different_icons_and_edges() {
    let mut h = super::tests::harness();
    h.state_mut().notify(NoticeKind::Error, ERROR);
    h.state_mut().notify(NoticeKind::Success, SUCCESS);
    h.run();
    let error = h.get_by_label(ERROR).rect();
    let success = h.get_by_label(SUCCESS).rect();
    // Each kind has its own icon, beside its own message.
    let error_icon = h.get_by_role_and_label(Role::Image, "Error").rect();
    let success_icon = h.get_by_role_and_label(Role::Image, "Success").rect();
    assert!(error_icon.right() <= error.left() && error_icon.top() < error.bottom() && error_icon.bottom() > error.top());
    assert!(success_icon.right() <= success.left() && success_icon.top() < success.bottom() && success_icon.bottom() > success.top());
    // And its own edge colour, from the theme.
    let t = h.state().theme.tokens();
    assert_eq!(NoticeKind::Error.color(t), t.danger);
    assert_eq!(NoticeKind::Success.color(t), t.done);
    assert_ne!(NoticeKind::Error.color(t), NoticeKind::Success.color(t));
    assert_ne!(NoticeKind::Error.icon(), NoticeKind::Success.icon());
    // Both stay in the stack; the slot holds the latest.
    assert_eq!(h.state().notice.as_deref(), Some(SUCCESS));
    assert!(success.bottom() <= error.top(), "the newest is on top");
}

#[test]
fn three_notices_stack_newest_on_top() {
    let mut h = super::tests::harness();
    let texts = ["First notice", "Second notice", "Third notice", "Fourth notice"];
    for (kind, text) in [NoticeKind::Info, NoticeKind::Success, NoticeKind::Warning, NoticeKind::Error].into_iter().zip(texts) {
        h.state_mut().notify(kind, text);
    }
    h.run();
    assert!(h.query_by_label(texts[0]).is_none(), "only {VISIBLE} show");
    let tops: Vec<f32> = texts[1..].iter().map(|text| h.get_by_label(text).rect().top()).collect();
    assert!(tops[2] < tops[1] && tops[1] < tops[0], "newest on top: {tops:?}");
    assert_eq!(h.query_all_by_role_and_label(Role::Button, DISMISS).count(), VISIBLE);
    // Dismissing one brings the older one back.
    h.get_all_by_role_and_label(Role::Button, DISMISS).next().unwrap().click();
    h.run();
    assert!(h.query_by_label(texts[3]).is_none());
    h.get_by_label(texts[0]);
}

#[test]
fn the_close_button_and_escape_dismiss() {
    let mut h = super::tests::harness();
    h.state_mut().notify(NoticeKind::Error, ERROR);
    h.run();
    h.get_by_role_and_label(Role::Button, DISMISS).click();
    h.run();
    assert!(h.query_by_label(ERROR).is_none());
    assert!(h.state().notice.is_none(), "dismissing the latest message clears it");

    h.state_mut().notify(NoticeKind::Error, ERROR);
    h.run();
    h.get_by_role_and_label(Role::Button, DISMISS).focus();
    h.run();
    assert!(h.get_by_role_and_label(Role::Button, DISMISS).accesskit_node().is_focused());
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.query_by_label(ERROR).is_none());
    assert!(h.query_by_role_and_label(Role::Button, DISMISS).is_none());
}

#[test]
fn escape_without_focus_keeps_the_notice() {
    let mut h = super::tests::harness();
    h.state_mut().notify(NoticeKind::Error, ERROR);
    h.run();
    h.key_press(egui::Key::Escape);
    h.run();
    h.get_by_label(ERROR);
}

#[test]
fn an_error_stays_after_its_timeout_and_a_success_leaves() {
    let mut h = super::tests::harness();
    h.state_mut().notify(NoticeKind::Error, ERROR);
    h.state_mut().notify(NoticeKind::Success, SUCCESS);
    h.run();
    h.run_steps(past_timeout());
    h.run();
    h.get_by_label(ERROR);
    assert!(h.query_by_label(SUCCESS).is_none(), "information and successes time out");
}

#[test]
fn hovering_a_notice_pauses_its_timeout() {
    let mut h = super::tests::harness();
    h.state_mut().notify(NoticeKind::Success, SUCCESS);
    h.run();
    h.hover_at(h.get_by_label(SUCCESS).rect().center());
    h.run_steps(past_timeout());
    h.get_by_label(SUCCESS);
    h.hover_at(Pos2::new(900.0, 100.0));
    h.run_steps(past_timeout());
    h.run();
    assert!(h.query_by_label(SUCCESS).is_none());
}

#[test]
fn the_live_region_is_assertive_for_errors_and_polite_otherwise() {
    let mut h = super::tests::harness();
    h.state_mut().notify(NoticeKind::Error, ERROR);
    h.state_mut().notify(NoticeKind::Success, SUCCESS);
    h.state_mut().notify(NoticeKind::Warning, "Recent projects could not be saved in settings.");
    h.run();
    assert_eq!(h.get_by_label(ERROR).accesskit_node().live(), Live::Assertive);
    assert_eq!(h.get_by_label(SUCCESS).accesskit_node().live(), Live::Polite);
    assert_eq!(h.get_by_label("Recent projects could not be saved in settings.").accesskit_node().live(), Live::Polite);
    // A message set straight into the slot is information.
    h.state_mut().notice = Some("Plain information".into());
    h.run();
    assert_eq!(h.get_by_label("Plain information").accesskit_node().live(), Live::Polite);
}

#[test]
fn the_latest_message_slot_still_shows_and_follows_its_changes() {
    let mut h = super::tests::harness();
    h.state_mut().notice = Some("Older plain message".into());
    h.run();
    h.get_by_label("Older plain message");
    // A plain message follows the slot: replaced, it goes.
    h.state_mut().notice = Some("Newer plain message".into());
    h.run();
    assert!(h.query_by_label("Older plain message").is_none());
    h.get_by_label("Newer plain message");
    // A typed error replaces the plain message but outlives a cleared slot.
    h.state_mut().notify(NoticeKind::Error, ERROR);
    h.run();
    assert!(h.query_by_label("Newer plain message").is_none());
    h.state_mut().notice = None;
    h.run();
    h.get_by_label(ERROR);
    // The same message twice shows once.
    h.state_mut().notify(NoticeKind::Error, ERROR);
    h.run();
    assert_eq!(h.query_all_by_label(ERROR).count(), 1);
}

#[test]
fn a_failed_command_from_the_palette_is_an_error_notice() {
    let mut h = super::tests::harness();
    // A command the session refuses for these params reports through the typed error helper.
    h.state_mut().dispatch_palette_command("canvas.no_such_command");
    h.run();
    let Some(text) = h.state().notice.clone() else { panic!("the failure is reported") };
    assert_eq!(h.get_by_label(&text).accesskit_node().live(), Live::Assertive);
    h.get_by_role_and_label(Role::Image, "Error");
}

/// The kind of the notice the latest-message slot holds.
fn latest_kind(h: &egui_kittest::Harness<'static, NodeCraftApp>) -> Option<NoticeKind> {
    let text = h.state().notice.clone()?;
    h.state().notices.kind_of(&text)
}

#[test]
fn a_file_that_cannot_be_read_is_an_error() {
    let mut h = super::tests::harness();
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.ncraft");
    h.state_mut().start_background_open(missing, false, super::file_dialogs::AfterOpen::File);
    for _ in 0..120 {
        h.step();
        if h.state().notice.is_some() {
            break;
        }
    }
    h.run();
    assert_eq!(latest_kind(&h), Some(NoticeKind::Error), "{:?}", h.state().notice);
    let text = h.state().notice.clone().unwrap();
    assert_eq!(h.get_by_label(&text).accesskit_node().live(), Live::Assertive);
    h.get_by_role_and_label(Role::Image, "Error");
}

#[test]
fn a_blocked_paste_is_a_warning_and_a_damaged_one_an_error() {
    let mut h = super::tests::harness();
    h.run();
    h.hover_at(egui::Pos2::new(400.0, 300.0));
    // Too large to read: nothing was pasted, and the person can paste something smaller.
    h.event(egui::Event::Paste("x".repeat(crate::clipboard::MAX_BYTES + 1)));
    h.run();
    assert_eq!(h.state().notice.as_deref(), Some("The clipboard holds more than 16 MiB; nothing was pasted."));
    assert_eq!(latest_kind(&h), Some(NoticeKind::Warning));
    h.get_by_role_and_label(Role::Image, "Warning");
    // A NodeCraft copy that can't be read is a fault.
    h.event(egui::Event::Paste(format!("{{\"format\":\"{}\", damaged", crate::clipboard::FORMAT)));
    h.run();
    assert!(h.state().notice.as_deref().is_some_and(|notice| notice.starts_with("Can't paste these cards")), "{:?}", h.state().notice);
    assert_eq!(latest_kind(&h), Some(NoticeKind::Error));
}

#[test]
fn a_copy_is_a_success_and_a_bad_image_an_error() {
    use nodecraft_engine::copy_cmds::Clip;
    let mut h = super::tests::harness();
    *h.state().copied.borrow_mut() = Some(Clip::Text("A lighthouse in fog".into()));
    h.run();
    assert_eq!(h.state().notice.as_deref(), Some("Copied the text."));
    assert_eq!(latest_kind(&h), Some(NoticeKind::Success));
    // The copy is handed over at the end of a frame; the stack shows it on the next.
    h.step();
    assert_eq!(h.get_by_label("Copied the text.").accesskit_node().live(), Live::Polite);
    h.get_by_role_and_label(Role::Image, "Success");
    // Pixels that don't fill the size: reported as an error, never copied.
    *h.state().copied.borrow_mut() = Some(Clip::Image { width: 2, height: 2, rgba: vec![0; 3] });
    h.run();
    assert_eq!(h.state().notice.as_deref(), Some("The image couldn't be copied."));
    assert_eq!(latest_kind(&h), Some(NoticeKind::Error));
}

#[test]
fn run_events_map_to_kinds_in_one_place() {
    use super::notices::kind_for;
    use nodecraft_engine::run_host::RunNotice;
    use nodecraft_types::{CanvasId, NodeId};
    let (canvas, node) = (CanvasId::from_bytes([7; 16]), NodeId::from_bytes([8; 16]));
    let reason = || "the provider refused the request".to_owned();
    for event in [
        RunNotice::Failed { canvas, node, reason: reason(), unsent: false },
        RunNotice::Unaccounted { canvas, node, reason: reason() },
        RunNotice::Refused { reason: reason() },
        RunNotice::Unsaved { reason: reason() },
    ] {
        assert_eq!(kind_for(&event), Some(NoticeKind::Error));
    }
    assert_eq!(kind_for(&RunNotice::Partial { canvas, node, reason: reason() }), Some(NoticeKind::Warning));
    assert_eq!(kind_for(&RunNotice::CutShort { canvas, node, reason: reason() }), Some(NoticeKind::Warning));
    assert_eq!(kind_for(&RunNotice::Placed { canvas, node }), Some(NoticeKind::Success));
    for event in [
        RunNotice::Started { canvas, nodes: vec![node] },
        RunNotice::Recorded { canvas, node },
        RunNotice::Cancelled { canvas, node },
        RunNotice::Stopped { canvas, node },
        RunNotice::Finished { canvas },
        RunNotice::Estimated { request: 1, canvas, quoted: 1, unquoted: 0 },
        RunNotice::NotEstimated { request: 1, reason: reason() },
    ] {
        assert_eq!(kind_for(&event), None, "shows no notice");
    }
    // Several at once take the most severe kind.
    assert!(NoticeKind::Error > NoticeKind::Warning && NoticeKind::Warning > NoticeKind::Success && NoticeKind::Success > NoticeKind::Info);
}

#[test]
fn escape_on_a_focused_notice_does_nothing_else() {
    let mut h = super::tests::chain_harness();
    h.run();
    let first = *h.state().session.document().canvases().get(&h.state().canvas).unwrap().nodes().keys().next().unwrap();
    h.state_mut().selection.only(first);
    h.state_mut().notify(NoticeKind::Error, ERROR);
    h.run();
    h.get_by_role_and_label(Role::Button, DISMISS).focus();
    h.run();
    h.key_press(egui::Key::Escape);
    h.run();
    assert!(h.query_by_label(ERROR).is_none(), "Escape dismissed the focused notice");
    assert!(h.state().selection.nodes().contains(&first), "and didn't also clear the selection");
}

/// Review follow-ups: several run events in one frame lead with the most severe one's text.
#[test]
fn several_run_events_lead_with_the_most_severe() {
    let told = vec![(NoticeKind::Success, "The held result is on the canvas.".to_owned()), (NoticeKind::Error, "A run failed: no credit.".to_owned())];
    assert_eq!(super::runs::lead(&told), Some((NoticeKind::Error, "A run failed: no credit. (and 1 more)".to_owned())));
    assert_eq!(super::runs::lead(&told[..1]), Some((NoticeKind::Success, "The held result is on the canvas.".to_owned())));
    assert_eq!(super::runs::lead(&[]), None);
}

/// A message added beside a typed one keeps both, each once and in its own kind; the slot holds
/// them joined. Beside an untyped message the two are one entry.
#[test]
fn a_message_added_beside_another_shows_each_once() {
    const ADDED: &str = "Some downloaded templates were skipped.";
    let mut h = super::tests::harness();
    {
        let app = h.state_mut();
        app.notice = app.notices.error(ERROR);
        let slot = app.notice.take();
        app.notice = app.notices.add(NoticeKind::Warning, slot, ADDED, false);
    }
    h.run();
    assert_eq!(h.state().notice.as_deref(), Some(format!("{ERROR} {ADDED}").as_str()));
    assert_eq!(h.query_all_by_label(ERROR).count(), 1, "the error shows once");
    assert_eq!(h.state().notices.kind_of(ERROR), Some(NoticeKind::Error), "and keeps its kind");
    assert_eq!(h.state().notices.kind_of(ADDED), Some(NoticeKind::Warning));
    assert!(h.query_by_label(&format!("{ERROR} {ADDED}")).is_none(), "no joined copy");

    let mut h = super::tests::harness();
    h.state_mut().notice = Some("Plain note.".into());
    h.run();
    {
        let app = h.state_mut();
        let slot = app.notice.take();
        app.notice = app.notices.add(NoticeKind::Warning, slot, ADDED, false);
    }
    h.run();
    assert_eq!(h.state().notices.kind_of(&format!("Plain note. {ADDED}")), Some(NoticeKind::Warning));
    assert!(h.query_by_label("Plain note.").is_none(), "folded into one entry");
}

/// Beside as many errors as are kept, a failure that would go by itself takes none of their places, and an
/// offer, which stays, takes the oldest one's. Neither is mistaken for the error that is last.
#[test]
fn a_full_stack_keeps_its_errors_apart_from_what_comes_after() {
    let mut h = super::tests::harness();
    let app = h.state_mut();
    let card = (app.canvas, NodeId::from_bytes([1; 16]));
    let error = |n: usize| format!("Error {n}.");
    for n in 0..8 {
        app.notice = app.notices.error(error(n));
    }
    app.notice = app.notices.failure(NoticeKind::Warning, "It can't be split.", [(card, Work::Live)], None);
    app.notices.told((card, Work::Live), &mut app.notice);
    app.notices.settled(&[card], &mut app.notice);
    for n in 0..8 {
        assert_eq!(app.notices.kind_of(&error(n)), Some(NoticeKind::Error), "{n}");
    }
    app.notice = app.notices.offer("It can be opened now.", "Open the project", Target::HeldOpen);
    h.run_steps(past_timeout());
    let kind = |text: &str| h.state().notices.kind_of(text);
    assert_eq!((kind("It can be opened now."), kind(&error(0)), kind(&error(1))), (Some(NoticeKind::Info), None, Some(NoticeKind::Error)));
}

/// A notice never lies on an open panel's controls: it stays left of the panel, or in a window too
/// narrow for that below it, a few lines tall, with the panel giving way.
#[test]
fn a_notice_leaves_an_open_panel_clear() {
    const LONG: &str = "The provider refused the request because the picture is larger than it takes. Choose a smaller size and run the card again; nothing was charged for this one.";
    for size in [Vec2::new(1000.0, 700.0), Vec2::new(720.0, 400.0), Vec2::new(640.0, 400.0), Vec2::new(420.0, 600.0)] {
        for texts in [&[SUCCESS][..], &[LONG, ERROR, SUCCESS][..]] {
            let app = NodeCraftApp::headless().unwrap();
            let mut h = egui_kittest::Harness::builder().with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
            h.run();
            super::topbar_tests::open_entry(&mut h, "Budgets");
            h.run_steps(6);
            let alone = crate::floating::open_panels(&h.ctx);
            assert_eq!(alone.len(), 1, "{size:?}");
            for text in texts {
                h.state_mut().notify(NoticeKind::Error, *text);
            }
            h.run_steps(12);
            super::panel_check::check_open_panels(&h, "Budgets with a notice");
            let newest = *texts.last().unwrap();
            let settled = |h: &egui_kittest::Harness<'static, NodeCraftApp>| {
                let close = h.query_all_by_role_and_label(Role::Button, DISMISS).map(|node| node.rect()).fold(Rect::NOTHING, Rect::union);
                (h.get_by_label(newest).rect().union(close), crate::floating::open_panels(&h.ctx))
            };
            let (notice, panels) = settled(&h);
            let screen = h.ctx.content_rect();
            assert!(screen.contains_rect(h.get_by_label(newest).rect()), "{size:?}: {notice:?}");
            assert!(panels.iter().all(|panel| !panel.intersect(notice.intersect(screen)).is_positive()), "{size:?}: {notice:?} on {panels:?}");
            h.run_steps(5);
            assert_eq!(settled(&h).1, panels, "{size:?}: it has come to rest");
            // Gone, it gives the room back.
            for _ in texts {
                h.get_all_by_role_and_label(Role::Button, DISMISS).next().unwrap().click();
                h.run_steps(6);
            }
            assert_eq!(crate::floating::open_panels(&h.ctx), alone, "{size:?}");
        }
    }
}

/// Nor on anything else of the window: the bars, the rail, the zoom pill, the map, Comments or Tag
/// filter. With nothing in the way it stands in the middle of the bottom.
#[test]
fn a_notice_lies_on_nothing_of_the_window() {
    const LONG: &str = "The provider refused the request because the picture is larger than it takes. Choose a smaller size and run the card again; nothing was charged for this one.";
    for size in [Vec2::new(1440.0, 900.0), Vec2::new(1000.0, 700.0), Vec2::new(640.0, 400.0), Vec2::new(500.0, 640.0), Vec2::new(320.0, 200.0)] {
        for panel in [None, Some("Comments"), Some("Tag filter")] {
            for texts in [&[SUCCESS][..], &[LONG, ERROR, SUCCESS][..]] {
                let app = NodeCraftApp::headless().unwrap();
                let mut h = egui_kittest::Harness::builder().with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
                h.state_mut().navigation.visible = true;
                h.run();
                if let Some(panel) = panel {
                    super::topbar_tests::open_entry(&mut h, panel);
                    h.run_steps(6);
                }
                for text in texts {
                    h.state_mut().notify(NoticeKind::Error, *text);
                }
                h.run_steps(12);
                let what = format!("{size:?}, {panel:?}, {}", texts.len());
                let newest = h.get_by_label(texts.last().unwrap()).rect();
                let close = h.query_all_by_role_and_label(Role::Button, DISMISS).map(|node| node.rect()).fold(Rect::NOTHING, Rect::union);
                let app = h.state();
                // A few lines of a stack that scrolls are in sight.
                let strip = app.notices.strip();
                let seen = if strip > 0.0 { app.viewport.with_min_y(app.viewport.bottom() - strip + 8.0) } else { app.viewport };
                let notice = newest.union(close).intersect(seen);
                assert!(notice.is_positive() && app.viewport.contains_rect(newest), "{what}: {newest:?}");
                let frame = app.shell_frame();
                for (name, rect) in frame.pieces() {
                    assert!(!rect.intersect(notice).is_positive(), "{what}: {notice:?} on {name} {rect:?}");
                }
                if app.tag_filter.open {
                    assert!(!app.tag_rect().intersect(notice).is_positive(), "{what}: {notice:?} on the tag filter {:?}", app.tag_rect());
                }
                if !app.navigation.covered && !app.navigation.away {
                    let corner = crate::navigation::layout(app.beside_dock(), true, app.theme.tokens());
                    assert!(
                        ![corner.toolbar, corner.map].iter().any(|rect| rect.intersect(notice).is_positive()),
                        "{what}: {notice:?} on {:?}",
                        corner.overlay
                    );
                }
                if size.x > 900.0 && panel.is_none() {
                    assert!((notice.center().x - app.viewport.center().x).abs() < 14.0, "{what}: {notice:?} is off the middle");
                }
            }
        }
    }
}

/// A notice about a card stands beside it, not on the end of the card where it says the same and
/// offers what to do. Any other notice, or one with no room beside the card, stays in the middle.
#[test]
fn a_notice_about_a_card_leaves_that_card_in_sight() {
    let node = NodeId::from_bytes([42; 16]);
    for (size, room) in [(Vec2::new(1200.0, 800.0), true), (Vec2::new(500.0, 640.0), false)] {
        let mut app = NodeCraftApp::headless().unwrap();
        let canvas = app.canvas;
        app.session.dispatch("node.create", &json!({"canvas": canvas, "id": node, "kind": "text.split", "pos": {"x": 900, "y": 0}})).unwrap();
        let mut h = egui_kittest::Harness::builder().with_size(size).build_ui_state(|ui, app: &mut NodeCraftApp| app.show(ui), app);
        h.run();
        let card = |h: &egui_kittest::Harness<'static, NodeCraftApp>| {
            h.state().view.rect_to_screen(h.state().viewport.min, h.state().navigation.geometry.rects[&node])
        };
        // Its lower end where a notice stands.
        let foot = h.state().viewport.center_bottom() - Vec2::new(0.0, 30.0);
        let at = card(&h).center_bottom();
        h.state_mut().view.pan_by(foot - at);
        h.run();
        let mut plain = None;
        for about in [None, Some("failed"), Some("comes next")] {
            let app = h.state_mut();
            app.notice = match about {
                None => app.notices.error(ERROR),
                Some("failed") => app.notices.failure(NoticeKind::Error, ERROR, [((canvas, node), Work::Run)], None),
                Some(_) => app.notices.sent_on(NoticeKind::Success, ERROR, Some(Sent { canvas, on: node, into: vec![node] }), None, false),
            };
            let about = about.is_some();
            h.run_steps(8);
            let close = h.get_by_role_and_label(Role::Button, DISMISS).rect();
            let notice = h.get_by_label(ERROR).rect().union(close);
            assert!(h.state().viewport.contains_rect(notice), "{size:?}: {notice:?}");
            assert_eq!(notice.intersects(card(&h)), !(about && room), "{size:?}, {about}: {notice:?} and {:?}", card(&h));
            assert_eq!(notice == *plain.get_or_insert(notice), !(about && room), "{size:?}, {about}: {notice:?}");
            h.get_by_role_and_label(Role::Button, DISMISS).click();
            h.run_steps(4);
        }
    }
}

/// What goes on for a while stands above the notices, one above the other.
#[test]
fn work_that_goes_on_stands_above_the_notices() {
    let mut h = egui_kittest::Harness::builder().with_size(Vec2::new(1000.0, 700.0)).build_ui_state(
        |ui, app: &mut NodeCraftApp| {
            app.show(ui);
            let t = app.theme.tokens();
            for (id, words) in [("one", "Reading pictures"), ("two", "Splitting a page")] {
                super::notices::working(ui.ctx(), t, id, words.into(), Some(0.5), "Stop");
            }
        },
        NodeCraftApp::headless().unwrap(),
    );
    h.run_steps(6);
    let places = |h: &egui_kittest::Harness<'static, NodeCraftApp>| ["one", "two"].map(|id| egui::AreaState::load(&h.ctx, egui::Id::new(id)).unwrap().rect());
    let [one, two] = places(&h);
    assert!(two.bottom() < one.top() && (one.bottom() - (h.state().viewport.bottom() - 12.0)).abs() < 1.5, "{one:?} {two:?}");
    h.state_mut().notify(NoticeKind::Error, ERROR);
    h.run_steps(8);
    let notice = h.get_by_label(ERROR).rect();
    let [above, two] = places(&h);
    assert!(above.bottom() < notice.top() && two.bottom() < above.top(), "{notice:?} {above:?} {two:?}");
    assert!((above.center().x - one.center().x).abs() < 1.0);
    h.run_steps(4);
    assert_eq!(places(&h), [above, two], "it has come to rest");
}

/// A window that isn't drawn queues what it has to say. Its time runs from when it is first seen,
/// however long after another notice that was.
#[test]
fn a_notice_queued_while_the_window_is_out_of_sight_is_shown_for_its_whole_time() {
    let ctx = egui::Context::default();
    let mut notices = super::notices::Notices::default();
    let begin = |notices: &mut super::notices::Notices, time: f64| {
        ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| notices.begin(ui.ctx())).textures_delta.clear();
        notices.visible().map(|notice| notice.text.clone()).collect::<Vec<_>>()
    };
    notices.success("seen before");
    assert_eq!(begin(&mut notices, 1.0), ["seen before"]);
    notices.warning("queued out of sight");
    assert_eq!(begin(&mut notices, 600.0), ["queued out of sight"]);
    assert_eq!(begin(&mut notices, 600.0 + f64::from(TIMEOUT_SECS) - 1.0), ["queued out of sight"]);
    assert_eq!(begin(&mut notices, 600.0 + f64::from(TIMEOUT_SECS) + 1.0), Vec::<String>::new());
}

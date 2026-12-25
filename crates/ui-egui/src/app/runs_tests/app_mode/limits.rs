//! What a Technique's form says and offers once what was paid for isn't all in its result (#1239).
use super::super::super::card_states::KEPT_PAID;
use super::super::super::generate::CONTINUE_HIGHER;
use super::super::batch_back::Painter;
use super::super::stop_at::{CONSENT, SECOND, pictured, two_on, type_amount};
use super::*;

const WITHOUT: &str = "The result below was made without it.";
const ANOTHER: &str = "The result below is another one.";
const UNFINISHED: &str = "An earlier run didn't finish";
const USES: &str = "A paid result waits in the queue panel. This run uses it unless something before it changed";

fn button(h: &mut Harness<'static, NodeCraftApp>, label: &str) {
    crate::app::tests::pictures(h);
    h.query_all_by_role_and_label(Role::Button, label).last().unwrap().scroll_to_me();
    h.run_steps(20);
    let at = h.query_all_by_role_and_label(Role::Button, label).last().unwrap().rect().center();
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        h.step();
    }
}

fn offers(h: &Harness<'static, NodeCraftApp>, label: &str) -> bool {
    h.query_all_by_role_and_label(Role::Button, label).any(|button| !button.accesskit_node().is_disabled())
}

/// Accepts the open question with this amount to stop at, and waits for the run to end.
fn up_to(h: &mut Harness<'static, NodeCraftApp>, amount: &str, start: &str) {
    frames(h, |app| app.run_confirm.as_ref().is_some_and(|confirm| !confirm.estimating()));
    type_amount(h, amount);
    h.get_by_role_and_label(Role::CheckBox, CONSENT).click();
    h.run_steps(4);
    button(h, start);
    frames(h, |app| app.run_confirm.is_none() && idle(app));
}

/// The form of a Technique that makes two pictures of each subject, at 0.04 USD each, after a run that
/// was stopped before the second of the owl.
fn stopped_short() -> (Harness<'static, NodeCraftApp>, stop_at::OneAtATime) {
    let (mut h, provider) = two_on("mock-metered", 0);
    placed(&mut h, "a fox\nan owl", &[(N, "Drawing"), (SECOND, "Sketch")]);
    button(&mut h, "Run");
    up_to(&mut h, "0.13", "Refresh now");
    assert_eq!(provider.mock.billed(), 3, "a fourth would have made it 0.16 USD");
    assert_eq!(results(h.state()).len(), 1);
    assert!(results(h.state())[0].incomplete.is_some(), "the fox has both");
    (h, provider)
}

fn held(app: &NodeCraftApp) -> usize {
    app.runs.as_ref().unwrap().held().len()
}

#[test]
fn a_technique_that_stopped_at_its_limit_goes_on_from_its_form() {
    let (mut h, provider) = stopped_short();
    assert!(says(&h, "1 of 2 items didn't finish. Run it again with a higher limit. The price is shown first."));
    assert!(says(&h, KEPT_PAID) && says(&h, PARTLY) && !says(&h, EARLIER) && !says(&h, WITHOUT) && !says(&h, ANOTHER));
    assert!(!says(&h, "only what is missing"), "a technique's steps run together");
    assert!(offers(&h, CONTINUE_HIGHER) && !offers(&h, "Try again"));
    assert!(h.state().notices.is_empty(), "the form says it, and no notice says it again: {:?}", h.state().notice);
    pictured(&mut h, "app-mode-stopped-at-its-limit");

    // Its price is asked over the form, and Escape answers that first.
    button(&mut h, CONTINUE_HIGHER);
    frames(&mut h, |app| app.run_confirm.as_ref().is_some_and(|confirm| !confirm.estimating()));
    assert!(h.state().app_mode.is_some(), "the form stays");
    assert!(says(&h, USES));
    pictured(&mut h, "app-mode-continue-price");
    h.key_press(egui::Key::Escape);
    h.run_steps(6);
    assert!(h.state().run_confirm.is_none() && h.state().app_mode.is_some());
    assert_eq!(provider.mock.billed(), 3);

    button(&mut h, CONTINUE_HIGHER);
    up_to(&mut h, "1", "Continue now");
    assert_eq!(provider.mock.billed(), 4, "only the owl's second picture");
    assert_eq!(held(h.state()), 0, "the first went into the result");
    let last = results(h.state()).last().unwrap();
    assert!(last.incomplete.is_none());
    assert_eq!(h.state().runs.as_ref().unwrap().made(C, PLACED), [last.id], "of the run that went on, held result and all");
    for gone in [KEPT_PAID, PARTLY, EARLIER, WITHOUT, ANOTHER, UNFINISHED, CONTINUE_HIGHER] {
        assert!(!says(&h, gone), "{gone}");
    }
    pictured(&mut h, "app-mode-continued");
}

/// One that goes on and is stopped again has made nothing: what is below is from before it.
#[test]
fn a_technique_that_goes_on_and_makes_nothing_says_so() {
    let (mut h, provider) = stopped_short();
    subjects(&mut h, "a hen");
    button(&mut h, CONTINUE_HIGHER);
    up_to(&mut h, "0.05", "Continue now");
    assert_eq!(provider.mock.billed(), 4, "one of the hen's two");
    assert_eq!(results(h.state()).len(), 1);
    assert!(says(&h, KEPT_PAID) && says(&h, EARLIER) && !says(&h, PARTLY));
    assert!(offers(&h, CONTINUE_HIGHER));
    assert!(h.state().notices.is_empty(), "{:?}", h.state().notice);
}

#[test]
fn a_form_says_what_waits_for_its_next_run_after_a_restart() {
    let (mut h, provider) = stopped_short();
    h.state_mut().runs.as_mut().unwrap().test_forget_ends();
    h.run_steps(6);
    assert!(says(&h, UNFINISHED) && says(&h, KEPT_PAID) && says(&h, WITHOUT));
    assert!(!says(&h, ANOTHER) && !says(&h, PARTLY) && !says(&h, EARLIER));
    pictured(&mut h, "app-mode-held-paid-results");

    button(&mut h, "Run again");
    frames(&mut h, |app| app.run_confirm.as_ref().is_some_and(|confirm| !confirm.estimating()));
    assert!(h.state().app_mode.is_some() && says(&h, USES));
    button(&mut h, "Cancel");
    h.run_steps(6);

    // A run of something else finishes. What it had no use for doesn't cover its result, and is still kept.
    subjects(&mut h, "a hen");
    button(&mut h, "Run");
    up_to(&mut h, "1", "Refresh now");
    assert_eq!((provider.mock.billed(), held(h.state())), (5, 1));
    assert!(!says(&h, UNFINISHED) && !says(&h, KEPT_PAID) && !says(&h, WITHOUT));

    // Asked for again, it is used, without being asked for a person's decision in between.
    subjects(&mut h, "an owl");
    button(&mut h, "Run");
    up_to(&mut h, "1", "Refresh now");
    assert_eq!((provider.mock.billed(), held(h.state())), (6, 0));
}

/// A launch of the app with its run journal at `path`: on `project`, or on a new one with the Technique.
fn launch(provider: &Painter, path: &std::path::Path, project: Option<Project>) -> Harness<'static, NodeCraftApp> {
    let made = provider.clone();
    let first = project.is_none();
    let mut h = scene_with(Box::new(move |_, _| Ok(Arc::new(made.clone()))), |scene, _| {
        if let Some(project) = project {
            *scene = project;
        }
    });
    h.state_mut().runs.as_mut().unwrap().open_journal(path.to_owned());
    if first {
        placed(&mut h, "a fox\nan owl", &[(N, "Drawing")]);
    } else {
        opened(&mut h);
    }
    h
}

/// After a run that drew a hen, one that draws a fox and an owl is cut off by a restart, with the owl
/// still being drawn.
fn cut_off(provider: &Painter, path: &std::path::Path) -> Project {
    let mut h = launch(provider, path, None);
    subjects(&mut h, "a hen");
    run(&mut h);
    frames(&mut h, |app| idle(app) && results(app).len() == 1);
    subjects(&mut h, "a fox\nan owl");
    run(&mut h);
    let held = path.with_file_name("held");
    let saved = || std::fs::read_dir(&held).map_or(0, |files| files.flatten().filter(|file| file.path().extension().is_some_and(|ext| ext == "held")).count());
    frames(&mut h, |_| saved() == 1 && std::fs::read_to_string(path).is_ok_and(|journal| journal.matches("\"remote_id\"").count() == 1));
    h.state().session.document().clone()
}

/// The run a restart cut off is still one run: what comes back of it is told as made by it.
#[test]
fn what_comes_back_after_a_restart_is_of_the_run_it_cut_off() {
    let provider = Painter::default();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runs.json");
    let project = cut_off(&provider, &path);
    let mut h = launch(&provider, &path, Some(project));
    frames(&mut h, |app| results(app).len() == 2 && !idle(app) && !app.runs.as_ref().unwrap().jobs().is_empty());
    assert!(results(h.state())[1].incomplete.is_some());
    assert!(says(&h, "The result below is what this run has made so far."), "the owl is still followed");
    provider.go.store(true, Ordering::SeqCst);
    frames(&mut h, |app| idle(app) && results(app).last().is_some_and(|last| last.incomplete.is_none()));
    let last = results(h.state()).last().unwrap().id;
    assert!(h.state().runs.as_ref().unwrap().made(C, PLACED).contains(&last));
    for wrong in [EARLIER, PARTLY, WITHOUT, ANOTHER, UNFINISHED, "from before this run", "Out of date"] {
        assert!(!says(&h, wrong), "{wrong}");
    }
    assert_eq!(provider.sent.load(Ordering::SeqCst), 3);
}

/// What a restart left without a place on the card is used by the next run that asks for it.
#[test]
fn what_found_no_place_after_a_restart_is_used_by_the_next_run() {
    let provider = Painter::default();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("runs.json");
    let mut project = cut_off(&provider, &path);
    // The form asks for the hen again when NodeCraft starts.
    Change::SetParam { canvas: C, id: BATCH, name: "text".into(), value: Some(Value::Text("a hen".into())) }.apply(&mut project).unwrap();
    provider.go.store(true, Ordering::SeqCst);
    let mut h = launch(&provider, &path, Some(project));
    frames(&mut h, |app| idle(app) && held(app) == 2);
    assert!(says(&h, "its card or its batch changed since it was sent") && says(&h, KEPT_PAID));
    assert!(says(&h, EARLIER) && !says(&h, PARTLY) && !says(&h, WITHOUT) && !says(&h, ANOTHER));

    subjects(&mut h, "a fox\nan owl");
    button(&mut h, "Try again");
    frames(&mut h, |app| app.run_confirm.is_some());
    assert!(says(&h, "2 paid results wait in the queue panel. This run uses them unless something before them changed"));
    let accept = h.get_by_label_contains("Generate for").accesskit_node().label().unwrap_or_default();
    button(&mut h, &accept);
    frames(&mut h, |app| app.run_confirm.is_none() && idle(app) && held(app) == 0);
    let last = results(h.state()).last().unwrap();
    assert!(last.incomplete.is_none());
    assert_eq!(h.state().runs.as_ref().unwrap().made(C, PLACED), [last.id]);
    assert_eq!(provider.sent.load(Ordering::SeqCst), 3, "nothing is bought twice");
}

/// What waits for a person stands beside a result that is another one. Kept, it is of the run that made it.
#[test]
fn what_is_kept_from_the_form_is_the_runs_own() {
    let provider = Painter::default();
    provider.go.store(true, Ordering::SeqCst);
    provider.cut.store(true, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let mut h = launch(&provider, &dir.path().join("runs.json"), None);
    run(&mut h);
    frames(&mut h, |app| idle(app) && held(app) == 1);
    assert!(says(&h, "A paid result isn't on its card") && says(&h, "stopped before it was done") && says(&h, ANOTHER));
    assert!(!says(&h, WITHOUT) && !says(&h, PARTLY) && !says(&h, "Running it again uses it"), "a run would buy it again");
    pictured(&mut h, "app-mode-held-for-a-decision");
    button(&mut h, "Keep result");
    frames(&mut h, |app| held(app) == 0);
    assert!(h.state().app_mode.is_some(), "the form stays");
    let last = results(h.state()).last().unwrap();
    assert!(last.incomplete.is_none() && h.state().runs.as_ref().unwrap().made(C, PLACED).contains(&last.id));
    for wrong in [EARLIER, PARTLY, WITHOUT, ANOTHER, UNFINISHED] {
        assert!(!says(&h, wrong), "{wrong}");
    }
    assert_eq!(provider.sent.load(Ordering::SeqCst), 2);
}

//! What is said about the project a new one replaces. The flows themselves are tested where the files
//! are (`file_dialogs`, `web_files`) and where live sharing is.
use super::*;

fn before(unsaved: bool, saved: bool, shared: Option<bool>) -> Before {
    Before { unsaved, saved, left: LeftFor::default(), shared }
}

#[test]
fn what_waits_for_the_project_before_is_counted_and_says_how_to_get_it() {
    let said = |jobs, held| waiting(LeftFor { jobs, held }, "the project before");
    assert_eq!(said(0, 0), None);
    assert_eq!(said(1, 0).unwrap(), "1 job is still running for the project before. Open it again to put the result on its card.");
    assert_eq!(said(0, 2).unwrap(), "2 results are held for the project before. Open it again to put the results on their cards.");
    assert_eq!(said(3, 1).unwrap(), "3 jobs are still running and 1 result is held for the project before. Open it again to put the results on their cards.");
}

#[test]
fn only_unsaved_work_and_live_sharing_are_asked_about() {
    let mut calm = before(false, true, None);
    calm.left.jobs = 2;
    assert!(!calm.asks(), "running jobs go on, which is said afterwards");
    assert!(before(true, false, None).asks() && before(false, true, Some(true)).asks());

    let shared = before(true, true, Some(true));
    assert_eq!(shared.title(), "Save changes before starting a new project?");
    assert_eq!(shared.also().len(), 1, "{:?}", shared.also());
    let shared = before(false, true, Some(true));
    assert_eq!((shared.title(), shared.also().len()), ("Stop sharing and start a new project?", 0));
    assert_eq!(before(false, false, Some(false)).title(), "Leave the shared project?");

    // The sharing can end while the question is up: nothing is said about it any more.
    let ended = before(false, true, None);
    let said = format!("{} {}", ended.title(), ended.words(true, true));
    assert!(ended.title() == "Start a new project?" && !said.contains("haring") && !said.contains("others"), "{said}");

    // Without a file there is nothing to open again.
    let mut never_saved = before(true, false, None);
    never_saved.left.jobs = 1;
    assert!(never_saved.also()[0].ends_with("save it, or it can't be opened again."), "{:?}", never_saved.also());
    assert!(never_saved.words(true, true).contains("since this question opened included"));
}

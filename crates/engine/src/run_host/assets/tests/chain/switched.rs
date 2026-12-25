//! Another project, or the same one again, is opened while a run is going (#1264). A run keeps the
//! media its steps read, so it goes on: nothing it paid for is lost, and nothing is bought twice.
use super::*;

const PROMPTS: NodeId = NodeId::from_bytes([9; 16]);
const MODELLED: NodeId = NodeId::from_bytes([10; 16]);

/// A Technique of three paid steps, the last of which reads what both before it made.
fn three_steps(kept: Kept) -> Chain {
    let mut f = chain_kept(PRICED, kept);
    f.remove(&[LOCAL]);
    f.wire(50, (FIRST, "out"), (SECOND, "image"));
    f.wire_nth(51, (FIRST, "out"), (ASIDE, "image"), 0);
    f.wire_nth(52, (SECOND, "out"), (ASIDE, "image"), 1);
    f.publish(ASIDE);
    f
}

impl Chain {
    fn file(&self) -> serde_json::Value {
        json!({"location": self._dir.path().join("sea.ncraft"), "discard_dirty": true})
    }
    fn save(&mut self) {
        let file = json!({"location": self._dir.path().join("sea.ncraft")});
        self.session.dispatch("file.save_as", &file).unwrap();
    }
    fn reopen(&mut self) {
        let file = self.file();
        self.session.dispatch("file.open", &file).unwrap();
    }
}

#[test]
fn a_technique_goes_on_after_another_project_was_opened_and_its_results_wait_for_their_own() {
    for kept in [Kept::SavedInMemory, Kept::Saved] {
        let mut f = three_steps(kept);
        f.save();
        let first = f.session.document().id();
        let before = f.session.assets().len();
        f.start("selected", &[PLACED], 3);
        // What the first step made is in, and the step after it is under way.
        f.until(|f| f.session.assets().len() > before);
        f.session.dispatch("file.new", &json!({"discard_dirty": true})).unwrap();
        let new = f.session.document().clone();
        f.done();
        assert_eq!(f.bought(), 3, "{kept:?}: every step found what it reads: {:?}", f.notices);
        assert!(f.why(PLACED).contains(crate::run_host::run_files::CLOSED), "{}", f.why(PLACED));
        assert!(f.why(PLACED).contains("running this card again uses it"), "{}", f.why(PLACED));
        assert_eq!((f.session.document(), f.session.assets().len()), (&new, 0), "{kept:?}: the open project gets nothing of it");
        assert!(f.host.held_results().iter().all(|held| held.paid), "{:?}", f.host.held_results());
        assert_eq!(f.host.left_for(first).held, 3, "{kept:?}");
        assert_eq!(f.host.left_for(new.id()), Default::default());

        f.reopen();
        f.start("selected", &[PLACED], 3);
        f.done();
        assert_eq!((f.bought(), f.results([PLACED]), f.host.held_results().len()), (3, [1], 0), "{kept:?}: nothing is bought twice: {:?}", f.notices);
    }
}

#[test]
fn a_technique_whose_project_is_opened_again_meanwhile_still_puts_its_result_on_its_card() {
    for kept in [Kept::SavedInMemory, Kept::Saved] {
        let mut f = three_steps(kept);
        f.save();
        let referred = f.session.assets().len();
        f.start("selected", &[PLACED], 3);
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut let_go = 0;
        while f.host.is_busy() {
            f.notices.extend(f.host.pump(&mut f.session));
            // Once it is on the card, opening the file again would leave it out: it isn't saved yet.
            if f.host.is_busy() && f.results([PLACED]) == [0] {
                let_go += usize::from(f.session.assets().len() > referred);
                f.reopen();
            }
            assert!(Instant::now() < deadline, "{:?}", f.notices);
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(let_go > 0, "{kept:?}: something a step had made went with the project");
        assert_eq!((f.bought(), f.results([PLACED]), f.host.held_results().len()), (3, [1], 0), "{kept:?}: {:?}", f.notices);
        f.save();
        f.reopen();
        assert_eq!(f.results([PLACED]), [1], "and it is in the file, picture and all");
    }
}

/// A batch's result names the files of every item, and its earlier ones came in before the project was
/// opened again.
#[test]
fn a_batch_whose_project_is_opened_again_meanwhile_keeps_every_item() {
    for kept in [Kept::SavedInMemory, Kept::Saved] {
        let mut f = chain_kept(PRICED, kept);
        f.add(PROMPTS, nodecraft_nodes::batch::ID, []);
        f.add(MODELLED, nodecraft_nodes::generation::MESH_KIND, [("model", "fixture.sculptor")]);
        let text = json!({"canvas": C, "id": PROMPTS, "name": "text", "value": Value::Text("a cup\na bowl\na plate\na jug\na dish\na pan".into())});
        f.session.dispatch("node.param_set", &text).unwrap();
        f.wire(50, (PROMPTS, "item"), (MODELLED, "prompt"));
        f.route(&[MODELLED]);
        f.save();
        let before = f.session.assets().len();
        f.painter.1.store(2, Ordering::SeqCst);
        f.start("selected", &[MODELLED], 6);
        f.until(|f| f.session.assets().len() == before + 2);
        f.reopen();
        assert_eq!(f.session.assets().len(), before, "{kept:?}: the first items' files went with the project");
        f.painter.1.store(0, Ordering::SeqCst);
        f.done();
        assert_eq!((f.bought(), f.results([MODELLED]), f.host.held_results().len()), (6, [1], 0), "{kept:?}: {:?}", f.notices);
    }
}

/// Reads a project only once it is let.
#[derive(Default)]
struct Reader(Mutex<Vec<crate::save_runner::SaveJob>>);

impl crate::save_runner::SaveRunner for Reader {
    fn spawn(&self, job: crate::save_runner::SaveJob) -> Result<(), crate::save_runner::SaveJob> {
        self.0.lock().unwrap().push(job);
        Ok(())
    }
}

/// While a project is read, the session takes nothing in. A result that comes then isn't refused for
/// it: it waits for the project, which may be its own.
#[test]
fn a_result_that_comes_while_a_project_is_being_opened_waits_for_it() {
    for same in [true, false] {
        let mut f = chain_kept(PRICED, Kept::Saved);
        f.save();
        let first = f.session.document().id();
        let reader = Arc::new(Reader::default());
        f.session.set_save_runner(Arc::<Reader>::clone(&reader));
        f.start("selected", &[FIRST], 1);
        let mut file = f.file();
        file["background"] = json!(true);
        if !same {
            let other = f._dir.path().join("other.ncraft");
            let copy = nodecraft_format::NativeStorage::new(f._dir.path().join("elsewhere")).unwrap();
            let mut session = Session::new(Project::new(ProjectId::from_bytes([99; 16]), "Another").unwrap()).unwrap();
            session.attach_storage(Box::new(copy)).unwrap();
            session.dispatch("file.save_as", &json!({"location": other})).unwrap();
            file["location"] = json!(other);
        }
        assert_eq!(f.session.dispatch("file.open", &file).unwrap()["opening"], true);
        f.until(|f| f.painter.0.lock().unwrap().len() == 1 && f.host.is_preparing_results());
        for _ in 0..20 {
            f.notices.extend(f.host.pump(&mut f.session));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(f.host.is_busy() && f.host.held_results().is_empty(), "{:?}", f.notices);

        let job = reader.0.lock().unwrap().pop().unwrap();
        job.run();
        f.session.poll_file().unwrap().unwrap();
        f.done();
        assert_eq!(f.bought(), 1);
        if same {
            assert_eq!((f.results([FIRST]), f.host.held_results().len()), ([1], 0), "{:?}", f.notices);
        } else {
            assert_eq!(f.host.left_for(first), crate::run_host::LeftFor { jobs: 0, held: 1 }, "{:?}", f.notices);
        }
    }
}

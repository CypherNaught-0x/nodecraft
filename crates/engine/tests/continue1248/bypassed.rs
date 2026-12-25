//! Bypassed cards (#1258) with real jobs: what was paid for before, during and after the switch is used and
//! bought once, and chosen results go on past a bypassed card as if it weren't there.
use super::*;
use nodecraft_engine::run_jobs::JobView;

const TALE: NodeId = NodeId::from_bytes([0x31; 16]);
/// Makes a wolf of the fox in the text.
const SWAP: NodeId = NodeId::from_bytes([0x32; 16]);
/// Makes a smaller picture.
const SMALL: NodeId = NodeId::from_bytes([0x33; 16]);

fn create(f: &mut Limited, id: NodeId, kind: &str, params: &[(&str, Value)]) {
    f.s.dispatch("node.create", &json!({"canvas": C, "id": id, "kind": kind, "pos": {"x": 0, "y": 600}})).unwrap();
    for (name, value) in params {
        f.s.dispatch("node.param_set", &json!({"canvas": C, "id": id, "name": name, "value": value})).unwrap();
    }
}
fn unplug(f: &mut Limited, node: NodeId, port: &str) {
    let old: Vec<EdgeId> = canvas(&f.s).edges().values().filter(|edge| edge.to.node == node && edge.to.port == port).map(|edge| edge.id).collect();
    for id in old {
        f.s.dispatch("edge.disconnect", &json!({"canvas": C, "id": id})).unwrap();
    }
}
fn link(f: &mut Limited, from: NodeId, to: (NodeId, &str)) {
    let id = EdgeId::from_bytes([u8::try_from(canvas(&f.s).edges().len()).unwrap() + 0x60; 16]);
    let edge = json!({"id": id, "from": {"node": from, "port": "out"}, "to": {"node": to.0, "port": to.1}, "order": 0});
    f.s.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
}
fn show(f: &mut Limited, node: NodeId, result: GenerationId) {
    f.s.dispatch("history.select", &json!({"canvas": C, "id": node, "generation": result})).unwrap();
}
fn switch(f: &mut Limited, card: NodeId, bypassed: bool) {
    f.s.dispatch("node.bypass_set", &json!({"canvas": C, "nodes": [card], "bypassed": bypassed})).unwrap();
}
fn stale(f: &Limited, node: NodeId) -> bool {
    nodecraft_exec::staleness::stale(canvas(&f.s), f.s.kinds()).unwrap().contains(&node)
}
fn results(f: &Limited, node: NodeId) -> Vec<GenerationId> {
    canvas(&f.s).nodes()[&node].history.iter().map(|result| result.id).collect()
}
fn shown(f: &Limited, node: NodeId) -> Option<GenerationId> {
    canvas(&f.s).nodes()[&node].active
}

/// The film of picture 1, whose prompt comes from a text with a word replaced on the way. The replaced text is
/// there already.
fn told_film() -> Limited {
    let mut f = limited(A_CALL, false);
    show(&mut f, FOX, g(1));
    unplug(&mut f, FILM, "prompt");
    create(&mut f, TALE, "source.text", &[("text", text("A fox in the snow"))]);
    create(&mut f, SWAP, "text.replace", &[("find", text("fox")), ("replacement", text("wolf"))]);
    link(&mut f, TALE, (SWAP, "text"));
    link(&mut f, SWAP, (FILM, "prompt"));
    assert_eq!(f.run(&[SWAP], None), 0);
    f
}
/// The film of picture 1, which is made smaller on the way, with its own prompt. The small one is there already.
fn small_film(pricing: &str) -> Limited {
    let mut f = limited(pricing, false);
    show(&mut f, FOX, g(1));
    unplug(&mut f, FILM, "prompt");
    unplug(&mut f, FILM, "first_frame");
    make_smaller(&mut f, FILM, "first_frame");
    f
}
/// Puts the card that makes the fox's picture smaller before an input.
fn make_smaller(f: &mut Limited, node: NodeId, port: &str) {
    create(f, SMALL, "image.resize", &[]);
    link(f, FOX, (SMALL, "image"));
    link(f, SMALL, (node, port));
    assert_eq!(f.run(&[SMALL], None), 0);
}
fn retell(f: &mut Limited, words: &str) {
    f.s.dispatch("node.param_set", &json!({"canvas": C, "id": SWAP, "name": "replacement", "value": text(words)})).unwrap();
    f.run(&[SWAP], None);
}

/// A paid film is under way when the card before it is bypassed: it is shown once the card is back, not the
/// old one, and nobody is offered to buy it again.
#[test]
fn a_paid_result_that_comes_while_a_card_before_it_is_bypassed_is_shown_once_that_is_back() {
    for (old, back_first) in [(true, false), (true, true), (false, false), (false, true)] {
        let mut f = told_film();
        if old {
            assert_eq!(f.run(&[FILM], None), 1);
            retell(&mut f, "bear");
            assert!(stale(&f, FILM));
        }
        let before = results(&f, FILM);
        *f.meter.slow.lock().unwrap() = true;
        f.start(&[FILM], None);
        while f.meter.billed() <= before.len() {
            f.host.pump(&mut f.s);
        }
        switch(&mut f, SWAP, true);
        if back_first {
            switch(&mut f, SWAP, false);
        }
        *f.meter.slow.lock().unwrap() = false;
        f.settle();
        let paid = *results(&f, FILM).last().unwrap();
        assert_eq!(results(&f, FILM).len(), before.len() + 1);
        if !back_first {
            assert!(stale(&f, FILM), "it was made with the card");
            switch(&mut f, SWAP, false);
        }
        assert_eq!((shown(&f, FILM), stale(&f, FILM)), (Some(paid), false), "old: {old}, back first: {back_first}");
        assert_eq!(f.meter.billed(), before.len() + 1);
        // There is nothing left to run, whatever is asked for.
        let quoted = f.s.dispatch("run.quote", &json!({"canvas": C, "mode": "all_stale", "nodes": []})).unwrap();
        assert_eq!(quoted["steps"], json!([]), "{quoted}");
    }
}

/// The same while both sides are bought: each side has its own film, and neither is bought twice.
#[test]
fn a_film_for_each_side_is_bought_once_whatever_is_switched_while_it_runs() {
    let mut f = told_film();
    *f.meter.slow.lock().unwrap() = true;
    f.start(&[FILM], None);
    while f.meter.billed() < 1 {
        f.host.pump(&mut f.s);
    }
    switch(&mut f, SWAP, true);
    *f.meter.slow.lock().unwrap() = false;
    f.settle();
    assert_eq!(f.run(&[FILM], None), 1, "without the wolf it is another film");
    let made = results(&f, FILM);
    for _ in 0..2 {
        switch(&mut f, SWAP, false);
        assert_eq!((shown(&f, FILM), stale(&f, FILM)), (Some(made[0]), false));
        switch(&mut f, SWAP, true);
        assert_eq!((shown(&f, FILM), stale(&f, FILM)), (Some(made[1]), false));
    }
    assert_eq!((f.meter.billed(), f.spent()), (2, 2 * EACH));
}

/// One of a batch's films is refused, and the others come while the card before them is bypassed.
#[test]
fn the_part_of_a_batch_that_came_is_shown_and_only_the_rest_is_bought() {
    let mut f = told_film();
    assert_eq!(f.run(&[FILM], None), 1);
    go(&mut f.s, chosen(FOX, &[1, 2, 3]));
    retell(&mut f, "bear");
    *f.meter.fails.lock().unwrap() = Some("film 2".into());
    *f.meter.slow.lock().unwrap() = true;
    f.start(&[FILM], None);
    while f.meter.billed() < 3 {
        f.host.pump(&mut f.s);
    }
    switch(&mut f, SWAP, true);
    *f.meter.slow.lock().unwrap() = false;
    f.settle();
    *f.meter.fails.lock().unwrap() = None;
    switch(&mut f, SWAP, false);
    assert_eq!(f.has(FILM), [true, false, true]);
    assert_eq!((jobs(&quote(&mut f.s, &[FILM]), FILM), f.run(&[FILM], None)), (1, 1), "the refused one alone");
    assert_eq!((f.has(FILM), stale(&f, FILM), f.meter.billed()), (vec![true; 3], false, 4));
}

/// The same for a card that never ran before, and which is run without the card before it meanwhile: its first
/// part is all there is of that side, and nothing says so but the card's results.
#[test]
fn the_part_of_a_first_batch_is_found_again_after_a_run_of_the_other_side() {
    for while_bypassed in [false, true] {
        let mut f = told_film();
        go(&mut f.s, chosen(FOX, &[1, 2, 3]));
        switch(&mut f, SWAP, while_bypassed);
        *f.meter.fails.lock().unwrap() = Some("film 2".into());
        *f.meter.slow.lock().unwrap() = true;
        f.start(&[FILM], None);
        while f.meter.billed() < 2 {
            f.host.pump(&mut f.s);
        }
        switch(&mut f, SWAP, !while_bypassed);
        *f.meter.slow.lock().unwrap() = false;
        f.settle();
        *f.meter.fails.lock().unwrap() = None;
        assert_eq!(f.run(&[FILM], None), 3, "the other side, whole");
        switch(&mut f, SWAP, while_bypassed);
        assert_eq!(f.has(FILM), [true, false, true]);
        assert_eq!((jobs(&quote(&mut f.s, &[FILM]), FILM), f.run(&[FILM], None)), (1, 1), "the refused one alone");
        switch(&mut f, SWAP, !while_bypassed);
        assert_eq!((f.has(FILM), stale(&f, FILM), f.meter.billed()), (vec![true; 3], false, 6));
    }
}

/// What somebody does with the canvas while films are made on it.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// The card that replaces the first or the second word is bypassed, or back.
    Switch(bool),
    /// Run changed, to its end; one of the pictures may be refused.
    Run(Option<u8>),
    /// The same, not waiting for the films, and what ends that.
    Begin(Option<u8>),
    Land,
    /// The same with a switch before the films are there.
    Across(Option<u8>, bool),
    /// Anything but the working out of a text: that is a change of the text like any other when it is done
    /// again, and a film made from the same words before is picked from the film's history.
    Undo,
    Redo,
    /// A result of the film that isn't the one shown is thrown away.
    Delete(u8),
}

fn steps() -> impl proptest::strategy::Strategy<Value = Vec<Step>> {
    use proptest::prelude::*;
    let refused = || prop_oneof![1 => Just(None), 2 => (1u8..4).prop_map(Some)];
    // Mostly the same card, or a side is hardly ever come back to.
    let second = || prop_oneof![4 => Just(false), 1 => Just(true)];
    let step = prop_oneof![
        6 => second().prop_map(Step::Switch),
        3 => (refused(), second()).prop_map(|(refused, second)| Step::Across(refused, second)),
        4 => refused().prop_map(Step::Run),
        3 => refused().prop_map(Step::Begin),
        2 => Just(Step::Land),
        1 => Just(Step::Undo),
        1 => Just(Step::Redo),
        1 => (0u8..4).prop_map(Step::Delete),
    ];
    proptest::collection::vec(step, 1..14)
}

/// The film of three pictures, told by a text with two words replaced on the way, one card for each: every
/// combination of those two is another film.
struct Sides {
    f: Limited,
    /// Cards and wires, which undoing never takes away here.
    laid: (usize, usize),
    /// The films under way.
    going: bool,
}

impl Sides {
    const CARDS: [NodeId; 2] = [SWAP, SMALL];

    fn new() -> Self {
        let mut f = told_film();
        unplug(&mut f, FILM, "prompt");
        create(&mut f, SMALL, "text.replace", &[("find", text("snow")), ("replacement", text("rain"))]);
        link(&mut f, SWAP, (SMALL, "text"));
        let edge = json!({"id": EdgeId::from_bytes([0x5f; 16]), "from": {"node": SMALL, "port": "out"}, "to": {"node": FILM, "port": "prompt"}, "order": 0});
        f.s.dispatch("edge.connect", &json!({"canvas": C, "edge": edge})).unwrap();
        assert_eq!(f.run(&[SMALL], None), 0);
        // Only the film is paid for here.
        f.s.dispatch("node.remove", &json!({"canvas": C, "id": READER})).unwrap();
        go(&mut f.s, chosen(FOX, &[1, 2, 3]));
        let laid = (canvas(&f.s).nodes().len(), canvas(&f.s).edges().len());
        Self { f, laid, going: false }
    }
    /// Which of the three films are not there, made from exactly what the card reads now.
    fn missing(&self) -> Vec<u8> {
        let now = nodecraft_exec::staleness::input_hash(canvas(&self.f.s), self.f.s.kinds(), FILM).unwrap();
        let own = canvas(&self.f.s).nodes()[&FILM].history.iter().filter(|result| result.input_hash == Some(now));
        let lacks = |result: &Generation, film: u8| result.incomplete.iter().any(|part| part.missing.iter().any(|gap| gap.item + 1 == u32::from(film)));
        let own: Vec<_> = own.collect();
        (1..=3).filter(|film| own.iter().all(|result| lacks(result, *film))).collect()
    }
    /// The texts are worked out for nothing; what is left of a Run changed is films.
    fn quoted(&mut self) -> usize {
        let free: Vec<NodeId> = Self::CARDS.into_iter().filter(|card| !canvas(&self.f.s).nodes()[card].bypass_switch() && stale(&self.f, *card)).collect();
        if !free.is_empty() {
            assert_eq!(self.f.run(&free, None), 0);
        }
        let quoted = self.f.s.dispatch("run.quote", &json!({"canvas": C, "mode": "pending", "nodes": []})).unwrap();
        quoted["steps"].as_array().unwrap().iter().map(|step| step["jobs"].as_u64().unwrap() as usize).sum()
    }
    fn begin(&mut self, refused: Option<u8>) {
        if self.going || self.quoted() == 0 {
            return;
        }
        *self.f.meter.fails.lock().unwrap() = refused.map(|picture| format!("film {picture}"));
        *self.f.meter.slow.lock().unwrap() = true;
        let films = self.missing().len();
        let last = self.f.host.jobs().iter().map(|job| job.key.run).max();
        self.f.start_as("pending", &[], None);
        self.going = true;
        // Until every job is with the provider, but for one it refused.
        let deadline = Instant::now() + Duration::from_secs(20);
        let under_way = |job: &JobView| Some(job.key.run) > last && job.node == FILM && (job.sent || matches!(job.state, JobState::Failed { .. }));
        while self.f.host.jobs().iter().filter(|job| under_way(job)).count() < films {
            self.f.host.pump(&mut self.f.s);
            assert!(Instant::now() < deadline, "{:?}", self.f.host.jobs());
        }
    }
    fn land(&mut self) {
        *self.f.meter.slow.lock().unwrap() = false;
        self.f.settle();
        self.going = false;
    }
    fn intact(&self) -> bool {
        (canvas(&self.f.s).nodes().len(), canvas(&self.f.s).edges().len()) == self.laid && Self::CARDS.iter().all(|card| shown(&self.f, *card).is_some())
    }
    fn take(&mut self, step: Step) {
        match step {
            Step::Switch(second) => {
                let card = Self::CARDS[usize::from(second)];
                let on = canvas(&self.f.s).nodes()[&card].bypass_switch();
                switch(&mut self.f, card, !on);
            }
            Step::Run(refused) => {
                self.begin(refused);
                self.land();
            }
            Step::Begin(refused) => self.begin(refused),
            Step::Across(refused, second) => {
                self.begin(refused);
                self.take(Step::Switch(second));
                self.land();
            }
            Step::Land => self.land(),
            Step::Undo | Step::Redo => {
                let (there, back) = if matches!(step, Step::Undo) { ("edit.undo", "edit.redo") } else { ("edit.redo", "edit.undo") };
                let texts = |f: &Limited| Self::CARDS.map(|card| results(f, card).len());
                let before = texts(&self.f);
                let fewer = |f: &Limited| texts(f).iter().zip(before).any(|(now, before)| *now < before);
                if self.f.s.dispatch(there, &json!({})).is_ok() && (!self.intact() || fewer(&self.f)) {
                    self.f.s.dispatch(back, &json!({})).unwrap();
                }
            }
            Step::Delete(nth) => {
                if let Some(result) = results(&self.f, FILM).get(usize::from(nth)).filter(|result| Some(**result) != shown(&self.f, FILM)) {
                    self.f.s.dispatch("history.delete", &json!({"canvas": C, "id": FILM, "generation": result})).unwrap();
                }
            }
        }
    }
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config { failure_persistence: None, ..proptest::test_runner::Config::with_cases(48) })]

    /// Whatever is run, refused, switched, undone and thrown away: a film that is there, made from exactly
    /// what the card reads now, is never in a price again.
    #[test]
    fn no_film_that_is_there_is_ever_quoted_again(steps in steps()) {
        let mut sides = Sides::new();
        for (nth, step) in steps.iter().enumerate() {
            sides.take(*step);
            if !sides.going {
                let quoted = sides.quoted();
                proptest::prop_assert_eq!(quoted, sides.missing().len(), "after {:?}", &steps[..=nth]);
            }
        }
    }
}

/// Each side has its films, and one more run for the other side ends after the switch: it was made from
/// something else than what the card reads by then, and the films that are right stay.
#[test]
fn films_of_the_other_side_dont_take_the_place_of_the_right_ones() {
    let mut sides = Sides::new();
    for step in [Step::Run(None), Step::Switch(false), Step::Begin(None), Step::Switch(false)] {
        sides.take(step);
    }
    let right = shown(&sides.f, FILM);
    sides.take(Step::Land);
    assert_eq!((shown(&sides.f, FILM), sides.quoted(), results(&sides.f, FILM).len()), (right, 0, 2));
    // They are there for their own side.
    sides.take(Step::Switch(false));
    assert_eq!((shown(&sides.f, FILM), sides.quoted()), (results(&sides.f, FILM).last().copied(), 0));
}

/// A job whose answer got lost is found again by its request, whatever was switched and bought meanwhile.
#[test]
fn a_lost_job_is_found_again_after_the_card_was_bypassed_and_is_back() {
    for how in [Lost::Accepted, Lost::Reply] {
        let mut f = told_film();
        f.meter.lose("film 1", how);
        assert_eq!((f.run(&[FILM], None), results(&f, FILM).len()), (1, 0), "{how:?}: billed, and nothing came back");
        *f.meter.lost.lock().unwrap() = None;
        switch(&mut f, SWAP, true);
        assert_eq!((f.run(&[FILM], None), results(&f, FILM).len()), (1, 1), "{how:?}: another film");
        switch(&mut f, SWAP, false);
        assert_eq!((f.run(&[FILM], None), results(&f, FILM).len()), (0, 2), "{how:?}: it is fetched");
        assert!(!stale(&f, FILM));
        assert_eq!(f.spent(), 2 * EACH, "{how:?}");
    }
}

/// A technique that stopped at the limit keeps what it paid for: the picture read. With the card before it
/// bypassed it reads another picture; what was kept for either is used when that is asked for again.
#[test]
fn what_a_technique_paid_for_is_kept_over_the_switch() {
    let mut f = limited(BY_USAGE, true);
    show(&mut f, FOX, g(1));
    let into = canvas(&f.s).nodes()[&TOLD].inputs[0].name.clone();
    unplug(&mut f, TOLD, &into);
    make_smaller(&mut f, TOLD, &into);
    assert_eq!(f.run(&[TOLD], Some(EACH)), 1, "the small picture is read, and the limit reached");
    switch(&mut f, SMALL, true);
    assert_eq!(f.host.held_results().len(), 1);
    assert_eq!(f.run(&[TOLD], Some(EACH)), 1, "the large one is another picture");
    let held = f.host.held_results();
    assert!(held.len() == 2 && held.iter().all(|view| view.paid && view.reuse && view.node == TOLD), "{held:?}");
    switch(&mut f, SMALL, false);
    assert_eq!(f.run(&[TOLD], Some(2 * EACH)), 1, "the film alone");
    switch(&mut f, SMALL, true);
    assert_eq!(f.run(&[TOLD], Some(2 * EACH)), 1, "and here");
    assert_eq!((f.meter.of("reader 0"), f.meter.of("reader 1"), f.meter.of("film 0"), f.meter.of("film 1")), (1, 1, 1, 1));
    assert!(f.host.held_results().is_empty(), "{:?}", f.host.held_results());
    switch(&mut f, SMALL, false);
    assert!(!stale(&f, TOLD));
}

/// Chosen pictures go into the bypassed card, and past it into the film: one job and its price for each.
#[test]
fn chosen_pictures_go_on_past_a_bypassed_card_one_job_for_each() {
    let mut f = small_film(A_CALL);
    switch(&mut f, SMALL, true);
    let answer = go(&mut f.s, chosen(FOX, &[1, 2, 3]));
    assert_eq!(answer["wired"], json!([{"node": READER, "port": "image"}, {"node": SMALL, "port": "image"}]));
    let feeds: Vec<_> = answer["feeds"].as_array().unwrap().iter().filter(|feed| feed["node"] == json!(FILM)).cloned().collect();
    assert_eq!(feeds, [json!({"node": FILM, "port": "first_frame", "takes": "each"})]);
    assert!(!answer["feeds"].to_string().contains(&SMALL.to_string()), "it takes nothing: {answer}");
    let quoted = quote(&mut f.s, &[FILM]);
    assert_eq!((jobs(&quoted, FILM), quoted["totals"]["USD"]["micros"].clone()), (3, json!(3 * EACH)));
    assert_eq!((f.run(&[FILM], None), f.meter.of("film 0"), f.spent()), (3, 0, 3 * EACH), "the pictures as they are");
    // Back in, it makes each of them smaller, and there are as many films again.
    switch(&mut f, SMALL, false);
    f.run(&[SMALL], None);
    assert_eq!((jobs(&quote(&mut f.s, &[FILM]), FILM), f.run(&[FILM], None), f.meter.of("film 0")), (3, 3, 3));
    switch(&mut f, SMALL, true);
    assert!(!stale(&f, FILM));
}

/// A job lost while the picture came past the bypassed card is the one asked for after Continue as well, though
/// the new card knows more about the picture.
#[test]
fn a_job_lost_past_a_bypassed_card_is_not_bought_again_after_continue() {
    let mut f = small_film(A_CALL);
    switch(&mut f, SMALL, true);
    f.meter.lose("film 1", Lost::Accepted);
    assert_eq!((f.run(&[FILM], None), results(&f, FILM).len()), (1, 0));
    *f.meter.lost.lock().unwrap() = None;
    go(&mut f.s, chosen(FOX, &[1, 2]));
    assert_eq!(f.run(&[FILM], None), 1, "picture 2 alone");
    assert_eq!((f.meter.of("film 1"), f.meter.of("film 2"), f.has(FILM)), (1, 1, vec![true; 2]));
}

/// Results of the bypassed card itself: they go straight into what it feeds, and the picture it passed on goes nowhere.
#[test]
fn chosen_results_of_a_bypassed_card_take_over_its_wire() {
    let mut f = small_film(A_CALL);
    let small = shown(&f, SMALL).unwrap();
    switch(&mut f, SMALL, true);
    let answer = go(&mut f.s, vec![json!({"node": SMALL, "generation": small})]);
    assert_eq!((&answer["batch"], &answer["wired"]), (&Json::Null, &json!([{"node": FILM, "port": "first_frame"}])));
    assert_eq!(into(&f.s, FILM, "first_frame"), [(NEW, "out".into(), 0)]);
    assert_eq!((f.run(&[FILM], None), f.meter.of("film 0"), f.meter.of("film 1")), (1, 1, 0));
}

/// Run from here on the film's picture reader: up to a limit, on with a higher one, and never twice.
#[test]
fn a_run_from_here_past_a_bypassed_card_goes_on_with_a_higher_limit() {
    let mut f = small_film(BY_USAGE);
    link(&mut f, READER, (FILM, "prompt"));
    switch(&mut f, SMALL, true);
    f.s.dispatch("node.param_set", &json!({"canvas": C, "id": READER, "name": "prompt", "value": text("What is it?")})).unwrap();
    f.start_as("from_here", &[READER], Some(EACH));
    f.settle();
    assert_eq!((f.meter.of("reader 1"), f.meter.of("film"), results(&f, FILM).len()), (1, 0, 0), "the limit is reached");
    // What is missing now, which is what "Continue with a higher limit" runs.
    f.start_as("selected", &[FILM], Some(EACH));
    f.settle();
    assert_eq!((f.meter.of("reader 1"), f.meter.of("film 1"), f.spent()), (1, 1, 2 * EACH));
    assert!(!stale(&f, FILM) && !stale(&f, READER));
}

/// What is open about the film's charge: the cards that may have been charged, and what the quote of a run in
/// `mode` from `nodes` says it buys again and asks for again.
fn doubts(f: &mut Limited, mode: &str, nodes: &[NodeId]) -> (bool, Json, Json) {
    let film = (C, FILM);
    assert_eq!(f.host.open_charges().contains(&film), f.host.possibly_charged().contains(&film));
    let quoted = f.s.dispatch("run.quote", &json!({"canvas": C, "mode": mode, "nodes": nodes})).unwrap();
    (f.host.open_charges().contains(&film), quoted["may_pay_again"].clone(), quoted["asked_again"].clone())
}

/// A result that comes for the other side of a bypass, or is held while its project is closed and the card
/// before it is bypassed meanwhile, was paid for like any other, however it gets onto its card: nothing is left
/// open about it.
#[test]
fn a_result_for_the_other_side_of_a_bypass_leaves_no_doubt_about_its_charge() {
    for closed in [false, true] {
        let mut f = told_film();
        *f.meter.slow.lock().unwrap() = true;
        f.start(&[FILM], None);
        while f.meter.billed() < 1 {
            f.host.pump(&mut f.s);
        }
        switch(&mut f, SWAP, true);
        *f.meter.slow.lock().unwrap() = false;
        if closed {
            let mut other = Session::new(Project::new(ProjectId::from_bytes([72; 16]), "Other").unwrap()).unwrap();
            let deadline = Instant::now() + Duration::from_secs(20);
            while f.host.is_busy() {
                f.host.pump(&mut other);
                assert!(Instant::now() < deadline, "the run never finished");
                std::thread::sleep(Duration::from_millis(1));
            }
            let held = f.host.held_results();
            assert!(held.len() == 1 && held[0].paid, "{held:?}");
            assert_eq!(doubts(&mut f, "selected", &[FILM]), (false, json!([]), json!([])));
            // By hand, on the side it wasn't made for.
            f.s.dispatch("run.held_retry", &json!({"id": held[0].id})).unwrap();
        }
        f.settle();
        assert!(f.host.held_results().is_empty() && results(&f, FILM).len() == 1, "closed: {closed}");
        for bypassed in [true, false] {
            switch(&mut f, SWAP, bypassed);
            assert_eq!(doubts(&mut f, "selected", &[FILM]), (false, json!([]), json!([])), "closed: {closed}, bypassed: {bypassed}");
        }
        assert!(!stale(&f, FILM));
        assert_eq!((f.meter.billed(), f.spent()), (1, EACH));
    }
}

/// A lost request is told alike on either side of a bypass, also in a run from the card before; a bypassed card
/// buys nothing, so there is nothing to say of it until it is back.
#[test]
fn a_lost_request_is_told_of_the_cards_that_run_whatever_is_bypassed() {
    let mut f = told_film();
    f.meter.lose("film 1", Lost::Reply);
    f.run(&[FILM], None);
    let again = json!([{"node": FILM, "requests": 1}]);
    for replaced in [false, true] {
        if replaced {
            f.host.keys_replaced(&mut f.s, &["mock".to_owned()]);
        }
        let told = if replaced { (true, again.clone(), json!([])) } else { (true, json!([]), json!([FILM])) };
        for bypassed in [true, false] {
            switch(&mut f, SWAP, bypassed);
            for (mode, from) in [("selected", FILM), ("from_here", SWAP), ("from_here", FILM), ("pending", FILM)] {
                assert_eq!(doubts(&mut f, mode, &[from]), told, "{mode}, replaced: {replaced}, bypassed: {bypassed}");
            }
        }
        // The film itself: the charge stays open, and no run pays for it.
        switch(&mut f, FILM, true);
        for (mode, from) in [("from_here", SWAP), ("pending", FILM)] {
            assert_eq!(doubts(&mut f, mode, &[from]), (true, json!([]), json!([])), "{mode}, replaced: {replaced}");
        }
        switch(&mut f, FILM, false);
    }
    *f.meter.lost.lock().unwrap() = None;
    assert_eq!((f.run(&[FILM], None), f.meter.billed()), (1, 2), "bought again, as it said");
    assert_eq!(doubts(&mut f, "selected", &[FILM]).1, json!([]));
}

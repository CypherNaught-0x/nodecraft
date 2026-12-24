//! What was paid for before Continue is used after it, and the other way round: a source card may know
//! more about a picture than the result it was made from says, and the provider gets the same picture.
use super::*;
use nodecraft_engine::held_store::MemoryHeld;
use nodecraft_engine::run_journal::{Journal, JournalStore, MemoryJournal, Submitted};
use nodecraft_nodes::{GenerateInput, GenerateOutput};
use nodecraft_types::{MediaMeta, ParamValues};

/// The film card alone, on picture `k` straight from the fox, with its own prompt.
fn filming(meter: &Meter, k: u8) -> Limited {
    let mut f = limited_by(meter.clone(), A_CALL, false);
    let prompt = canvas(&f.s).edges().values().find(|edge| edge.to.port == "prompt").unwrap().id;
    f.s.dispatch("edge.disconnect", &json!({"canvas": C, "id": prompt})).unwrap();
    straight(&mut f, FILM, k);
    f
}

/// Picture `k` is the one in use, and goes to `node` by a wire of its own.
fn straight(f: &mut Limited, node: NodeId, k: u8) {
    if canvas(&f.s).nodes()[&FOX].active != Some(g(k)) {
        f.s.dispatch("history.select", &json!({"canvas": C, "id": FOX, "generation": g(k)})).unwrap();
    }
    let port = canvas(&f.s).nodes()[&node].inputs.iter().find(|input| input.port_type.modality == Modality::Image).unwrap().name.clone();
    let old: Vec<EdgeId> = canvas(&f.s).edges().values().filter(|edge| edge.to.node == node && edge.to.port == port).map(|edge| edge.id).collect();
    for id in old {
        f.s.dispatch("edge.disconnect", &json!({"canvas": C, "id": id})).unwrap();
    }
    wire(&mut f.s, (FOX, "out"), (node, &port), 0);
}

fn made_by(f: &Limited, node: NodeId) -> usize {
    canvas(&f.s).nodes()[&node].history.len()
}

#[test]
fn a_job_that_was_lost_is_not_bought_again_after_continue() {
    for how in [Lost::Accepted, Lost::Reply] {
        let mut f = filming(&Meter::default(), 1);
        f.meter.lose("film 1", how);
        assert_eq!((f.run(&[FILM], None), made_by(&f, FILM)), (1, 0), "{how:?}: billed, and nothing came back");
        *f.meter.lost.lock().unwrap() = None;
        go(&mut f.s, chosen(FOX, &[1, 2]));
        assert_eq!(f.run(&[FILM], None), 1, "{how:?}: picture 2 alone");
        assert_eq!((f.meter.of("film 1"), f.meter.of("film 2"), f.has(FILM)), (1, 1, vec![true; 2]), "{how:?}");
        assert_eq!(f.spent(), 2 * EACH, "{how:?}");
    }
}

#[test]
fn a_job_lost_after_continue_is_not_bought_again_without_it() {
    for how in [Lost::Accepted, Lost::Reply] {
        let mut f = filming(&Meter::default(), 1);
        go(&mut f.s, chosen(FOX, &[1, 2]));
        f.meter.lose("film 1", how);
        assert_eq!((f.run(&[FILM], None), f.has(FILM)), (2, vec![false, true]), "{how:?}");
        *f.meter.lost.lock().unwrap() = None;
        straight(&mut f, FILM, 1);
        assert_eq!((f.run(&[FILM], None), made_by(&f, FILM)), (0, 2), "{how:?}: it is fetched");
    }
}

#[test]
fn a_techniques_held_result_is_used_after_continue() {
    let mut f = limited(BY_USAGE, true);
    straight(&mut f, TOLD, 1);
    assert_eq!(f.run(&[TOLD], Some(EACH)), 1, "the picture is read, and the limit reached");
    let held = f.host.held_results();
    assert!(matches!(held.as_slice(), [view] if view.paid && view.reuse && view.node == TOLD), "{held:?}");
    go(&mut f.s, chosen(FOX, &[1, 2, 3]));
    assert_eq!(f.run(&[TOLD], Some(6 * EACH)), 5, "picture 1 was read already");
    assert_eq!((f.meter.of("reader"), f.meter.of("film"), f.spent()), (3, 3, 6 * EACH));
    assert_eq!(f.has(TOLD), vec![true; 3]);
    assert!(f.host.held_results().is_empty(), "{:?}", f.host.held_results());
}

/// Reading a picture's colours another way is a request of its own, and what was paid for the first stays.
#[test]
fn a_picture_whose_colours_are_read_differently_is_another_request() {
    let mut f = filming(&Meter::default(), 7);
    f.meter.lose("film 7", Lost::Accepted);
    assert_eq!(f.run(&[FILM], None), 1);
    *f.meter.lost.lock().unwrap() = None;
    let card = go(&mut f.s, chosen(FOX, &[7]))["sources"][0]["id"].clone();
    let profile = |f: &mut Limited, apply: bool| f.s.dispatch("image.use_profile", &json!({"canvas": C, "id": card, "apply": apply})).unwrap();
    assert_eq!(profile(&mut f, false)["changed"], true);
    assert_eq!((f.run(&[FILM], None), made_by(&f, FILM)), (1, 1), "without its profile it is bought");
    profile(&mut f, true);
    assert_eq!((f.run(&[FILM], None), made_by(&f, FILM)), (0, 2), "with it, it is the one that was lost");
}

/// What NodeCraft hashed of a request before it left out what only describes a file.
#[derive(serde::Serialize)]
struct Whole<'a> {
    provider: &'a str,
    instance: Option<nodecraft_types::ProviderInstanceId>,
    model: &'a str,
    outputs: &'a [GenerateOutput],
    params: &'a ParamValues,
    inputs: &'a [GenerateInput],
}

/// The request of `job` as an earlier version saved it, its picture described by `meta`.
fn whole(job: &Submitted, meta: &MediaMeta) -> Blake3 {
    let settings = job.recipe.as_ref().unwrap().settings.as_ref().unwrap();
    let input = |input: &nodecraft_graph::JobInput| {
        let value = match &input.value {
            Value::Media(file) => Value::Media(AssetRef { meta: meta.clone(), ..file.clone() }),
            other => other.clone(),
        };
        GenerateInput { role: input.role.clone(), value }
    };
    let inputs: Vec<GenerateInput> = settings.inputs.iter().map(input).collect();
    let asked = Whole {
        provider: job.target.adapter(),
        instance: job.target.instance(),
        model: &job.model,
        outputs: &job.routes,
        params: &settings.params,
        inputs: &inputs,
    };
    let text = [b"nodecraft.run.request".as_slice(), &serde_json::to_vec(&asked).unwrap()].concat();
    Blake3::from_bytes(*blake3::hash(&text).as_bytes())
}

/// A job that an earlier version lost and saved, asked for by this one after a restart: `before` Continue,
/// when the picture came straight from the result, or after it, by a card that knew all about the picture.
#[test]
fn a_job_an_earlier_version_saved_is_found_from_either_side() {
    for before in [true, false] {
        let (meter, journal) = (Meter::default(), MemoryJournal::default());
        let mut f = filming(&meter, 1);
        f.host.open_journal(Box::new(journal.clone())).unwrap();
        if !before {
            go(&mut f.s, chosen(FOX, &[1]));
        }
        meter.lose("film 1", Lost::Accepted);
        assert_eq!(f.run(&[FILM], None), 1);
        f.host.shut_down();

        let mut saved = journal.saved().unwrap();
        let job = saved.submitted.first_mut().unwrap();
        let known = match &job.recipe.as_ref().unwrap().settings.as_ref().unwrap().inputs.iter().find(|input| input.role == "first_frame").unwrap().value {
            Value::Media(file) => file.meta.clone(),
            other => panic!("no picture: {other:?}"),
        };
        assert_eq!(known.width.is_some(), !before, "{known:?}");
        let digest = job.request.as_ref().unwrap().digest;
        assert_eq!(digest, whole(job, &MediaMeta::default()), "it is kept as a result would be asked for");
        let earlier = whole(job, &known);
        assert_eq!(earlier == digest, before);
        job.request.as_mut().unwrap().digest = earlier;
        journal.save(&Journal::from_bytes(&saved.to_bytes().unwrap()).unwrap()).unwrap();

        let mut f = filming(&meter, 1);
        f.host.open_held(Box::<MemoryHeld>::default()).unwrap();
        f.host.open_journal(Box::new(journal.clone())).unwrap();
        let binding = ProviderRouting::new().bind_default(Arc::new(meter.clone())).unwrap();
        f.host.resume(&f.s, &binding);
        f.settle();
        assert_eq!(made_by(&f, FILM), 0, "the provider still can't be asked");
        *meter.lost.lock().unwrap() = None;
        go(&mut f.s, chosen(FOX, if before { &[1, 2] } else { &[1] }));
        assert_eq!(f.run(&[FILM], None), usize::from(before), "picture 2 at most");
        assert_eq!((meter.of("film 1"), made_by(&f, FILM)), (1, 1));
        assert!(journal.saved().unwrap().submitted.is_empty());
    }
}

//! Batch items on their card once the run that asked for them is gone (#1239).
use super::tests::{C, batched, id, kinds, plan_of};
use super::*;
use nodecraft_graph::{Changeset, Node, Project};

fn text(s: &str) -> Value {
    Value::Text(s.into())
}

fn node(p: &Project) -> &Node {
    &p.canvases()[&C].nodes()[&id(2)]
}

fn card(p: &Project) -> Layout {
    let expanded = crate::technique::Expanded::plain(&p.canvases()[&C]);
    layout(&expanded, &kinds(), id(2), &Default::default()).unwrap().unwrap()
}

/// The key item `index` of the run behind the result `step` was sent under.
fn key(step: u8, index: u32) -> String {
    format!("nodecraft:{}:{index}", format!("{step:02x}").repeat(16))
}

/// Item `index` of node 2 of a run whose result would have been `step`, sent when it was `then`.
fn part(then: &Layout, step: u8, index: u32, made: &str) -> Part {
    let recipe = ResumeRecipe {
        node: id(2),
        generation: GenerationId::from_bytes([step; 16]),
        input_hash: Some(then.input_hash),
        settings: None,
        ports: vec![RecipePort { name: "out".into(), many: false, from: None }],
        later: Vec::new(),
        item: Some(RecipeItem { index, items: items_digest(&then.items) }),
        others: None,
        technique: Some(false),
        variations: None,
    };
    let sent = [key(step, index)];
    Part { made: recipe.assemble(vec![("out".into(), text(made))], &sent, None, None).unwrap(), recipe }
}

/// Puts `parts` on the card as the engine does. `Ok(false)`: they were there.
fn put(p: &mut Project, parts: Vec<Part>) -> Result<bool, String> {
    let now = card(p);
    let Some(generation) = land(node(p), parts, || Ok(Some(now)))? else { return Ok(false) };
    let changes = fill_changes(C, node(p), generation).map_err(|error| error.message)?;
    Changeset::new(changes).apply(p).unwrap();
    Ok(true)
}

fn missing(generation: &Generation) -> Vec<u32> {
    generation.incomplete.iter().flat_map(|incomplete| &incomplete.missing).map(|missing| missing.item).collect()
}

#[test]
fn items_fill_one_result_whatever_order_they_come_in() {
    let mut p = batched();
    let then = card(&p);
    assert_eq!(put(&mut p, vec![part(&then, 7, 1, "OWL")]), Ok(true));
    let [partial] = &node(&p).history[..] else { panic!() };
    assert_eq!((partial.outputs.clone(), missing(partial)), (vec![Value::List(vec![Value::List(Vec::new()), text("OWL")])], vec![0]));
    assert_eq!(node(&p).active, Some(partial.id));
    // What comes next completes it: only the fox is planned.
    assert_eq!(plan_of(&p, &[2]).steps.iter().map(|step| step.jobs.as_ref().map(Vec::len)).collect::<Vec<_>>(), [Some(1)]);

    assert_eq!(put(&mut p, vec![part(&then, 7, 1, "OWL")]), Ok(false), "it is there");
    assert_eq!(put(&mut p, vec![part(&then, 7, 0, "FOX")]), Ok(true));
    let [whole] = &node(&p).history[..] else { panic!() };
    assert_eq!((whole.outputs.clone(), missing(whole)), (vec![Value::List(vec![text("FOX"), text("OWL")])], vec![]));
    assert_eq!(node(&p).active, Some(whole.id));
    assert!(!crate::staleness::stale(&p.canvases()[&C], &kinds()).unwrap().contains(&id(2)));
    assert_eq!(put(&mut p, vec![part(&then, 7, 0, "FOX"), part(&then, 7, 1, "OWL")]), Ok(false));
}

#[test]
fn an_item_goes_only_where_the_same_items_were_made_from_the_same_inputs() {
    let mut p = batched();
    let then = card(&p);
    let was = p.canvases()[&C].nodes()[&id(5)].params["text"].clone();
    let set = |p: &mut Project, value: Value| Change::SetParam { canvas: C, id: id(5), name: "text".into(), value: Some(value) }.apply(p).unwrap();
    set(&mut p, text("fox\ncat"));
    let refused = put(&mut p, vec![part(&then, 7, 0, "FOX")]).unwrap_err();
    assert!(refused.contains("changed since it was sent"), "{refused}");
    assert!(node(&p).history.is_empty());
    set(&mut p, was);
    put(&mut p, vec![part(&then, 7, 0, "FOX")]).unwrap();
    // A result it can complete is completed even while the card has other inputs, in its place.
    set(&mut p, text("fox\ncat"));
    let now = card(&p);
    put(&mut p, vec![part(&now, 8, 0, "FOX")]).unwrap();
    assert_eq!(put(&mut p, vec![part(&then, 7, 1, "OWL")]), Ok(true));
    let history: Vec<_> = node(&p).history.iter().map(|generation| (generation.id, missing(generation))).collect();
    assert_eq!(history, [(GenerationId::from_bytes([7; 16]), vec![]), (GenerationId::from_bytes([8; 16]), vec![1])]);
    assert_eq!(node(&p).active, Some(GenerationId::from_bytes([8; 16])), "and isn't what the card shows for it");
}

#[test]
fn an_item_of_a_later_run_completes_the_result_an_earlier_one_left() {
    let mut p = batched();
    let then = card(&p);
    put(&mut p, vec![part(&then, 7, 0, "FOX")]).unwrap();
    assert_eq!(put(&mut p, vec![part(&then, 9, 1, "OWL")]), Ok(true));
    assert_eq!(node(&p).history.len(), 1);
    // Another value for an item it has already is never dropped, nor put over it.
    let refused = put(&mut p, vec![part(&then, 9, 0, "ANOTHER FOX")]).unwrap_err();
    assert!(refused.contains("has another result for that item"), "{refused}");
    assert_eq!(put(&mut p, vec![part(&then, 9, 0, "FOX")]), Ok(false), "the same value is there");
}

#[test]
fn parts_that_dont_belong_together_or_fit_are_refused() {
    let mut p = batched();
    let then = card(&p);
    assert!(put(&mut p, vec![part(&then, 7, 0, "FOX"), part(&then, 8, 1, "OWL")]).is_err(), "of two runs");
    assert!(put(&mut p, vec![part(&then, 7, 9, "BAT")]).is_err(), "no such item");
    let mut other = part(&then, 7, 0, "FOX");
    other.recipe.ports[0].name = "picture".into();
    assert!(put(&mut p, vec![other]).unwrap_err().contains("other outputs"));
    let mut alone = part(&then, 7, 0, "FOX");
    alone.recipe.item = None;
    assert!(put(&mut p, vec![alone]).is_err());
    assert_eq!(put(&mut p, Vec::new()), Ok(false));
    assert!(node(&p).history.is_empty());
}

#[test]
fn filling_never_loses_what_a_result_has() {
    let mut p = batched();
    let then = card(&p);
    put(&mut p, vec![part(&then, 7, 0, "FOX")]).unwrap();
    let partial = node(&p).history[0].clone();
    let refused = |generation: Generation| fill_changes(C, node(&p), generation).unwrap_err().message;
    let mut emptied = partial.clone();
    emptied.outputs = vec![Value::List(vec![text("ANOTHER FOX"), text("OWL")])];
    assert!(refused(emptied).contains("isn't a partial one of the same items"));
    let mut lacking = partial.clone();
    lacking.incomplete = Some(Incomplete { missing: vec![MissingItem::new(0, Missing::Cancelled)] });
    refused(lacking);
    let mut other = partial.clone();
    other.items.pop();
    refused(other);
    // Without a result of its id it is a result like any other.
    let mut fresh = partial;
    fresh.id = GenerationId::from_bytes([9; 16]);
    Changeset::new(fill_changes(C, node(&p), fresh).unwrap()).apply(&mut p).unwrap();
    assert_eq!(node(&p).history.len(), 2);
}

/// Its charges are found by the keys of every call behind it (#1232), those of the run that made
/// the rest of it too; where one of them isn't known, it names none.
#[test]
fn a_result_put_together_after_a_restart_knows_all_its_calls() {
    let mut p = batched();
    let then = card(&p);
    assert_eq!(put(&mut p, vec![part(&then, 7, 1, "OWL")]), Ok(true));
    assert_eq!(node(&p).history[0].job_keys, Some(vec![key(7, 1)]));
    // The other item comes from a later run, which was cut off too.
    assert_eq!(put(&mut p, vec![part(&then, 8, 0, "FOX")]), Ok(true));
    assert_eq!(node(&p).history[0].job_keys, Some(vec![key(7, 1), key(8, 0)]));

    let mut p = batched();
    let unknown = Part { made: Generation { job_keys: None, ..part(&then, 7, 1, "OWL").made }, ..part(&then, 7, 1, "OWL") };
    assert_eq!(put(&mut p, vec![unknown]), Ok(true));
    assert_eq!(put(&mut p, vec![part(&then, 7, 0, "FOX")]), Ok(true));
    assert_eq!(node(&p).history[0].job_keys, None, "one call isn't known, so none is claimed to be all");
}

#[test]
fn a_techniques_result_names_the_calls_of_its_other_cards() {
    let p = batched();
    let recipe = part(&card(&p), 7, 0, "FOX").recipe;
    let port = RecipePort { name: "out".into(), many: false, from: Some("inner".into()) };
    let of_technique = ResumeRecipe { ports: vec![port], item: None, technique: Some(true), others: Some(vec![key(7, 3)]), ..recipe };
    let made = |recipe: &ResumeRecipe| recipe.assemble(vec![("inner".into(), text("FOX"))], &[key(7, 4)], None, None).unwrap().job_keys;
    assert_eq!(made(&of_technique), Some(vec![key(7, 3), key(7, 4)]));
    assert_eq!(made(&ResumeRecipe { others: None, ..of_technique }), None);
}

/// A technique's output may have the name of the inner card's that gives it (an untitled card), so
/// the names say nothing about whether the recipe is a technique's.
#[test]
fn a_recipe_says_itself_whether_it_is_a_techniques() {
    let p = batched();
    let recipe = part(&card(&p), 7, 0, "FOX").recipe;
    let calls = |recipe: &ResumeRecipe| recipe.assemble(vec![("out".into(), text("FOX"))], &[key(7, 4)], None, None).unwrap().job_keys;
    assert_eq!(calls(&recipe), Some(vec![key(7, 4)]), "a card's own");
    let of_technique = ResumeRecipe { item: None, technique: Some(true), others: Some(vec![key(7, 3)]), ..recipe };
    assert_eq!(calls(&of_technique), Some(vec![key(7, 3), key(7, 4)]));
    assert_eq!(calls(&ResumeRecipe { others: None, ..of_technique.clone() }), None, "one of its calls isn't known");
    // An output that the technique doesn't give is no mistake of the provider.
    let more = vec![("out".into(), text("FOX")), ("aside".into(), text("more"))];
    assert!(of_technique.assemble(more, &[key(7, 4)], None, None).is_ok());
}

/// A recipe that an earlier version saved doesn't say, so it only claims the calls it names.
#[test]
fn a_recipe_saved_without_that_loads_and_claims_no_cost_it_cannot_prove() {
    let p = batched();
    let mut saved = serde_json::to_value(part(&card(&p), 7, 0, "FOX").recipe).unwrap();
    assert!(saved.as_object_mut().unwrap().remove("technique").is_some());
    let old: ResumeRecipe = serde_json::from_value(saved).unwrap();
    let calls = |recipe: &ResumeRecipe| recipe.assemble(vec![("out".into(), text("FOX"))], &[key(7, 4)], None, None).unwrap().job_keys;
    assert_eq!(calls(&old), None, "it may be a technique's");
    assert_eq!(calls(&ResumeRecipe { others: Some(vec![key(7, 3)]), ..old }), Some(vec![key(7, 3), key(7, 4)]), "only a technique's has others");
}

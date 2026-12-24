//! Batch items that finished after a restart, put on their card (#1239): each goes into a partial
//! result ([`nodecraft_exec::run::land`]), so running the card again makes only what is missing.
use super::assets;
use crate::Session;
use crate::held_store::HeldItem;
use crate::run_cmds::RunCatalog;
use nodecraft_exec::run::{Layout, Part, land, layout};
use nodecraft_graph::Canvas;
use nodecraft_nodes::GenerateOutput;
use nodecraft_providers::Completed;
use nodecraft_types::{CanvasId, Error, GenerationId, NodeId, ProviderTarget, Value};
use serde_json::json;
use std::borrow::Cow;

/// Puts `completed`, the results of batch `items` in order, on `node` on `canvas` as items of a
/// partial result. `sent` are the keys their jobs were sent under, one for each item; where there
/// aren't as many, which item is whose isn't known, and none is kept with the result. Ones that are there already go nowhere.
/// Returns the result they are in. `Err` says why they can't go there.
pub(super) fn record_items(
    session: &mut Session,
    (canvas, node): (CanvasId, NodeId),
    routes: &[GenerateOutput],
    items: &[HeldItem],
    sent: &[String],
    completed: &Completed,
    prepared: Option<Result<assets::Prepared, String>>,
) -> Result<GenerationId, String> {
    let prepared = assets::ready(routes, completed, prepared)?;
    let mut outputs = prepared.outputs().iter().cloned();
    let mut parts = Vec::with_capacity(items.len());
    for (n, item) in items.iter().enumerate() {
        let key = if sent.len() == items.len() { sent.get(n) } else { None };
        let count = usize::try_from(item.outputs).map_err(|_| "it has too many outputs")?;
        let own: Vec<_> = outputs.by_ref().take(count).collect();
        if own.len() != count {
            return Err("its outputs don't match its items".into());
        }
        parts.push(Part {
            made: item.recipe.assemble(own, key.map(std::slice::from_ref).unwrap_or_default(), item.billable_units, item.execution_ms)?,
            recipe: item.recipe.clone(),
        });
    }
    if outputs.next().is_some() {
        return Err("its outputs don't match its items".into());
    }
    let on = session.document().canvases().get(&canvas).ok_or("its canvas is gone")?;
    let card = on.nodes().get(&node).ok_or("its card is gone")?;
    let Some(generation) = land(card, parts, || now(session, on, node))? else {
        return items.first().map(|item| item.recipe.generation).ok_or_else(|| "it has no items".to_owned());
    };
    let id = generation.id;
    prepared.adopt(session)?;
    let params = json!({"canvas": canvas, "results": [{"node": node, "generation": generation, "fill": true}]});
    session.dispatch("run.record", &params).map(|_| id).map_err(|error| format!("the result could not be saved: {}", error.message))
}

/// What `node` would run now. A provider that isn't set up (yet, just after a start) doesn't keep a
/// result off its card: nothing is sent, and which one runs a card isn't part of its result's inputs.
fn now(session: &Session, canvas: &Canvas, node: NodeId) -> Result<Option<Layout>, Error> {
    let kinds = session.kinds();
    let expanded = nodecraft_exec::technique::expand(session.document().canvases(), canvas, kinds)?;
    let mut targets = Cow::Borrowed(session.provider_targets());
    if let Some(catalog) = session.resource::<RunCatalog>() {
        for (id, card) in expanded.canvas.nodes().iter().filter(|(id, _)| expanded.owner(**id) == node) {
            let Some(Value::Text(model)) = card.params.get(nodecraft_nodes::generation::MODEL) else { continue };
            if let Some(model) = catalog.catalog().get(model).filter(|model| targets.get(*id, &model.provider).is_none()) {
                targets.to_mut().insert(*id, &ProviderTarget::default_instance(&model.provider)?)?;
            }
        }
    }
    layout(&expanded, kinds, node, &targets)
}

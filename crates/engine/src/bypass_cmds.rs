//! `node.bypass_set` (#1258): takes cards out of runs for a while, and puts them back. What a bypassed
//! card passes on, and the kinds of cards the switch is for, is in [`nodecraft_nodes::bypass`].
//!
//! Switching puts what follows out of date, since it reads something else now. A card there whose
//! history holds a result made from exactly what it reads after the switch shows that one again, in
//! the same undo step: comparing with and without a card buys each side once.
use crate::commands::{CommandSpec, Context, Effect, Phase, params};
use nodecraft_graph::{Canvas, CanvasKind, Change, Changeset, Node};
use nodecraft_nodes::{Registry, bypass};
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId, Value as Wire};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BypassParams {
    canvas: CanvasId,
    nodes: Vec<NodeId>,
    bypassed: bool,
}

fn schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": ["canvas", "nodes", "bypassed"],
        "properties": {"canvas": {"type": "string"}, "nodes": {"type": "array", "minItems": 1, "maxItems": nodecraft_graph::MAX_NODES, "items": {"type": "string"}}, "bypassed": {"type": "boolean"}}})
}

/// Whether the switch is offered on `node` of `canvas`: its kind has work a run could leave out. A
/// sheet's rows are run by being chosen and nothing follows them, so there is nothing to bypass there.
pub fn offered(canvas: &Canvas, kinds: &Registry, node: &Node) -> bool {
    canvas.kind() == CanvasKind::Canvas && bypass::offered(kinds, node)
}

fn read(c: &Context<'_>, value: &Value) -> Result<(BypassParams, Vec<NodeId>), Error> {
    if value.get("nodes").and_then(Value::as_array).is_some_and(|nodes| nodes.is_empty() || nodes.len() > nodecraft_graph::MAX_NODES) {
        return Err(Error::new(ErrorKind::InvalidInput, "name at least one card, and no more than a canvas holds"));
    }
    let p: BypassParams = params(value)?;
    let canvas = c.document.canvases().get(&p.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    let mut changing = Vec::new();
    for id in p.nodes.iter().collect::<BTreeSet<_>>() {
        let node = canvas.nodes().get(id).ok_or_else(|| Error::new(ErrorKind::NotFound, "document entity does not exist"))?;
        if p.bypassed && !offered(canvas, c.kinds, node) {
            let message = if canvas.kind() == CanvasKind::Sheet {
                "a sheet's rows can't be bypassed; leave a row out by not choosing it"
            } else {
                "only cards that make or change something can be bypassed; this one has nothing to run"
            };
            return Err(Error::new(ErrorKind::Unsupported, format!("node {id}: {message}")));
        }
        if node.bypass_switch() != p.bypassed {
            changing.push(*id);
        }
    }
    Ok((p, changing))
}

fn set(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let (p, changing) = read(c, value)?;
    if c.phase == Phase::Preview || changing.is_empty() {
        return Ok(Effect::None { result: json!({"changed": [], "reselected": []}) });
    }
    let mut document = c.document.clone();
    let mut changes = Vec::with_capacity(changing.len());
    for id in &changing {
        let mut node = c
            .document
            .canvases()
            .get(&p.canvas)
            .and_then(|canvas| canvas.nodes().get(id))
            .cloned()
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "document entity does not exist"))?;
        if p.bypassed {
            node.config.insert(bypass::BYPASS_CONFIG.into(), Wire::Bool(true));
        } else {
            node.config.remove(bypass::BYPASS_CONFIG);
        }
        changes.push(Change::SetNode { canvas: p.canvas, node });
    }
    Changeset::new(changes.clone()).apply(&mut document)?;
    let from: BTreeSet<NodeId> = changing.iter().copied().collect();
    // A canvas too large to compare switches all the same; what follows is then out of date.
    let found = match document.canvases().get(&p.canvas).map(|canvas| nodecraft_exec::routing::after(canvas, c.kinds, &from)) {
        Some(Ok(after)) => crate::cache::own_again(&document, p.canvas, c.kinds, after).unwrap_or_default(),
        _ => Vec::new(),
    };
    let reselected: Vec<NodeId> = found.iter().map(|(node, _)| *node).collect();
    changes.extend(found.into_iter().map(|(id, generation)| Change::SetActiveGeneration { canvas: p.canvas, id, generation: Some(generation) }));
    Ok(Effect::Edit { changes: Changeset::new(changes), result: json!({"changed": changing, "reselected": reselected}), gesture: None })
}

fn enabled(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    read(c, value).map(|_| ())
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "node.bypass_set",
        label: "Bypass on or off",
        shortcut: Some("Command+B"),
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{canvas, nodes: [NodeId], bypassed: bool}; takes cards out of runs, or puts them back, as one undo step. A bypassed card isn't quoted, run or billed; each of its outputs passes on what is wired into the first input of its type from the top that no output above took, lists and batches as they are (a port called mask only pairs with another). A card fed by an output with nothing to pass on can't run until bypass is off. What follows goes out of date; a card there that already holds the result of what it reads now shows it again. For cards that make or change something: sources, Elements, routers, batches, notes, decks, exports and sheet rows are refused. Returns {changed: [NodeId], reselected: [NodeId]}.",
        enabled,
        run: set,
    }]
}

#[cfg(test)]
mod tests;

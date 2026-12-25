//! Paid results a run couldn't keep (#369), held by the run host until someone decides.
//!
//! - `run.held` (read-only): the held results, oldest first, with why each couldn't be kept.
//! - `run.held_retry {id}`: records a held result on its card again, as its step would have; for a
//!   result whose step was its alone.
//! - `run.held_place {id}`: puts its outputs on its canvas as source nodes, in order, as one undo
//!   step.
//! - `run.held_place_all {}`: the same for every held result of the open project.
//! - `run.held_discard {id}` (human only): lets it go for good.
//!
//! None of them calls the provider or charges again. Retry and place are carried out by the host
//! on its next frame; the result stays held until they work, and a failure is reported on the
//! card. Host contract: provide [`HELD_SERVICE`] (the desktop's
//! [`crate::run_host::RunHost::register`] does).

use crate::commands::{CommandSpec, Context, Effect, params};
use nodecraft_types::{Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};

/// The host service that keeps held results.
pub const HELD_SERVICE: &str = "run.held_results";
/// Most results held at once before new jobs are refused.
pub const MAX_HELD: usize = 16;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListParams {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdParams {
    id: u64,
}

fn host(c: &Context<'_>) -> Result<(), Error> {
    if c.services.contains(HELD_SERVICE) { Ok(()) } else { Err(Error::new(ErrorKind::Unsupported, "this host holds no run results")) }
}

fn run_list(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_list(c, value)?;
    Ok(Effect::Service { capability: HELD_SERVICE, request: json!({"op": "list"}) })
}

fn enabled_list(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    params::<ListParams>(value)?;
    host(c)
}

fn enabled_id(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    params::<IdParams>(value)?;
    host(c)
}

fn request(c: &Context<'_>, value: &Value, op: &str) -> Result<Effect, Error> {
    let p = params::<IdParams>(value)?;
    host(c)?;
    Ok(Effect::Service { capability: HELD_SERVICE, request: json!({"op": op, "id": p.id}) })
}

fn run_retry(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    request(c, value, "retry")
}

fn run_place(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    request(c, value, "place")
}

fn run_place_all(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    enabled_list(c, value)?;
    Ok(Effect::Service { capability: HELD_SERVICE, request: json!({"op": "place_all", "project": c.document.id()}) })
}

fn run_discard(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    request(c, value, "discard")
}

fn list_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": [], "properties": {}})
}

fn id_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": ["id"],
        "properties": {"id": {"type": "integer", "minimum": 0}}})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec {
            id: "run.held",
            label: "List held run results",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: list_schema,
            params_doc: "{} -> {held: [{id, canvas, node, provider, model, reason, outputs, retry, reuse, items, pending, saved, paid}], max}. Results that aren't on their card (they couldn't be converted, fitted to the node's ports or recorded, or a Technique stopped before it finished what they were made for), oldest first. `retry` says whether run.held_retry can record it. `reuse`: the next run of its card, a Technique, uses it where a step asks for exactly the same again, and doesn't pay for that again. `items`: the batch items it was made for, counted from 0; empty when it isn't known or there is no batch. `pending` is retry|place while the host carries that out, and use while a run has it: then it can't be kept, placed or discarded. While `max` are held, new jobs that cost something are refused before they are sent. `saved` says whether it survives a restart: the desktop saves held results, except one too large to keep or that couldn't be written. `paid` false: its jobs were free; true: at least one was charged, or may have been. Read-only.",
            enabled: enabled_list,
            run: run_list,
        },
        CommandSpec {
            id: "run.held_retry",
            label: "Retry recording a held result",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: id_schema,
            params_doc: "{id} -> {id, pending: \"retry\"}. Records a held result on its card again, as its step would have, without calling the provider. Only for a result whose step was its alone, or for batch items made by one job each, which go into a partial result of the card (`retry` in run.held). The host does it on its next frame; the result stays held until it works, and a failure is reported on the card. Refused while a run uses it.",
            enabled: enabled_id,
            run: run_retry,
        },
        CommandSpec {
            id: "run.held_place",
            label: "Put a held result on the canvas",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: id_schema,
            params_doc: "{id} -> {id, pending: \"place\"}. Puts a held result's outputs on its canvas as source nodes, in order, to the right of its node, as one undo step, without calling the provider. The host does it on its next frame; the result stays held until it works. Refused while a run uses it.",
            enabled: enabled_id,
            run: run_place,
        },
        CommandSpec {
            id: "run.held_place_all",
            label: "Put all held results on the canvas",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: list_schema,
            params_doc: "{} -> {placing, in_other_projects}. run.held_place for every held result of the open project, one undo step each; `placing` counts them, `in_other_projects` those of projects that aren't open, which stay held, as do those a run is using.",
            enabled: enabled_list,
            run: run_place_all,
        },
        CommandSpec {
            id: "run.held_discard",
            label: "Discard a held result",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: id_schema,
            params_doc: "{id} -> {id, discarded: true}. Lets a held result go for good; its charge stands. Refused while it is being retried or placed, or a run uses it. Human only.",
            enabled: enabled_id,
            run: run_discard,
        },
    ]
}

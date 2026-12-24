//! `run.changed` and `run.workflow` (#965): a run of the whole canvas, quoted first; and
//! `run.from_here` (#1258): of chosen cards and what follows them. Each is `run.quote` in one mode
//! (`pending`, `workflow`, `from_here`) under its own stable id, so the palette, the shortcuts, the
//! CLI and agents reach it by name. Neither starts anything: the run
//! starts only through `run.start` with the same mode and the quote's token and totals, so
//! paid work is always priced and confirmed first.
use super::{enabled_quote, run_quote};
use crate::commands::{CommandSpec, Context, Effect, params};
use nodecraft_types::{CanvasId, Error, NodeId};
use serde::Deserialize;
use serde_json::{Value, json};

/// The `run.start` mode a Run changed quote starts with.
pub const CHANGED_MODE: &str = "pending";
/// The `run.start` mode a Run workflow quote starts with.
pub const WORKFLOW_MODE: &str = "workflow";
/// The `run.start` mode a Run from here quote starts with.
pub const FROM_HERE_MODE: &str = "from_here";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WholeParams {
    canvas: CanvasId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FromHereParams {
    canvas: CanvasId,
    nodes: Vec<NodeId>,
}

fn from_here_request(value: &Value) -> Result<Value, Error> {
    super::check_requested(value)?;
    let p: FromHereParams = params(value)?;
    if p.nodes.is_empty() {
        return Err(super::invalid("name the cards to run from"));
    }
    Ok(json!({"canvas": p.canvas, "nodes": p.nodes, "mode": FROM_HERE_MODE}))
}

/// The `run.quote` request `value` stands for, in `mode`.
fn quote_request(value: &Value, mode: &str) -> Result<Value, Error> {
    let p: WholeParams = params(value)?;
    Ok(json!({"canvas": p.canvas, "mode": mode}))
}

fn quote(c: &Context<'_>, value: &Value, mode: &str) -> Result<Effect, Error> {
    said(run_quote(c, &quote_request(value, mode)?)?, mode)
}

fn said(mut effect: Effect, mode: &str) -> Result<Effect, Error> {
    // Says how to start what was quoted.
    if let Effect::None { result: Value::Object(map) } = &mut effect {
        map.insert("mode".into(), json!(mode));
    }
    Ok(effect)
}

fn run_from_here(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    said(run_quote(c, &from_here_request(value)?)?, FROM_HERE_MODE)
}

fn enabled_from_here(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    enabled_quote(c, &from_here_request(value)?)
}

fn from_here_schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas", "nodes"], "properties": {"canvas": {"type": "string", "format": "uuid"},
            "nodes": {"type": "array", "minItems": 1, "maxItems": super::MAX_REQUESTED, "items": {"type": "string", "format": "uuid"}}}})
}

fn run_changed(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    quote(c, value, CHANGED_MODE)
}

fn run_workflow(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    quote(c, value, WORKFLOW_MODE)
}

fn enabled_changed(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    enabled_quote(c, &quote_request(value, CHANGED_MODE)?)
}

fn enabled_workflow(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    enabled_quote(c, &quote_request(value, WORKFLOW_MODE)?)
}

fn schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false,
        "required": ["canvas"], "properties": {"canvas": {"type": "string", "format": "uuid"}}})
}

pub(super) fn specs() -> [CommandSpec; 3] {
    [
        CommandSpec {
            id: "run.from_here",
            label: "Run from here",
            shortcut: Some("Command+Shift+Enter"),
            alternate_shortcuts: &[],
            input_schema: from_here_schema,
            params_doc: "{canvas, nodes: [NodeId]} -> run.quote's result for mode `from_here`, plus {mode: \"from_here\"}. Quotes the named cards, whether or not they are up to date, and every card after them that has to be made again because of it, in dependency order. Nothing before them runs: results there are used as they are, `reads` names the ones that are out of date, and a missing one blocks the run by name. A named card with nothing to run (a source, a router, a batch, a bypassed card) stands for what follows it. Cards after a batch the run feeds are listed in `waiting` for the next run. Starts nothing: start it with run.start {canvas, nodes, mode: \"from_here\", accept}. Read-only.",
            enabled: enabled_from_here,
            run: run_from_here,
        },
        CommandSpec {
            id: "run.changed",
            label: "Run changed",
            shortcut: Some("Command+Enter"),
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{canvas} -> run.quote's result for mode `pending`, plus {mode: \"pending\"}. Quotes every generation, action and technique node on the canvas whose result is stale, part-made or missing, with the upstream it needs, in dependency order; notes, decks, routers, batches and sources have nothing to run. A node with work between two nodes of the run runs too, in order; nodes after a batch the run feeds are listed in `waiting` for the next run. Starts nothing: start it with run.start {canvas, mode: \"pending\", accept}. A quote with no steps and nothing reused means everything is up to date. Read-only.",
            enabled: enabled_changed,
            run: run_changed,
        },
        CommandSpec {
            id: "run.workflow",
            label: "Run workflow",
            shortcut: None,
            alternate_shortcuts: &[],
            input_schema: schema,
            params_doc: "{canvas} -> run.quote's result for mode `workflow`, plus {mode: \"workflow\"}. Quotes every generation and technique node on the canvas, fresh or not, with everything run.changed would run; a fresh action keeps its result (it recomputes by itself when its inputs change). Starts nothing: start it with run.start {canvas, mode: \"workflow\", accept}. Read-only.",
            enabled: enabled_workflow,
            run: run_workflow,
        },
    ]
}

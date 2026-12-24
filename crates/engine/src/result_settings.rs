//! What a result was made with: its settings, seed, inputs, time and cost (`history.settings`),
//! putting them back on its card or on a new one (`history.restore_settings`), and which of them
//! differ between two results ([`differences`]). See
//! `docs/decisions/2026-12-22-show-and-reuse-settings.md`.
//!
//! Everything here is read from what a run recorded with the result. What wasn't recorded is said
//! to be unknown, and what no longer exists (a model, a setting, a choice, a file) is named; nothing
//! is guessed or replaced. What is shown or returned goes through the same filter as a recipe:
//! no key, address or file path, and never which account or server made it.
use crate::commands::Context;
use crate::generation_catalog::GenerationCatalog;
use nodecraft_graph::{Generation, JobSettings, Node};
use nodecraft_nodes::generation::GenerationModel;
use nodecraft_types::{CanvasId, Error, ErrorKind, GenerationId, NodeId, ParamControl, ParamSpec, Value};
use serde::{Deserialize, Serialize};

mod cmds;
mod compare;
mod cost;
mod read;
mod restore;
mod values;

pub use cmds::specs;
pub use compare::{Difference, differences};
pub use cost::Cost;
pub use read::{Details, Input, Model, ModelState, Prompt};
pub use restore::{LeftOut, Restored};
pub use values::{Chosen, Setting};

/// One model call of one result: which card, which result, and which call where it took several.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Recorded {
    pub canvas: CanvasId,
    pub id: NodeId,
    pub generation: GenerationId,
    /// Counted from 0, in the order the result holds what they made.
    pub call: usize,
}

impl crate::Session {
    /// What `history.settings` answers for `at`, as it is.
    pub fn result_settings(&self, at: Recorded) -> Result<Details, Error> {
        crate::session::guard(|| read::details(&self.context(crate::commands::Phase::Preview), at))
    }

    /// What `history.compare_settings` answers for two results, as it is.
    pub fn result_differences(&self, first: Recorded, second: Recorded) -> Result<Vec<Difference>, Error> {
        crate::session::guard(|| differences(&self.context(crate::commands::Phase::Preview), first, second))
    }
}

/// A result found in the document, with the call that is asked about.
struct Found<'a> {
    node: &'a Node,
    /// Its place in the card's history, oldest first.
    index: usize,
    generation: &'a Generation,
    call: usize,
    /// `None` when the result has no settings at all.
    job: Option<&'a JobSettings>,
}

fn find<'a>(c: &'a Context<'_>, at: Recorded) -> Result<Found<'a>, Error> {
    let missing = |what: &str| Error::new(ErrorKind::NotFound, what);
    let canvas = c.document.canvases().get(&at.canvas).ok_or_else(|| missing("canvas does not exist"))?;
    let node = canvas.nodes().get(&at.id).ok_or_else(|| missing("node does not exist"))?;
    let found = node.history.iter().enumerate().find(|(_, result)| result.id == at.generation);
    let (index, generation) = found.ok_or_else(|| missing("the node has no such result"))?;
    let job = generation.settings.get(at.call);
    if job.is_none() && at.call > 0 {
        return Err(missing("the result has no such model call"));
    }
    Ok(Found { node, index, generation, call: at.call, job })
}

/// The catalog model a recorded call names, with the kind of card that uses it.
fn model<'a>(c: &'a Context<'_>, node: &'a Node, job: &JobSettings) -> Option<(&'static str, &'a GenerationModel)> {
    crate::recipe::catalog_model(&node.kind, job, c.resources.get::<GenerationCatalog>()?)
}

/// What the model of a recorded call is called, as `history.settings` says it: its name in the catalog,
/// or what was recorded of one the catalog no longer has.
pub(crate) fn model_name(c: &Context<'_>, node: &Node, job: &JobSettings) -> String {
    read::name_of(c, job, model(c, node, job))
}

/// Whether the settings are a ComfyUI workflow card's.
fn is_workflow(job: &JobSettings) -> bool {
    job.inputs.iter().any(|input| input.role == nodecraft_nodes::comfy_workflow::WORKFLOW_ROLE)
}

/// The call that made value `item` of output `port`: the one to show for a picture in a viewer.
pub fn call_of(node: &Node, generation: GenerationId, port: &str, item: Option<usize>) -> usize {
    let Some(result) = node.history.iter().find(|result| result.id == generation) else { return 0 };
    let Some(item) = item else { return 0 };
    if !result.items.is_empty() {
        let fan = crate::history_cmds::fan_of(node, generation, port, item).and_then(|fan| u32::try_from(fan).ok());
        return result.settings.iter().position(|job| job.item.is_some() && job.item == fan).unwrap_or(0);
    }
    // One call for each value, in the order they stand in. Otherwise nothing says which made which.
    let output = node.outputs.iter().position(|output| output.name == port).and_then(|at| result.outputs.get(at));
    match output {
        Some(Value::List(values)) if values.len() == result.settings.len() && item < values.len() => item,
        _ => 0,
    }
}

/// Whether text recorded with a result holds `query`, in small letters: the prompt, a text input or
/// what was typed into a ComfyUI workflow card. The first that does is returned as it may be shown.
pub(crate) fn text_with(generation: &Generation, query: &str) -> Option<String> {
    let mut seen: Vec<&str> = Vec::new();
    for job in &generation.settings {
        for input in &job.inputs {
            let Value::Text(text) = &input.value else { continue };
            // A batch often sends the same prompt with every item.
            if seen.contains(&text.as_str()) {
                continue;
            }
            seen.push(text);
            let found = match input.role.as_str() {
                nodecraft_nodes::comfy_workflow::WORKFLOW_ROLE | nodecraft_nodes::comfy_workflow::OUTPUTS_ROLE => None,
                nodecraft_nodes::comfy_workflow::VALUES_ROLE => values::texts(text).into_iter().find_map(|text| holding(&text, query)),
                _ => holding(text, query),
            };
            if found.is_some() {
                return found;
            }
        }
    }
    None
}

/// `text` as it may be shown, if it then holds `query`: what is taken out can't be searched for.
fn holding(text: &str, query: &str) -> Option<String> {
    if !text.to_lowercase().contains(query) {
        return None;
    }
    Some(crate::recipe::scrubbed(text).0).filter(|text| text.to_lowercase().contains(query))
}

/// The prompt recorded with a result, as it may be shown.
pub(crate) fn prompt_of(generation: &Generation) -> Option<String> {
    let job = generation.settings.first()?;
    prompt(job).map(|text| crate::recipe::scrubbed(text).0)
}

fn prompt(job: &JobSettings) -> Option<&str> {
    job.inputs.iter().find(|input| input.role == nodecraft_nodes::generation::PROMPT).and_then(|input| match &input.value {
        Value::Text(text) => Some(text.as_str()),
        _ => None,
    })
}

/// How a setting or an input is written where only its name is known: `start_frame` as "Start frame".
fn words(name: &str) -> String {
    let name = crate::recipe::shown(name).replace(['_', '-'], " ");
    let mut chars = name.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => name,
    }
}

#[cfg(test)]
mod tests;

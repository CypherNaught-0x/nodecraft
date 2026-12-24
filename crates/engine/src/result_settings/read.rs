//! `history.settings`: everything known about how one result was made, as a person reads it.
use super::values::{kept, said};
use super::*;
use crate::library_browse_cmds::{Located, kind_of, locate_all, short_label};
use nodecraft_catalog::Catalog;
use nodecraft_graph::JobInput;
use nodecraft_nodes::{Category, comfy_workflow, generation};
use nodecraft_types::{Blake3, Mime, Modality};
use std::collections::HashMap;

/// The most text one answer holds, as JSON: a command's answer may be 1 MiB.
const MAX_ANSWER: usize = 640 * 1024;
/// The most text of one setting or text input besides the prompt.
const MAX_TEXT: usize = 32 * 1024;

/// What is known about one result, for one of its model calls.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct Details {
    /// Its place in the card's history, counted from 1 for the oldest, and how many there are.
    pub index: usize,
    pub count: usize,
    pub active: bool,
    /// The card's title, or its kind's name.
    pub label: String,
    /// Whether any settings were recorded. If not, `says` tells what is known instead.
    pub recorded: bool,
    /// What can't be known about this result, or what to know about it, as sentences.
    pub says: Vec<String>,
    /// How many model calls made the result, and which this is, counted from 0.
    pub calls: usize,
    pub call: usize,
    /// The batch item the call was for, counted from 0, and how many items the result has.
    pub item: Option<u32>,
    pub items: usize,
    pub provider: Option<String>,
    pub model: Option<Model>,
    pub prompt: Option<Prompt>,
    pub settings: Vec<Setting>,
    pub inputs: Vec<Input>,
    /// How long the provider worked on it, without waiting, when it said.
    pub execution_ms: Option<u64>,
    /// How many of its own units the provider billed, when it said. Not money.
    pub billed_units: Option<String>,
    /// What the whole result cost, not only this call.
    pub cost: Cost,
}

/// The model a call used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct Model {
    /// Its catalog id, when the catalog has it or the result recorded it.
    pub id: Option<String>,
    pub name: String,
    pub state: ModelState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
#[serde(rename_all = "snake_case")]
pub enum ModelState {
    /// It is in the catalog as it was, as far as is known.
    Here,
    /// Its settings or modes aren't what they were.
    Changed,
    /// Its provider has switched it off.
    Retired,
    /// The catalog has no such model.
    Gone,
}

/// The prompt a call was sent, as it may be shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct Prompt {
    pub text: String,
    /// What looks like a key, an address or a file path was taken out.
    pub removed: bool,
    /// It is longer than what is given here.
    pub cut: bool,
}

/// One input besides the prompt.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct Input {
    pub role: String,
    pub label: String,
    /// `None` for a value that is neither text nor a file.
    pub kind: Option<Modality>,
    /// A text input's text.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, serde(default))]
    pub text: Option<String>,
    /// The card in this project that holds the file, by its title.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, serde(default))]
    pub from: Option<String>,
    /// The file's content hash, when the project still has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, serde(default))]
    pub asset: Option<Blake3>,
    /// What kind of file that is.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, serde(default))]
    pub mime: Option<Mime>,
}

/// Room left for text in the answer.
pub(super) struct Room(usize);
impl Room {
    pub fn new() -> Self {
        Self(MAX_ANSWER)
    }

    /// `text`, cut to `most` bytes and to the room there is, and whether it was.
    fn take(&mut self, text: String, most: usize) -> (String, bool) {
        let mut bytes = 0usize;
        let mut end = text.len();
        for (at, c) in text.char_indices() {
            // As JSON writes it: a control character takes six bytes, a quote two.
            bytes = bytes.saturating_add(match c {
                '"' | '\\' | '\n' | '\r' | '\t' => 2,
                c if c.is_control() => 6,
                c => c.len_utf8(),
            });
            if bytes > most.min(self.0) {
                end = at;
                break;
            }
        }
        self.0 = self.0.saturating_sub(bytes);
        let cut = end < text.len();
        (if cut { text.get(..end).unwrap_or_default().to_owned() } else { text }, cut)
    }
}

pub(super) fn details(c: &Context<'_>, at: Recorded) -> Result<Details, Error> {
    let found = find(c, at)?;
    let Found { node, index, generation, call, job } = found;
    let model = job.and_then(|job| super::model(c, node, job));
    let mut room = Room::new();
    let mut says = Vec::new();
    if job.is_none() {
        unrecorded(c, at.canvas, node, generation, &mut says);
    }
    if job.is_some_and(|job| job.cut_short) {
        says.push("The provider stopped before this result was finished.".into());
    }
    let missing = generation.incomplete.as_ref().map_or(0, |incomplete| incomplete.missing.len());
    if missing > 0 {
        says.push(format!("{missing} of its {} items weren\u{2019}t made, so nothing is known about those.", generation.items.len()));
    }
    let described = job.map(|job| described(c, node, job, model));
    let model_state = described.as_ref().map(|model| model.state);
    let prompt = job.and_then(prompt).map(|text| {
        let (text, removed) = crate::recipe::scrubbed(text);
        let (text, cut) = room.take(text, MAX_ANSWER);
        Prompt { text, removed, cut }
    });
    // A result too large to keep whole loses what its calls were given first.
    if job.is_some_and(|job| job.inputs.is_empty()) {
        says.push("No prompt or inputs were stored with this result.".into());
    }
    // Its settings can have changed since; then nothing says that it could have been given one.
    let unsaid = job.zip(model).and_then(|(job, (_, model))| values::unsaid_seed(job, model)).filter(|_| model_state == Some(ModelState::Here));
    if let Some(seed) = unsaid {
        let name = if seed.name == "seed" { "The seed".to_owned() } else { crate::recipe::shown(&seed.label) };
        says.push(format!("{name} was left empty, so the provider chose one and didn\u{2019}t say which."));
    }
    let settings = job.map(|job| settings(node, job, model.map(|(_, model)| model), &mut room)).unwrap_or_default();
    let inputs = job.map(|job| inputs(c, job, &mut room)).unwrap_or_default();
    Ok(Details {
        index: index.saturating_add(1),
        count: node.history.len(),
        active: node.active == Some(generation.id),
        label: short_label(&title(c, node)),
        recorded: job.is_some(),
        says,
        calls: generation.settings.len(),
        call,
        item: job.and_then(|job| job.item),
        items: generation.items.len(),
        provider: job.map(|job| crate::recipe::shown(crate::provider_names::provider_name(&job.provider))),
        model: described,
        prompt,
        settings,
        inputs,
        execution_ms: job.and_then(|job| job.execution_ms),
        billed_units: job.and_then(|job| job.billable_units.as_ref()).map(ToString::to_string),
        cost: cost::of(c, node, generation),
    })
}

/// A card's title, or what its kind is called.
fn title(c: &Context<'_>, node: &Node) -> String {
    if !node.title.trim().is_empty() {
        return node.title.clone();
    }
    c.kinds.get(&node.kind).map_or_else(|_| node.kind.clone(), |kind| kind.descriptor().label.clone())
}

/// Whether results of `node` can come from a model.
pub(super) fn calls_models(c: &Context<'_>, node: &Node) -> bool {
    node.kind == nodecraft_nodes::technique::ID || c.kinds.get(&node.kind).is_ok_and(|kind| kind.descriptor().category == Category::Generation)
}

/// Says why a result has no settings, as far as that is known.
fn unrecorded(c: &Context<'_>, canvas: CanvasId, node: &Node, generation: &Generation, says: &mut Vec<String>) {
    let kind = c.kinds.get(&node.kind).ok();
    if node.kind == nodecraft_nodes::technique::ID {
        // A run records only what the Technique gives back, never what the cards inside it were sent.
        says.push(
            match &generation.job_keys {
                Some(keys) if keys.is_empty() => "Made on this computer by the cards inside this Technique, without a model: there is no prompt or seed, and it cost nothing.",
                _ => "Made by the cards inside this Technique. Their models, prompts and seeds aren\u{2019}t kept with its result. Open the Technique to see its cards.",
            }
            .into(),
        );
    } else if calls_models(c, node) {
        says.push("No settings were recorded with this result, so its model, prompt and seed aren\u{2019}t known.".into());
        says.push("NodeCraft keeps them for the results it makes now. This one is older, came from elsewhere, or was too large to store with them.".into());
    } else {
        let label = kind.map_or_else(|| words(&node.kind), |kind| crate::recipe::shown(&kind.descriptor().label));
        says.push(format!("Made on this computer by \u{201c}{label}\u{201d}, without a model: there is no prompt or seed, and it cost nothing."));
    }
    // A result keeps a digest of everything it was made from; the card can still be compared.
    let now = c.document.canvases().get(&canvas).and_then(|canvas| nodecraft_exec::staleness::input_hash(canvas, c.kinds, node.id).ok());
    if let (Some(then), Some(now)) = (generation.input_hash, now) {
        says.push(
            if then == now {
                "The card and its inputs haven\u{2019}t changed since, so what it is set to now is what made this result."
            } else {
                "The card or its inputs have changed since, so what it is set to now isn\u{2019}t what made this result."
            }
            .into(),
        );
    }
}

/// What the model of a call is called: as in the catalog, where `found` says that it is there.
pub(super) fn name_of(c: &Context<'_>, job: &JobSettings, found: Option<(&'static str, &GenerationModel)>) -> String {
    if is_workflow(job) {
        return "ComfyUI workflow".into();
    }
    let Some((_, model)) = found else {
        // The recorded name is the provider's, and a custom one can hold an account's number.
        let name = job.catalog.as_ref().map_or(job.model.as_str(), |entry| entry.model.as_str());
        return crate::recipe::shown(&crate::recipe::scrubbed(name).0);
    };
    let run = c.resources.get::<GenerationCatalog>().map(GenerationCatalog::run_catalog);
    run.as_ref().and_then(|run| run.catalog().get(&model.id)).map_or_else(|| model.id.clone(), |entry| entry.label.clone())
}

pub(super) fn described(c: &Context<'_>, node: &Node, job: &JobSettings, found: Option<(&'static str, &GenerationModel)>) -> Model {
    let name = name_of(c, job, found);
    if is_workflow(job) {
        let same = matches!(
            (job.inputs.iter().find(|input| input.role == comfy_workflow::WORKFLOW_ROLE).map(|input| &input.value), node.config.get(comfy_workflow::WORKFLOW)),
            (Some(then), Some(now)) if then == now
        );
        let state = if same { ModelState::Here } else { ModelState::Changed };
        return Model { id: None, name, state };
    }
    let Some((kind, model)) = found else {
        return Model { id: job.catalog.as_ref().map(|entry| crate::recipe::shown(&entry.model)), name, state: ModelState::Gone };
    };
    let catalog = c.resources.get::<GenerationCatalog>();
    let run = catalog.map(GenerationCatalog::run_catalog);
    let entry = run.as_ref().map(|run| run.catalog()).and_then(|catalog: &Catalog| catalog.get(&model.id));
    let now = catalog.and_then(|catalog| catalog.version(kind, &model.id));
    let state = if entry.is_some_and(|entry| entry.retired(crate::calendar::today(c.resources))) {
        ModelState::Retired
    } else if job.catalog.as_ref().is_some_and(|then| now.as_ref() != Some(&then.version)) {
        ModelState::Changed
    } else {
        ModelState::Here
    };
    Model { id: Some(model.id.clone()), name, state }
}

fn settings(node: &Node, job: &JobSettings, model: Option<&GenerationModel>, room: &mut Room) -> Vec<Setting> {
    let kept = kept(node, job, model);
    kept.into_iter()
        .map(|kept| {
            let (value, cut) = room.take(said(kept.spec.as_ref(), &kept.value).0, MAX_TEXT);
            Setting { label: kept.label(), value, known: kept.spec.is_some(), seed: kept.seed, cut, name: crate::recipe::shown(&kept.name) }
        })
        .collect()
}

/// Whether an input is listed as one, unlike the prompt and what a workflow card sends as text.
pub(super) fn is_input(input: &JobInput) -> bool {
    let own = [generation::PROMPT, comfy_workflow::WORKFLOW_ROLE, comfy_workflow::VALUES_ROLE, comfy_workflow::OUTPUTS_ROLE];
    matches!(input.value, Value::Media(_)) || !own.contains(&input.role.as_str())
}

pub(super) fn inputs(c: &Context<'_>, job: &JobSettings, room: &mut Room) -> Vec<Input> {
    // The document is walked once, and only for a call that was given files.
    let files = job.inputs.iter().any(|input| matches!(input.value, Value::Media(_)));
    let located: HashMap<Blake3, Located> = if files { locate_all(c.document) } else { HashMap::new() };
    job.inputs
        .iter()
        .filter(|input| is_input(input))
        .map(|input| {
            // A workflow's input is named by its place in the workflow: `12.image`.
            let label = words(input.role.rsplit_once('.').map_or(input.role.as_str(), |(_, name)| name));
            let role = crate::recipe::shown(&input.role);
            match &input.value {
                Value::Text(text) => {
                    let text = room.take(crate::recipe::scrubbed(text).0, MAX_TEXT).0;
                    Input { role, label, kind: Some(Modality::Text), text: Some(text), from: None, asset: None, mime: None }
                }
                Value::Media(asset) => {
                    let here = located.get(&asset.hash).filter(|_| c.assets.contains(&asset.hash));
                    let from = here.map(|found| if found.titled { short_label(&found.label) } else { kind_name(c, &found.label) });
                    Input { role, label, kind: kind_of(&asset.mime), text: None, from, asset: here.map(|_| asset.hash), mime: here.map(|_| asset.mime.clone()) }
                }
                _ => Input { role, label, kind: None, text: None, from: None, asset: None, mime: None },
            }
        })
        .collect()
}

/// What a card without a title is called: its kind's name.
fn kind_name(c: &Context<'_>, kind: &str) -> String {
    c.kinds.get(kind).map_or_else(|_| words(kind), |kind| kind.descriptor().label.clone())
}

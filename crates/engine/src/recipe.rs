//! Portable recipes: how an exported image was made, stored with it when a person asks for that,
//! and read back from a dropped file. See `docs/decisions/2026-12-22-recipes-in-images.md`.
//!
//! A recipe is built from the settings recorded with a result, and only from the fields named in
//! [`build`]: what isn't listed there can't get in. A recipe that is read is hostile input: its
//! size, counts and names are checked here, and nothing in it is used until the catalog and the
//! project agree with it ([`rebuild`]).
use crate::generation_catalog::GenerationCatalog;
use crate::import::MAX_DROP_TEXT_BYTES;
use nodecraft_graph::{Generation, JobSettings};
use nodecraft_media::{PngText, is_png, png_texts};
use nodecraft_nodes::{comfy_workflow, generation::GenerationModel};
use nodecraft_types::{Blake3, Error, ErrorKind, Integer, Mime, ParamControl, ParamSpec, Unsigned, Value};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek};

mod cmds;
pub(crate) mod rebuild;
mod scrub;
pub(crate) mod store;
pub use cmds::specs;
pub(crate) use cmds::{for_export, of};

/// The PNG text keyword a recipe is stored under.
pub const KEYWORD: &str = "NodeCraft recipe";
/// What a recipe file beside an image adds to the image's whole name.
pub const SIDECAR: &str = ".recipe.json";
/// The format this build writes and reads.
const VERSION: u32 = 1;
/// The largest recipe, written or read.
pub const MAX_BYTES: usize = 64 * 1024;
/// The most model calls one recipe describes.
pub const MAX_JOBS: usize = 16;
const MAX_PARAMS: usize = 128;
const MAX_INPUTS: usize = 64;
const MAX_NAME: usize = 256;
/// The most entries in the list of what was left out.
const MAX_LEFT_OUT: usize = 24;
/// Free-text settings a recipe may hold besides the prompt; every other one is left out.
const TEXT_SETTINGS: [&str; 2] = ["checkpoint", "instructions"];

/// How an image was made, in a form another project can use.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    #[serde(rename = "nodecraft_recipe")]
    version: u32,
    /// The NodeCraft version that wrote it.
    app: String,
    jobs: Vec<Job>,
}

/// One model call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Job {
    /// The kind of card that makes the call.
    kind: String,
    provider: String,
    /// The catalog's id for the model.
    model: String,
    /// The version its catalog entry had, for results recorded since that is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    catalog_version: Option<String>,
    /// The provider's own name for the model, when the catalog has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_model: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    params: BTreeMap<String, Scalar>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    inputs: Vec<Input>,
}

/// One setting. Media and lists are never stored as settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum Scalar {
    Bool(bool),
    Unsigned(u64),
    Integer(i64),
    Number(f64),
    Text(String),
}

/// One input: its text, or which file it was, by content.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Input {
    role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    blake3: Option<Blake3>,
    #[serde(default, rename = "type", skip_serializing_if = "Option::is_none")]
    mime: Option<String>,
}

impl Recipe {
    /// How many model calls it describes: how many cards it would make, at most.
    pub fn calls(&self) -> usize {
        self.jobs.len()
    }
    /// The catalog ids of its models, for a one-line summary, without repeats.
    pub fn models(&self) -> Vec<&str> {
        let mut seen = BTreeSet::new();
        self.jobs.iter().map(|job| job.model.as_str()).filter(|id| seen.insert(*id)).collect()
    }
}

/// A recipe ready to store, as the preview shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Built {
    pub recipe: Recipe,
    /// Exactly the bytes that are stored.
    pub text: String,
    /// What was recorded with the result and isn't stored, in words.
    pub left_out: Vec<String>,
}

#[derive(Default)]
struct LeftOut(Vec<String>);
impl LeftOut {
    fn add(&mut self, what: impl Into<String>) {
        let what = what.into();
        if self.0.len() < MAX_LEFT_OUT && !self.0.contains(&what) {
            self.0.push(what);
        }
    }
}

/// The recipe of `generation`, or of the item `fan` of a batch result; why there is none
/// otherwise. `card` is the kind of the card that holds the result.
///
/// This is the whole list of what a recipe can hold: the app version; per model call the card
/// kind, provider id, catalog id and version of the model, the provider's public name for it, the
/// model's own settings that are numbers, switches, listed choices or colours, the two free-text
/// settings in [`TEXT_SETTINGS`], text inputs, and media inputs by content hash and type.
pub fn build(card: &str, generation: &Generation, fan: Option<usize>, catalog: Option<&GenerationCatalog>) -> Result<Built, String> {
    let jobs: Vec<&JobSettings> =
        generation.settings.iter().filter(|job| fan.is_none_or(|n| job.item.is_none_or(|item| usize::try_from(item) == Ok(n)))).collect();
    if jobs.is_empty() {
        return Err("no settings were recorded with this result".into());
    }
    // Its settings ask for the whole: a recipe would say that this is what they make.
    if jobs.iter().any(|job| job.cut_short) {
        return Err("the provider stopped before this result was finished".into());
    }
    let mut left_out = LeftOut::default();
    let mut kept = Vec::new();
    for job in jobs.iter().take(MAX_JOBS) {
        if job.inputs.iter().any(|input| input.role == comfy_workflow::WORKFLOW_ROLE) {
            left_out.add("the ComfyUI workflow the card runs");
            continue;
        }
        match entry(card, job, catalog, &mut left_out) {
            Some(job) => kept.push(job),
            None => left_out.add("a model that isn't in the catalog"),
        }
    }
    if jobs.len() > MAX_JOBS {
        left_out.add(format!("{} more model calls", jobs.len().saturating_sub(MAX_JOBS)));
    }
    if kept.is_empty() {
        return Err(format!("a recipe can't describe {}", left_out.0.first().map_or("this result", String::as_str)));
    }
    let recipe = Recipe { version: VERSION, app: crate::build_info::VERSION.into(), jobs: kept };
    let text = serde_json::to_string(&recipe).map_err(|_| "the recipe couldn't be written".to_owned())?;
    if text.len() > MAX_BYTES {
        return Err(format!("the recipe is larger than {} KiB", MAX_BYTES / 1024));
    }
    // Whatever is stored must read back; a name this format can't hold is found here.
    parse(&text).map_err(|error| error.message)?;
    Ok(Built { recipe, text, left_out: left_out.0 })
}

/// The kind and catalog model a recorded job names: by the catalog id recorded with it, or (for
/// a result recorded before that was kept) by the provider's name for the model.
pub(crate) fn catalog_model<'a>(card: &'a str, job: &JobSettings, catalog: &'a GenerationCatalog) -> Option<(&'static str, &'a GenerationModel)> {
    catalog.find(card, |model| model.provider == job.provider && job.catalog.as_ref().map_or(model.remote == job.model, |entry| entry.model == model.id))
}

fn entry(card: &str, job: &JobSettings, catalog: Option<&GenerationCatalog>, left_out: &mut LeftOut) -> Option<Job> {
    let (kind, model) = catalog_model(card, job, catalog?)?;
    if job.instance.is_some() {
        left_out.add("which account or server made it");
    }
    let mut params = BTreeMap::new();
    for (name, value) in &job.params {
        let spec = model.parameters.schema.params.iter().find(|spec| spec.name == *name);
        match spec.and_then(|spec| setting(spec, value, left_out)) {
            Some(value) if params.len() < MAX_PARAMS => {
                params.insert(name.clone(), value);
            }
            _ => left_out.add(format!("the setting \u{201c}{}\u{201d}", shown(spec.map_or(name, |spec| &spec.label)))),
        }
    }
    let mut inputs = Vec::new();
    for input in &job.inputs {
        let declared = model.modes.iter().flat_map(|mode| &mode.inputs).any(|role| role.role == input.role);
        let kept = match &input.value {
            Value::Text(text) if declared => {
                Some(Input { role: input.role.clone(), text: Some(clean(text, "the prompt", left_out)), blake3: None, mime: None })
            }
            Value::Media(asset) if declared => {
                Some(Input { role: input.role.clone(), text: None, blake3: Some(asset.hash), mime: Some(asset.mime.essence().to_owned()) })
            }
            _ => None,
        };
        match kept {
            Some(kept) if inputs.len() < MAX_INPUTS => inputs.push(kept),
            _ => left_out.add("an input"),
        }
    }
    Some(Job {
        kind: kind.into(),
        provider: model.provider.clone(),
        model: model.id.clone(),
        catalog_version: job.catalog.as_ref().map(|entry| entry.version.clone()),
        // The catalog's own name for it, never the recorded one: a custom name can hold an
        // account number.
        provider_model: (model.remote == job.model).then(|| model.remote.clone()),
        params,
        inputs,
    })
}

/// `text` without what looks like a web address, a file path, an email address or a key, and
/// whether anything was taken out.
pub(crate) fn scrubbed(text: &str) -> (String, bool) {
    scrub::text(text)
}

/// `text` without what must not travel, saying so when something went.
fn clean(text: &str, place: &str, left_out: &mut LeftOut) -> String {
    let (text, found) = scrub::text(text);
    if found {
        left_out.add(format!("web addresses, file paths, email addresses or keys in {place}"));
    }
    text
}

/// A setting's value as a recipe may hold it.
fn setting(spec: &ParamSpec, value: &Value, left_out: &mut LeftOut) -> Option<Scalar> {
    match (value, &spec.control) {
        (Value::Bool(on), _) => Some(Scalar::Bool(*on)),
        (Value::Unsigned(Unsigned(n)), _) => Some(Scalar::Unsigned(*n)),
        (Value::Integer(Integer(n)), _) => Some(Scalar::Integer(*n)),
        (Value::Number(n), _) => Some(Scalar::Number(n.get())),
        // Only a choice the catalog itself lists: one fetched from an account names that account's
        // voices, styles or identities.
        (Value::Text(text), ParamControl::Choice { options }) => options.iter().any(|option| option.value == *text).then(|| Scalar::Text(text.clone())),
        (Value::Text(text), ParamControl::Color) => {
            let hex = text.strip_prefix('#')?;
            (hex.len() <= 8 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then(|| Scalar::Text(text.clone()))
        }
        (Value::Text(text), ParamControl::Text { .. }) if TEXT_SETTINGS.contains(&spec.name.as_str()) => {
            Some(Scalar::Text(clean(text, &format!("the setting \u{201c}{}\u{201d}", shown(&spec.label)), left_out)))
        }
        _ => None,
    }
}

/// A name for a message: short, without control characters.
pub(crate) fn shown(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(80).collect()
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidInput, message.into())
}

/// A catalog, provider or setting name: short printable ASCII without spaces.
fn name(text: &str) -> bool {
    !text.is_empty() && text.len() <= MAX_NAME && text.bytes().all(|b| b.is_ascii_graphic())
}

/// Whether `text` claims to be a NodeCraft recipe, of any version.
pub fn is_recipe(text: &str) -> bool {
    #[derive(Deserialize)]
    struct Claim {
        #[allow(dead_code)]
        nodecraft_recipe: serde_json::Number,
    }
    text.len() <= MAX_BYTES && serde_json::from_str::<Claim>(text).is_ok()
}

/// Reads a recipe, refusing one that is too large, from a newer format or malformed.
pub fn parse(text: &str) -> Result<Recipe, Error> {
    #[derive(Deserialize)]
    struct Claim {
        nodecraft_recipe: u64,
    }
    if text.len() > MAX_BYTES {
        return Err(invalid(format!("the recipe is larger than {} KiB", MAX_BYTES / 1024)));
    }
    let malformed = || invalid("the recipe is damaged or isn't a NodeCraft recipe");
    let claim: Claim = serde_json::from_str(text).map_err(|_| malformed())?;
    if claim.nodecraft_recipe != u64::from(VERSION) {
        return Err(Error::new(ErrorKind::Unsupported, "the recipe was written by a newer NodeCraft; update to use it"));
    }
    let recipe: Recipe = serde_json::from_str(text).map_err(|_| malformed())?;
    let job = |job: &Job| {
        let hash = |text: &String| name(text) && text.len() <= nodecraft_graph::MAX_CATALOG_VERSION;
        [&job.kind, &job.provider, &job.model].into_iter().all(|text| name(text))
            && job.provider_model.as_ref().is_none_or(|text| name(text))
            && job.catalog_version.as_ref().is_none_or(hash)
            && job.params.len() <= MAX_PARAMS
            && job.params.keys().all(|text| name(text))
            && job.inputs.len() <= MAX_INPUTS
            && job.inputs.iter().all(input)
    };
    fn input(input: &Input) -> bool {
        let media = input.blake3.is_some() && input.mime.as_ref().is_some_and(|mime| mime.parse::<Mime>().is_ok());
        name(&input.role) && if input.text.is_some() { input.blake3.is_none() && input.mime.is_none() } else { media }
    }
    if recipe.jobs.is_empty() || recipe.jobs.len() > MAX_JOBS || !name(&recipe.app) || !recipe.jobs.iter().all(job) {
        return Err(malformed());
    }
    Ok(recipe)
}

/// What a file says about how it was made.
#[derive(Clone, Debug, PartialEq)]
pub enum Found {
    /// A NodeCraft recipe, checked, with the text it was read from.
    Recipe(Box<Recipe>, String),
    /// A ComfyUI workflow, as text for `comfy.workflow.import`.
    Workflow(String),
}

/// The recipe or ComfyUI workflow stored in a PNG. A NodeCraft recipe comes first; ComfyUI's own
/// record of what ran (`prompt`) comes before the editor's drawing of it (`workflow`). An error
/// says why a file that has one can't be used.
pub fn find(png: &mut (impl Read + Seek)) -> Result<Option<Found>, Error> {
    let texts = png_texts(png, &[KEYWORD, "prompt", "workflow"], MAX_DROP_TEXT_BYTES.saturating_mul(2)).map_err(|error| invalid(error.to_string()))?;
    let text = |keyword: &str| texts.iter().find(|text| text.keyword == keyword);
    let mut refused = None;
    if let Some(PngText { text, .. }) = text(KEYWORD) {
        let recipe = text.as_ref().map_err(|error| invalid(error.to_string())).and_then(|text| Ok((parse(text)?, text)));
        match recipe {
            Ok((recipe, text)) => return Ok(Some(Found::Recipe(Box::new(recipe), text.clone()))),
            Err(error) => refused = Some(error),
        }
    }
    for keyword in ["prompt", "workflow"] {
        match text(keyword).map(|text| text.text.as_ref().map(|text| json_numbers(text))) {
            Some(Ok(text)) if text.len() > MAX_DROP_TEXT_BYTES => {
                refused.get_or_insert_with(|| invalid("the ComfyUI workflow in the image is too large"));
            }
            Some(Ok(text)) if crate::comfy_workflow_cmds::is_workflow(&text) => return Ok(Some(Found::Workflow(text.into_owned()))),
            // Other programs use these words too: text that isn't a workflow is just not one.
            Some(Ok(_)) | None => {}
            Some(Err(error)) => {
                refused.get_or_insert_with(|| invalid(error.to_string()));
            }
        }
    }
    refused.map_or(Ok(None), Err)
}

/// What a stored image already says, whether or not it can be used. An export copies the stored
/// file, so all of it goes along.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Held {
    pub recipe: bool,
    pub workflow: bool,
    /// Text that is neither, is damaged or is too large to read: some programs put a prompt there.
    pub other: bool,
    /// The file isn't a PNG, so nothing was looked for: other formats can hold text too.
    pub unchecked: bool,
}

/// What a PNG holds under the names NodeCraft, ComfyUI and other image programs use.
pub(crate) fn held(png: &mut (impl Read + Seek)) -> Result<Held, Error> {
    if !is_png(png) {
        return Ok(Held { unchecked: true, ..Default::default() });
    }
    let texts =
        png_texts(png, &[KEYWORD, "prompt", "workflow", "parameters"], MAX_DROP_TEXT_BYTES.saturating_mul(2)).map_err(|error| invalid(error.to_string()))?;
    let mut held = Held::default();
    for PngText { keyword, text } in &texts {
        match text {
            _ if keyword == KEYWORD => held.recipe = true,
            Ok(text) if keyword != "parameters" && crate::comfy_workflow_cmds::is_workflow(&json_numbers(text)) => held.workflow = true,
            Ok(text) if text.trim().is_empty() => {}
            _ => held.other = true,
        }
    }
    Ok(held)
}

/// `text` with `null` for the bare `NaN` and `Infinity` ComfyUI writes where a node always runs
/// again. They aren't JSON, so one of them would hide the whole workflow. Quoted text is left alone.
fn json_numbers(text: &str) -> Cow<'_, str> {
    const WORDS: [&str; 3] = ["NaN", "-Infinity", "Infinity"];
    if !WORDS.iter().any(|word| text.contains(word)) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let (mut quoted, mut escaped, mut skip) = (false, false, 0usize);
    for (at, c) in text.char_indices() {
        if skip > 0 {
            skip = skip.saturating_sub(1);
            continue;
        }
        let word = (!quoted).then(|| WORDS.iter().find(|word| text.get(at..).is_some_and(|rest| rest.starts_with(**word)))).flatten();
        if let Some(word) = word {
            out.push_str("null");
            skip = word.len().saturating_sub(1);
            continue;
        }
        if c == '"' && !escaped {
            quoted = !quoted;
        }
        escaped = quoted && c == '\\' && !escaped;
        out.push(c);
    }
    Cow::Owned(out)
}

/// How a dropped file can be made again, for the offer a frontend shows (`Rebuild as cards`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// The file's name, for the offer's text.
    pub name: String,
    /// The card the file became; `None` for a recipe file, which becomes none itself.
    pub node: Option<nodecraft_types::NodeId>,
    /// Why what the file says can't be used, when it can't.
    pub what: Result<Rebuildable, String>,
}

/// What a rebuild starts from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rebuildable {
    /// A checked recipe's text, for `recipe.rebuild`, and the models it names.
    /// `sources` is the most cards it would add to take inputs from, besides their prompts.
    Recipe { text: String, models: Vec<String>, calls: usize, sources: usize },
    /// A ComfyUI workflow, for `comfy.workflow.import`.
    Workflow(String),
}

impl Offer {
    /// What a dropped PNG offers; `None` when it says nothing about how it was made.
    pub(crate) fn of_png(name: &str, node: nodecraft_types::NodeId, bytes: &[u8]) -> Option<Self> {
        let what = match find(&mut std::io::Cursor::new(bytes)) {
            Ok(None) => return None,
            Ok(Some(Found::Recipe(recipe, text))) => Ok(Rebuildable::of(&recipe, text)),
            Ok(Some(Found::Workflow(text))) => Ok(Rebuildable::Workflow(text)),
            Err(error) => Err(error.message),
        };
        Some(Self { name: name.into(), node: Some(node), what })
    }
    /// What a dropped recipe file offers; `None` when the text isn't one.
    pub(crate) fn of_text(name: &str, text: &str) -> Option<Self> {
        let what = is_recipe(text).then(|| parse(text))?;
        Some(Self { name: name.into(), node: None, what: what.map(|recipe| Rebuildable::of(&recipe, text.into())).map_err(|error| error.message) })
    }
}
impl Rebuildable {
    fn of(recipe: &Recipe, text: String) -> Self {
        let wired = |input: &&Input| input.role != nodecraft_nodes::generation::PROMPT || input.text.is_none();
        // One that several calls use gets one card. Inserted one by one: collecting them compiles a sort.
        let mut sources = BTreeSet::new();
        for input in recipe.jobs.iter().flat_map(|job| &job.inputs).filter(wired) {
            sources.insert((&input.text, &input.blake3));
        }
        Self::Recipe { text, models: recipe.models().into_iter().map(shown).collect(), calls: recipe.calls(), sources: sources.len() }
    }
}

#[cfg(test)]
pub(crate) mod tests;

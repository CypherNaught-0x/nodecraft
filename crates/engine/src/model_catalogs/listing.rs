//! Turning a LiteLLM proxy's model list into catalog models. The list is untrusted: every field is
//! bounded and checked, and an entry that doesn't make a valid model is skipped on its own.
use super::price;
use nodecraft_catalog::ModelDescriptor;
use nodecraft_providers::litellm_images;
use nodecraft_types::{Error, ErrorKind};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Most entries read from one list, whatever it holds.
const MAX_ENTRIES: usize = 2048;
/// Longest model name a proxy may give.
const MAX_NAME: usize = 120;
const MAX_LABEL: usize = 120;
const MAX_DESCRIPTION: usize = 400;
/// The editorial tier listed models get: below the curated catalog's, so that automatic selection
/// keeps preferring models NodeCraft has checked.
const LISTED_TIER: u8 = 2;
/// Most images a listed chat model is sent with one prompt (the chat client's own cap).
const MAX_CHAT_IMAGES: u64 = 16;
/// The longest reply asked for by default, and the chat client's own ceiling.
const DEFAULT_REPLY_TOKENS: u64 = 8192;
const MAX_REPLY_TOKENS: u64 = 128_000;

/// What NodeCraft can do with a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Text,
    Image,
    /// Embeddings, speech, ranking and so on: no card runs these through LiteLLM.
    Other,
}

/// What the proxy says about one model, from `/model/info` or `/model_group/info`.
#[derive(Clone, Debug, Default)]
struct Detail {
    mode: Option<String>,
    endpoints: Vec<String>,
    /// USD per token, as written.
    input: Option<Value>,
    output: Option<Value>,
    reply_tokens: Option<u64>,
    vision: bool,
}

impl Detail {
    fn read(info: &Value) -> Self {
        let text = |value: &Value| value.as_str().filter(|text| !text.is_empty() && text.len() <= 64).map(str::to_owned);
        // Numbers come as floats too (`4096.0`).
        let whole = |value: &Value| value.as_u64().or_else(|| value.as_f64().filter(|n| (1.0..1e12).contains(n)).map(|n| n as u64));
        Self {
            mode: info.get("mode").and_then(text),
            endpoints: info.get("supported_endpoints").and_then(Value::as_array).into_iter().flatten().take(32).filter_map(text).collect(),
            input: info.get("input_cost_per_token").filter(|value| !value.is_null()).cloned(),
            output: info.get("output_cost_per_token").filter(|value| !value.is_null()).cloned(),
            reply_tokens: info.get("max_output_tokens").and_then(whole),
            // Only `true` says anything: LiteLLM writes `false` for what it doesn't know as well.
            vision: info.get("supports_vision").and_then(Value::as_bool) == Some(true),
        }
    }
    /// Fills what this doesn't say from `other`.
    fn or(self, other: &Self) -> Self {
        Self {
            mode: self.mode.or_else(|| other.mode.clone()),
            endpoints: if self.endpoints.is_empty() { other.endpoints.clone() } else { self.endpoints },
            input: self.input.or_else(|| other.input.clone()),
            output: self.output.or_else(|| other.output.clone()),
            reply_tokens: self.reply_tokens.or(other.reply_tokens),
            vision: self.vision || other.vision,
        }
    }
    /// Whether it says that this is a chat model rather than nothing: `/model_group/info` answers
    /// `chat` for a model LiteLLM doesn't know, which then has no price per token either.
    fn says_chat(&self) -> bool {
        self.input.is_some() || self.output.is_some() || self.reply_tokens.is_some()
    }
}

/// The proxy's details by model name.
#[derive(Clone, Debug, Default)]
pub(super) struct Details(BTreeMap<String, Detail>);

impl Details {
    /// Adds an answer's entries, each named by `name` with its details under `under` or in itself.
    /// Several deployments of one model fill in what the first doesn't say.
    pub(super) fn add(&mut self, body: &[u8], name: &str, under: Option<&str>) -> Result<(), Error> {
        for entry in entries(body)? {
            let Some(model) = entry.get(name).and_then(Value::as_str).filter(|model| model.len() <= MAX_NAME) else { continue };
            let info = match under {
                Some(under) => entry.get(under),
                None => Some(&entry),
            };
            let Some(info) = info else { continue };
            let detail = Detail::read(info);
            let known = self.0.remove(model).unwrap_or_default();
            self.0.insert(model.to_owned(), known.or(&detail));
        }
        Ok(())
    }
    /// Whether every one of `names` has a kind given.
    pub(super) fn cover(&self, names: &[String]) -> bool {
        names.iter().all(|name| self.0.get(name).is_some_and(|detail| detail.mode.is_some()))
    }
}

/// The `data` array of a reply.
fn entries(body: &[u8]) -> Result<Vec<Value>, Error> {
    let unreadable = || Error::new(ErrorKind::InvalidInput, "it answered with something that isn't a model list");
    let Ok(Value::Object(mut object)) = serde_json::from_slice::<Value>(body) else { return Err(unreadable()) };
    let Some(Value::Array(mut list)) = object.remove("data") else { return Err(unreadable()) };
    list.truncate(MAX_ENTRIES);
    Ok(list)
}

/// The names in a `/v1/models` answer, once each. Wildcards (`openai/*`) name no model.
pub(super) fn names(body: &[u8]) -> Result<Vec<String>, Error> {
    let mut seen = BTreeSet::new();
    let usable = |name: &str| !name.is_empty() && name.len() <= MAX_NAME && !name.contains('*') && !name.chars().any(char::is_control);
    Ok(entries(body)?
        .iter()
        .filter_map(|entry| entry.get("id").and_then(Value::as_str))
        .filter(|name| usable(name) && seen.insert((*name).to_owned()))
        .map(str::to_owned)
        .collect())
}

/// What a model is, by its name alone.
fn kind_by_name(name: &str) -> Kind {
    let name = name.to_ascii_lowercase();
    let has = |parts: &[&str]| parts.iter().any(|part| name.contains(part));
    let words: Vec<&str> = name.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let word = |list: &[&str]| words.iter().any(|word| list.contains(word));
    if has(&["embed", "rerank", "whisper", "transcri", "moderation", "text-to-speech"])
        || word(&["tts", "stt", "speech", "ocr", "video", "veo", "sora", "realtime"])
    {
        return Kind::Other;
    }
    let families = ["dall-e", "dalle", "stable-diffusion", "stable-image", "nano-banana", "seedream", "ideogram", "recraft", "midjourney", "hidream", "imagen"];
    if word(&["image", "images", "flux", "sdxl", "sd3"]) || has(&families) {
        return Kind::Image;
    }
    Kind::Text
}

/// What a model is, and whether that had to be told from its name.
fn kind(name: &str, detail: Option<&Detail>) -> (Kind, bool) {
    let guess = kind_by_name(name);
    let Some(detail) = detail else { return (guess, true) };
    match detail.mode.as_deref() {
        Some("image_generation") => (Kind::Image, false),
        Some("chat") if guess == Kind::Image && !detail.says_chat() => (guess, true),
        Some("chat" | "completion" | "responses") => (Kind::Text, false),
        Some(_) => (Kind::Other, false),
        None => {
            let takes = |path: &str| detail.endpoints.iter().any(|endpoint| endpoint.ends_with(path));
            if takes("/chat/completions") {
                (Kind::Text, false)
            } else if takes("/images/generations") {
                (Kind::Image, false)
            } else if detail.endpoints.is_empty() {
                (guess, true)
            } else {
                (Kind::Other, false)
            }
        }
    }
}

/// The models of a list that NodeCraft can offer, and what it made of the rest.
#[derive(Clone, Debug, Default)]
pub struct Models {
    pub models: Vec<ModelDescriptor>,
    pub text: usize,
    pub image: usize,
    /// Kinds no card runs through LiteLLM, and entries that make no valid model.
    pub skipped: usize,
    /// Of those offered, how many had their kind told from their name.
    pub guessed: usize,
    /// The ids of those.
    pub(super) unsure: BTreeSet<String>,
    /// Models beyond the most that are ever offered; they aren't kept.
    pub(super) over: usize,
}

pub(super) fn models(names: &[String], details: &Details) -> Models {
    let mut found = Models::default();
    for name in names {
        let detail = details.0.get(name);
        let (kind, guessed) = kind(name, detail);
        let model = match kind {
            Kind::Text => chat(name, detail.unwrap_or(&Detail::default()), guessed),
            Kind::Image => image(name, guessed),
            Kind::Other => None,
        };
        let Some(model) = model else {
            found.skipped += 1;
            continue;
        };
        let count = if kind == Kind::Image { &mut found.image } else { &mut found.text };
        *count += 1;
        found.guessed += usize::from(guessed);
        if *count > super::MAX_LISTED {
            found.over += 1;
            continue;
        }
        if guessed {
            found.unsure.insert(model.id.clone());
        }
        found.models.push(model);
    }
    found
}

/// The catalog id for a proxy's model: `litellm.` and its name in the catalog's alphabet (`:`
/// becomes `.`, anything else outside it `-`). `None` when that makes no valid id.
fn catalog_id(name: &str) -> Option<String> {
    let mapped: String = name
        .chars()
        .map(|c| match c.to_ascii_lowercase() {
            c @ ('a'..='z' | '0'..='9' | '.' | '-' | '_' | '/') => c,
            ':' => '.',
            _ => '-',
        })
        .collect();
    let id = format!("litellm.{mapped}");
    nodecraft_catalog::model::is_id(&id).then_some(id)
}

/// `text` in one line of at most `max` characters, without those that could make it read as another.
fn shown(text: &str, max: usize) -> Option<String> {
    let flat: String = text.chars().filter(|c| !crate::comfy_models::invisible(*c)).map(|c| if c.is_control() { ' ' } else { c }).collect();
    let line = flat.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = if line.chars().count() > max { line.chars().take(max.saturating_sub(1)).chain(['…']).collect() } else { line };
    (!cut.is_empty()).then_some(cut)
}

fn description(cost: &str, guessed: bool) -> Option<String> {
    let unsure = if guessed { " The server didn't say what this model makes, so NodeCraft went by its name." } else { "" };
    shown(&format!("Served by your LiteLLM server. {cost}{unsure}"), MAX_DESCRIPTION)
}

fn descriptor(value: Value) -> Option<ModelDescriptor> {
    let model: ModelDescriptor = serde_json::from_value(value).ok()?;
    model.validate().ok()?;
    Some(model)
}

const UNPRICED: &str = "Its price is known only once a run reports it.";

fn prompt() -> Value {
    json!({"role": "prompt", "modality": "text", "min": 1, "max": 1, "inline": true})
}

/// A chat model on a text card. What the server says a token costs is told, but prices no quote: it is
/// the server's own bookkeeping (docs/decisions/2026-11-03-custom-endpoint-cost.md).
fn chat(name: &str, detail: &Detail, guessed: bool) -> Option<ModelDescriptor> {
    let max = detail.reply_tokens.filter(|n| *n > 0).map_or(MAX_REPLY_TOKENS, |n| n.min(MAX_REPLY_TOKENS));
    let price = |value: &Option<Value>| value.as_ref().and_then(price::per_thousand_tokens);
    let rates = price(&detail.input).zip(price(&detail.output)).filter(|(input, output)| input.0.micros > 0 || output.0.micros > 0);
    let mut modes = vec![json!({"id": "text-to-text", "output": "text", "inputs": [prompt()]})];
    if detail.vision {
        let image = json!({"role": "image", "modality": "image", "min": 1, "max": MAX_CHAT_IMAGES});
        modes.push(json!({"id": "image-to-text", "output": "text", "inputs": [prompt(), image]}));
    }
    let cost = match rates {
        Some((input, output)) => format!(
            "It lists {} per million input tokens and {} per million output tokens. {UNPRICED}",
            price::per_million_label(input),
            price::per_million_label(output)
        ),
        None => UNPRICED.to_owned(),
    };
    descriptor(json!({
        "id": catalog_id(name)?, "provider": "litellm", "provider_model": name,
        "label": shown(name, MAX_LABEL)?, "description": description(&cost, guessed)?,
        "latency_s": 20, "quality": LISTED_TIER, "modes": modes,
        "pricing": {"type": "by_usage", "currency": "USD"},
        "params": {"params": [{
            "name": "max_tokens", "label": "Max output tokens",
            "description": "Upper limit on the reply, reasoning tokens included. The reply stops when it is reached.",
            "control": {"type": "unsigned", "min": "1", "max": max.to_string()},
            "default": {"type": "unsigned", "value": DEFAULT_REPLY_TOKENS.min(max).to_string()}
        }]},
    }))
}

/// An image model on an image card, made from a prompt. What an image costs depends on the model
/// behind the proxy, so the price is what the run reports.
fn image(name: &str, guessed: bool) -> Option<ModelDescriptor> {
    let choice = |name: &str, label: &str, description: &str, values: &[&str]| {
        let options: Vec<Value> =
            values.iter().map(|value| json!({"value": value, "label": if *value == "auto" { "Model's default" } else { value }})).collect();
        json!({"name": name, "label": label, "description": description, "control": {"type": "choice", "options": options}, "default": {"type": "text", "value": "auto"}})
    };
    descriptor(json!({
        "id": catalog_id(name)?, "provider": litellm_images::ID, "provider_model": name,
        "label": shown(name, MAX_LABEL)?, "description": description(UNPRICED, guessed)?,
        "latency_s": 30, "quality": LISTED_TIER, "pricing": {"type": "by_usage", "currency": "USD"},
        "modes": [{"id": "text-to-image", "output": "image", "inputs": [prompt()]}],
        "params": {"params": [
            choice("size", "Size", "Not every model takes every size.", &litellm_images::SIZES),
            choice("quality", "Quality", "Not every model has this setting.", &litellm_images::QUALITIES),
            {"name": "n", "label": "Images", "description": "Some models make only one at a time.",
                "control": {"type": "unsigned", "min": "1", "max": litellm_images::MAX_IMAGES.to_string()}, "default": {"type": "unsigned", "value": "1"}},
        ]},
    }))
}

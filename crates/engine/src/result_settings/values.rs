//! The settings recorded with one call, with the names and choices the model gives them now.
use super::*;
use nodecraft_nodes::comfy_workflow;
use nodecraft_types::{Integer, Number, Unsigned};
use serde_json::Value as Json;

/// Who chose a seed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
#[serde(rename_all = "snake_case")]
pub enum Chosen {
    /// The run drew it, because the card asked for a new one.
    Run,
    /// It was set on the card.
    Card,
    /// The result was recorded before that was kept.
    Unknown,
}

/// One recorded setting, as it is shown.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct Setting {
    pub name: String,
    pub label: String,
    /// In words: the label of a choice, On or Off, a number, or text without keys, addresses or paths.
    pub value: String,
    /// Whether the model or the workflow still has this setting.
    pub known: bool,
    /// Set for a seed only.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(test, serde(default))]
    pub seed: Option<Chosen>,
    /// The text is longer than what is given here.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(test, serde(default))]
    pub cut: bool,
}

/// One recorded setting with what putting it back needs.
pub(super) struct Kept {
    pub name: String,
    pub value: Value,
    /// The setting as the model or the workflow has it now; `None` when it is gone.
    pub spec: Option<ParamSpec>,
    /// The setting takes another type of value now, so this one can't go back.
    pub other: bool,
    pub seed: Option<Chosen>,
    /// The ComfyUI setting that says how the seed changes from run to run.
    pub mode: Option<String>,
}

impl Kept {
    pub fn label(&self) -> String {
        match &self.spec {
            Some(spec) => crate::recipe::shown(&spec.label),
            None => words(&self.name),
        }
    }
}

fn named_seed(name: &str) -> bool {
    name == "seed" || name.ends_with("_seed")
}

/// Whether a setting is a seed. Most models have a plain number of that name, which a person may fill in.
pub(super) fn is_seed(spec: &ParamSpec) -> bool {
    match spec.control {
        ParamControl::Seed { .. } => true,
        ParamControl::Unsigned { .. } | ParamControl::Integer { .. } => named_seed(&spec.name),
        _ => false,
    }
}

/// The seed a model has in every mode and wasn't sent: its provider chose one.
pub(super) fn unsaid_seed<'a>(job: &JobSettings, model: &'a GenerationModel) -> Option<&'a ParamSpec> {
    let mut specs = model.parameters.schema.params.iter();
    specs.find(|spec| is_seed(spec) && !job.params.contains_key(&spec.name) && model.modes.iter().all(|mode| mode.sends(&spec.name)))
}

/// Every setting recorded with `job`, in the order its model or workflow has them; what they no
/// longer have comes last.
pub(super) fn kept(node: &Node, job: &JobSettings, model: Option<&GenerationModel>) -> Vec<Kept> {
    if is_workflow(job) {
        return workflow(node, job);
    }
    let specs = model.map(|model| model.parameters.schema.params.as_slice()).unwrap_or_default();
    let of = |name: &String, value: &Value, spec: Option<&ParamSpec>| {
        // A model that is gone can't say which of its settings was the seed; its name does.
        let seed = spec.map_or(named_seed(name), is_seed);
        let drawable = spec.is_none_or(|spec| matches!(spec.control, ParamControl::Seed { .. }));
        let chosen = match &job.drawn {
            // A run draws no number for a plain one: left empty, it isn't sent and the provider chooses.
            _ if !drawable => Chosen::Card,
            None => Chosen::Unknown,
            Some(drawn) if drawn.contains(name) => Chosen::Run,
            Some(_) => Chosen::Card,
        };
        Kept { name: name.clone(), value: value.clone(), spec: spec.cloned(), other: false, seed: seed.then_some(chosen), mode: None }
    };
    let mut kept = Vec::new();
    for spec in specs {
        kept.extend(job.params.get(&spec.name).map(|value| of(&spec.name, value, Some(spec))));
    }
    for (name, value) in &job.params {
        if !specs.iter().any(|spec| spec.name == *name) {
            kept.push(of(name, value, None));
        }
    }
    kept
}

/// The values a workflow card sent, by the settings it has now. They are recorded by the workflow's
/// own `<node>.<input>`, so a setting that was renamed since is still found.
fn workflow(node: &Node, job: &JobSettings) -> Vec<Kept> {
    let mut sent = sent(job);
    let mapping = comfy_workflow::mapping(node).ok();
    let mut kept = Vec::new();
    for param in mapping.iter().flat_map(|mapping| &mapping.params) {
        let Some(json) = sent.remove(&format!("{}.{}", param.node, param.input)) else { continue };
        let Some(value) = typed(&param.spec.control, &json) else {
            kept.push(Kept { name: param.spec.name.clone(), value: untyped(&json), spec: Some(param.spec.clone()), other: true, seed: None, mode: None });
            continue;
        };
        let seed = param.seed.is_some() || matches!(param.spec.control, ParamControl::Seed { .. });
        // The mode is recorded only for a number the run chose itself, also in older results.
        let chosen = match &param.seed {
            Some(mode) if job.params.contains_key(&mode.name) => Chosen::Run,
            _ => Chosen::Card,
        };
        let mode = param.seed.as_ref().map(|seed| seed.name.clone());
        kept.push(Kept { name: param.spec.name.clone(), value, spec: Some(param.spec.clone()), other: false, seed: seed.then_some(chosen), mode });
    }
    // The values of every setting are recorded, so what is left belongs to no setting now.
    kept.extend(sent.into_iter().map(|(name, json)| Kept { name, value: untyped(&json), spec: None, other: false, seed: None, mode: None }));
    kept
}

pub(super) fn sent(job: &JobSettings) -> serde_json::Map<String, Json> {
    let values = job.inputs.iter().find(|input| input.role == comfy_workflow::VALUES_ROLE);
    let Some(Value::Text(text)) = values.map(|input| &input.value) else { return Default::default() };
    serde_json::from_str(text).unwrap_or_default()
}

/// The texts among a workflow card's values.
pub(super) fn texts(values: &str) -> Vec<String> {
    let values: serde_json::Map<String, Json> = serde_json::from_str(values).unwrap_or_default();
    values.into_iter().filter_map(|(_, value)| if let Json::String(text) = value { Some(text) } else { None }).collect()
}

/// A value a workflow was sent as its setting holds it; `None` when it is of another type.
fn typed(control: &ParamControl, json: &Json) -> Option<Value> {
    let value = match control {
        ParamControl::Toggle => Value::Bool(json.as_bool()?),
        ParamControl::Slider { .. } => Value::Number(Number::new(json.as_f64()?).ok()?),
        ParamControl::Integer { .. } => Value::Integer(Integer(json.as_i64()?)),
        ParamControl::Unsigned { .. } | ParamControl::Seed { .. } => Value::Unsigned(Unsigned(json.as_u64()?)),
        ParamControl::Text { .. } | ParamControl::Choice { .. } | ParamControl::Color | ParamControl::Model => Value::Text(json.as_str()?.to_owned()),
        ParamControl::Asset { .. } => return None,
    };
    Some(value)
}

fn untyped(json: &Json) -> Value {
    match json {
        Json::Bool(on) => Value::Bool(*on),
        Json::String(text) => Value::Text(text.clone()),
        Json::Number(number) => match (number.as_u64(), number.as_i64()) {
            (Some(number), _) => Value::Unsigned(Unsigned(number)),
            (_, Some(number)) => Value::Integer(Integer(number)),
            _ => Value::Text(number.to_string()),
        },
        other => Value::Text(other.to_string()),
    }
}

/// `value` in words, and whether something was taken out of it.
pub(super) fn said(spec: Option<&ParamSpec>, value: &Value) -> (String, bool) {
    let listed = |text: &String| match spec.map(|spec| &spec.control) {
        Some(ParamControl::Choice { options }) => options.iter().find(|option| option.value == *text).map(|option| option.label.clone()),
        _ => None,
    };
    let plain = |text: String| (text, false);
    match value {
        Value::Bool(on) => plain(if *on { "On" } else { "Off" }.into()),
        Value::Integer(Integer(n)) => plain(n.to_string()),
        Value::Unsigned(Unsigned(n)) => plain(n.to_string()),
        Value::Number(n) => plain(n.get().to_string()),
        Value::Text(text) if text.is_empty() => plain("Empty".into()),
        Value::Text(text) => listed(text).map_or_else(|| crate::recipe::scrubbed(text), plain),
        Value::Media(_) => plain("A file".into()),
        Value::List(items) => plain(match items.len() {
            1 => "1 value".into(),
            n => format!("{n} values"),
        }),
    }
}

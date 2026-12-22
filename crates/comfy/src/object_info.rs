//! `/object_info`: the node classes a server has, with their inputs and outputs in order.
//!
//! Input order matters: the UI workflow format stores widget values by position, so converting it
//! needs the order the server declares (`input_order` when present, otherwise the JSON order).

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use crate::ComfyError;
use crate::ordered::OValue;

/// Cap on an `/object_info` reply. Large installs with many custom nodes send tens of MB.
pub const MAX_OBJECT_INFO_BYTES: usize = 128 * 1024 * 1024;

/// A kind of media file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Media {
    Image,
    Video,
    Audio,
    Mesh,
}

/// What kind of value an input takes.
#[derive(Debug, Clone, PartialEq)]
pub enum InputKind {
    /// Whole numbers; `i128` because seeds range over all of `u64`.
    Int {
        default: Option<i128>,
        min: Option<i128>,
        max: Option<i128>,
        step: Option<i128>,
    },
    Float {
        default: Option<f64>,
        min: Option<f64>,
        max: Option<f64>,
        step: Option<f64>,
    },
    String {
        default: Option<String>,
        multiline: bool,
    },
    Boolean {
        default: Option<bool>,
    },
    /// One of a list of strings: samplers, schedulers, model files, input files. `upload` is set
    /// for loaders whose file is uploaded first (`LoadImage`, `LoadVideo`, `LoadAudio`).
    Combo {
        options: Vec<String>,
        default: Option<String>,
        upload: Option<Media>,
    },
    /// Connection-only input of a ComfyUI type such as `MODEL`, `LATENT` or `IMAGE`, or a comma
    /// list of the types it takes (`IMAGE,MASK`); `*` takes anything.
    Link(String),
    /// A choice that brings inputs of its own, set as `<name>.<sub>` (`COMFY_DYNAMICCOMBO_V3`):
    /// Resize Image/Mask's `resize_type`, with `resize_type.width` for one choice and
    /// `resize_type.multiplier` for another.
    DynamicCombo {
        options: Vec<DynamicOption>,
    },
    /// As many inputs of one kind as are wired, set as `<name>.<item>` (`COMFY_AUTOGROW_V3`):
    /// Batch Images' `images.image0`, `images.image1`, ….
    Autogrow(Autogrow),
    /// Repeated rows of inputs, set as `<name>.<row>.<sub>` (`COMFY_DYNAMICGROUP_V3`).
    DynamicGroup {
        row: Vec<InputSpec>,
        min: usize,
        max: Option<usize>,
    },
    /// A type only the server and its own editor understand (a colour, a crop box, a dynamic input
    /// newer than this client): any value is left for the server to check. `widget` when the editor
    /// stores a value for it.
    Custom {
        ty: String,
        widget: bool,
    },
}

/// One choice of an [`InputKind::DynamicCombo`] and the inputs it brings.
#[derive(Debug, Clone, PartialEq)]
pub struct DynamicOption {
    pub key: String,
    pub inputs: Vec<InputSpec>,
}

/// The inputs of an [`InputKind::Autogrow`].
#[derive(Debug, Clone, PartialEq)]
pub struct Autogrow {
    /// What each input takes; its own `name` isn't used.
    pub item: Box<InputSpec>,
    /// The inputs' names, when the server lists them; otherwise `<prefix><number from 0>`.
    pub names: Vec<String>,
    pub prefix: String,
    /// How many are needed.
    pub min: usize,
}

impl Autogrow {
    /// The name of input `index`, if there can be one.
    pub(crate) fn name(&self, index: usize) -> Option<String> {
        if self.names.is_empty() { Some(format!("{}{index}", self.prefix)) } else { self.names.get(index).cloned() }
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        if self.names.is_empty() {
            name.strip_prefix(self.prefix.as_str()).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        } else {
            self.names.iter().any(|n| n == name)
        }
    }
}

/// One input of a node class.
#[derive(Debug, Clone, PartialEq)]
pub struct InputSpec {
    pub name: String,
    pub required: bool,
    pub kind: InputKind,
    /// The UI adds a "control after generate" widget after this input (seeds), whose value is
    /// stored in UI workflows but not sent to the server.
    pub control_after_generate: bool,
    pub tooltip: Option<String>,
}

impl InputSpec {
    /// True for inputs edited as a widget (stored in `widgets_values` in UI workflows).
    pub fn is_widget(&self) -> bool {
        match &self.kind {
            InputKind::Link(_) | InputKind::Autogrow(_) | InputKind::DynamicGroup { .. } => false,
            InputKind::Custom { widget, .. } => *widget,
            _ => true,
        }
    }

    /// Checks `value` fits this input; returns a reason when it doesn't.
    pub fn check(&self, value: &Value) -> Result<(), String> {
        crate::json_bounds::Budget::default().value(value, 0).map_err(|error| error.to_string())?;
        let kind = crate::json_bounds::kind(value);
        match &self.kind {
            InputKind::Int { min, max, .. } => {
                let n = whole_number(value).ok_or_else(|| format!("expected a whole number, got {kind}"))?;
                in_range(n, *min, *max)
            }
            InputKind::Float { min, max, .. } => {
                let n = value.as_f64().filter(|n| n.is_finite()).ok_or_else(|| format!("expected a number, got {kind}"))?;
                in_range(n, *min, *max)
            }
            InputKind::String { .. } => value.is_string().then_some(()).ok_or_else(|| format!("expected text, got {kind}")),
            InputKind::Boolean { .. } => value.is_boolean().then_some(()).ok_or_else(|| format!("expected true or false, got {kind}")),
            InputKind::Combo { options, upload, .. } => {
                let text = match value {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    _ => return Err(format!("expected one of the options, got {kind}")),
                };
                // Uploaded files are named by the upload reply, so they need not be listed yet; an
                // empty list means the options are fetched elsewhere (remote combos).
                if upload.is_some() || options.is_empty() || options.contains(&text) {
                    Ok(())
                } else {
                    Err("the selected option is not available on this server".into())
                }
            }
            InputKind::DynamicCombo { options } => match value.as_str() {
                Some(key) if options.iter().any(|o| o.key == key) => Ok(()),
                Some(_) => Err("the selected option is not available on this server".into()),
                None => Err(format!("expected one of the options, got {kind}")),
            },
            // The editor sends a primitive wired into such an input as its value.
            InputKind::Link(want) if takes_literal(want, value) => Ok(()),
            InputKind::Link(_) => Err("this input takes a connection, not a value".into()),
            InputKind::Autogrow(_) | InputKind::DynamicGroup { .. } => Err("this input takes numbered inputs of its own, not a value".into()),
            InputKind::Custom { .. } => Ok(()),
        }
    }

    /// The value the editor starts this input with, for the kinds edited as a plain widget.
    pub fn default_value(&self) -> Option<Value> {
        match &self.kind {
            InputKind::Int { default, .. } => default.and_then(|d| i64::try_from(d).ok().map(Value::from).or_else(|| u64::try_from(d).ok().map(Value::from))),
            InputKind::Float { default, .. } => default.and_then(|d| serde_json::Number::from_f64(d).map(Value::Number)),
            InputKind::String { default, .. } => default.clone().map(Value::String),
            InputKind::Boolean { default } => default.map(Value::Bool),
            InputKind::Combo { default, .. } => default.clone().map(Value::String),
            InputKind::DynamicCombo { options } => options.first().map(|o| Value::String(o.key.clone())),
            InputKind::Link(_) | InputKind::Autogrow(_) | InputKind::DynamicGroup { .. } | InputKind::Custom { .. } => None,
        }
    }
}

/// Whether a connection of type `want` can hold `value` instead: a primitive of one of its types,
/// or anything for `*`.
fn takes_literal(want: &str, value: &Value) -> bool {
    want.split(',').any(|ty| match ty.trim() {
        "*" => true,
        "INT" => whole_number(value).is_some(),
        "FLOAT" => value.is_number(),
        "STRING" => value.is_string(),
        "BOOLEAN" => value.is_boolean(),
        _ => false,
    })
}

/// A whole number from JSON: any integer up to `u64::MAX`, or a float without a fraction (API
/// JSON written from Python often has `1024.0`).
pub(crate) fn whole_number(v: &Value) -> Option<i128> {
    if let Some(n) = v.as_i64() {
        return Some(i128::from(n));
    }
    if let Some(n) = v.as_u64() {
        return Some(i128::from(n));
    }
    let f = v.as_f64()?;
    (f.is_finite() && f.fract() == 0.0 && f.abs() < 1.8e19).then_some(f as i128)
}

fn in_range<T: PartialOrd + std::fmt::Display + Copy>(n: T, min: Option<T>, max: Option<T>) -> Result<(), String> {
    if let Some(min) = min
        && n < min
    {
        return Err(format!("{n} is below the minimum {min}"));
    }
    if let Some(max) = max
        && n > max
    {
        return Err(format!("{n} is above the maximum {max}"));
    }
    Ok(())
}

/// One output of a node class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputSpec {
    pub name: String,
    /// ComfyUI type such as `IMAGE` or `LATENT`; the types it can be when it follows an input
    /// (`IMAGE,MASK`), `*` when it can be any.
    pub kind: String,
    pub is_list: bool,
}

/// A node class from `/object_info`.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeInfo {
    pub class_type: String,
    pub display_name: String,
    pub category: String,
    pub inputs: Vec<InputSpec>,
    pub outputs: Vec<OutputSpec>,
    /// Output nodes (savers, previews) are what a prompt executes towards.
    pub output_node: bool,
    /// A paid Comfy API node: running it costs credits.
    pub api_node: bool,
}

impl NodeInfo {
    /// The input the class declares as `name`. Inputs a dynamic input adds depend on the node's
    /// values: see [`NodeInfo::lookup`].
    pub fn input(&self, name: &str) -> Option<&InputSpec> {
        self.inputs.iter().find(|i| i.name == name)
    }
}

/// Every node class a server has, by class name.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodeCatalog {
    nodes: BTreeMap<String, NodeInfo>,
}

impl NodeCatalog {
    /// Parses an `/object_info` reply. Classes whose description can't be read are skipped (a
    /// broken custom node must not hide the rest); their names are returned as the second value.
    pub fn parse(bytes: &[u8]) -> Result<(Self, Vec<String>), ComfyError> {
        let root: OValue = crate::error::parse_json("/object_info", bytes, MAX_OBJECT_INFO_BYTES)?;
        let OValue::Object(entries) = root else {
            return Err(ComfyError::Malformed { what: "/object_info", message: "not a JSON object".into() });
        };
        let mut nodes = BTreeMap::new();
        let mut skipped = Vec::new();
        for (class, raw) in entries {
            match parse_node(&class, &raw) {
                Some(info) => {
                    nodes.insert(class, info);
                }
                None => skipped.push(class),
            }
        }
        Ok((Self { nodes }, skipped))
    }

    /// Adds (or replaces) node classes, e.g. from a second `/object_info` call.
    pub fn extend(&mut self, other: NodeCatalog) {
        self.nodes.extend(other.nodes);
    }

    pub fn get(&self, class_type: &str) -> Option<&NodeInfo> {
        self.nodes.get(class_type)
    }

    pub fn contains(&self, class_type: &str) -> bool {
        self.nodes.contains_key(class_type)
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &NodeInfo> {
        self.nodes.values()
    }

    /// Whether some node has an output that fits an input of type `ty`.
    pub(crate) fn produces(&self, ty: &str) -> bool {
        let wanted: Vec<&str> = ty.split(',').map(str::trim).collect();
        wanted.contains(&"*") || self.nodes.values().flat_map(|n| &n.outputs).any(|o| o.kind.split(',').any(|k| wanted.contains(&k.trim())))
    }

    /// The choices of a combo input, e.g. `("CheckpointLoaderSimple", "ckpt_name")` lists the
    /// checkpoints installed on the server.
    pub fn options(&self, class_type: &str, input: &str) -> Option<&[String]> {
        match &self.get(class_type)?.input(input)?.kind {
            InputKind::Combo { options, .. } => Some(options),
            _ => None,
        }
    }
}

fn parse_node(class: &str, ordered: &OValue) -> Option<NodeInfo> {
    let raw = ordered.to_value();
    let obj = raw.as_object()?;
    let text = |key: &str| obj.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let order = obj.get("input_order").and_then(Value::as_object);
    let mut inputs = Vec::new();
    for (section, required) in [("required", true), ("optional", false)] {
        let Some(specs) = ordered.get("input").and_then(|i| i.get(section)).and_then(OValue::as_object) else { continue };
        // `input_order` (newer servers) is authoritative; otherwise the document order. A malformed
        // one may repeat a large spec thousands of times: each input is read once.
        let listed = order.and_then(|o| o.get(section)).and_then(Value::as_array);
        let mut parsed = parse_specs(class, specs, required);
        if let Some(listed) = listed {
            let mut by_name: HashMap<String, InputSpec> = parsed.drain(..).map(|spec| (spec.name.clone(), spec)).collect();
            parsed.extend(listed.iter().filter_map(Value::as_str).filter_map(|name| by_name.remove(name)));
        }
        inputs.append(&mut parsed);
    }
    let types = obj.get("output").and_then(Value::as_array).cloned().unwrap_or_default();
    let names = obj.get("output_name").and_then(Value::as_array);
    let lists = obj.get("output_is_list").and_then(Value::as_array);
    let follows = obj.get("output_matchtypes").and_then(Value::as_array);
    let mut allowed = HashMap::new();
    if types.iter().any(|t| t == MATCH_TYPE)
        && let Some(input) = ordered.get("input")
    {
        allowed_types(input, &mut allowed);
    }
    let outputs = types
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let kind = match t {
                // The type of whatever its template's input is connected to.
                Value::String(s) if s == MATCH_TYPE => {
                    let id = follows.and_then(|f| f.get(i)).and_then(Value::as_str);
                    id.and_then(|id| allowed.get(id).copied()).unwrap_or("*").to_owned()
                }
                Value::String(s) => s.clone(),
                Value::Array(_) => "COMBO".into(),
                other => other.to_string(),
            };
            let name = names.and_then(|n| n.get(i)).and_then(Value::as_str).map_or_else(|| kind.clone(), str::to_owned);
            let is_list = lists.and_then(|l| l.get(i)).and_then(Value::as_bool).unwrap_or(false);
            OutputSpec { name, kind, is_list }
        })
        .collect();
    let display_name = obj.get("display_name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(class).to_owned();
    Some(NodeInfo {
        class_type: class.to_owned(),
        display_name,
        category: text("category"),
        inputs,
        outputs,
        output_node: obj.get("output_node").and_then(Value::as_bool).unwrap_or(false),
        api_node: obj.get("api_node").and_then(Value::as_bool).unwrap_or(false),
    })
}

/// ComfyUI's type names for inputs whose shape depends on the node's values.
const MATCH_TYPE: &str = "COMFY_MATCHTYPE_V3";
const DYNAMIC_COMBO: &str = "COMFY_DYNAMICCOMBO_V3";
const AUTOGROW: &str = "COMFY_AUTOGROW_V3";
const DYNAMIC_GROUP: &str = "COMFY_DYNAMICGROUP_V3";

/// The inputs of one `required` or `optional` section, in document order.
fn parse_specs(class: &str, specs: &[(String, OValue)], required: bool) -> Vec<InputSpec> {
    specs
        .iter()
        .filter_map(|(name, spec)| {
            let mut spec = parse_input(class, name, spec, required)?;
            if let InputKind::Combo { upload: upload @ None, .. } = &mut spec.kind {
                *upload = unflagged_upload(class, name);
            }
            Some(spec)
        })
        .collect()
}

/// The inputs under a dynamic input's `{"required": {…}, "optional": {…}}`. Nesting is bounded by
/// the JSON parser's depth limit.
fn parse_sections(class: &str, sections: Option<&OValue>) -> Vec<InputSpec> {
    let mut inputs = Vec::new();
    for (section, required) in [("required", true), ("optional", false)] {
        if let Some(specs) = sections.and_then(|s| s.get(section)).and_then(OValue::as_object) {
            inputs.append(&mut parse_specs(class, specs, required));
        }
    }
    inputs
}

/// The `allowed_types` of every match-type template under `input`, by template id.
fn allowed_types<'a>(input: &'a OValue, found: &mut HashMap<&'a str, &'a str>) {
    match input {
        OValue::Object(entries) => {
            let text = |key: &str| input.get(key).and_then(OValue::as_str).filter(|t| !t.trim().is_empty());
            if let (Some(id), Some(allowed)) = (text("template_id"), text("allowed_types")) {
                found.entry(id).or_insert(allowed);
            }
            entries.iter().for_each(|(_, v)| allowed_types(v, found));
        }
        OValue::Array(items) => items.iter().for_each(|v| allowed_types(v, found)),
        _ => {}
    }
}

fn parse_input(class: &str, name: &str, spec: &OValue, required: bool) -> Option<InputSpec> {
    let OValue::Array(parts) = spec else { return None };
    let ty = parts.first()?;
    let opts = parts.get(1);
    let opt = |k: &str| opts.and_then(|o| o.get(k));
    let i = |k: &str| opt(k).and_then(OValue::scalar).as_ref().and_then(whole_number);
    let f = |k: &str| opt(k).and_then(OValue::scalar).and_then(|v| v.as_f64()).filter(|v| v.is_finite());
    let count = |k: &str, from: Option<&OValue>| {
        from.and_then(|o| o.get(k)).and_then(OValue::scalar).as_ref().and_then(whole_number).and_then(|n| usize::try_from(n).ok())
    };
    let flag = |k: &str| opt(k).is_some_and(|v| *v == OValue::Bool(true));
    // Custom nodes give optional sockets a default of null, which is no value to start from.
    let has_default = opt("default").is_some_and(|d| *d != OValue::Null);
    let strings = |v: &OValue| v.as_array().map(|a| a.iter().filter_map(scalar_text).collect::<Vec<_>>()).unwrap_or_default();
    let base = |t: &str| {
        Some(match t {
            "INT" => InputKind::Int { default: i("default"), min: i("min"), max: i("max"), step: i("step") },
            "FLOAT" => InputKind::Float { default: f("default"), min: f("min"), max: f("max"), step: f("step") },
            "STRING" => InputKind::String { default: opt("default").and_then(OValue::as_str).map(str::to_owned), multiline: flag("multiline") },
            "BOOLEAN" => InputKind::Boolean { default: opt("default").and_then(OValue::scalar).and_then(|v| v.as_bool()) },
            _ => return None,
        })
    };
    let kind = match ty {
        // Several choices at once are a list, which only the server checks.
        OValue::Array(_) if flag("multiselect") => InputKind::Custom { ty: "COMBO".into(), widget: true },
        OValue::String(t) if t == "COMBO" && flag("multiselect") => InputKind::Custom { ty: "COMBO".into(), widget: true },
        OValue::Array(_) => combo(strings(ty), opts),
        OValue::String(t) if flag("forceInput") => InputKind::Link(t.clone()),
        OValue::String(t) => match t.as_str() {
            "COMBO" => combo(opt("options").map(strings).unwrap_or_default(), opts),
            MATCH_TYPE => {
                let allowed = opt("template").and_then(|t| t.get("allowed_types")).and_then(OValue::as_str).filter(|t| !t.trim().is_empty());
                InputKind::Link(allowed.unwrap_or("*").to_owned())
            }
            DYNAMIC_COMBO => {
                let options = opt("options").and_then(OValue::as_array).unwrap_or_default();
                InputKind::DynamicCombo {
                    options: options
                        .iter()
                        .filter_map(|o| Some(DynamicOption { key: o.get("key").and_then(scalar_text)?, inputs: parse_sections(class, o.get("inputs")) }))
                        .collect(),
                }
            }
            AUTOGROW => {
                let template = opt("template");
                let mut items = parse_sections(class, template.and_then(|t| t.get("input")));
                match (items.pop(), items.is_empty()) {
                    (Some(item), true) => InputKind::Autogrow(Autogrow {
                        item: Box::new(item),
                        names: template.and_then(|t| t.get("names")).map(strings).unwrap_or_default(),
                        prefix: template.and_then(|t| t.get("prefix")).and_then(OValue::as_str).unwrap_or_default().to_owned(),
                        min: count("min", template).unwrap_or(0),
                    }),
                    // Not a shape known here: the server checks it.
                    _ => InputKind::Custom { ty: "*".into(), widget: false },
                }
            }
            DYNAMIC_GROUP => {
                InputKind::DynamicGroup { row: parse_sections(class, opt("template")), min: count("min", opts).unwrap_or(0), max: count("max", opts) }
            }
            other if other.starts_with("COMFY_") => InputKind::Custom { ty: "*".into(), widget: has_default },
            other => match base(other).or_else(|| opt("widgetType").and_then(OValue::as_str).and_then(base)) {
                Some(kind) => kind,
                // A type with an editor of its own: it has a starting value or names its widget.
                None if has_default || opt("widgetType").is_some() => InputKind::Custom { ty: other.to_owned(), widget: true },
                None => InputKind::Link(other.to_owned()),
            },
        },
        _ => return None,
    };
    Some(InputSpec {
        name: name.to_owned(),
        required,
        control_after_generate: opt("control_after_generate").is_some_and(|v| matches!(v, OValue::Bool(true) | OValue::String(_))),
        tooltip: opt("tooltip").and_then(OValue::as_str).map(str::to_owned),
        kind,
    })
}

/// File inputs of popular custom loaders whose upload button is added by the browser client, so
/// `/object_info` doesn't flag them (#110). Known by observed class and input name only.
const UNFLAGGED_UPLOADS: &[(&str, &str, Media)] = &[("VHS_LoadVideo", "video", Media::Video), ("VHS_LoadAudioUpload", "audio", Media::Audio)];

fn unflagged_upload(class: &str, input: &str) -> Option<Media> {
    UNFLAGGED_UPLOADS.iter().find(|(c, i, _)| *c == class && *i == input).map(|(_, _, media)| *media)
}

fn combo(options: Vec<String>, opts: Option<&OValue>) -> InputKind {
    InputKind::Combo {
        default: opts.and_then(|o| o.get("default")).and_then(scalar_text),
        upload: [("image_upload", Media::Image), ("video_upload", Media::Video), ("audio_upload", Media::Audio)]
            .into_iter()
            .find(|(flag, _)| opts.and_then(|o| o.get(flag)).is_some_and(|v| *v == OValue::Bool(true)))
            .map(|(_, media)| media),
        options,
    }
}

/// Combo options are usually strings, sometimes numbers.
fn scalar_text(v: &OValue) -> Option<String> {
    match v {
        OValue::String(s) => Some(s.clone()),
        OValue::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    #[test]
    fn parses_the_fixture_catalog() {
        let (catalog, skipped) = NodeCatalog::parse(fixtures::OBJECT_INFO.as_bytes()).unwrap();
        assert_eq!(skipped, vec!["BrokenCustomNode".to_string()]);
        let ks = catalog.get("KSampler").unwrap();
        let names: Vec<&str> = ks.inputs.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["model", "seed", "steps", "cfg", "sampler_name", "scheduler", "positive", "negative", "latent_image", "denoise"]);
        assert!(ks.input("seed").unwrap().control_after_generate);
        assert_eq!(ks.input("steps").unwrap().kind, InputKind::Int { default: Some(20), min: Some(1), max: Some(10000), step: None });
        assert_eq!(ks.input("model").unwrap().kind, InputKind::Link("MODEL".into()));
        assert_eq!(ks.outputs, vec![OutputSpec { name: "LATENT".into(), kind: "LATENT".into(), is_list: false }]);
        assert!(!ks.output_node);
        assert!(catalog.get("SaveImage").unwrap().output_node);
        assert_eq!(catalog.options("CheckpointLoaderSimple", "ckpt_name").unwrap(), ["sd_xl_base_1.0.safetensors", "flux1-dev.safetensors"]);
        let load = catalog.get("LoadImage").unwrap().input("image").unwrap();
        assert!(matches!(load.kind, InputKind::Combo { upload: Some(Media::Image), .. }));
        let seed = ks.input("seed").unwrap();
        assert_eq!(seed.kind, InputKind::Int { default: Some(0), min: Some(0), max: Some(i128::from(u64::MAX)), step: None });
        assert!(seed.check(&serde_json::json!(u64::MAX)).is_ok(), "seeds use all of u64");
        assert!(ks.input("steps").unwrap().check(&serde_json::json!(30.0)).is_ok(), "integral floats are whole numbers");
        assert!(ks.input("steps").unwrap().check(&serde_json::json!(30.5)).is_err());
        assert_eq!(catalog.get("CLIPTextEncode").unwrap().input("text").unwrap().kind, InputKind::String { default: None, multiline: true });
    }

    #[test]
    fn input_order_wins_over_json_order() {
        let json = r#"{"N":{"input":{"required":{"b":["INT",{}],"a":["INT",{}]}},"input_order":{"required":["a","b"]},"output":[]}}"#;
        let (c, _) = NodeCatalog::parse(json.as_bytes()).unwrap();
        let names: Vec<&str> = c.get("N").unwrap().inputs.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        let json = r#"{"N":{"input":{"required":{"b":["INT",{}],"a":["INT",{}]}},"output":[]}}"#;
        let (c, _) = NodeCatalog::parse(json.as_bytes()).unwrap();
        let names: Vec<&str> = c.get("N").unwrap().inputs.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["b", "a"], "document order without input_order");
    }

    #[test]
    fn new_combo_format_and_force_input() {
        let json = r#"{"N":{"input":{"required":{"s":["COMBO",{"options":["x",1]}],"n":["INT",{"forceInput":true}]}},"output":["IMAGE"],"output_name":["out"],"output_is_list":[true]}}"#;
        let (c, _) = NodeCatalog::parse(json.as_bytes()).unwrap();
        let n = c.get("N").unwrap();
        assert_eq!(n.input("s").unwrap().kind, InputKind::Combo { options: vec!["x".into(), "1".into()], default: None, upload: None });
        assert_eq!(n.input("n").unwrap().kind, InputKind::Link("INT".into()));
        assert!(!n.input("n").unwrap().is_widget());
        assert_eq!(n.outputs, vec![OutputSpec { name: "out".into(), kind: "IMAGE".into(), is_list: true }]);
        assert_eq!(n.display_name, "N");
    }

    #[test]
    fn upload_flags_api_nodes_and_numeric_combos() {
        let json = r#"{"V":{"input":{"required":{"file":[["a.mp4"],{"video_upload":true}],"n":[[1,2,4],{}],"remote":["COMBO",{"options":[]}]}},"output":[],"api_node":true}}"#;
        let (c, _) = NodeCatalog::parse(json.as_bytes()).unwrap();
        let v = c.get("V").unwrap();
        assert!(v.api_node);
        assert!(matches!(v.input("file").unwrap().kind, InputKind::Combo { upload: Some(Media::Video), .. }));
        assert!(v.input("file").unwrap().check(&serde_json::json!("just_uploaded.mp4")).is_ok());
        assert!(v.input("n").unwrap().check(&serde_json::json!(2)).is_ok());
        assert!(v.input("n").unwrap().check(&serde_json::json!(3)).is_err());
        assert!(v.input("remote").unwrap().check(&serde_json::json!("anything")).is_ok());
    }

    #[test]
    fn checks_values_against_specs() {
        let (c, _) = NodeCatalog::parse(fixtures::OBJECT_INFO.as_bytes()).unwrap();
        let ks = c.get("KSampler").unwrap();
        let steps = ks.input("steps").unwrap();
        assert!(steps.check(&serde_json::json!(30)).is_ok());
        assert!(steps.check(&serde_json::json!(0)).is_err());
        assert!(steps.check(&serde_json::json!(2.5)).is_err());
        assert!(ks.input("cfg").unwrap().check(&serde_json::json!(7)).is_ok());
        assert!(ks.input("sampler_name").unwrap().check(&serde_json::json!("euler")).is_ok());
        assert!(ks.input("sampler_name").unwrap().check(&serde_json::json!("nope")).is_err());
        assert!(ks.input("model").unwrap().check(&serde_json::json!("x")).is_err());
        assert!(c.get("LoadImage").unwrap().input("image").unwrap().check(&serde_json::json!("uploaded.png")).is_ok());
    }

    #[test]
    fn hostile_replies_are_errors_not_panics() {
        for bad in ["", "[]", "{", "null", r#"{"N":5}"#, r#"{"N":{"input":{"required":{"a":5,"b":[],"c":[{}]}}}}"#] {
            let _ = NodeCatalog::parse(bad.as_bytes());
        }
        let (c, skipped) = NodeCatalog::parse(br#"{"N":5,"M":{"input":{"required":{"a":5,"b":[]}}}}"#).unwrap();
        assert_eq!(skipped, ["N"]);
        assert!(c.get("M").unwrap().inputs.is_empty());
        let deep = format!("{}{}", "[".repeat(10_000), "]".repeat(10_000));
        assert!(NodeCatalog::parse(deep.as_bytes()).is_err());
    }
}

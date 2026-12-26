//! Catalog-neutral production generation: image (`generation.image`), text (`generation.text`,
//! #84), 3D (`generation.mesh`, #22), video (`generation.video`, #559), trained-style
//! (`generation.style`, #167) and audio (`generation.audio`, #672) cards over the same contract. Engine compiles the
//! validated catalog into these immutable definitions; this L2 module never depends on catalog
//! or a provider.
use crate::{
    Category, GenerateInput, GenerateOutput, InputContract, InputValue, JobSpec, ModeContract, ModeId, NodeContract, NodeDescriptor, NodeKind, NodeMigration,
    PlanCtx, PortCount, descriptor::invalid, mention,
};
use nodecraft_graph::{Node, Port};
use nodecraft_types::{
    AssetRef, AudioOverrun, AudioUse, ConnectedText, Contract, DocumentUse, Error, ErrorKind, Modality, NodeId, ParamControl, ParamOwner, ParamSchema,
    ParamSpec, ParamValues, PortType, ReadingUse, ResolvedParams, TextPrecedence, Value, VideoEdit, compose_text,
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
pub const KIND: &str = "generation.image";
/// A text generation card: an instruction in, a model's answer out (#84).
pub const TEXT_KIND: &str = "generation.text";
/// A 3D generation card: a prompt or images in, one 3D model out (#22).
pub const MESH_KIND: &str = "generation.mesh";
/// A video generation card: a prompt, frames or audio in, one clip out (#559).
pub const VIDEO_KIND: &str = "generation.video";
/// A style training card: images in, one trained style out (#167).
pub const STYLE_KIND: &str = "generation.style";
/// An audio generation card: a prompt or a recording in, one sound out (#672).
pub const AUDIO_KIND: &str = "generation.audio";
/// All catalog-backed generation kinds, including kinds without models in the current catalog.
pub const KINDS: [&str; 6] = [KIND, TEXT_KIND, MESH_KIND, VIDEO_KIND, STYLE_KIND, AUDIO_KIND];
pub const MODEL: &str = "model";
/// The node config key naming which of its provider's keys a card runs on (#1272), as
/// `<account>:<name>`: a card whose model is changed to another provider's doesn't keep it for that one.
/// Who pays for a result isn't part of what it is.
pub const KEY_CONFIG: &str = "provider.key";
pub const PROMPT: &str = "prompt";
/// Longest typed prompt a generation card holds, in bytes.
pub const MAX_PROMPT_BYTES: usize = 1024 * 1024;
const MAX_PROMPTS: usize = 1024;
/// How the error of a card ends whose provider isn't there. A window that says which key or server is
/// missing leaves it out.
pub const NO_ROUTE: &str = "provider route is not configured";

mod known;

/// Whether `kind` is one of the catalog-backed generation kinds.
pub fn is_generation(kind: &str) -> bool {
    KINDS.contains(&kind)
}
/// The generation kind whose cards make `output`, if there is one.
pub fn kind_for(output: Modality) -> Option<&'static str> {
    match output {
        Modality::Image => Some(KIND),
        Modality::Text => Some(TEXT_KIND),
        Modality::Mesh => Some(MESH_KIND),
        Modality::Video => Some(VIDEO_KIND),
        Modality::Style => Some(STYLE_KIND),
        Modality::Audio => Some(AUDIO_KIND),
        _ => None,
    }
}

/// Original provider role cardinality; wire-to-prompt composition is a separate operation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct GenerationRole {
    pub role: String,
    pub modality: Modality,
    pub min: u16,
    pub max: u16,
    pub inline: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct GenerationMode {
    pub id: ModeId,
    pub inputs: Vec<GenerationRole>,
    /// The model settings this mode sends; `None` sends them all (#559).
    pub params: Option<Vec<String>>,
    /// How the mode treats its audio input, when it has one.
    pub audio: Option<AudioUse>,
    /// The source video edit it makes, when it edits one (#179).
    pub edit: Option<VideoEdit>,
    /// How it reads wired PDFs, when it takes them (#591).
    pub document: Option<DocumentUse>,
    /// What a text mode promises about reading its inputs (#84): its context window, and how it
    /// samples a wired video. Planning refuses a prompt clearly past the window, and a video of
    /// a type it doesn't list or longer than the frames it reads, before anything is quoted.
    pub reads: Option<ReadingUse>,
}
impl GenerationMode {
    /// Whether this mode sends the model setting `name`.
    pub fn sends(&self, name: &str) -> bool {
        self.params.as_ref().is_none_or(|names| names.iter().any(|n| n == name))
    }
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct GenerationModel {
    pub id: String,
    pub provider: String,
    pub remote: String,
    pub parameters: Contract,
    pub modes: Vec<GenerationMode>,
    /// The base-model family of the styles it trains or takes (#167).
    pub style_family: Option<String>,
    /// Choices of its settings the provider has switched off (#1221). Left out of
    /// [`Self::version`] when there are none.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub retired_values: Vec<RetiredValue>,
    /// Settings as input hashes keep seeing them, where that differs from `parameters` (#1221).
    /// Not part of [`Self::version`]: they change nothing a run does.
    #[serde(skip)]
    pub hashed_params: ParamSchema,
}
/// A choice a setting no longer lists because the model's provider switched it off (#1221). A card
/// saved with it opens, copies and edits as it is, is refused before a run is quoted, and takes
/// `replacement` from [`NodeKind::migrate`], never by itself.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct RetiredValue {
    pub param: String,
    pub value: String,
    pub replacement: String,
    /// What the card says: what happened, and what to do.
    pub notice: String,
    /// What it says after taking the replacement.
    pub replaced: String,
}
impl GenerationModel {
    /// The first setting in `params` that holds a switched-off choice.
    pub fn retired_value(&self, params: &ParamValues) -> Option<&RetiredValue> {
        self.retired_values.iter().find(|retired| matches!(params.get(&retired.param), Some(Value::Text(value)) if *value == retired.value))
    }
    /// A digest of this definition: the same for equal definitions on every machine, and
    /// different once the model's modes, settings or provider name change behind its id.
    fn version(&self) -> Result<String, Error> {
        let bytes = serde_json::to_vec(self).map_err(|_| invalid("the model definition can't be versioned"))?;
        // 128 bits: it tells versions of one model apart, it is not a security boundary.
        Ok(blake3::hash(&bytes).to_hex().chars().take(32).collect())
    }
}
struct Definition {
    model: GenerationModel,
    version: String,
    descriptor: NodeDescriptor,
    contract: NodeContract,
}
#[derive(Clone)]
pub struct GenerationKind {
    output: Modality,
    id: &'static str,
    base: NodeDescriptor,
    snapshot: [u8; 32],
    definitions: Arc<BTreeMap<String, Definition>>,
}
fn local_schema(model: Option<&str>, output: Modality) -> ParamSchema {
    let mut schema = ParamSchema {
        params: vec![
            ParamSpec {
                name: MODEL.into(),
                label: "Model".into(),
                description: None,
                control: ParamControl::Model,
                required: true,
                default: model.map(|s| Value::Text(s.into())),
                visible_if: None,
            },
            ParamSpec {
                name: PROMPT.into(),
                label: "Prompt".into(),
                description: None,
                control: ParamControl::Text { multiline: true, max_bytes: MAX_PROMPT_BYTES },
                required: false,
                default: Some(Value::Text(String::new())),
                visible_if: None,
            },
        ],
    };
    if output == Modality::Mesh {
        schema.params.extend(crate::mesh::view::schema());
    }
    schema
}
fn base(id: &'static str, output: Modality) -> NodeDescriptor {
    NodeDescriptor {
        id: id.into(),
        label: match output {
            Modality::Text => "Generate text",
            Modality::Mesh => "Generate 3D",
            Modality::Video => "Generate video",
            Modality::Style => "Train style",
            Modality::Audio => "Generate audio",
            _ => "Generate image",
        }
        .into(),
        category: Category::Generation,
        inputs: vec![Port { name: PROMPT.into(), port_type: PortType { modality: Modality::Text, many: true } }],
        // One answer or model per run; an image run can make several.
        outputs: vec![Port { name: "out".into(), port_type: PortType { modality: output, many: output == Modality::Image } }],
        params: local_schema(None, output),
        quick_add: None,
    }
}
/// The ports a text card was saved with before its model read images (#592): the prompt alone,
/// where the model now also takes an image. None for any other ports, so a lost port still fails.
fn earlier(output: Modality, base: &NodeDescriptor, descriptor: &NodeDescriptor, node: &Node) -> Option<NodeDescriptor> {
    if !saved_earlier(output, &base.inputs, &descriptor.inputs, &node.inputs) {
        return None;
    }
    let mut earlier = descriptor.clone();
    earlier.inputs.truncate(node.inputs.len());
    Some(earlier)
}
fn saved_earlier(output: Modality, base: &[Port], current: &[Port], saved: &[Port]) -> bool {
    output == Modality::Text && saved == base && saved.len() < current.len() && current.starts_with(saved)
}
/// Whether no mode of a model takes more than one file as `role`, so a batch can only mean one run
/// per file.
fn takes_one(modes: &[GenerationMode], role: &str) -> bool {
    modes.iter().flat_map(|mode| &mode.inputs).filter(|input| input.role == role).all(|input| input.max <= 1)
}

/// What a kind's messages call its output, so image wording stays exactly as it was.
fn noun(output: Modality) -> &'static str {
    match output {
        Modality::Text => "text",
        Modality::Mesh => "3D",
        Modality::Video => "video",
        Modality::Style => "style",
        Modality::Audio => "audio",
        _ => "image",
    }
}
fn said(kind: ErrorKind, output: Modality, message: &str) -> Error {
    Error::new(kind, message.replace("{noun}", noun(output)))
}
fn bad(output: Modality, message: &str) -> Error {
    said(ErrorKind::InvalidInput, output, message)
}
impl GenerationKind {
    /// Image generation. Takes ownership of already-admitted neutral definitions. The engine
    /// bounds aggregate retained definition bytes before constructing these owners.
    pub fn new(models: Vec<GenerationModel>, snapshot: [u8; 32]) -> Result<Self, Error> {
        Self::making(Modality::Image, models, snapshot)
    }
    /// Text generation over the same rules: each model's modes here all answer in text.
    pub fn text(models: Vec<GenerationModel>, snapshot: [u8; 32]) -> Result<Self, Error> {
        Self::making(Modality::Text, models, snapshot)
    }
    /// 3D generation: each model's modes here all make one 3D model.
    pub fn mesh(models: Vec<GenerationModel>, snapshot: [u8; 32]) -> Result<Self, Error> {
        Self::making(Modality::Mesh, models, snapshot)
    }
    /// Video generation: each model's modes here all make one clip.
    pub fn video(models: Vec<GenerationModel>, snapshot: [u8; 32]) -> Result<Self, Error> {
        Self::making(Modality::Video, models, snapshot)
    }
    /// Style training: each model's modes here all train one style from wired images (#167).
    pub fn style(models: Vec<GenerationModel>, snapshot: [u8; 32]) -> Result<Self, Error> {
        Self::making(Modality::Style, models, snapshot)
    }
    /// Audio generation: each model's modes here all make one sound, from text or a recording.
    pub fn audio(models: Vec<GenerationModel>, snapshot: [u8; 32]) -> Result<Self, Error> {
        Self::making(Modality::Audio, models, snapshot)
    }
    /// What this kind's cards make.
    pub fn output(&self) -> Modality {
        self.output
    }
    fn unavailable(&self) -> Error {
        said(ErrorKind::Unsupported, self.output, "selected {noun} model is unavailable; choose a supported catalog model")
    }
    fn unchosen(&self) -> Error {
        said(ErrorKind::InvalidInput, self.output, "no {noun} model is chosen; choose one on the card")
    }
    fn making(output: Modality, models: Vec<GenerationModel>, snapshot: [u8; 32]) -> Result<Self, Error> {
        let id = kind_for(output).ok_or_else(|| Error::new(ErrorKind::Unsupported, "generation of this modality is not supported"))?;
        if models.len() > 4096 {
            return Err(invalid("too many generation models"));
        }
        let mut definitions = BTreeMap::new();
        for model in models {
            model.parameters.validate()?;
            if !nodecraft_types::model_namespace(&model.id)
                || !nodecraft_types::model_namespace(&model.provider)
                || model.remote.is_empty()
                || model.remote.len() > 4096
                || model.remote.chars().any(char::is_control)
                || model.parameters.namespace != model.id
                || model.parameters.owner != ParamOwner::Model
                || model.modes.is_empty()
                || model.modes.len() > 32
                || model.style_family.as_deref().is_some_and(|family| !nodecraft_types::style_family(family))
                || !model.retired_values.iter().all(|retired| retired_fits(&model.parameters.schema, retired))
                || !model.hashed_params.params.iter().all(|spec| model.parameters.schema.params.iter().any(|own| own.name == spec.name))
            {
                return Err(bad(output, "invalid {noun} model definition"));
            }
            if model.parameters.schema.params.iter().any(|p| p.name == MODEL || p.name == PROMPT || p.control == ParamControl::Model) {
                return Err(invalid("model settings collide with node-owned model or prompt controls"));
            }
            let local = local_schema(Some(&model.id), output);
            ParamSchema::validate_parts(&[&local, &model.parameters.schema])?;
            let mut descriptor = base(id, output);
            descriptor.params = local;
            descriptor.params.params.extend(model.parameters.schema.params.iter().cloned());
            let mut roles: BTreeMap<String, Modality> = [(PROMPT.into(), Modality::Text)].into();
            for mode in &model.modes {
                if mode.inputs.len() > 16 {
                    return Err(bad(output, "too many {noun} input roles"));
                }
                let mut seen = BTreeSet::new();
                for input in &mode.inputs {
                    if !crate::descriptor::identifier(&input.role) || input.max == 0 || input.min > input.max || !seen.insert(input.role.as_str()) {
                        return Err(bad(output, "unsupported or ambiguous {noun} input role"));
                    }
                    if let Some(prior) = roles.insert(input.role.clone(), input.modality)
                        && prior != input.modality
                    {
                        return Err(invalid("one input role has different modalities"));
                    }
                }
                if mode.params.as_ref().is_some_and(|names| {
                    names.len() > model.parameters.schema.params.len()
                        || names.iter().any(|name| !model.parameters.schema.params.iter().any(|spec| spec.name == *name))
                }) {
                    return Err(bad(output, "a {noun} mode lists a setting its model doesn't have"));
                }
                if mode.audio.as_ref().is_some_and(|audio| {
                    !mode.inputs.iter().any(|role| role.role == audio.role && role.modality == Modality::Audio)
                        || audio.max_ms.is_some_and(|ms| ms == 0 || ms > nodecraft_types::MAX_AUDIO_MS)
                }) {
                    return Err(bad(output, "a {noun} mode describes audio it doesn't take"));
                }
                if mode.document.as_ref().is_some_and(|document| {
                    !mode.inputs.iter().any(|role| role.role == document.role && role.modality == Modality::Document) || document.validate().is_err()
                }) {
                    return Err(bad(output, "a {noun} mode describes PDFs it doesn't take"));
                }
                if mode.reads.as_ref().is_some_and(|reads| {
                    output != Modality::Text
                        || reads.validate().is_err()
                        || reads.frames.is_some() != mode.inputs.iter().any(|role| role.modality == Modality::Video)
                }) {
                    return Err(bad(output, "a {noun} mode describes reading it can't do"));
                }
                if mode.edit.as_ref().is_some_and(|edit| {
                    output != Modality::Video
                        || !mode.inputs.iter().any(|role| role.role == edit.role && role.modality == Modality::Video && role.min == 1 && role.max == 1)
                        || edit.validate().is_err()
                }) {
                    return Err(bad(output, "a {noun} mode edits a source it doesn't take"));
                }
            }
            for (role, modality) in &roles {
                if role != PROMPT {
                    descriptor.inputs.push(Port { name: role.clone(), port_type: PortType { modality: *modality, many: true } });
                }
            }
            let mut contract = NodeContract::derive(&descriptor);
            contract.params = Contract::from_schema(id, ParamOwner::Node, local_schema(Some(&model.id), output));
            if output == Modality::Mesh {
                crate::mesh::view::contract(&mut contract.params);
            }
            contract.owned_groups.push(model.parameters.clone());
            contract.inputs = descriptor
                .inputs
                .iter()
                .map(|p| InputContract {
                    port: p.name.clone(),
                    role: p.name.clone(),
                    min: 0,
                    max: Some(if p.name == PROMPT { 1024 } else { 255 }),
                    // A batch of prompts makes one result per prompt (an answer, or a list of
                    // media that a list port downstream flattens, #519), and so does a batch into
                    // a role that takes one file, such as a first frame (#1248): together its
                    // files would only be refused. Roles taking several collect them.
                    fans_out: p.name == PROMPT || takes_one(&model.modes, &p.name),
                })
                .collect();
            contract.modes = model
                .modes
                .iter()
                .map(|mode| ModeContract {
                    mode: mode.id.clone(),
                    inputs: descriptor
                        .inputs
                        .iter()
                        .map(|port| {
                            let role = mode.inputs.iter().find(|role| role.role == port.name);
                            let (min, max) = role.map_or((0, 0), |r| if r.role == PROMPT { (if r.inline { 0 } else { r.min }, 1024) } else { (r.min, r.max) });
                            PortCount { port: port.name.clone(), min, max: Some(max) }
                        })
                        .collect(),
                    params: mode.params.clone(),
                })
                .collect();
            descriptor.validate()?;
            contract.validate(&descriptor)?;
            let model_id = model.id.clone();
            let version = model.version()?;
            if definitions.insert(model_id, Definition { model, version, descriptor, contract }).is_some() {
                return Err(bad(output, "duplicate {noun} model"));
            }
        }
        Ok(Self { output, id, base: base(id, output), snapshot, definitions: Arc::new(definitions) })
    }
    /// The media wired into `mode`'s non-prompt roles, one input per asset: roles in the order
    /// the mode declares them, each role's assets in wire order. Every asset must carry its
    /// role's modality, and each role gets between its `min` and `max` assets.
    fn media(&self, mode: &GenerationMode, inputs: &[InputValue]) -> Result<Vec<GenerateInput>, Error> {
        let mut media = Vec::new();
        for role in mode.inputs.iter().filter(|role| role.role != PROMPT) {
            let mut count = 0usize;
            for input in inputs.iter().filter(|input| input.port == role.role) {
                if role.modality == Modality::Text {
                    return Err(said(ErrorKind::Unsupported, self.output, "connected text only feeds the {noun} prompt"));
                }
                let items = match &input.value {
                    Value::List(items) => items.as_slice(),
                    value => std::slice::from_ref(value),
                };
                for value in items {
                    let Value::Media(asset) = value else {
                        return Err(bad(self.output, "{noun} media inputs must be assets"));
                    };
                    if !role.modality.accepts_mime(asset.mime.essence()) {
                        return Err(Error::new(
                            ErrorKind::InvalidInput,
                            format!("input {} takes {:?} assets, not {}", role.role, role.modality, asset.mime.essence()),
                        ));
                    }
                    count = count.saturating_add(1);
                    if count > usize::from(role.max) {
                        return Err(Error::new(ErrorKind::InvalidInput, format!("input {} takes at most {} assets", role.role, role.max)));
                    }
                    media.push(GenerateInput { role: role.role.clone(), value: value.clone() });
                }
            }
            if count < usize::from(role.min) {
                return Err(Error::new(ErrorKind::InvalidInput, format!("input {} needs at least {} assets", role.role, role.min)));
            }
        }
        Ok(media)
    }
    pub fn model(&self, id: &str) -> Option<&GenerationModel> {
        self.definitions.get(id).map(|d| &d.model)
    }
    /// The setting of `node` that holds a choice its model's provider has switched off.
    pub fn retired_value(&self, node: &Node) -> Option<&RetiredValue> {
        self.definition(node).ok()?.model.retired_value(&node.params)
    }
    /// Every model this kind defines, by id.
    pub fn models(&self) -> impl Iterator<Item = &GenerationModel> {
        self.definitions.values().map(|d| &d.model)
    }
    /// The catalog entry model `id` has now, as results record it.
    pub fn entry(&self, id: &str) -> Option<nodecraft_graph::CatalogEntry> {
        self.definitions.get(id).map(|d| nodecraft_graph::CatalogEntry { model: d.model.id.clone(), version: d.version.clone() })
    }
    /// Borrow immutable destination layout/contracts without constructing a candidate node.
    pub fn model_descriptor(&self, id: &str) -> Option<&NodeDescriptor> {
        self.definitions.get(id).map(|d| &d.descriptor)
    }
    pub fn model_contract(&self, id: &str) -> Option<&NodeContract> {
        self.definitions.get(id).map(|d| &d.contract)
    }
    fn definition(&self, node: &Node) -> Result<&Definition, Error> {
        let id = match node.params.get(MODEL) {
            Some(Value::Text(id)) => id,
            // Nobody chose one yet, unlike a saved choice the catalog no longer has.
            None => return Err(self.unchosen()),
            Some(_) => return Err(self.unavailable()),
        };
        self.definitions.get(id).ok_or_else(|| self.unavailable())
    }
    fn version(node: &Node) -> Result<(), Error> {
        if node.config.get("generation_contract_major").is_some_and(|v| v != &Value::Unsigned(nodecraft_types::Unsigned(1))) {
            return Err(Error::new(ErrorKind::Unsupported, "generation parameter version is unsupported"));
        }
        Ok(())
    }
    /// Detached construction for the shared model-swap preparation. No migration, no document
    /// mutation, no inference about incident edges; consumers validate actual wiring separately.
    pub fn prepare_instance(&self, existing: &Node, destination: &str, proposed: &ParamValues) -> Result<Node, Error> {
        existing.validate_payload()?;
        let definition = self.definitions.get(destination).ok_or_else(|| self.unavailable())?;
        definition.model.parameters.resolve(proposed, false)?.submission()?;
        let mut values = proposed.clone();
        values.insert(MODEL.into(), Value::Text(destination.into()));
        if let Some(prompt) = existing.params.get(PROMPT) {
            values.insert(PROMPT.into(), prompt.clone());
        }
        if self.output == Modality::Mesh {
            for name in crate::mesh::view::NAMES {
                if let Some(value) = existing.params.get(name) {
                    values.insert(name.into(), value.clone());
                }
            }
        }
        let detached = self.instantiate_instance(existing.id, existing.config.clone(), &values)?;
        let mut candidate = existing.clone();
        candidate.params = detached.params;
        candidate.config = detached.config;
        candidate.inputs = detached.inputs;
        candidate.outputs = detached.outputs;
        self.validate_instance(&candidate, false)?;
        Ok(candidate)
    }
}
/// Whether `retired` is a choice its setting no longer lists, with a replacement it does.
fn retired_fits(schema: &ParamSchema, retired: &RetiredValue) -> bool {
    let lists = |wanted: &str| match schema.params.iter().find(|spec| spec.name == retired.param).map(|spec| &spec.control) {
        Some(ParamControl::Choice { options }) => Some(options.iter().any(|option| option.value == wanted)),
        _ => None,
    };
    lists(&retired.value) == Some(false) && lists(&retired.replacement) == Some(true)
}
impl NodeKind for GenerationKind {
    fn contract(&self, descriptor: &NodeDescriptor) -> NodeContract {
        let mut contract = NodeContract::derive(descriptor);
        if self.output == Modality::Mesh {
            crate::mesh::view::contract(&mut contract.params);
        }
        contract
    }

    fn descriptor(&self) -> &NodeDescriptor {
        &self.base
    }
    fn definition_snapshot(&self) -> Option<[u8; 32]> {
        Some(self.snapshot)
    }
    fn catalog_entry(&self, node: &Node) -> Option<nodecraft_graph::CatalogEntry> {
        match node.params.get(MODEL) {
            Some(Value::Text(id)) => self.entry(id),
            _ => None,
        }
    }
    fn instance<'a>(&'a self, node: &Node) -> Result<Cow<'a, NodeDescriptor>, Error> {
        Self::version(node)?;
        let Ok(d) = self.definition(node) else { return Ok(Cow::Borrowed(&self.base)) };
        Ok(earlier(self.output, &self.base, &d.descriptor, node).map_or(Cow::Borrowed(&d.descriptor), Cow::Owned))
    }
    /// A card saved before its model gained an input role (a vision mode, #592) takes the new
    /// ports; the inputs it had keep their place and wires. One that holds a switched-off choice
    /// (#1221) takes its replacement, and the warning says so.
    fn migrate(&self, node: &Node) -> Result<Option<NodeMigration>, Error> {
        let Ok(d) = self.definition(node) else { return Ok(None) };
        let ports = earlier(self.output, &self.base, &d.descriptor, node).is_some();
        if !ports && d.model.retired_value(&node.params).is_none() {
            return Ok(None);
        }
        let mut node = node.clone();
        if ports {
            node.inputs = d.descriptor.inputs.clone();
        }
        let mut warnings = Vec::new();
        // Each replacement is a listed choice, so none is replaced twice.
        for retired in &d.model.retired_values {
            if matches!(node.params.get(&retired.param), Some(Value::Text(value)) if *value == retired.value) {
                node.params.insert(retired.param.clone(), Value::Text(retired.replacement.clone()));
                warnings.push(retired.replaced.clone());
            }
        }
        Ok(Some(NodeMigration { node, warnings }))
    }
    fn instance_contract(&self, node: &Node) -> Result<NodeContract, Error> {
        node.validate_payload()?;
        Self::version(node)?;
        match self.definition(node) {
            Ok(d) => Ok(d.contract.clone()),
            Err(_) => Ok(self.contract(&self.base)),
        }
    }
    /// A check only refuses a run, and `hashed_params` stands for the settings whose definition
    /// changed after results were made with it, so neither makes a finished result stale.
    fn identity_contract(&self, node: &Node) -> Result<NodeContract, Error> {
        let mut contract = self.instance_contract(node)?;
        let hashed = self.definition(node).map(|d| d.model.hashed_params.params.as_slice()).unwrap_or_default();
        for group in &mut contract.owned_groups {
            group.checks.clear();
            for spec in &mut group.schema.params {
                if let Some(earlier) = hashed.iter().find(|earlier| earlier.name == spec.name) {
                    *spec = earlier.clone();
                }
            }
        }
        Ok(contract)
    }
    fn validate_instance(&self, node: &Node, ready: bool) -> Result<ResolvedParams, Error> {
        node.validate_payload()?;
        Self::version(node)?;
        let d = self.definition(node)?;
        let inputs = node.inputs == d.descriptor.inputs || saved_earlier(self.output, &self.base.inputs, &d.descriptor.inputs, &node.inputs);
        if node.kind != self.id || !inputs || node.outputs != d.descriptor.outputs {
            return Err(invalid("generation ports do not match the selected model"));
        }
        if let Some(retired) = d.model.retired_value(&node.params) {
            if ready {
                return Err(Error::new(ErrorKind::Unsupported, retired.notice.clone()));
            }
            // The card opens, copies and edits as it was saved: everything else is checked, and the
            // choice itself is kept, so a result made with it is hashed as it was.
            let mut params = node.params.clone();
            let mut kept = Vec::new();
            for retired in &d.model.retired_values {
                if let Some(value) = params.get_mut(&retired.param).filter(|value| matches!(value, Value::Text(text) if *text == retired.value)) {
                    kept.push((retired.param.clone(), std::mem::replace(value, Value::Text(retired.replacement.clone()))));
                }
            }
            let mut resolved = d.contract.resolve(&params, ready)?.into_identity(ready)?;
            resolved.values.extend(kept);
            return Ok(resolved);
        }
        // Generation submits through submission() in plan; visible is only its identity.
        d.contract.resolve(&node.params, ready)?.into_identity(ready)
    }
    fn instantiate_instance(&self, id: NodeId, mut config: BTreeMap<String, Value>, supplied: &ParamValues) -> Result<Node, Error> {
        let mut node = Node::new(id, self.id);
        // Resolve before copying supplied values; known controls reject lists recursively by type.
        let definition = match supplied.get(MODEL) {
            Some(Value::Text(id)) => self.definitions.get(id),
            _ => None,
        };
        let (descriptor, contract) = match definition {
            Some(d) => (&d.descriptor, d.contract.clone()),
            None => (&self.base, self.contract(&self.base)),
        };
        let r = contract.resolve(supplied, false)?;
        if let Some(issue) = r.issues.first() {
            return Err(Error::new(ErrorKind::InvalidInput, issue.message.clone()));
        }
        config.entry("generation_contract_major".into()).or_insert(Value::Unsigned(nodecraft_types::Unsigned(1)));
        node.config = config;
        Self::version(&node)?;
        node.params = r
            .params
            .into_iter()
            .filter_map(|p| match p.value {
                nodecraft_types::Effective::Explicit(value) if !p.reset => Some((p.name, value)),
                nodecraft_types::Effective::Default(value) if p.enabled => Some((p.name, value)),
                _ => None,
            })
            .collect();
        node.inputs = descriptor.inputs.clone();
        node.outputs = descriptor.outputs.clone();
        node.validate_payload()?;
        Ok(node)
    }
    fn mode(&self, inputs: &[PortType]) -> Option<ModeId> {
        let mode = match self.output {
            Modality::Text => "text-to-text",
            Modality::Mesh => "text-to-mesh",
            Modality::Video => "text-to-video",
            Modality::Style => "text-to-style",
            Modality::Audio => "text-to-audio",
            _ => "text-to-image",
        };
        inputs.iter().all(|p| p.modality == Modality::Text).then(|| ModeId::new(mode).ok()).flatten()
    }
    /// Wired media is accepted when one of the model's modes declares a role of every connected
    /// modality (#502); `plan` then checks roles, counts and asset types by port. The mode named
    /// here is advisory: `plan` resolves the mode again from asset counts and may pick another.
    fn instance_mode(&self, node: &Node, inputs: &[PortType]) -> Result<Option<ModeId>, Error> {
        self.resolve_instance(node)?;
        if inputs.iter().all(|p| p.modality == Modality::Text) {
            return Ok(self.mode(inputs));
        }
        Ok(self
            .definition(node)?
            .model
            .modes
            .iter()
            .find(|mode| {
                inputs.iter().all(|p| p.modality == Modality::Text || mode.inputs.iter().any(|role| role.role != PROMPT && role.modality == p.modality))
            })
            .map(|mode| mode.id.clone()))
    }
    fn check_known_inputs(&self, ctx: &crate::PreflightCtx<'_>) -> Result<(), Error> {
        self.check_known_media(ctx)
    }
    /// One model call, whatever text or media its inputs bring.
    fn fixed_jobs(&self, _: &Node) -> Option<usize> {
        Some(1)
    }
    fn plan(&self, ctx: &PlanCtx<'_>) -> Result<Vec<JobSpec>, Error> {
        self.validate_instance(ctx.node, true)?;
        let definition = self.definition(ctx.node)?;
        if ctx.inputs.len() > MAX_PROMPTS {
            return Err(bad(self.output, "too many {noun} prompt inputs"));
        }
        // Cards the prompt @mentions (#505) aren't wires: their text goes into the prompt.
        let (mentioned, wired): (Vec<&InputValue>, Vec<&InputValue>) = ctx.inputs.iter().partition(|input| input.port == mention::PORT);
        let inputs: Vec<InputValue> = wired.into_iter().cloned().collect();
        let mut wires = BTreeMap::new();
        for input in &inputs {
            let port = definition.descriptor.inputs.iter().find(|port| port.name == input.port);
            if !port.is_some_and(|port| port.port_type.modality == input.port_type.modality)
                || !definition.contract.inputs.iter().any(|port| port.port == input.port)
            {
                return Err(bad(self.output, "{noun} input names an unavailable port"));
            }
            // The planner folds a port's wires into one list, so a media role counts its assets.
            let n = match (&input.value, input.port == PROMPT) {
                (Value::List(items), false) => items.len(),
                _ => 1,
            };
            let count = wires.entry(input.port.as_str()).or_insert(0usize);
            *count = count.checked_add(n).ok_or_else(|| bad(self.output, "too many {noun} input wires"))?;
        }
        // Count actual connected inputs, not composed text fragments or the local prompt.
        // In particular local text is never a substitute for a required non-inline wire.
        let mode_id = match definition.contract.resolve_mode(&wires, true) {
            Ok(mode) => mode.ok_or_else(|| bad(self.output, "{noun} model has no declared input mode"))?,
            // With one mode, say which role the inputs break rather than that no mode fits.
            Err(error) => match definition.model.modes.as_slice() {
                [only] => return Err(self.media(only, &inputs).err().unwrap_or(error)),
                _ => return Err(error),
            },
        };
        let mode = definition.model.modes.iter().find(|mode| mode.id == *mode_id).ok_or_else(|| bad(self.output, "{noun} model mode is unavailable"))?;
        // Media roles are sent as assets (#502); a required text role other than the prompt has
        // no source yet.
        if !mode
            .inputs
            .iter()
            .all(|r| (r.role == PROMPT && r.modality == Modality::Text && r.min <= 1 && r.max >= 1) || r.modality != Modality::Text || r.min == 0)
        {
            return Err(said(ErrorKind::Unsupported, self.output, "this {noun} model requires unsupported input roles"));
        }
        let media = self.media(mode, &inputs)?;
        media_fits(
            &definition.model,
            mode,
            media.iter().filter_map(|input| match &input.value {
                Value::Media(asset) => Some((input.role.as_str(), asset)),
                _ => None,
            }),
        )?;
        let prompt = match mode.inputs.iter().find(|r| r.role == PROMPT && r.modality == Modality::Text) {
            Some(role) => Some(self.prompt(role, ctx, &inputs, &mentioned)?).filter(|prompt| !prompt.is_empty()),
            // A mode without a prompt (image to 3D) takes its media alone; its declared counts
            // already refuse wired prompts, and a mode with no inputs at all has nothing to send.
            None if media.is_empty() => return Err(Error::new(ErrorKind::Unsupported, "model has no supported prompt role")),
            None if !mentioned.is_empty() => return Err(bad(self.output, "this {noun} model takes no prompt, so it can't use @mentions")),
            None => None,
        };
        if let (Some(reads), Some(prompt)) = (&mode.reads, &prompt) {
            reads.context_fits(&definition.model.id, prompt.len())?;
        }
        let target = ctx
            .targets
            .get(ctx.node.id, &definition.model.provider)
            .ok_or_else(|| said(ErrorKind::Unsupported, self.output, &format!("{{noun}} {NO_ROUTE}")))?;
        // A mode that doesn't take a setting (an audio-driven clip has no duration) never sends
        // it, whatever the card holds; the card keeps it for the modes that do.
        let mut params = definition.model.parameters.resolve_selected(&ctx.node.params, true)?.submission()?;
        params.retain(|name, _| mode.sends(name));
        Ok(vec![JobSpec::Generate {
            node: ctx.node.id,
            outputs: vec![GenerateOutput {
                port: "out".into(),
                modality: self.output,
                style_family: (self.output == Modality::Style).then(|| definition.model.style_family.clone()).flatten(),
            }],
            provider: definition.model.provider.clone(),
            instance: target.instance(),
            model: definition.model.remote.clone(),
            params,
            inputs: prompt.map(|text| GenerateInput { role: PROMPT.into(), value: Value::Text(text) }).into_iter().chain(media).collect(),
        }])
    }
}
impl GenerationKind {
    /// The prompt a run sends: wired text replaces the card's own where the role is inline, and
    /// @mentioned cards' text replaces their tokens.
    fn prompt(&self, prompt_role: &GenerationRole, ctx: &PlanCtx<'_>, inputs: &[InputValue], mentioned: &[&InputValue]) -> Result<String, Error> {
        let mut texts = Vec::new();
        for input in inputs.iter().filter(|input| input.port == PROMPT) {
            if texts.len() >= MAX_PROMPTS {
                return Err(invalid("too many prompt values"));
            }
            match &input.value {
                Value::Text(text) => {
                    texts.push(ConnectedText { order: u32::try_from(texts.len()).map_err(|_| invalid("too many prompt values"))?, tie: [0; 16], text })
                }
                Value::List(items) => {
                    for value in items {
                        if texts.len() >= MAX_PROMPTS {
                            return Err(invalid("too many prompt values"));
                        }
                        let Value::Text(text) = value else {
                            return Err(bad(self.output, "{noun} prompts must contain text"));
                        };
                        texts.push(ConnectedText { order: u32::try_from(texts.len()).map_err(|_| invalid("too many prompt values"))?, tie: [0; 16], text });
                    }
                }
                _ => return Err(bad(self.output, "{noun} prompts must contain text")),
            }
        }
        let local = match ctx.node.params.get(PROMPT) {
            Some(Value::Text(text)) => text.as_str(),
            None => "",
            _ => return Err(bad(self.output, "{noun} prompt must be text")),
        };
        let local = if mentioned.is_empty() { Cow::Borrowed(local) } else { Cow::Owned(mention::substitute(local, &mentioned_texts(mentioned)?)?) };
        let local = local.as_ref();
        let prompt = compose_text(TextPrecedence::ConnectedReplaces, prompt_role.inline.then_some(local), &texts, "\n")?;
        if prompt.trim().is_empty() {
            // An optional prompt (a source video edit's, #179) is simply not sent.
            if prompt_role.min == 0 {
                return Ok(String::new());
            }
            return Err(bad(self.output, "{noun} generation needs a prompt"));
        }
        Ok(prompt)
    }
}

/// Shared known-metadata checks for complete plans and deferred-input preflight (#795).
fn media_fits<'a>(model: &GenerationModel, mode: &GenerationMode, media: impl Iterator<Item = (&'a str, &'a AssetRef)> + Clone) -> Result<(), Error> {
    styles_fit(model, media.clone())?;
    if let Some(audio) = &mode.audio {
        audio_fits(audio, media.clone())?;
    }
    if let Some(edit) = &mode.edit {
        edit_fits(edit, media.clone())?;
    }
    if let Some(document) = &mode.document {
        document_fits(document, media.clone())?;
    }
    if let Some(reads) = &mode.reads {
        for (role, asset) in media.filter(|(_, asset)| Modality::Video.accepts_mime(asset.mime.essence())) {
            reads.video_type_fits(role, asset.mime.essence())?;
            reads.frames_fit(role, asset.meta.duration_ms)?;
        }
    }
    Ok(())
}

/// Refuses a wired style trained for another base-model family than the model's (#167), naming
/// both, before anything is quoted or sent. A style's asset carries its family as a MIME
/// parameter; the engine checks that against the descriptor's own bytes when it sends one.
fn styles_fit<'a>(model: &GenerationModel, media: impl Iterator<Item = (&'a str, &'a AssetRef)>) -> Result<(), Error> {
    for (_, asset) in media {
        if asset.mime.essence() != nodecraft_types::STYLE_MIME {
            continue;
        }
        let Some(family) = asset.mime.param("family") else {
            return Err(Error::new(ErrorKind::InvalidInput, "this style doesn't say which models it was trained for; train it again"));
        };
        match model.style_family.as_deref() {
            Some(wanted) if wanted == family => {}
            Some(wanted) => {
                let family: String = family.chars().take(64).collect();
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    format!(
                        "this style was trained for {family} models; {} takes {wanted} styles. Choose a {family} model or train the style again for {wanted}",
                        model.id
                    ),
                ));
            }
            None => return Err(Error::new(ErrorKind::Unsupported, format!("{} doesn't take trained styles", model.id))),
        }
    }
    Ok(())
}

/// Refuses audio longer than the mode takes when the model can't trim it, before anything is
/// sent or charged. Audio whose length is unknown goes through; the provider still checks it.
fn audio_fits<'a>(audio: &AudioUse, media: impl Iterator<Item = (&'a str, &'a AssetRef)>) -> Result<(), Error> {
    let Some(max) = audio.max_ms.filter(|_| audio.longer == AudioOverrun::Refuse) else { return Ok(()) };
    for (_, asset) in media.filter(|(role, _)| *role == audio.role) {
        if let Some(ms) = asset.meta.duration_ms.filter(|ms| *ms > max) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "the {} audio is {} long and this mode takes at most {}; trim it first",
                    audio.role,
                    // Rounded up, so a track just over the limit never reads as the limit.
                    nodecraft_types::seconds(ms.div_ceil(100).saturating_mul(100)),
                    nodecraft_types::seconds(max)
                ),
            ));
        }
    }
    Ok(())
}

/// Refuses PDFs with more pages than the mode reads at once, before anything is sent (#591).
fn document_fits<'a>(document: &DocumentUse, media: impl Iterator<Item = (&'a str, &'a AssetRef)>) -> Result<(), Error> {
    let pages = media.filter(|(role, _)| *role == document.role).map(|(_, asset)| asset.meta.page_count);
    document.pages(pages).map(|_| ())
}

/// Refuses a source video the edit won't take (too short, frames too small), before anything is
/// sent or charged (#179).
fn edit_fits<'a>(edit: &VideoEdit, media: impl Iterator<Item = (&'a str, &'a AssetRef)>) -> Result<(), Error> {
    for (_, asset) in media.filter(|(role, _)| *role == edit.role) {
        let size = asset.meta.width.zip(asset.meta.height);
        edit.fits(asset.mime.essence(), asset.meta.duration_ms, size)?;
    }
    Ok(())
}

/// The text each @mentioned card brings, by card.
fn mentioned_texts<'v>(inputs: &[&'v InputValue]) -> Result<BTreeMap<NodeId, &'v str>, Error> {
    let mut texts = BTreeMap::new();
    for input in inputs {
        let values = match &input.value {
            Value::List(items) => items.as_slice(),
            value => std::slice::from_ref(value),
        };
        if values.len() != input.origins.len() {
            return Err(invalid("a mentioned card's text arrived without its card"));
        }
        for (value, origin) in values.iter().zip(&input.origins) {
            let Value::Text(text) = value else { return Err(invalid("a mentioned card gives no text")) };
            // The planner feeds one text per card; several would leave a token ambiguous.
            if texts.insert(*origin, text.as_str()).is_some() {
                return Err(invalid("a mentioned card gave several texts; mention a card with one text"));
            }
        }
    }
    Ok(texts)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_mode_ids_are_lossless_and_bounded() {
        let mode = ModeId::new("text-to-image").unwrap();
        assert_eq!(mode.as_str(), "text-to-image");
        let encoded = serde_json::to_string(&mode).unwrap();
        assert_eq!(serde_json::from_str::<ModeId>(&encoded).unwrap(), mode);
        for bad in ["", ".", "..", "/mode", "mode/", "mode//next", "mode/../next", "Mode", "mode space"] {
            assert!(ModeId::new(bad).is_err());
        }
        assert!(ModeId::new("x".repeat(129)).is_err());
        assert!(ModeId::new("x".repeat(128)).is_ok());
    }
}

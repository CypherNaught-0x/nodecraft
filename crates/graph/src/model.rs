use std::collections::BTreeMap;

use nodecraft_types::{
    BillableUnits, Blake3, CanvasId, CommentId, EdgeId, Error, FieldId, GenerationId, ItemId, NodeId, ParamValues, PortType, ProjectId, ProviderInstanceId,
    SkillId, TagId, Value, VersionId,
};

use crate::{Skill, Version, validate};
use serde::{Deserialize, Serialize};

/// World coordinates, independent of the UI toolkit. Validation rejects non-finite values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Port {
    pub name: String,
    pub port_type: PortType,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub node: NodeId,
    pub port: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edge {
    pub id: EdgeId,
    pub from: Endpoint,
    pub to: Endpoint,
    /// Stable ordering within one input. Gaps are allowed; single inputs use zero.
    pub order: u32,
}

/// A history entry; provider/run-specific provenance is added by the generation milestone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Generation {
    pub id: GenerationId,
    #[serde(default)]
    pub outputs: Vec<Value>,
    /// Hash of everything the result was made from (kind, parameters, input values), recorded
    /// when it is produced; a node whose inputs now hash differently is stale (#75). Absent for
    /// results recorded before hashing, which are never reported stale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_hash: Option<Blake3>,
    /// A result fanned out by batches (#92): one tag per item, and every output is a list with
    /// one value per item, in this order. Empty for an ordinary result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<ItemTag>,
    /// What each of its provider jobs was asked to do (#162), in job order: the provider,
    /// model, its catalog version, parameters and inputs it was submitted with. Empty for a result
    /// made without a provider, one recorded before settings were kept, or one whose settings were
    /// too large to keep.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<JobSettings>,
    /// Content versions used by named parts of a local render (#578). A role is the clip's
    /// stable id, not a filename. Hashes describe the source bytes without keeping them alive.
    /// Empty on older results and kinds that do not record source provenance.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_versions: Vec<SourceVersion>,
    /// The idempotency keys of every model call made for it, in job order, so that its charges are
    /// found in the usage log: also the calls inside a Technique, and those of the earlier runs
    /// whose items or lost jobs it completes. Empty for a Technique that called no model, and for a copy
    /// of its result. Absent when that isn't known (an older result, a copy of another card's that a
    /// model made, too many to keep) and for a result of a local card, which calls none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_keys: Option<Vec<String>>,
    /// A fanned result some of whose items have no value (#480): which, and why each is
    /// missing. `None` for a complete result. A partial result never stands in for a
    /// complete one: it is stale, and nothing downstream reads it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub incomplete: Option<Incomplete>,
}

/// One named part's source in a successful render. For a fanned result, `item` indexes `items`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceVersion {
    pub role: String,
    pub hash: Blake3,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<u32>,
}

/// Most keys kept in [`Generation::job_keys`].
pub const MAX_JOB_KEYS: usize = 4096;

/// Bounds source provenance independently of serialized node bytes (which also apply).
pub const MAX_SOURCE_VERSIONS: usize = 65_536;

impl Generation {
    /// Forgets what the calls behind it were charged, for a copy of it on another card: that isn't the
    /// copy's own. One made without a model still says so.
    pub fn without_charges(mut self) -> Self {
        self.job_keys = self.job_keys.filter(Vec::is_empty);
        for job in &mut self.settings {
            (job.billable_units, job.execution_ms) = (None, None);
        }
        self
    }

    /// A result with no recorded input hash.
    pub fn new(id: GenerationId, outputs: Vec<Value>) -> Self {
        Self { id, outputs, input_hash: None, items: Vec::new(), settings: Vec::new(), source_versions: Vec::new(), job_keys: None, incomplete: None }
    }

    /// Whether some of its items have no value.
    pub fn is_partial(&self) -> bool {
        self.incomplete.is_some()
    }
}

/// The items of a fanned result that have no value (#480). Each output holds an empty list in
/// their place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Incomplete {
    /// By index into the result's `items`, ascending; never all of them.
    pub missing: Vec<MissingItem>,
}

/// One item of a partial result that has no value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissingItem {
    pub item: u32,
    pub why: Missing,
    /// For a failed item, the jobs that may have been billed although they didn't finish (#517):
    /// a reply lost on submit, or a job the provider accepted whose outputs then failed here.
    /// Running the item again sends them under these keys, so a provider that keeps a job by
    /// its key answers with it instead of charging again. Empty when none may have been billed,
    /// or the provider reported them failed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<SentKey>,
}

impl MissingItem {
    /// An item with no job that may have been billed.
    pub fn new(item: u32, why: Missing) -> Self {
        Self { item, why, keys: Vec::new() }
    }
}

/// The idempotency key one job of an item was last sent under (#517).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentKey {
    /// Which of the item's jobs, by position among them.
    pub job: u32,
    /// Opaque ASCII, at most [`MAX_SENT_KEY`] long: nothing about the account or the provider.
    pub key: String,
    /// The numbers the run chose for the job's seeds, by parameter name as its settings would
    /// record them. The provider may answer with the result they made, so the job is sent with
    /// them again. Empty when the run chose none, or in a file from before they were kept.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub seeds: ParamValues,
}

/// Most seed numbers kept with one [`SentKey`].
pub const MAX_SENT_SEEDS: usize = 256;

/// The longest idempotency key a job is sent under.
pub const MAX_SENT_KEY: usize = 64;

/// Whether `key` is one NodeCraft sends jobs under: short visible ASCII, `nodecraft:…`.
pub fn is_sent_key(key: &str) -> bool {
    key.len() <= MAX_SENT_KEY && key.starts_with("nodecraft:") && key.bytes().all(|b| b.is_ascii_graphic())
}

/// Why an item of a partial result has no value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    /// Its job failed.
    Failed,
    /// It was stopped, or never started, before it finished.
    Cancelled,
}

/// The effective settings one provider job was submitted with: never a credential, only the
/// provider, which configured instance of it, the provider's model id, the parameters and the
/// inputs it was given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSettings {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<ProviderInstanceId>,
    pub model: String,
    /// The catalog's entry for the model when the job was made, so a model whose definition
    /// changes behind the same id can be told apart. Absent on older results, and for a card
    /// whose model isn't chosen from the catalog (an imported ComfyUI workflow).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub catalog: Option<CatalogEntry>,
    #[serde(default)]
    pub params: ParamValues,
    /// The inputs the job was given, in submission order. Media are recorded by reference.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<JobInput>,
    /// For a fanned result, the index into its `items` of the item this job was for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<u32>,
    /// Unlike the fields above, what the provider reported after the job ran (#437): how many of
    /// its own units it billed, when it says. A unit's price depends on the provider's pricing
    /// for `model`, so this is never read as money.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billable_units: Option<BillableUnits>,
    /// Execution time reported by the provider in milliseconds, excluding queue time (#339).
    /// Never interpreted as money; absent for old results or when the provider does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_ms: Option<u64>,
    /// The provider said it stopped before the end, so these settings made only part of what
    /// they ask for. Absent for a whole result, and for one recorded before this was kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cut_short: bool,
    /// The names of those `params` the run chose itself, because the card asked for a new number
    /// each time. Absent on a result recorded before this was kept: whether its seed was the
    /// card's own is then unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn: Option<Vec<String>>,
}

/// Which catalog entry a job's model came from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
    /// NodeCraft's id for the model (`fal.flux-dev`), which a card selects.
    pub model: String,
    /// A digest of what the catalog said the model takes: its modes, settings and provider name.
    /// Equal versions mean the same definition; it says nothing about the provider's own changes.
    pub version: String,
}

/// The longest [`CatalogEntry::version`].
pub const MAX_CATALOG_VERSION: usize = 64;

/// One input a provider job was given, in a role such as `prompt` or `image`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobInput {
    pub role: String,
    pub value: Value,
}

/// One batch item a fanned result was made from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ItemKey {
    pub batch: NodeId,
    pub item: ItemId,
}

/// Which items of which batches one value of a fanned result comes from: one key per batch,
/// ordered by batch id.
pub type ItemTag = Vec<ItemKey>;

/// The node `config` key of the bypass switch (#1258): `true` while the card is bypassed, absent
/// otherwise. It is kept in `config` because every build keeps keys there it doesn't know.
pub const BYPASS_CONFIG: &str = "nodecraft.bypass";

/// A detached node is editable data. Once stored, document edits go through changesets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub kind: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub pos: Position,
    #[serde(default)]
    pub params: BTreeMap<String, Value>,
    /// Kind-owned, namespaced/versioned configuration; unknown keys are retained.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub config: BTreeMap<String, Value>,
    #[serde(default)]
    pub inputs: Vec<Port>,
    #[serde(default)]
    pub outputs: Vec<Port>,
    #[serde(default)]
    pub history: Vec<Generation>,
    pub active: Option<GenerationId>,
    pub tag: Option<TagId>,
    pub field: Option<FieldId>,
}

impl Node {
    /// A copy with only its active result in its history (see [`Canvas::active_only`]); the
    /// other generations are never copied.
    pub fn active_only(&self) -> Self {
        let Node { id, kind, title, pos, params, config, inputs, outputs, history, active, tag, field } = self;
        Self {
            id: *id,
            kind: kind.clone(),
            title: title.clone(),
            pos: *pos,
            params: params.clone(),
            config: config.clone(),
            inputs: inputs.clone(),
            outputs: outputs.clone(),
            history: history.iter().filter(|g| Some(g.id) == *active).cloned().collect(),
            active: *active,
            tag: *tag,
            field: *field,
        }
    }

    /// Whether the card's bypass switch is on. What it means depends on the kind: a run asks
    /// `nodecraft_nodes::bypass::is_on`, which knows the kinds and canvases the switch is for.
    pub fn bypass_switch(&self) -> bool {
        matches!(self.config.get(BYPASS_CONFIG), Some(Value::Bool(true)))
    }

    /// Validate all payload limits before a kind clones or interprets detached instance data.
    pub fn validate_payload(&self) -> Result<(), Error> {
        crate::validate::node(self)
    }

    pub fn new(id: NodeId, kind: impl Into<String>) -> Self {
        Self {
            id,
            kind: kind.into(),
            title: String::new(),
            pos: Position::default(),
            params: BTreeMap::new(),
            config: BTreeMap::new(),
            inputs: Vec::new(),
            outputs: Vec::new(),
            history: Vec::new(),
            active: None,
            tag: None,
            field: None,
        }
    }
}

/// Persistent layout zone; membership is held only by `Node::field`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldRect {
    pub pos: Position,
    pub width: f32,
    pub height: f32,
}
impl Default for FieldRect {
    fn default() -> Self {
        Self { pos: Position::default(), width: 320.0, height: 240.0 }
    }
}
impl FieldRect {
    pub fn validate(&self) -> Result<(), Error> {
        crate::validate::position(self.pos)?;
        let x = f64::from(self.pos.x) + f64::from(self.width);
        let y = f64::from(self.pos.y) + f64::from(self.height);
        if !self.width.is_finite()
            || !self.height.is_finite()
            || self.width <= 0.0
            || self.height <= 0.0
            || self.width > 20_000_000.0
            || self.height > 20_000_000.0
            || x.abs() > 10_000_000.0
            || y.abs() > 10_000_000.0
        {
            return Err(crate::validate::invalid("field rectangle must be positive, finite and within canvas bounds"));
        }
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub id: FieldId,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub rect: FieldRect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default)]
    pub collapsed: bool,
}
impl Field {
    pub fn new(id: FieldId, title: impl Into<String>) -> Self {
        Self { id, title: title.into(), rect: FieldRect::default(), color: None, collapsed: false }
    }
    pub fn validate(&self) -> Result<(), Error> {
        crate::validate::text(&self.title, 4096)?;
        if let Some(color) = &self.color {
            crate::validate::palette_color(color)?;
        }
        self.rect.validate()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    pub id: TagId,
    #[serde(default)]
    pub title: String,
    /// Palette identifier; unknown bounded identifiers remain round-trippable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}
impl Tag {
    pub fn validate(&self) -> Result<(), Error> {
        crate::validate::text(&self.title, 4096)?;
        if let Some(color) = &self.color {
            crate::validate::palette_color(color)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommentReply {
    pub id: CommentId,
    pub text: String,
    /// Who wrote it, as shown in a shared session (#121); none for a local note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
}

impl CommentReply {
    pub fn new(id: CommentId, text: impl Into<String>) -> Self {
        Self { id, text: text.into(), author: None }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommentPin {
    pub id: CommentId,
    pub offset: Position,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: CommentId,
    pub text: String,
    #[serde(default)]
    pub pos: Position,
    /// None: canvas position. Some: offset from that node's body origin.
    #[serde(default)]
    pub node: Option<NodeId>,
    #[serde(default)]
    pub replies: Vec<CommentReply>,
    #[serde(default)]
    pub resolved: bool,
    /// Who started the discussion, as shown in a shared session (#121); none for a local note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
}

impl Comment {
    pub fn new(id: CommentId, text: impl Into<String>, pos: Position) -> Self {
        Self { id, text: text.into(), pos, node: None, replies: Vec::new(), resolved: false, author: None }
    }

    pub fn validate_payload(&self) -> Result<(), Error> {
        crate::validate::comment(self)
    }

    /// Resolve using stored node coordinates, independently of view/theme/schema geometry.
    pub fn world_position(&self, canvas: &Canvas) -> Result<Position, Error> {
        match self.node {
            None => {
                crate::validate::position(self.pos)?;
                Ok(self.pos)
            }
            Some(id) => {
                let node = canvas.nodes.get(&id).ok_or_else(|| crate::validate::invalid("comment anchor node is missing"))?;
                let x = f64::from(node.pos.x) + f64::from(self.pos.x);
                let y = f64::from(node.pos.y) + f64::from(self.pos.y);
                if !x.is_finite() || !y.is_finite() || x.abs() > 10_000_000.0 || y.abs() > 10_000_000.0 {
                    return Err(crate::validate::invalid("comment anchor exceeds canvas bounds"));
                }
                Ok(Position { x: x as f32, y: y as f32 })
            }
        }
    }
}

/// What a canvas is for (#163). A sheet is a Batch Generate table: its Generate nodes are its
/// rows, in position order, and it opens as a table rather than as a node graph. A technique is
/// a published Technique version (#93): frozen, and described by its canvas's `Technique`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasKind {
    #[default]
    Canvas,
    Sheet,
    Technique,
}

impl CanvasKind {
    pub fn is_canvas(&self) -> bool {
        *self == Self::Canvas
    }
}

/// How tall the cards of a canvas may be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardLayout {
    /// No card reaches lower than it did before cards took the height of what they show, so nothing on
    /// a canvas arranged for those heights comes to lie on something else.
    #[default]
    Compact,
    /// Every card is as tall as what it shows.
    Roomy,
}

impl CardLayout {
    pub fn is_compact(&self) -> bool {
        *self == Self::Compact
    }

    /// Reads a canvas's layout. One a newer version wrote that this one doesn't know is the default: how
    /// tall cards are is no reason to refuse a project.
    pub fn read<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Known(CardLayout),
            Other(serde::de::IgnoredAny),
        }
        Ok(match Saved::deserialize(deserializer)? {
            Saved::Known(layout) => layout,
            Saved::Other(_) => Self::default(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    pub(crate) id: CanvasId,
    #[serde(default)]
    pub(crate) title: String,
    #[serde(default, skip_serializing_if = "CanvasKind::is_canvas")]
    pub(crate) kind: CanvasKind,
    #[serde(default)]
    pub(crate) nodes: BTreeMap<NodeId, Node>,
    #[serde(default)]
    pub(crate) edges: BTreeMap<EdgeId, Edge>,
    #[serde(default)]
    pub(crate) fields: BTreeMap<FieldId, Field>,
    #[serde(default)]
    pub(crate) comments: BTreeMap<CommentId, Comment>,
    #[serde(default)]
    pub(crate) tags: BTreeMap<TagId, Tag>,
    /// What a technique canvas publishes; present exactly when the kind is technique.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) technique: Option<crate::Technique>,
    /// Kept by whoever marked it so: a project shared live leaves it out (#121).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) private: bool,
    /// Whether a run's extra variations become cards beside their source instead of entries in
    /// its history (#808).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) variation_cards: bool,
    /// How tall its cards may be. Not written while it is the default, so a project from before it is
    /// saved as it was.
    #[serde(default, skip_serializing_if = "CardLayout::is_compact", deserialize_with = "CardLayout::read")]
    pub(crate) card_layout: CardLayout,
}

/// What a canvas holds, for making one whole ([`Canvas::holding`]).
#[derive(Clone, Debug, Default)]
pub struct CanvasContents {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub fields: Vec<Field>,
    pub comments: Vec<Comment>,
    pub tags: Vec<Tag>,
    pub private: bool,
    pub variation_cards: bool,
    pub card_layout: CardLayout,
}

impl Canvas {
    /// A plain canvas or a sheet that already holds `contents`. Refused when two of them share an
    /// id, or when together they aren't a canvas a project may hold.
    pub fn holding(id: CanvasId, title: impl Into<String>, kind: CanvasKind, contents: CanvasContents) -> Result<Self, Error> {
        let CanvasContents { nodes, edges, fields, comments, tags, private, variation_cards, card_layout } = contents;
        let counts = [nodes.len(), edges.len(), fields.len(), comments.len(), tags.len()];
        let canvas = Self {
            kind,
            nodes: nodes.into_iter().map(|node| (node.id, node)).collect(),
            edges: edges.into_iter().map(|edge| (edge.id, edge)).collect(),
            fields: fields.into_iter().map(|field| (field.id, field)).collect(),
            comments: comments.into_iter().map(|comment| (comment.id, comment)).collect(),
            tags: tags.into_iter().map(|tag| (tag.id, tag)).collect(),
            private,
            variation_cards,
            card_layout,
            ..Self::new(id, title)
        };
        if counts != [canvas.nodes.len(), canvas.edges.len(), canvas.fields.len(), canvas.comments.len(), canvas.tags.len()] {
            return Err(validate::invalid("two things on the canvas have the same id"));
        }
        canvas.validate()?;
        Ok(canvas)
    }

    pub fn new(id: CanvasId, title: impl Into<String>) -> Self {
        Self {
            id,
            title: title.into(),
            kind: CanvasKind::Canvas,
            nodes: BTreeMap::new(),
            edges: BTreeMap::new(),
            fields: BTreeMap::new(),
            comments: BTreeMap::new(),
            tags: BTreeMap::new(),
            technique: None,
            private: false,
            variation_cards: false,
            card_layout: CardLayout::Compact,
        }
    }

    /// A canvas nothing was arranged on yet, whose cards are as tall as what they show.
    pub fn roomy(id: CanvasId, title: impl Into<String>) -> Self {
        Self { card_layout: CardLayout::Roomy, ..Self::new(id, title) }
    }

    /// Whether `self` and `other` differ at most in where things are and how they are grouped:
    /// node positions and fields, the canvas's fields and comments, how tall its cards may be, and whether it is private. Nothing a run plans or
    /// reads differs, so work derived from one canvas holds for the other (#549). Every other
    /// field counts; a new one does too until it is listed here as layout.
    pub fn same_but_layout(&self, other: &Canvas) -> bool {
        let Canvas { id, title, kind, nodes, edges, fields: _, comments: _, tags, technique, private: _, variation_cards, card_layout: _ } = self;
        let same_node = |a: &Node, b: &Node| {
            let Node { id, kind, title, pos: _, params, config, inputs, outputs, history, active, tag, field: _ } = a;
            *id == b.id
                && *kind == b.kind
                && *title == b.title
                && *params == b.params
                && *config == b.config
                && *inputs == b.inputs
                && *outputs == b.outputs
                && *history == b.history
                && *active == b.active
                && *tag == b.tag
        };
        *id == other.id
            && *title == other.title
            && *kind == other.kind
            && *edges == other.edges
            && *tags == other.tags
            && *technique == other.technique
            && *variation_cards == other.variation_cards
            && nodes.len() == other.nodes.len()
            && nodes.iter().zip(&other.nodes).all(|((a_id, a), (b_id, b))| a_id == b_id && same_node(a, b))
    }

    /// This canvas with each node's history cut down to its active result: the copy a run plans,
    /// hashes and assembles against (#254). A run reads no other generation, and the history is
    /// most of what a large canvas weighs, so a run doesn't carry it. Never stored.
    pub fn active_only(&self) -> Self {
        let Canvas { id, title, kind, nodes, edges, fields, comments, tags, technique, private, variation_cards, card_layout } = self;
        Self {
            id: *id,
            title: title.clone(),
            kind: *kind,
            nodes: nodes.iter().map(|(id, node)| (*id, node.active_only())).collect(),
            edges: edges.clone(),
            fields: fields.clone(),
            comments: comments.clone(),
            tags: tags.clone(),
            technique: technique.clone(),
            private: *private,
            variation_cards: *variation_cards,
            card_layout: *card_layout,
        }
    }

    /// [`Canvas::active_only`], cutting this copy down in place rather than copying it.
    pub fn into_active_only(mut self) -> Self {
        for node in self.nodes.values_mut() {
            let active = node.active;
            node.history.retain(|g| Some(g.id) == active);
            node.history.shrink_to_fit();
        }
        self
    }

    /// An empty Batch Generate sheet (#163).
    pub fn sheet(id: CanvasId, title: impl Into<String>) -> Self {
        Self { kind: CanvasKind::Sheet, ..Self::new(id, title) }
    }

    pub fn id(&self) -> CanvasId {
        self.id
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn kind(&self) -> CanvasKind {
        self.kind
    }
    /// Whether a project shared live keeps this canvas to whoever marked it (#121).
    pub fn is_private(&self) -> bool {
        self.private
    }
    /// Whether a run's extra variations become cards beside their source (#808).
    pub fn variation_cards(&self) -> bool {
        self.variation_cards
    }
    /// How tall its cards may be.
    pub fn card_layout(&self) -> CardLayout {
        self.card_layout
    }
    pub fn nodes(&self) -> &BTreeMap<NodeId, Node> {
        &self.nodes
    }
    pub fn edges(&self) -> &BTreeMap<EdgeId, Edge> {
        &self.edges
    }
    pub fn fields(&self) -> &BTreeMap<FieldId, Field> {
        &self.fields
    }
    pub fn comments(&self) -> &BTreeMap<CommentId, Comment> {
        &self.comments
    }
    pub fn tags(&self) -> &BTreeMap<TagId, Tag> {
        &self.tags
    }
}

/// A validated document. Maps are private so there is one mutation path: `Changeset::apply`.
/// File/control readers must bound input bytes and retain their decoder's recursion limit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "ProjectData")]
pub struct Project {
    pub(crate) id: ProjectId,
    pub(crate) title: String,
    pub(crate) canvases: BTreeMap<CanvasId, Canvas>,
    /// The project's own agent skills (#168), which travel with the file.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) skills: BTreeMap<SkillId, Skill>,
    /// The states of this project someone chose to keep, by id. They are this person's own: a
    /// project shared live leaves them out.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) versions: BTreeMap<VersionId, Version>,
}

#[derive(Deserialize)]
struct ProjectData {
    id: ProjectId,
    #[serde(default)]
    title: String,
    #[serde(default)]
    canvases: BTreeMap<CanvasId, Canvas>,
    #[serde(default)]
    skills: BTreeMap<SkillId, Skill>,
    #[serde(default)]
    versions: BTreeMap<VersionId, Version>,
}

impl TryFrom<ProjectData> for Project {
    type Error = Error;
    fn try_from(data: ProjectData) -> Result<Self, Self::Error> {
        let project = Self { id: data.id, title: data.title, canvases: data.canvases, skills: data.skills, versions: data.versions };
        project.validate()?;
        Ok(project)
    }
}

impl Project {
    pub fn new(id: ProjectId, title: impl Into<String>) -> Result<Self, Error> {
        let project = Self { id, title: title.into(), canvases: BTreeMap::new(), skills: BTreeMap::new(), versions: BTreeMap::new() };
        project.validate()?;
        Ok(project)
    }

    /// A copy holding only the canvases `keep` admits, and no skills or versions: for work on part of the
    /// project (a drag preview, #88) that shouldn't copy the rest. It may not validate as a
    /// whole: staging a change on it checks the copy, not the project.
    pub fn subset(&self, keep: impl Fn(&Canvas) -> bool) -> Project {
        let canvases = self.canvases.iter().filter(|(_, canvas)| keep(canvas)).map(|(id, canvas)| (*id, canvas.clone())).collect();
        Self { id: self.id, title: self.title.clone(), canvases, skills: BTreeMap::new(), versions: BTreeMap::new() }
    }

    pub fn id(&self) -> ProjectId {
        self.id
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn canvases(&self) -> &BTreeMap<CanvasId, Canvas> {
        &self.canvases
    }
    pub fn skills(&self) -> &BTreeMap<SkillId, Skill> {
        &self.skills
    }
    pub fn versions(&self) -> &BTreeMap<VersionId, Version> {
        &self.versions
    }
    /// This project with `other`'s versions in place of its own: a version never holds versions,
    /// so one that is restored takes on those the project has now.
    pub fn with_versions_of(mut self, other: &Project) -> Project {
        self.versions = other.versions.clone();
        self
    }
    /// This project without its versions: what one version keeps of it, and what a project shared
    /// live shows the others.
    pub fn without_versions(&self) -> Project {
        let Self { id, title, canvases, skills, versions: _ } = self;
        Self { id: *id, title: title.clone(), canvases: canvases.clone(), skills: skills.clone(), versions: BTreeMap::new() }
    }
}

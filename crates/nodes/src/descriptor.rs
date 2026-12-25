use nodecraft_graph::{Node, Port};
use nodecraft_types::{Error, ErrorKind, Modality, NodeId, ParamSchema, ParamValues, PortType, Value};
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Source,
    Generation,
    Action,
    Structure,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeDescriptor {
    pub id: String,
    pub label: String,
    pub category: Category,
    pub inputs: Vec<Port>,
    pub outputs: Vec<Port>,
    pub params: ParamSchema,
    pub quick_add: Option<String>,
}

pub(crate) fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}
pub(crate) fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
}

impl NodeDescriptor {
    pub fn validate(&self) -> Result<(), Error> {
        if !identifier(&self.id) || self.label.trim().is_empty() || self.label.len() > 256 {
            return Err(invalid("node descriptor needs a stable bounded id and label"));
        }
        if self.quick_add.as_ref().is_some_and(|key| key.is_empty() || key.len() > 32 || key.chars().any(char::is_control)) {
            return Err(invalid("invalid quick-add shortcut"));
        }
        for ports in [&self.inputs, &self.outputs] {
            if ports.len() > 256 {
                return Err(invalid("descriptor exceeds port limit"));
            }
            let mut names = BTreeSet::new();
            for port in ports {
                if !identifier(&port.name) || !names.insert(&port.name) {
                    return Err(invalid("port names must be bounded and unique per direction"));
                }
            }
        }
        self.params.validate()
    }

    /// Creates detached graph data. The caller inserts it through a command/changeset.
    /// Missing required values are allowed until planning, so media can be selected later.
    pub fn instantiate(&self, id: NodeId, supplied: &ParamValues) -> Result<Node, Error> {
        self.validate()?;
        let values = self.params.resolve(supplied, false)?.values;
        let mut node = Node::new(id, &self.id);
        // Empty means automatic title: the shell derives it from the prompt or this label.
        node.inputs = self.inputs.clone();
        node.outputs = self.outputs.clone();
        node.params = values;
        Ok(node)
    }

    /// Static-descriptor helper. Stored/dynamic node consumers use NodeKind::validate_instance.
    pub fn validate_node(&self, node: &Node, ready: bool) -> Result<ParamValues, Error> {
        self.validate()?;
        if node.kind != self.id || node.inputs != self.inputs || node.outputs != self.outputs {
            return Err(invalid("node kind or ports do not match its descriptor"));
        }
        Ok(self.params.resolve(&node.params, ready)?.values)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ModeId(String);

impl ModeId {
    pub fn new(value: impl Into<String>) -> Result<Self, Error> {
        Self::try_from(value.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub(crate) fn annotation() -> Self {
        Self("annotation".into())
    }
    pub(crate) fn source() -> Self {
        Self("source".into())
    }
}
impl TryFrom<String> for ModeId {
    type Error = Error;
    fn try_from(value: String) -> Result<Self, Error> {
        if nodecraft_types::model_namespace(&value) { Ok(Self(value)) } else { Err(invalid("invalid mode id")) }
    }
}
impl From<ModeId> for String {
    fn from(value: ModeId) -> Self {
        value.0
    }
}

#[derive(Clone, Debug)]
pub struct InputValue {
    pub port: String,
    pub port_type: PortType,
    pub value: Value,
    /// The upstream node each value came from, in order: one per item of a list input, one for
    /// a single input. A kind can key per-source state on it (the layer editor's layers, #101);
    /// it may be empty or shorter when the origin isn't known.
    pub origins: Vec<NodeId>,
}

#[derive(Clone, Debug)]
pub struct PlanCtx<'a> {
    pub node: &'a Node,
    pub inputs: &'a [InputValue],
    /// Pure endpoint selection, captured before the first planning hook.
    pub targets: &'a nodecraft_types::TargetSelection,
}

/// Already-budgeted facts about one connected input whose upstream steps may still be running.
/// `known` borrows the top-level values the fully folded input will contain. Counts describe
/// that input's elements: an unresolved scalar contributes one, an unresolved list zero or more.
#[derive(Debug)]
pub struct InputFacts<'a> {
    pub port: &'a str,
    pub port_type: PortType,
    pub known: Vec<&'a Value>,
    pub min_count: usize,
    pub max_count: Option<usize>,
}

#[derive(Debug)]
pub struct PreflightCtx<'a> {
    pub node: &'a Node,
    pub inputs: &'a [InputFacts<'a>],
}

/// Pure job descriptions consumed by the run planner. Source jobs emit existing values/assets;
/// they perform no decoding, filesystem access or paid provider calls. Generate jobs call a model
/// through a provider adapter (#79): the host uses the authorized captured target binding,
/// sends its model, parameters and role-tagged inputs, and maps the returned results to outputs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum JobSpec {
    Source {
        node: NodeId,
        output: String,
        value: Value,
    },
    Generate {
        node: NodeId,
        /// Where results go: each result goes to the first port whose modality it has (several
        /// results on one port make a list output's items). A result no port takes fails the job.
        outputs: Vec<GenerateOutput>,
        /// The provider adapter's id (`fal`, `comfyui`, `mock`). The typed target supplies its canonical scheduler lane.
        provider: String,
        /// Absent means the legacy default instance; every UUID denotes a named instance.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instance: Option<nodecraft_types::ProviderInstanceId>,
        /// The provider's model id (from the catalog).
        model: String,
        /// The model's parameters, as the node resolved them.
        params: ParamValues,
        inputs: Vec<GenerateInput>,
    },
    /// A deterministic local action (#410): `action` names the operation (`image.blur`,
    /// `text.split`), `params` are the node's visible values, `inputs` the values connected to
    /// its input port, in order; the result goes to `output`. No provider, no cost.
    Action {
        node: NodeId,
        action: String,
        params: ParamValues,
        inputs: Vec<Value>,
        output: String,
    },
}

/// An output port a model call fills, and the modality of results it takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenerateOutput {
    pub port: String,
    pub modality: Modality,
    /// For a style output, the family its trainer trains (#167): a style of any other family is
    /// refused rather than kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_family: Option<String>,
}

/// One input to a model call, in a role such as `prompt`, `system` or `image`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GenerateInput {
    pub role: String,
    pub value: Value,
}

/// A proposed explicit schema migration. Apply `node` with graph's SetNode only after showing
/// the warnings; migrations never silently discard stale parameters in the live document.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeMigration {
    pub node: Node,
    pub warnings: Vec<String>,
}

/// What [`NodeKind::validate_instance`] does unless a kind says otherwise, for one that only adds
/// to it.
pub(crate) fn validated<K: NodeKind + ?Sized>(kind: &K, node: &Node, ready: bool) -> Result<crate::ResolvedParams, Error> {
    let descriptor = kind.resolve_instance(node)?;
    if node.inputs != descriptor.inputs || node.outputs != descriptor.outputs {
        return Err(invalid("node ports do not match its instance descriptor"));
    }
    // The contract (#162) decides what is submitted: hidden or disabled values never are.
    // This is instance_contract on the descriptor already resolved; a kind overriding
    // instance_contract must override this too (generation does).
    let contract = kind.contract(&descriptor);
    contract.validate(&descriptor)?;
    contract.resolve(&node.params, ready)?.into_resolved(ready)
}

pub trait NodeKind: Send + Sync {
    fn descriptor(&self) -> &NodeDescriptor;
    /// Runtime-only identity of an immutable definition snapshot. It is not a serialized
    /// parameter identity or a caller-created capability. Legacy kinds have none.
    fn definition_snapshot(&self) -> Option<[u8; 32]> {
        None
    }
    /// The catalog entry of the model `node` selects, recorded with each of its jobs. `None` for
    /// a kind whose model isn't chosen from the catalog.
    fn catalog_entry(&self, _node: &Node) -> Option<nodecraft_graph::CatalogEntry> {
        None
    }
    /// Static palette metadata only. Instance consumers call resolve_instance().
    fn instance<'a>(&'a self, _node: &Node) -> Result<Cow<'a, NodeDescriptor>, Error> {
        Ok(Cow::Borrowed(self.descriptor()))
    }
    /// Validates detached input before invoking a dynamic kind, then validates its descriptor
    /// before callers clone schema/ports. UI, MCP and planning use this checked entry point.
    fn resolve_instance<'a>(&'a self, node: &Node) -> Result<Cow<'a, NodeDescriptor>, Error> {
        node.validate_payload()?;
        let descriptor = self.instance(node)?;
        descriptor.validate()?;
        if node.kind != descriptor.id || descriptor.id != self.descriptor().id {
            return Err(invalid("instance descriptor changed its node kind"));
        }
        Ok(descriptor)
    }
    fn validate_instance(&self, node: &Node, ready: bool) -> Result<crate::ResolvedParams, Error> {
        validated(self, node, ready)
    }
    fn instantiate_instance(&self, id: NodeId, config: BTreeMap<String, Value>, supplied: &ParamValues) -> Result<Node, Error> {
        self.descriptor().validate()?;
        let mut node = Node::new(id, &self.descriptor().id);
        node.config = config;
        let descriptor = self.resolve_instance(&node)?;
        node.params = descriptor.params.resolve(supplied, false)?.values;
        node.inputs = descriptor.inputs.clone();
        node.outputs = descriptor.outputs.clone();
        node.validate_payload()?;
        Ok(node)
    }
    /// Kind-owned version migration. Unknown config keys must be retained. Callers use
    /// prepare_migration(), show warnings, and apply the returned node through SetNode.
    fn migrate(&self, _node: &Node) -> Result<Option<NodeMigration>, Error> {
        Ok(None)
    }
    fn prepare_migration(&self, node: &Node) -> Result<Option<NodeMigration>, Error> {
        node.validate_payload()?;
        let migration = self.migrate(node)?;
        if let Some(proposed) = &migration {
            if proposed.node.id != node.id || proposed.node.kind != node.kind {
                return Err(invalid("migration changed node identity"));
            }
            if proposed.warnings.len() > 256 || proposed.warnings.iter().any(|warning| warning.len() > 4096) {
                return Err(invalid("migration warnings exceed limits"));
            }
            self.validate_instance(&proposed.node, false)?;
        }
        Ok(migration)
    }
    /// The descriptor contract (#162) for `descriptor`, this kind's static descriptor or one of
    /// its instance descriptors. The default is implied by the descriptor; kinds override it to
    /// add port roles, wire bounds, modes and parameter rules.
    fn contract(&self, descriptor: &NodeDescriptor) -> crate::NodeContract {
        crate::NodeContract::derive(descriptor)
    }
    /// The checked contract of a stored node. CLI, MCP and UI describe nodes through this.
    fn instance_contract(&self, node: &Node) -> Result<crate::NodeContract, Error> {
        let descriptor = self.resolve_instance(node)?;
        let contract = self.contract(&descriptor);
        contract.validate(&descriptor)?;
        Ok(contract)
    }
    /// [`Self::instance_contract`] as the input hash of a generation card's result covers it: a
    /// change to it makes the card's finished results stale. Kinds leave out what doesn't change
    /// what the card makes.
    fn identity_contract(&self, node: &Node) -> Result<crate::NodeContract, Error> {
        self.instance_contract(node)
    }
    fn mode(&self, inputs: &[PortType]) -> Option<ModeId>;
    /// Dynamic kinds can override input compatibility using their per-instance config.
    fn instance_mode(&self, node: &Node, inputs: &[PortType]) -> Result<Option<ModeId>, Error> {
        self.resolve_instance(node)?;
        Ok(self.mode(inputs))
    }
    /// Why a quote can't price `node` beyond its models, when it spends money no catalog price
    /// covers (a ComfyUI workflow's partner nodes). Its step is then quoted as unpriced, never free.
    fn unpriced(&self, _node: &Node) -> Option<String> {
        None
    }
    /// Refuse an input problem already proven before upstream work is admitted. This is pure
    /// and conservative: unavailable values must not be treated as absent. The complete plan
    /// still runs after all inputs arrive. Legacy kinds need no partial-input implementation.
    fn check_known_inputs(&self, _ctx: &PreflightCtx<'_>) -> Result<(), Error> {
        Ok(())
    }
    /// How many jobs [`Self::plan`] makes for one run of `node` (one item, one variation), when
    /// that never depends on the values its inputs bring. A run counts and prices a step fed by
    /// another step with it, and refuses to plan another number. `None` where an input's value
    /// decides: the count is then known once the step before it is done.
    fn fixed_jobs(&self, _node: &Node) -> Option<usize> {
        None
    }
    fn plan(&self, ctx: &PlanCtx<'_>) -> Result<Vec<JobSpec>, Error>;
}

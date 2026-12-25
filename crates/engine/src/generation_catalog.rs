//! Paired immutable catalog/production-generation definitions (#465): one generation kind per
//! output the catalog's modes make (image; text since #84, 3D since #22, video since #559,
//! trained styles since #167, audio since #672),
//! each looked up by node kind.
use crate::{Session, commands::Resources, run_cmds::RunCatalog};
use nodecraft_catalog::Catalog;
use nodecraft_exec::admission::measure::{add, contract, mul, schema};
use nodecraft_graph::Node;
use nodecraft_nodes::{
    NodeContract, NodeKind,
    generation::{GenerationKind, GenerationMode, GenerationModel, GenerationRole, MODEL, RetiredValue, is_generation, kind_for},
};
use nodecraft_types::{Contract, Error, ErrorKind, Modality, ParamOwner, ParamValues};
use std::sync::Arc;
mod wiring;
pub use wiring::GenerationWiring;

const LIMIT: usize = nodecraft_exec::admission::MAX_WITNESS_BYTES;
#[derive(Clone)]
pub struct GenerationCatalog(Arc<Snapshot>);
struct Snapshot {
    catalog: RunCatalog,
    kinds: Vec<GenerationKind>,
}
/// The outputs that get a generation kind, in registration order.
const OUTPUTS: [Modality; 6] = [Modality::Image, Modality::Text, Modality::Mesh, Modality::Video, Modality::Style, Modality::Audio];
#[derive(Clone)]
pub struct GenerationCatalogStamp(RunCatalog);
impl GenerationCatalogStamp {
    /// Bind this runtime snapshot into a consumer preparation token, without exposing a
    /// replacement constructor or minting another identity.
    pub fn bind(&self, hash: &mut blake3::Hasher) {
        hash.update(b"nodecraft.generation-catalog.v1");
        hash.update(&self.0.definition_identity());
    }
}
impl PartialEq for GenerationCatalogStamp {
    fn eq(&self, other: &Self) -> bool {
        self.0.same_snapshot(&other.0)
    }
}
impl Eq for GenerationCatalogStamp {}
impl std::fmt::Debug for GenerationCatalogStamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GenerationCatalogStamp(..)")
    }
}
impl GenerationCatalog {
    pub fn builtin() -> Result<Self, Error> {
        Self::new(RunCatalog::new(Catalog::builtin()?)?)
    }
    pub fn new(catalog: RunCatalog) -> Result<Self, Error> {
        let identity = catalog.definition_identity();
        // A model with modes for both outputs is defined, and charged, once per kind.
        let mut charge = 0usize;
        let mut kinds = Vec::new();
        for output in OUTPUTS {
            let models = Self::admit(&catalog, output, &mut charge)?;
            // The image kind is always offered; another kind only once the catalog has a model
            // for it, so the palette never adds a card with nothing to choose (#84).
            match output {
                Modality::Image => kinds.push(GenerationKind::new(models, identity)?),
                _ if models.is_empty() => {}
                Modality::Text => kinds.push(GenerationKind::text(models, identity)?),
                Modality::Video => kinds.push(GenerationKind::video(models, identity)?),
                Modality::Style => kinds.push(GenerationKind::style(models, identity)?),
                Modality::Audio => kinds.push(GenerationKind::audio(models, identity)?),
                _ => kinds.push(GenerationKind::mesh(models, identity)?),
            }
        }
        Ok(Self(Arc::new(Snapshot { catalog, kinds })))
    }
    fn admit(catalog: &RunCatalog, output: Modality, charge: &mut usize) -> Result<Vec<GenerationModel>, Error> {
        // Four simultaneous schema owners (neutral model, instance layout, model contract,
        // validation/constructor copy) plus fixed per-model/mode/role shells. The existing
        // catalog owner is caller-owned; no deep copy precedes this aggregate reservation.
        for m in catalog.catalog().card_models().filter(|m| m.modes.iter().any(|mode| mode.output == output)) {
            // Admit validation/index scratch before model.validate allocates its indexes.
            *charge = add(*charge, add(64 * 1024, nodecraft_exec::admission::measure::scratch(&m.params)?)?)?;
            if *charge > LIMIT {
                return Err(Error::new(ErrorKind::Budget, "generation definitions exceed the 64 MiB logical metadata limit"));
            }
            m.validate()?;
            *charge = add(*charge, add(m.id.len(), add(m.provider.len(), m.provider_model.len())?)?)?;
            *charge = add(*charge, mul(4, schema(&m.params)?)?)?;
            if let Some(c) = &m.parameter_contract {
                *charge = add(*charge, mul(3, contract(c)?)?)?;
            }
            *charge = add(*charge, mul(2, schema(&m.hashed_params)?)?)?;
            // Bounded by the catalog; each keeps two sentences.
            *charge = add(*charge, mul(m.retired_values.len(), 4096)?)?;
            let mut ports = std::collections::BTreeSet::from(["prompt"]);
            for mode in m.modes.iter().filter(|mode| mode.output == output) {
                for role in &mode.inputs {
                    ports.insert(role.role.as_str());
                    if ports.len() > 256 {
                        return Err(Error::new(ErrorKind::Unsupported, "generation model has too many distinct input roles"));
                    }
                }
            }
            let names = ports.iter().try_fold(0usize, |n, name| add(n, name.len()))?;
            // Each declared mode lists the FULL union of ports, including explicit zeroes
            // for omitted roles. Charge this cross-product before creating ModeContract rows.
            let mode_ports = mul(m.modes.len(), add(mul(ports.len(), 256)?, names)?)?;
            *charge = add(*charge, mul(3, mode_ports)?)?;
            for mode in &m.modes {
                *charge = add(*charge, add(1024, add(mode.id.len(), mul(mode.inputs.len(), 1024)?)?)?)?;
                // Validated above: each listed setting is a distinct model setting.
                let listed = mode.params.iter().flatten().try_fold(0usize, |n, name| add(n, add(name.len(), 64)?))?;
                let audio = mode.audio.as_ref().map_or(0, |audio| audio.role.len().saturating_add(256));
                let audio = audio.saturating_add(mode.edit.as_ref().map_or(0, |edit| edit.role.len().saturating_add(256)));
                *charge = add(*charge, add(listed, audio)?)?;
            }
            if *charge > LIMIT {
                return Err(Error::new(ErrorKind::Budget, "generation definitions exceed the 64 MiB logical metadata limit"));
            }
        }
        let mut models = Vec::new();
        for m in catalog.catalog().card_models() {
            let modes: Vec<_> = m
                .modes
                .iter()
                .filter(|mode| mode.output == output)
                .map(|mode| {
                    Ok(GenerationMode {
                        id: nodecraft_nodes::ModeId::new(mode.id.clone())?,
                        inputs: mode
                            .inputs
                            .iter()
                            .map(|r| GenerationRole {
                                role: r.role.clone(),
                                modality: r.modality,
                                min: u16::from(r.min),
                                max: u16::from(r.max),
                                inline: r.inline,
                            })
                            .collect(),
                        params: mode.params.clone(),
                        audio: mode.audio.clone(),
                        edit: mode.edit.clone(),
                        document: mode.document.clone(),
                        reads: mode.reads.clone(),
                    })
                })
                .collect::<Result<_, Error>>()?;
            if modes.is_empty() {
                continue;
            }
            models.push(GenerationModel {
                id: m.id.clone(),
                provider: m.provider.clone(),
                remote: m.provider_model.clone(),
                parameters: m.parameter_contract.clone().unwrap_or_else(|| Contract::from_schema(m.id.clone(), ParamOwner::Model, m.params.clone())),
                modes,
                style_family: m.style_family.clone(),
                retired_values: m
                    .retired_values
                    .iter()
                    .map(|retired| RetiredValue {
                        param: retired.param.clone(),
                        value: retired.value.clone(),
                        replacement: retired.replacement.clone(),
                        notice: m.retired_value_notice(retired),
                        replaced: m.retired_value_replaced(retired),
                    })
                    .collect(),
                hashed_params: m.hashed_params.clone(),
            });
        }
        Ok(models)
    }
    /// The generation kind a node of `kind` belongs to.
    fn kind(&self, kind: &str) -> Result<&GenerationKind, Error> {
        self.0.kinds.iter().find(|k| kind_for(k.output()) == Some(kind)).ok_or_else(|| Error::new(ErrorKind::Unsupported, "not a catalog generation kind"))
    }
    /// Current paired resource. Commands retain stamp(), then recheck this pair and every
    /// targeted installed kind before publishing, even when Session revision is unchanged.
    pub fn current(resources: &Resources) -> Result<&Self, Error> {
        let snapshot = resources.require::<Self>()?;
        if !snapshot.matches(resources.require::<RunCatalog>()?) {
            return Err(Error::new(ErrorKind::InvalidInput, "generation catalog snapshot changed; refresh model selection"));
        }
        Ok(snapshot)
    }
    pub fn validate_instance_binding(&self, kind: &dyn NodeKind, node: &Node) -> Result<(), Error> {
        if !is_generation(&node.kind) {
            return Ok(());
        }
        node.validate_payload()?;
        self.validate_definition_binding(kind)
    }
    /// Constant-time runtime binding check; view caches use it without walking node values.
    pub fn validate_definition_binding(&self, kind: &dyn NodeKind) -> Result<(), Error> {
        if kind.definition_snapshot() != Some(self.0.catalog.definition_identity()) {
            return Err(Error::new(ErrorKind::InvalidInput, "generation definitions do not match current catalog snapshot"));
        }
        Ok(())
    }
    pub fn run_catalog(&self) -> RunCatalog {
        self.0.catalog.clone()
    }
    pub fn matches(&self, catalog: &RunCatalog) -> bool {
        self.0.catalog.same_snapshot(catalog)
    }
    pub fn stamp(&self) -> GenerationCatalogStamp {
        GenerationCatalogStamp(self.run_catalog())
    }
    /// Model `id` as a card of `kind` sees it; None when that kind has no such model.
    pub fn model(&self, kind: &str, id: &str) -> Option<&GenerationModel> {
        self.kind(kind).ok()?.model(id)
    }
    /// The setting of `node` that holds a choice its model's provider has switched off (#1221).
    pub fn retired_value(&self, node: &Node) -> Option<&RetiredValue> {
        self.kind(&node.kind).ok()?.retired_value(node)
    }
    /// The version of model `id`'s definition, as results record it.
    pub(crate) fn version(&self, kind: &str, id: &str) -> Option<String> {
        self.kind(kind).ok()?.entry(id).map(|entry| entry.version)
    }
    /// The first model `wanted` accepts, with its card kind: `first`'s models before the others'.
    pub(crate) fn find(&self, first: &str, wanted: impl Fn(&GenerationModel) -> bool) -> Option<(&'static str, &GenerationModel)> {
        let of = |own: bool| self.0.kinds.iter().filter(move |kind| (kind_for(kind.output()) == Some(first)) == own);
        of(true).chain(of(false)).find_map(|kind| Some((kind_for(kind.output())?, kind.models().find(|model| wanted(model))?)))
    }
    /// Every model a card of `kind` can select, by id.
    pub fn models(&self, kind: &str) -> impl Iterator<Item = &GenerationModel> {
        self.kind(kind).ok().into_iter().flat_map(GenerationKind::models)
    }
    /// This catalog with its plugin models (#174) replaced by `packages`' models: every model
    /// whose provider is a plugin's goes, and each package's join the rest. A package whose
    /// models the catalog can't hold (too many, or past its limits) is left out on its own, so
    /// it never takes the other packages' models with it.
    /// Models a server lists only fill what plugins leave, whichever was published first.
    pub(crate) fn with_plugin_models(&self, packages: Vec<Vec<nodecraft_catalog::ModelDescriptor>>) -> Result<Self, Error> {
        let prefix = nodecraft_plugin::id::PLUGIN_PREFIX;
        let is_listed = |m: &&nodecraft_catalog::ModelDescriptor| crate::model_catalogs::LISTED_PROVIDERS.contains(&m.provider.as_str());
        let mut listed: Vec<_> = self.0.catalog.catalog().models().filter(is_listed).cloned().collect();
        if !listed.is_empty() {
            listed.sort_by_key(crate::model_catalogs::rank);
            let (without, _) = self.with_listed_models(Vec::new())?;
            return Ok(without.with_plugin_models(packages)?.with_listed_models(listed)?.0);
        }
        let base: Vec<_> = self.0.catalog.catalog().models().filter(|m| !m.provider.starts_with(prefix)).cloned().collect();
        let build = |models: &[nodecraft_catalog::ModelDescriptor]| Self::new(RunCatalog::new(Catalog::from_models(models.iter().cloned())?)?);
        let all: Vec<_> = base.iter().cloned().chain(packages.iter().flatten().cloned()).collect();
        if let Ok(catalog) = build(&all) {
            return Ok(catalog);
        }
        let mut kept = base;
        for package in packages {
            let before = kept.len();
            kept.extend(package);
            if build(&kept).is_err() {
                kept.truncate(before);
            }
        }
        build(&kept)
    }
    /// This catalog with the models a server lists ([`crate::model_catalogs`]) replaced by `models`,
    /// in order, as many as it holds; and how many that is. The rest is untouched.
    pub(crate) fn with_listed_models(&self, models: Vec<nodecraft_catalog::ModelDescriptor>) -> Result<(Self, usize), Error> {
        let listed = crate::model_catalogs::LISTED_PROVIDERS;
        let base: Vec<_> = self.0.catalog.catalog().models().filter(|m| !listed.contains(&m.provider.as_str())).cloned().collect();
        let build = |n: usize| {
            let models = models.iter().take(n);
            Self::new(RunCatalog::new(Catalog::from_models(base.iter().chain(models).cloned())?)?)
        };
        if let Ok(catalog) = build(models.len()) {
            return Ok((catalog, models.len()));
        }
        // The most that fit; none always do.
        let (mut fits, mut fails) = (0usize, models.len());
        while fails.saturating_sub(fits) > 1 {
            let mid = fits.midpoint(fails);
            if build(mid).is_ok() { fits = mid } else { fails = mid }
        }
        Ok((build(fits)?, fits))
    }
    /// `kinds` with this catalog's generation kinds in place of the ones it has.
    pub(crate) fn rebind(&self, kinds: &nodecraft_nodes::Registry) -> Result<nodecraft_nodes::Registry, Error> {
        kinds.with_generation(self.0.kinds.clone())
    }
    pub fn registry(&self) -> Result<nodecraft_nodes::Registry, Error> {
        let mut kinds = nodecraft_nodes::Registry::builtins()?;
        for kind in &self.0.kinds {
            kinds.register_generation(kind.clone())?;
        }
        Ok(kinds)
    }
    pub fn is_model_selector(kind: &str, name: &str) -> bool {
        is_generation(kind) && name == MODEL
    }
    pub fn prepare_instance(&self, existing: &Node, destination: &str, values: &ParamValues) -> Result<Node, Error> {
        self.kind(&existing.kind)?.prepare_instance(existing, destination, values)
    }
    /// Capture only bounded incident port metadata once per target, borrowing the live canvas.
    /// This value is ephemeral; UI controllers retain stamp/IDs instead of this borrow.
    pub fn capture_wiring<'a>(
        &self,
        canvas: &'a nodecraft_graph::Canvas,
        kinds: &nodecraft_nodes::Registry,
        id: nodecraft_types::NodeId,
    ) -> Result<GenerationWiring<'a>, Error> {
        GenerationWiring::capture(canvas, kinds, id)
    }
    /// Borrow destination metadata for picker filtering; no Node/params/history copies.
    pub fn validate_destination_wiring(&self, kind: &str, wiring: &GenerationWiring<'_>, destination: &str, ready: bool) -> Result<(), Error> {
        let kind = self.kind(kind)?;
        let descriptor = kind.model_descriptor(destination).ok_or_else(|| Error::new(ErrorKind::Unsupported, "destination model is unavailable"))?;
        let contract = kind.model_contract(destination).ok_or_else(|| Error::new(ErrorKind::Unsupported, "destination model contract is unavailable"))?;
        wiring.validate(descriptor, contract, ready)
    }
    pub fn validate_wiring(&self, canvas: &nodecraft_graph::Canvas, kinds: &nodecraft_nodes::Registry, candidate: &Node, ready: bool) -> Result<(), Error> {
        let kind = self.kind(&candidate.kind)?;
        kind.validate_instance(candidate, ready)?;
        let contract = kind.instance_contract(candidate)?;
        let descriptor = kind.resolve_instance(candidate)?;
        GenerationWiring::capture(canvas, kinds, candidate.id)?.validate(&descriptor, &contract, ready)
    }
    pub fn instance_contract(&self, node: &Node) -> Result<NodeContract, Error> {
        self.kind(&node.kind)?.instance_contract(node)
    }
    pub(crate) fn install(&self, session: &mut Session) {
        session.swap_resource(Some(self.clone()));
        session.swap_resource(Some(self.run_catalog()));
    }
}
/// The one standard registry composition. Explicit custom registries remain caller-owned.
pub fn default_registry() -> Result<(nodecraft_nodes::Registry, GenerationCatalog), Error> {
    let snapshot = GenerationCatalog::builtin()?;
    Ok((snapshot.registry()?, snapshot))
}
/// Check immutable resource pairing and the selected installed definition before quote or
/// launch. Generic resource replacement cannot revive an old UI/migration/run stamp.
pub(crate) fn validate_plan(
    resources: &Resources,
    kinds: &nodecraft_nodes::Registry,
    canvas: &nodecraft_graph::Canvas,
    nodes: impl IntoIterator<Item = nodecraft_types::NodeId>,
) -> Result<(), Error> {
    let mut incoming: Option<Vec<&nodecraft_graph::Edge>> = None;
    for id in nodes {
        let node = canvas.nodes().get(&id).ok_or_else(|| Error::new(ErrorKind::NotFound, "planned node is missing"))?;
        if !is_generation(&node.kind) {
            continue;
        }
        let catalog = GenerationCatalog::current(resources)?;
        catalog.validate_instance_binding(kinds.get(&node.kind)?, node)?;
        if incoming.is_none() {
            // One borrowed index for this admission phase, not one full edge scan per node.
            // Reserve before allocating. Counts use <=256 borrowed port-name entries (32 KiB);
            // leave4 MiB of the existing16 MiB scratch ceiling for validation temporaries.
            // The entire index drops before pricing/admission uses its scratch phase.
            let bytes = add(
                std::mem::size_of::<Vec<&nodecraft_graph::Edge>>(),
                add(mul(canvas.edges().len(), std::mem::size_of::<&nodecraft_graph::Edge>())?, 32 * 1024)?,
            )?;
            if bytes > nodecraft_exec::admission::MAX_SCRATCH_BYTES.saturating_sub(4 * 1024 * 1024) {
                return Err(Error::new(ErrorKind::Budget, "generation wire admission exceeds scratch limit"));
            }
            let mut edges = Vec::new();
            edges.try_reserve_exact(canvas.edges().len()).map_err(|_| Error::new(ErrorKind::Budget, "generation wire index allocation refused"))?;
            edges.extend(canvas.edges().values());
            edges.sort_unstable_by_key(|edge| edge.to.node);
            incoming = Some(edges);
        }
        let edges = incoming.as_deref().ok_or_else(|| Error::new(ErrorKind::InvalidInput, "generation wire index is unavailable"))?;
        let start = edges.partition_point(|edge| edge.to.node < id);
        let end = edges.partition_point(|edge| edge.to.node <= id);
        let mut wires = std::collections::BTreeMap::new();
        for edge in edges.get(start..end).ok_or_else(|| Error::new(ErrorKind::InvalidInput, "generation wire range is invalid"))? {
            if !node.inputs.iter().any(|port| port.name == edge.to.port) {
                return Err(Error::new(ErrorKind::InvalidInput, "generation wire reaches an unavailable port"));
            }
            if wires.len() >= 256 && !wires.contains_key(edge.to.port.as_str()) {
                return Err(Error::new(ErrorKind::Budget, "too many generation input ports"));
            }
            let count = wires.entry(edge.to.port.as_str()).or_insert(0usize);
            *count = count.checked_add(1).ok_or_else(|| Error::new(ErrorKind::Budget, "generation wire count overflow"))?;
        }
        // Planning already validates actual endpoint types and the installed kind's hooks.
        // Recheck real wire readiness against the SAME immutable model contract without
        // cloning descriptors/values or substituting a local prompt for a required edge.
        let model = match node.params.get(MODEL) {
            Some(nodecraft_types::Value::Text(id)) => id,
            _ => return Err(Error::new(ErrorKind::InvalidInput, "no model is chosen; choose one on the card")),
        };
        if let Some(definition) = catalog.model(&node.kind, model).filter(|model| model.provider == "azure-openai") {
            // Resolve the same defaults, conditions and submission values as the generation
            // job, including when upstream media defers planning that job until later.
            let submitted = definition.parameters.resolve_selected(&node.params, true)?.submission()?;
            let deployment = if definition.remote == "nodecraft-deployment" {
                match submitted.get("deployment") {
                    Some(nodecraft_types::Value::Text(name)) => name.as_str(),
                    _ => "",
                }
            } else {
                definition.remote.as_str()
            };
            nodecraft_providers::llm::validate_azure_deployment(deployment).map_err(|error| Error::new(ErrorKind::InvalidInput, error.message))?;
        }
        // A model its provider has switched off is refused here, before anything is quoted or sent.
        let models = catalog.0.catalog.catalog();
        if let Some(definition) = models.get(model).filter(|definition| definition.retired(crate::calendar::today(resources))) {
            return Err(Error::new(ErrorKind::Unsupported, crate::calendar::notice(resources, models, definition).unwrap_or_default()));
        }
        let contract = catalog.kind(&node.kind)?.model_contract(model).ok_or_else(|| {
            Error::new(
                ErrorKind::Unsupported,
                match node.kind.as_str() {
                    nodecraft_nodes::generation::TEXT_KIND => "selected text model is unavailable",
                    nodecraft_nodes::generation::MESH_KIND => "selected 3D model is unavailable",
                    nodecraft_nodes::generation::VIDEO_KIND => "selected video model is unavailable",
                    nodecraft_nodes::generation::STYLE_KIND => "selected style trainer is unavailable",
                    nodecraft_nodes::generation::AUDIO_KIND => "selected audio model is unavailable",
                    _ => "selected image model is unavailable",
                },
            )
        })?;
        contract.resolve_mode(&wires, true)?;
    }
    Ok(())
}

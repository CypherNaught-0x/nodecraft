//! Turns a recipe back into cards: one generation card per model call, with source cards for the
//! inputs the project already has. Everything a recipe says is checked against the catalog and
//! the project first, exactly as a hand-made card is; nothing is fetched and nothing runs.
use super::{Input, Job, Recipe, Scalar, shown};
use crate::card_layout_cmds::{CARD_STEP, LOW_SOURCE_STEP, source_step};
use crate::commands::Context;
use crate::generation_catalog::GenerationCatalog;
use crate::history_cmds::source_kind;
use crate::library_browse_cmds::{Located, locate_all, short_label};
use crate::technique_cmds::derive;
use nodecraft_exec::planner::value_without_running;
use nodecraft_graph::{Canvas, Change, Changeset, Edge, Endpoint, JobSettings, Node, Position};
use nodecraft_nodes::generation::{GenerationModel, MODEL, PROMPT, is_generation};
use nodecraft_types::{Blake3, CanvasId, EdgeId, Error, ErrorKind, Integer, NodeId, Number, ParamControl, ParamValues, Unsigned, Value};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The distance between the source column and the cards.
const COLUMN: f32 = 400.0;
/// The most notes a rebuild reports.
const MAX_NOTES: usize = 24;

#[derive(Default)]
struct Notes(Vec<String>);
impl Notes {
    fn add(&mut self, note: String) {
        if self.0.len() < MAX_NOTES && !self.0.contains(&note) {
            self.0.push(note);
        }
    }
}

struct Builder<'a> {
    c: &'a Context<'a>,
    canvas: CanvasId,
    /// The first card's id; every other id is derived from it, so a replay makes the same ones.
    seed: NodeId,
    at: Position,
    /// How far below one another its source cards go.
    source_step: f32,
    located: HashMap<Blake3, Located>,
    /// Source cards made so far, by what they hold.
    sources: BTreeMap<String, (NodeId, String)>,
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    notes: Notes,
}

/// The change that rebuilds `recipe` with its first card at `at`, and what to tell the caller.
pub(super) fn changes(c: &Context<'_>, canvas: CanvasId, seed: NodeId, at: Position, recipe: &Recipe) -> Result<(Changeset, Json), Error> {
    let catalog = GenerationCatalog::current(c.resources)?;
    let target = c.document.canvases().get(&canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    if target.nodes().contains_key(&seed) {
        return Err(Error::new(ErrorKind::Conflict, "a new card id is already taken; choose a fresh id"));
    }
    let wants_media = recipe.jobs.iter().flat_map(|job| &job.inputs).any(|input| input.blake3.is_some());
    let located = if wants_media { locate_all(c.document) } else { HashMap::new() };
    let mut build = Builder {
        c,
        canvas,
        seed,
        at,
        source_step: source_step(target, LOW_SOURCE_STEP),
        located,
        sources: BTreeMap::new(),
        nodes: Vec::new(),
        edges: Vec::new(),
        notes: Notes::default(),
    };
    let mut placed = Vec::new();
    for job in &recipe.jobs {
        let Some((kind, model)) = find(catalog, job) else {
            build.notes.add(format!("{} isn\u{2019}t in this NodeCraft\u{2019}s catalog, so its card was left out", shown(&job.model)));
            continue;
        };
        let now = catalog.version(kind, &model.id);
        if job.catalog_version.as_ref().is_some_and(|then| now.as_ref() != Some(then)) {
            build.notes.add(format!("{} has changed since the image was made; check the card\u{2019}s settings", shown(&model.id)));
        }
        let id = if placed.is_empty() { seed } else { NodeId::from_bytes(derive(seed, "recipe card", placed.len())) };
        let row = placed.len() as f32;
        let mut wanted = Vec::new();
        for (name, stored) in &job.params {
            let spec = model.parameters.schema.params.iter().find(|spec| spec.name == *name);
            match spec.and_then(|spec| value(&spec.control, stored)) {
                Some(value) => wanted.push((name.clone(), value)),
                None => build.dropped(model, name),
            }
        }
        let prompt = job.inputs.iter().find(|input| input.role == PROMPT).and_then(|input| input.text.as_deref());
        let node = build.card(kind, model, prompt, wanted, id, Position { x: at.x, y: at.y + CARD_STEP * row })?;
        placed.push(json!({"id": id, "kind": kind, "model": model.id}));
        build.wire(&node, model, &job.inputs, &HashMap::new())?;
        build.nodes.push(node);
    }
    if placed.is_empty() {
        let named = recipe.models().into_iter().take(3).map(shown).collect::<Vec<_>>().join(", ");
        return Err(Error::new(ErrorKind::NotFound, format!("this NodeCraft\u{2019}s catalog has none of the recipe\u{2019}s models ({named})")));
    }
    let sources = build.sources.values().map(|(id, _)| id).collect::<Vec<_>>();
    let result = json!({"placed": placed, "sources": sources, "notes": build.notes.0});
    let canvas = build.canvas;
    let changes = build
        .nodes
        .into_iter()
        .map(|node| Change::AddNode { canvas, node })
        .chain(build.edges.into_iter().map(|edge| Change::Connect { canvas, edge }))
        .collect();
    Ok((Changeset::new(changes), result))
}

/// `make` with `base` and every setting in `wanted` it accepts, and the names of those it doesn't:
/// all of them at once, else each on its own, in their order. Fails only when `base` alone does.
pub(crate) fn fit(
    mut base: ParamValues,
    wanted: Vec<(String, Value)>,
    make: &dyn Fn(&ParamValues) -> Result<Node, Error>,
) -> Result<(Node, Vec<String>), Error> {
    let mut all = base.clone();
    all.extend(wanted.iter().cloned());
    if let Ok(made) = make(&all) {
        return Ok((made, Vec::new()));
    }
    let mut node = make(&base)?;
    let mut dropped = Vec::new();
    for (name, value) in wanted {
        let mut next = base.clone();
        next.insert(name.clone(), value);
        match make(&next) {
            Ok(made) => (node, base) = (made, next),
            Err(_) => dropped.push(name),
        }
    }
    Ok((node, dropped))
}

/// Outputs on the canvas that give a file a call used, by the role it was used in.
pub(crate) type Feeds = HashMap<(String, Blake3), (NodeId, String)>;

/// One recorded call as a card of its own, for a result of this project: its text is taken as it
/// was, and a file is wired from the output in `feeds` that gives it, where there is one.
pub(crate) struct Again<'a> {
    pub canvas: CanvasId,
    /// The new card's id.
    pub id: NodeId,
    pub at: Position,
    pub kind: &'static str,
    pub model: &'a GenerationModel,
    pub job: &'a JobSettings,
    /// The settings to use, in the model's order.
    pub settings: Vec<(String, Value)>,
    pub feeds: Feeds,
}

/// The files the Elements named in the prompt of `node` give it, once it is on `canvas`.
fn brought(canvas: &Canvas, kinds: &nodecraft_nodes::Registry, node: &Node) -> HashSet<Blake3> {
    let mut files = HashSet::new();
    for mention in nodecraft_exec::mentions::of(canvas, kinds, node) {
        let nodecraft_exec::mentions::Resolved::Element(id) = mention.resolved else { continue };
        let element = canvas.nodes().get(&id);
        match element.and_then(|element| value_without_running(kinds, element, nodecraft_nodes::element::REFERENCE)) {
            Some(Value::Media(asset)) => drop(files.insert(asset.hash)),
            Some(Value::List(items)) => files.extend(items.iter().filter_map(|item| if let Value::Media(asset) = item { Some(asset.hash) } else { None })),
            _ => {}
        }
    }
    files
}

/// What [`again`] made.
pub(crate) struct Made {
    /// The change that adds it.
    pub changes: Changeset,
    /// The source cards it needed.
    pub sources: Vec<NodeId>,
    /// The settings left out, by name.
    pub dropped: Vec<String>,
    pub notes: Vec<String>,
}

/// The change that adds the card `again` describes, with the source cards it needs.
pub(crate) fn again(c: &Context<'_>, again: Again<'_>) -> Result<Made, Error> {
    let Again { canvas, id, at, kind, model, job, settings, feeds } = again;
    let target = c.document.canvases().get(&canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    if target.nodes().contains_key(&id) {
        return Err(Error::new(ErrorKind::Conflict, "a new card id is already taken; choose a fresh id"));
    }
    let inputs: Vec<Input> = job
        .inputs
        .iter()
        .filter_map(|input| {
            let (text, asset) = match &input.value {
                Value::Text(text) => (Some(text.clone()), None),
                Value::Media(asset) => (None, Some(asset)),
                _ => return None,
            };
            Some(Input { role: input.role.clone(), text, blake3: asset.map(|asset| asset.hash), mime: asset.map(|asset| asset.mime.essence().to_owned()) })
        })
        .collect();
    let wants_media = inputs.iter().any(|input| input.blake3.is_some());
    let mut build = Builder {
        c,
        canvas,
        seed: id,
        at,
        source_step: source_step(target, LOW_SOURCE_STEP),
        located: if wants_media { locate_all(c.document) } else { HashMap::new() },
        sources: BTreeMap::new(),
        nodes: Vec::new(),
        edges: Vec::new(),
        notes: Notes::default(),
    };
    let prompt = inputs.iter().find(|input| input.role == PROMPT).and_then(|input| input.text.as_deref());
    let kinds = c.kinds.get(kind)?;
    let mut base = ParamValues::from([(MODEL.into(), Value::Text(model.id.clone()))]);
    base.extend(prompt.map(|text| (PROMPT.to_owned(), Value::Text(text.to_owned()))));
    let (mut node, dropped) = fit(base, settings, &|values| kinds.instantiate_instance(id, BTreeMap::new(), values))?;
    node.pos = at;
    // What an Element named in the prompt brings needs no wire: the new card names it too.
    let brought = brought(target, c.kinds, &node);
    let inputs: Vec<Input> = inputs.into_iter().filter(|input| input.blake3.is_none_or(|hash| !brought.contains(&hash))).collect();
    build.wire(&node, model, &inputs, &feeds)?;
    build.nodes.push(node);
    let sources = build.sources.values().map(|(id, _)| *id).collect();
    let changes = build
        .nodes
        .into_iter()
        .map(|node| Change::AddNode { canvas, node })
        .chain(build.edges.into_iter().map(|edge| Change::Connect { canvas, edge }))
        .collect();
    Ok(Made { changes: Changeset::new(changes), sources, dropped, notes: build.notes.0 })
}

/// The catalog model a recorded call names: by the catalog's id, else by the provider's name.
fn find<'a>(catalog: &'a GenerationCatalog, job: &Job) -> Option<(&'static str, &'a GenerationModel)> {
    if !is_generation(&job.kind) {
        return None;
    }
    let of = |wanted: &dyn Fn(&GenerationModel) -> bool| {
        catalog.find(&job.kind, |model| model.provider == job.provider && wanted(model)).filter(|(kind, _)| *kind == job.kind)
    };
    of(&|model| model.id == job.model).or_else(|| of(&|model| job.provider_model.as_ref() == Some(&model.remote)))
}

/// A stored setting as the model's control takes it; `None` when it is another type.
fn value(control: &ParamControl, stored: &Scalar) -> Option<Value> {
    Some(match (control, stored) {
        (ParamControl::Toggle, Scalar::Bool(on)) => Value::Bool(*on),
        (ParamControl::Slider { .. }, Scalar::Number(n)) => Value::Number(Number::new(*n).ok()?),
        (ParamControl::Slider { .. }, Scalar::Unsigned(n)) => Value::Number(Number::new(*n as f64).ok()?),
        (ParamControl::Slider { .. }, Scalar::Integer(n)) => Value::Number(Number::new(*n as f64).ok()?),
        (ParamControl::Integer { .. }, Scalar::Integer(n)) => Value::Integer(Integer(*n)),
        (ParamControl::Integer { .. }, Scalar::Unsigned(n)) => Value::Integer(Integer(i64::try_from(*n).ok()?)),
        (ParamControl::Unsigned { .. } | ParamControl::Seed { .. }, Scalar::Unsigned(n)) => Value::Unsigned(Unsigned(*n)),
        (ParamControl::Text { .. } | ParamControl::Choice { .. } | ParamControl::Color, Scalar::Text(text)) => Value::Text(text.clone()),
        _ => return None,
    })
}

impl Builder<'_> {
    /// A card of `kind` on `model` with the call's prompt and every setting the model accepts.
    fn card(
        &mut self,
        kind: &str,
        model: &GenerationModel,
        prompt: Option<&str>,
        wanted: Vec<(String, Value)>,
        id: NodeId,
        pos: Position,
    ) -> Result<Node, Error> {
        let kinds = self.c.kinds.get(kind)?;
        let mut supplied = ParamValues::new();
        supplied.insert(MODEL.into(), Value::Text(model.id.clone()));
        if let Some(text) = prompt {
            supplied.insert(PROMPT.into(), Value::Text(text.to_owned()));
        }
        let (mut node, dropped) = fit(supplied, wanted, &|values| kinds.instantiate_instance(id, BTreeMap::new(), values))?;
        for name in dropped {
            self.dropped(model, &name);
        }
        node.pos = pos;
        Ok(node)
    }

    fn dropped(&mut self, model: &GenerationModel, name: &str) {
        let label = model.parameters.schema.params.iter().find(|spec| spec.name == name).map_or(name, |spec| &spec.label);
        self.notes.add(format!("the setting \u{201c}{}\u{201d} doesn\u{2019}t fit {} and was left out", shown(label), shown(&model.id)));
    }

    /// Wires the call's inputs into `node`: from the outputs in `feeds` that give them already,
    /// else from source cards holding what the project has.
    fn wire(&mut self, node: &Node, model: &GenerationModel, inputs: &[Input], feeds: &Feeds) -> Result<(), Error> {
        let mut order: BTreeMap<&str, u32> = BTreeMap::new();
        for input in inputs {
            if input.role == PROMPT && input.text.is_some() {
                continue;
            }
            let Some(port) = node.inputs.iter().find(|port| port.name == input.role) else {
                self.notes.add(format!("{} has no input \u{201c}{}\u{201d} now", shown(&model.id), shown(&input.role)));
                continue;
            };
            let fed = input.blake3.and_then(|hash| feeds.get(&(input.role.clone(), hash)).cloned());
            let source = if fed.is_some() { fed } else { self.source(input, port.port_type.modality)? };
            let Some((source, output)) = source else { continue };
            let next = order.entry(input.role.as_str()).or_insert(0);
            self.edges.push(Edge {
                id: EdgeId::from_bytes(derive(self.seed, "recipe wire", self.edges.len())),
                from: Endpoint { node: source, port: output },
                to: Endpoint { node: node.id, port: port.name.clone() },
                order: *next,
            });
            *next = next.saturating_add(1);
        }
        Ok(())
    }

    /// The source card for `input`, made once however many calls use it. `None`, with a note,
    /// when the project doesn't have the file.
    fn source(&mut self, input: &Input, wanted: nodecraft_types::Modality) -> Result<Option<(NodeId, String)>, Error> {
        let role = shown(&input.role);
        let (key, modality, value, title) = match (&input.text, &input.blake3) {
            (Some(text), _) => (format!("text {text}"), nodecraft_types::Modality::Text, Value::Text(text.clone()), String::new()),
            (None, Some(hash)) => {
                let Some(found) = self.located.get(hash).filter(|_| self.c.assets.contains(hash)) else {
                    self.notes.add(format!("the file used as \u{201c}{role}\u{201d} isn\u{2019}t in this project; add it and wire it in"));
                    return Ok(None);
                };
                let title = if found.titled { short_label(&found.label) } else { String::new() };
                (hash.to_string(), found.kind, Value::Media(found.asset.clone()), title)
            }
            (None, None) => return Ok(None),
        };
        if modality != wanted {
            self.notes.add(format!("the input \u{201c}{role}\u{201d} takes another kind of file now; wire it in yourself"));
            return Ok(None);
        }
        if let Some(made) = self.sources.get(&key) {
            return Ok(Some(made.clone()));
        }
        let (kind, parameter) = source_kind(modality)?;
        let count = self.sources.len();
        let id = NodeId::from_bytes(derive(self.seed, "recipe source", count));
        let supplied: ParamValues = [(parameter.to_owned(), value)].into();
        let mut node = self.c.kinds.get(kind)?.instantiate_instance(id, BTreeMap::new(), &supplied)?;
        node.pos = Position { x: self.at.x - COLUMN, y: self.at.y + self.source_step * count as f32 };
        node.title = title;
        let output = node.outputs.first().map(|port| port.name.clone()).ok_or_else(|| Error::new(ErrorKind::Internal, "the source card has no output"))?;
        self.nodes.push(node);
        self.sources.insert(key, (id, output.clone()));
        Ok(Some((id, output)))
    }
}

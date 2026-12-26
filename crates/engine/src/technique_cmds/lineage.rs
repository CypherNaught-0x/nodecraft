//! What a new version has to do with the one before it: which card each of the older version's
//! copies was made from, which ports and parameters are the same ones under another name, and what
//! changed (`docs/decisions/2026-12-22-publishing-a-technique.md`).
use super::{Built, TechniqueUse};
use crate::commands::Context;
use nodecraft_graph::{Canvas, CanvasKind, Node, Project, Technique, TechniqueParam, TechniquePort};
use nodecraft_nodes::technique;
use nodecraft_types::{CanvasId, NodeId, ParamSpec, TechniqueId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Most placed cards a check lists.
const MAX_USES: usize = 1000;

/// The id of `node`'s copy on the version `published`. It is derived from both, so the next
/// draft can tell which card each copy was made from without the file saying so.
pub(super) fn copy_id(published: CanvasId, node: NodeId) -> NodeId {
    let mut hash = blake3::Hasher::new_derive_key("nodecraft technique origins 2026-12-22");
    hash.update(published.as_bytes());
    hash.update(node.as_bytes());
    let mut bytes = [0; 16];
    if let Some(head) = hash.finalize().as_bytes().first_chunk::<16>() {
        bytes = *head;
    }
    NodeId::from_bytes(bytes)
}

/// The latest version of a technique still in the project, seen from a canvas it could be
/// published from again.
pub(super) struct Last<'a> {
    pub canvas: &'a Canvas,
    pub info: &'a Technique,
    /// The card on that canvas each of the version's copies was made from.
    origins: BTreeMap<NodeId, NodeId>,
}

impl<'a> Last<'a> {
    pub fn of(document: &'a Project, technique: TechniqueId, source: &Canvas) -> Option<Self> {
        let (canvas, info) = document
            .canvases()
            .values()
            .filter_map(|canvas| Some((canvas, canvas.technique_info()?)))
            .filter(|(_, info)| info.id == technique && !info.retired)
            .max_by_key(|(_, info)| info.version)?;
        let mut origins: BTreeMap<NodeId, NodeId> = BTreeMap::new();
        for id in source.nodes().keys() {
            let copy = copy_id(canvas.id(), *id);
            if canvas.nodes().contains_key(&copy) {
                origins.insert(copy, *id);
            }
        }
        if origins.is_empty() {
            // Published before copies' ids said where they came from: a card is the same one when
            // nothing else is of its kind, with its title, where it stood.
            type Place<'n> = (&'n str, &'n str, u32, u32);
            let place = |node: &'_ Node| (node.pos.x.to_bits(), node.pos.y.to_bits());
            let mut seen: BTreeMap<Place<'_>, Option<NodeId>> = BTreeMap::new();
            for node in source.nodes().values() {
                let (x, y) = place(node);
                seen.entry((&node.kind, &node.title, x, y)).and_modify(|one| *one = None).or_insert(Some(node.id));
            }
            for node in canvas.nodes().values() {
                let (x, y) = place(node);
                if let Some(id) = seen.get_mut(&(node.kind.as_str(), node.title.as_str(), x, y)).and_then(Option::take) {
                    origins.insert(node.id, id);
                }
            }
        }
        Some(Self { canvas, info, origins })
    }

    /// The card a copy was made from, if it is still on the canvas.
    pub fn origin(&self, copy: NodeId) -> Option<NodeId> {
        self.origins.get(&copy).copied()
    }
}

/// The keys to store for what is called `named`, each with the key it asked for: none at all while
/// the names alone give the same ones.
fn stored(named: &[(&str, Option<&str>)]) -> Vec<Option<String>> {
    let plain = technique::keys(named.iter().map(|(name, _)| (*name, None)));
    let wanted = technique::keys(named.iter().copied());
    if plain == wanted { vec![None; named.len()] } else { wanted.into_iter().map(Some).collect() }
}

/// Leaves out the keys that say nothing the names don't. Those that stay are what lets cards
/// upgraded to this version keep their wires and values where something was renamed.
pub(super) fn settle_keys(inputs: &mut [TechniquePort], outputs: &mut [TechniquePort], params: &mut [TechniqueParam]) {
    for ports in [inputs, outputs] {
        let keys = stored(&ports.iter().map(|port| (port.name.as_str(), port.key.as_deref())).collect::<Vec<_>>());
        for (port, key) in ports.iter_mut().zip(keys) {
            port.key = key;
        }
    }
    let keys = stored(&params.iter().map(|param| (param.name.as_str(), param.key.as_deref())).collect::<Vec<_>>());
    for (param, key) in params.iter_mut().zip(keys) {
        param.key = key;
    }
}

/// Which list of a Technique something is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TechniquePart {
    Name,
    Description,
    Category,
    Tags,
    Inputs,
    Outputs,
    Params,
    /// The cards it is made of.
    Cards,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TechniqueChangeKind {
    Added,
    Removed,
    Renamed,
    /// It takes or gives another type now, or a setting no longer takes a value it had.
    Retyped,
    /// The cards inside, or how they are wired.
    Edited,
}

/// One difference between the version a check describes and the last one.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TechniqueChange {
    pub part: TechniquePart,
    pub change: TechniqueChangeKind,
    pub message: String,
    /// How many placed cards lose a wire or a value of their own when they are upgraded.
    pub affected: usize,
}

/// The first cards that run `technique` on the project's own canvases.
pub(crate) fn uses(document: &Project, technique: TechniqueId) -> Vec<TechniqueUse> {
    placed(document, technique).map(|(canvas, node, pinned)| TechniqueUse { canvas, node: node.id, version: pinned.version }).take(MAX_USES).collect()
}

/// All of them, each with the interface it pins.
pub(crate) fn placed(document: &Project, id: TechniqueId) -> impl Iterator<Item = (CanvasId, &Node, technique::Interface)> {
    document
        .canvases()
        .values()
        .filter(|canvas| canvas.kind() == CanvasKind::Canvas)
        .flat_map(|canvas| canvas.nodes().values().map(|node| (canvas.id(), node)))
        .filter(|(_, node)| node.kind == technique::ID)
        .filter_map(move |(canvas, node)| Some((canvas, node, technique::interface(node).ok().filter(|pinned| pinned.technique == id)?)))
}

/// The placed cards something happens to, as the subject of a sentence.
fn using(n: usize) -> String {
    if n == 1 { "1 card using this Technique has".into() } else { format!("{n} cards using this Technique have") }
}

/// `n` cards.
fn cards(n: usize) -> String {
    if n == 1 { "1 card".into() } else { format!("{n} cards") }
}

/// How many wires into or out of placed cards, and values of their own, each key carries.
#[derive(Default)]
struct Carried {
    inputs: BTreeMap<String, usize>,
    outputs: BTreeMap<String, usize>,
    params: BTreeMap<String, usize>,
    /// The values that the setting of that key no longer takes.
    refused: BTreeMap<String, usize>,
}

impl Carried {
    /// `now` is what the settings are to be, by key.
    fn of(document: &Project, technique: TechniqueId, now: &BTreeMap<String, ParamSpec>) -> Self {
        let mut found = Self::default();
        let mut placed_on: BTreeMap<CanvasId, BTreeSet<NodeId>> = BTreeMap::new();
        for (canvas, node, pinned) in placed(document, technique) {
            placed_on.entry(canvas).or_default().insert(node.id);
            for (name, value) in &node.params {
                if pinned.params.iter().any(|spec| &spec.name == name && spec.default.as_ref() != Some(value)) {
                    *found.params.entry(name.clone()).or_default() += 1;
                }
                if now.get(name).is_some_and(|spec| spec.control.validate_value(value).is_err()) {
                    *found.refused.entry(name.clone()).or_default() += 1;
                }
            }
        }
        for (canvas, nodes) in placed_on {
            let mut into = BTreeSet::new();
            let mut out_of = BTreeSet::new();
            for edge in document.canvases().get(&canvas).into_iter().flat_map(|canvas| canvas.edges().values()) {
                if nodes.contains(&edge.to.node) {
                    into.insert((edge.to.node, edge.to.port.as_str()));
                }
                if nodes.contains(&edge.from.node) {
                    out_of.insert((edge.from.node, edge.from.port.as_str()));
                }
            }
            for (_, port) in into {
                *found.inputs.entry(port.to_owned()).or_default() += 1;
            }
            for (_, port) in out_of {
                *found.outputs.entry(port.to_owned()).or_default() += 1;
            }
        }
        found
    }
}

/// What the version `built` describes would change since the last one, what upgrading placed cards
/// loses first. Things are the same when they have the same key, as an upgrade sees them.
pub(super) fn changes(c: &Context<'_>, source: &Canvas, last: &Last<'_>, built: &Built) -> Vec<TechniqueChange> {
    let (old, new) = (technique::param_keys(&last.info.params), technique::param_keys(&built.params));
    let settings = built.params.iter().zip(&new).filter_map(|(param, key)| {
        let node = source.nodes().get(&param.node)?;
        let instance = c.kinds.get(&node.kind).and_then(|kind| kind.resolve_instance(node)).ok()?;
        let mut spec = instance.params.params.iter().find(|spec| spec.name == param.param)?.clone();
        // What a card upgraded to this version gets, as `technique::interface_of` has it.
        spec.default = node.params.get(&param.param).cloned().or(spec.default);
        Some((key.clone(), spec))
    });
    let settings: BTreeMap<String, ParamSpec> = settings.collect();
    let carried = Carried::of(c.document, last.info.id, &settings);
    let mut found = Vec::new();
    let mut say = |part, change, message: String, affected| found.push(TechniqueChange { part, change, message, affected });
    for (part, noun, before, now, carried) in [
        (TechniquePart::Inputs, "input", &last.info.inputs, &built.inputs, &carried.inputs),
        (TechniquePart::Outputs, "output", &last.info.outputs, &built.outputs, &carried.outputs),
    ] {
        let (old, new) = (technique::port_keys(before), technique::port_keys(now));
        for (port, key) in before.iter().zip(&old) {
            let affected = carried.get(key).copied().unwrap_or(0);
            let lost =
                |message: String| if affected == 0 { message } else { format!("{message} {} a wire on it; upgrading takes that wire off.", using(affected)) };
            match new.iter().position(|at| at == key).and_then(|at| now.get(at)) {
                None => say(part, TechniqueChangeKind::Removed, lost(format!("The {noun} “{}” is gone.", port.name)), affected),
                Some(same) if same.port_type != port.port_type => {
                    say(part, TechniqueChangeKind::Retyped, lost(format!("The {noun} “{}” is another kind of media now.", same.name)), affected);
                }
                Some(same) if same.name != port.name => {
                    let message = format!("The {noun} “{}” is called “{}” now. Its wires stay.", port.name, same.name);
                    say(part, TechniqueChangeKind::Renamed, message, 0);
                }
                Some(_) => {}
            }
        }
        for port in now.iter().zip(&new).filter(|(_, key)| !old.contains(key)).map(|(port, _)| port) {
            say(part, TechniqueChangeKind::Added, format!("New {noun}: “{}”.", port.name), 0);
        }
    }
    for (param, key) in last.info.params.iter().zip(&old) {
        // Its provider may have switched off the choice a card is on. Nothing is chosen for anyone unsaid.
        let refused = carried.refused.get(key).copied().unwrap_or(0);
        match new.iter().position(|at| at == key).and_then(|at| built.params.get(at)) {
            None => {
                let affected = carried.params.get(key).copied().unwrap_or(0);
                let mut message = format!("The setting “{}” is gone.", param.name);
                if affected > 0 {
                    message.push_str(&format!(" {} another value for it; upgrading drops that.", using(affected)));
                }
                say(TechniquePart::Params, TechniqueChangeKind::Removed, message, affected);
            }
            Some(same) => {
                if refused > 0 {
                    let gets = settings.get(key).and_then(|spec| super::draft::shown(&spec.control, spec.default.as_ref()));
                    let gets = gets.map_or_else(|| "leaves it empty".to_owned(), |value| format!("sets it to “{value}”"));
                    let message = format!("The setting “{}” no longer takes the value {} for it; upgrading {gets}.", same.name, using(refused));
                    say(TechniquePart::Params, TechniqueChangeKind::Retyped, message, refused);
                }
                if same.name != param.name {
                    let stays = if refused == 0 { "Its value stays." } else { "Other values stay." };
                    let message = format!("The setting “{}” is called “{}” now. {stays}", param.name, same.name);
                    say(TechniquePart::Params, TechniqueChangeKind::Renamed, message, 0);
                }
            }
        }
    }
    for param in built.params.iter().zip(&new).filter(|(_, key)| !old.contains(key)).map(|(param, _)| param) {
        say(TechniquePart::Params, TechniqueChangeKind::Added, format!("New setting: “{}”.", param.name), 0);
    }
    if let Some(message) = edited(source, last, &built.nodes) {
        say(TechniquePart::Cards, TechniqueChangeKind::Edited, message, 0);
    }
    let (mut first, rest): (Vec<_>, Vec<_>) = found.into_iter().partition(|change| change.affected > 0);
    first.extend(rest);
    first
}

/// What of a card's configuration a version has: not which key it runs on (#1272), or which result was chosen
/// on it (#1285).
fn own_config(node: &nodecraft_graph::Node) -> Vec<(&String, &nodecraft_types::Value)> {
    node.config.iter().filter(|(key, _)| *key != crate::named_keys::KEY_CONFIG && *key != nodecraft_exec::chosen::CHOSEN_CONFIG).collect()
}

/// What is different inside: cards added, taken away and changed, and their wires.
fn edited(source: &Canvas, last: &Last<'_>, nodes: &BTreeSet<NodeId>) -> Option<String> {
    let mut kept = BTreeSet::new();
    let (mut removed, mut changed) = (0usize, 0usize);
    for copy in last.canvas.nodes().values() {
        match last.origin(copy.id).filter(|id| nodes.contains(id)).and_then(|id| source.nodes().get(&id)) {
            Some(node) => {
                kept.insert(node.id);
                if node.kind != copy.kind || *super::published_params(source, node) != copy.params || own_config(node) != own_config(copy) {
                    changed = changed.saturating_add(1);
                }
            }
            None => removed = removed.saturating_add(1),
        }
    }
    let added = nodes.len().saturating_sub(kept.len());
    let mut said = Vec::new();
    for (n, verb) in [(added, "added"), (removed, "taken out"), (changed, "changed")] {
        if n > 0 {
            said.push(if said.is_empty() { format!("{} {verb}", cards(n)) } else { format!("{n} {verb}") });
        }
    }
    if said.is_empty() {
        // As text, so that they can be compared in any order.
        let wire = |from: Option<NodeId>, to: Option<NodeId>, edge: &nodecraft_graph::Edge| {
            format!("{from:?} {:?} {to:?} {:?} {}", edge.from.port, edge.to.port, edge.order)
        };
        let mut before: Vec<String> = last.canvas.edges().values().map(|edge| wire(last.origin(edge.from.node), last.origin(edge.to.node), edge)).collect();
        let inside = |edge: &&nodecraft_graph::Edge| nodes.contains(&edge.from.node) && nodes.contains(&edge.to.node);
        let mut now: Vec<String> = source.edges().values().filter(inside).map(|edge| wire(Some(edge.from.node), Some(edge.to.node), edge)).collect();
        before.sort();
        now.sort();
        return (before != now).then(|| "The cards inside are wired differently.".to_owned());
    }
    Some(format!("Inside: {}.", said.join(", ")))
}

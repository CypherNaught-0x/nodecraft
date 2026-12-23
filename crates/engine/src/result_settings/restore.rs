//! `history.restore_settings`: puts what a result was made with back on its card, or on a new card
//! beside it. One change, checked as the same edit by hand is, and nothing runs.
//!
//! The card's wires stay: what a wire brings isn't the card's to set. What no longer exists is left
//! out and named, and a model that is gone or switched off refuses the whole, because another
//! model's settings under its name would be a guess.
use super::values::{Kept, is_seed, kept};
use super::*;
use crate::recipe::rebuild::{Again, Feeds, Made, again, fit};
use crate::technique_cmds::derive;
use nodecraft_exec::planner::value_without_running;
use nodecraft_graph::{Canvas, Change, Changeset, Edge, Endpoint, Position};
use nodecraft_nodes::generation::{MAX_PROMPT_BYTES, MODEL, PROMPT, is_generation};
use nodecraft_nodes::{NodeContract, comfy_workflow, mention};
use nodecraft_types::{Blake3, EdgeId, IssueCode, ParamValues};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The settings of a workflow card's seed that make it stay as it is.
const FIXED: &str = "fixed";

/// What to put back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum What {
    /// The model, the prompt and the settings. A seed only if it was set on the card.
    #[default]
    Settings,
    /// The seed alone, whoever chose it.
    Seed,
    /// Both: what makes the same again, as far as the provider can.
    Both,
}

/// One recorded setting that wasn't put back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    pub name: String,
    pub label: String,
    pub why: String,
}

/// What a restore did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restored {
    /// The card that has the settings now.
    pub id: NodeId,
    /// What was changed on it, by name. Empty when it had them all already.
    pub changed: Vec<String>,
    pub left_out: Vec<LeftOut>,
    /// What else to know, as sentences.
    pub notes: Vec<String>,
    /// The cards added to hold inputs, for a new card.
    pub sources: Vec<NodeId>,
}

fn refuse(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::Unsupported, message)
}

/// The changes that put `what` of the call at `at` back, on its own card or on the `new` one.
pub(super) fn changes(c: &Context<'_>, at: Recorded, what: What, new: Option<(NodeId, Position)>) -> Result<(Changeset, Restored), Error> {
    let found = find(c, at)?;
    let Some(job) = found.job else {
        return Err(Error::new(ErrorKind::Conflict, "no settings were recorded with this result, so there is nothing to put back"));
    };
    let node = found.node;
    let canvas = c.document.canvases().get(&at.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
    let model = super::model(c, node, job);
    let kept = kept(node, job, model.map(|(_, model)| model));
    if !kept.iter().any(|kept| kept.seed.is_some()) && what == What::Seed {
        return Err(Error::new(ErrorKind::Conflict, "no seed was recorded with this result"));
    }
    if let Some((id, pos)) = new {
        if what == What::Seed {
            return Err(Error::new(ErrorKind::InvalidInput, "a new card takes the settings; choose settings or both"));
        }
        return if is_workflow(job) {
            workflow_copy(c, canvas, node, job, kept, what, id, pos)
        } else {
            new_card(c, canvas, node, job, model, kept, what, id, pos)
        };
    }
    let mut edit = Edit::new(c, canvas, node, job);
    if what == What::Seed {
        edit.seed(kept)?;
    } else if is_workflow(job) {
        if node.kind != comfy_workflow::ID {
            return Err(refuse("these settings belong to a ComfyUI workflow inside the Technique; open the Technique to change them"));
        }
        edit.workflow(kept, what)?;
    } else {
        let (kind, model) = model.ok_or_else(|| gone(job))?;
        if kind != node.kind {
            return Err(refuse(if is_generation(&node.kind) {
                format!("{} is for another kind of card; make a new card with these settings", name(c, model))
            } else {
                "these settings belong to a card inside the Technique; make a new card with them".to_owned()
            }));
        }
        edit.settings(model, kept, what)?;
    }
    edit.finish(at.canvas)
}

/// The model a result was made with isn't in the catalog: said by the name it was recorded under.
fn gone(job: &JobSettings) -> Error {
    let name = job.catalog.as_ref().map_or(job.model.as_str(), |entry| entry.model.as_str());
    let name = crate::recipe::shown(&crate::recipe::scrubbed(name).0);
    Error::new(ErrorKind::NotFound, format!("this NodeCraft\u{2019}s catalog has no model {name} any more, so its settings can\u{2019}t be put back"))
}

/// A model's name for a message.
fn name(c: &Context<'_>, model: &GenerationModel) -> String {
    let run = c.resources.get::<GenerationCatalog>().map(GenerationCatalog::run_catalog);
    run.as_ref().and_then(|run| run.catalog().get(&model.id)).map_or_else(|| model.id.clone(), |entry| crate::recipe::shown(&entry.label))
}

/// Refuses a model its provider has switched off, with what to use instead.
fn in_use(c: &Context<'_>, model: &GenerationModel) -> Result<(), Error> {
    let run = GenerationCatalog::current(c.resources)?.run_catalog();
    let entry = run.catalog().get(&model.id).filter(|entry| entry.retired(crate::calendar::today(c.resources)));
    match entry {
        Some(entry) => Err(refuse(crate::calendar::notice(c.resources, run.catalog(), entry).unwrap_or_else(|| format!("{} no longer runs", name(c, model))))),
        None => Ok(()),
    }
}

/// Which recorded settings to put back, and what is said about the rest.
struct Wanted {
    values: Vec<(String, Value)>,
    /// Settings to go back to their own default, because the run was given none.
    clear: Vec<String>,
    left_out: Vec<LeftOut>,
    notes: Vec<String>,
}

fn seed_note(chosen: Chosen) -> &'static str {
    match chosen {
        Chosen::Unknown => "This result doesn\u{2019}t say whether its seed was set or drawn, so the seed was left alone. Reuse this seed puts it back.",
        _ => "The seed was drawn for this result, so the card draws a new one. Reuse this seed keeps it.",
    }
}

/// What a restore of `what` takes from `kept`; `owner` names what the settings belong to.
fn wanted(kept: Vec<Kept>, what: What, owner: &str) -> Wanted {
    let mut wanted = Wanted { values: Vec::new(), clear: Vec::new(), left_out: Vec::new(), notes: Vec::new() };
    for kept in kept {
        if let Some(chosen) = kept.seed.filter(|chosen| what == What::Settings && *chosen != Chosen::Card) {
            // A workflow's seed has a mode of its own, which the result doesn't record.
            if chosen == Chosen::Run && kept.mode.is_none() {
                wanted.clear.push(kept.name);
            }
            let note = if kept.mode.is_some() {
                "The seed was chosen by the run, so the card\u{2019}s own was left alone. Reuse this seed keeps it."
            } else {
                seed_note(chosen)
            };
            if !wanted.notes.iter().any(|said| said == note) {
                wanted.notes.push(note.into());
            }
            continue;
        }
        if kept.spec.is_none() {
            let why = format!("{owner} no longer has this setting");
            wanted.left_out.push(LeftOut { label: kept.label(), name: crate::recipe::shown(&kept.name), why });
            continue;
        }
        if let Some(mode) = kept.mode {
            wanted.values.push((mode, Value::Text(FIXED.into())));
        }
        wanted.values.push((kept.name, kept.value));
    }
    wanted
}

/// Edits one card, by the rules `node.set_param` and `node.set_model` have.
struct Edit<'a> {
    c: &'a Context<'a>,
    canvas: &'a Canvas,
    node: &'a Node,
    job: &'a JobSettings,
    /// The card as it is to be.
    next: Node,
    left_out: Vec<LeftOut>,
    notes: Vec<String>,
}

impl<'a> Edit<'a> {
    fn new(c: &'a Context<'a>, canvas: &'a Canvas, node: &'a Node, job: &'a JobSettings) -> Self {
        Self { c, canvas, node, job, next: node.clone(), left_out: Vec::new(), notes: Vec::new() }
    }

    fn contract(&self) -> Result<NodeContract, Error> {
        let kind = self.c.kinds.get(&self.node.kind)?;
        if is_generation(&self.node.kind) {
            GenerationCatalog::current(self.c.resources)?.validate_instance_binding(kind, self.node)?;
        }
        kind.instance_contract(self.node)
    }

    /// Sets the wanted settings on the card, whose model stays. Each is refused or taken as
    /// `node.set_param` would.
    fn apply(&mut self, wanted: Wanted, owner: &str) -> Result<(), Error> {
        let Wanted { values, clear, left_out, notes } = wanted;
        self.left_out.extend(left_out);
        self.notes.extend(notes);
        let contract = self.contract()?;
        let node = self.node;
        let stored = contract.resolve(&node.params, false)?.issues;
        let retired = self.c.resources.get::<GenerationCatalog>().and_then(|catalog| catalog.retired_value(node)).map(|retired| retired.param.clone());
        let base: ParamValues = node.params.iter().filter(|(name, _)| !clear.contains(name)).map(|(name, value)| (name.clone(), value.clone())).collect();
        let labels = labels(&contract);
        let make = |values: &ParamValues| {
            let resolution = contract.resolve_with(values, false, crate::option_cmds::lookup(self.c.resources))?;
            let edited = |name: &str| values.contains_key(name) && values.get(name) != node.params.get(name);
            for issue in &resolution.issues {
                let edited = issue.param.as_deref().filter(|name| edited(name));
                if let Some(issue) = crate::option_cmds::refusing(std::slice::from_ref(issue), &stored, edited, retired.as_deref()) {
                    return Err(Error::new(ErrorKind::InvalidInput, issue.message.clone()));
                }
            }
            if resolution.params.iter().any(|state| !state.enabled && edited(&state.name)) {
                return Err(Error::new(ErrorKind::InvalidInput, "the setting isn\u{2019}t used with the others"));
            }
            let mut next = node.clone();
            next.params = values.clone();
            for state in resolution.params.iter().filter(|state| state.reset) {
                next.params.remove(&state.name);
            }
            Ok(next)
        };
        let (next, dropped) = fit(base, values, make)?;
        self.next = next;
        self.drop(dropped, &labels, owner);
        Ok(())
    }

    fn drop(&mut self, dropped: Vec<String>, labels: &BTreeMap<String, String>, owner: &str) {
        for name in dropped {
            let label = labels.get(&name).cloned().unwrap_or_else(|| words(&name));
            self.left_out.push(LeftOut { name, label, why: format!("{owner} doesn\u{2019}t take the value it had now") });
        }
    }

    /// The seed alone, on whatever model the card has now.
    fn seed(&mut self, kept: Vec<Kept>) -> Result<(), Error> {
        let contract = self.contract()?;
        let seeds: Vec<&ParamSpec> = specs(&contract).filter(|spec| is_seed(spec)).collect();
        let mut values = Vec::new();
        for kept in kept.into_iter().filter(|kept| kept.seed.is_some()) {
            // The card's model can have changed since: its seed then goes by the same name, or is
            // the only one it has.
            let same = specs(&contract).find(|spec| spec.name == kept.name && (kept.mode.is_some() || is_seed(spec)));
            let Some(target) = same.or(if let [only] = seeds.as_slice() { Some(only) } else { None }) else { continue };
            if let Some(mode) = kept.mode {
                values.push((mode, Value::Text(FIXED.into())));
            }
            values.push((target.name.clone(), kept.value));
        }
        if values.is_empty() {
            return Err(refuse("the card has no seed to set now"));
        }
        let asked = values.len();
        self.apply(Wanted { values, clear: Vec::new(), left_out: Vec::new(), notes: Vec::new() }, "The card\u{2019}s model")?;
        if self.left_out.len() == asked {
            return Err(refuse("the card\u{2019}s model doesn\u{2019}t take a seed this large, or doesn\u{2019}t use one with its other settings"));
        }
        Ok(())
    }

    fn workflow(&mut self, kept: Vec<Kept>, what: What) -> Result<(), Error> {
        let sent = self.job.inputs.iter().find(|input| input.role == comfy_workflow::WORKFLOW_ROLE).map(|input| &input.value);
        if sent != self.node.config.get(comfy_workflow::WORKFLOW) {
            self.notes.push("The workflow on the card has changed since, and stays as it is now.".into());
        }
        let mut wanted = wanted(kept, what, "The workflow");
        let mapping = comfy_workflow::mapping(self.node)?;
        let sent: BTreeSet<&String> = wanted.values.iter().map(|(name, _)| name).collect();
        let unset = mapping.params.iter().map(|param| &param.spec.name).filter(|name| !sent.contains(name) && param_unsent(self.job, &mapping, name));
        let unset: Vec<String> = unset.cloned().collect();
        wanted.clear.extend(unset);
        self.apply(wanted, "The workflow")?;
        self.files();
        Ok(())
    }

    fn settings(&mut self, model: &GenerationModel, kept: Vec<Kept>, what: What) -> Result<(), Error> {
        let owner = name(self.c, model);
        let mut wanted = wanted(kept, what, &owner);
        let same = matches!(self.node.params.get(MODEL), Some(Value::Text(id)) if *id == model.id);
        if same {
            // Not sent, so the card had no value of its own, unless the model has modes that leave
            // the setting out: then nothing is known about it.
            let known = |name: &str| model.modes.iter().all(|mode| mode.sends(name));
            let schema = model.parameters.schema.params.iter().map(|spec| &spec.name);
            wanted.clear.extend(schema.filter(|name| !self.job.params.contains_key(*name) && known(name)).cloned());
            self.apply(wanted, &owner)?;
        } else {
            in_use(self.c, model)?;
            self.change_model(model, wanted, &owner)?;
        }
        self.prompt(model)?;
        self.files();
        if !same {
            let catalog = GenerationCatalog::current(self.c.resources)?;
            catalog.validate_wiring(self.canvas, self.c.kinds, &self.next, false).map_err(|error| {
                refuse(format!("the card\u{2019}s wires don\u{2019}t fit {owner} ({}); make a new card with these settings", error.message))
            })?;
        }
        Ok(())
    }

    fn change_model(&mut self, model: &GenerationModel, wanted: Wanted, owner: &str) -> Result<(), Error> {
        let Wanted { values, left_out, mut notes, .. } = wanted;
        // Another model's card starts without the seed it had.
        let unknown = "This result doesn\u{2019}t say whether its seed was set or drawn, so the card draws a new one. Reuse this seed keeps it.";
        notes.iter_mut().filter(|note| *note == seed_note(Chosen::Unknown)).for_each(|note| *note = unknown.into());
        self.left_out.extend(left_out);
        self.notes.extend(notes);
        let catalog = GenerationCatalog::current(self.c.resources)?;
        let (c, node) = (self.c, self.node);
        catalog.validate_instance_binding(c.kinds.get(&node.kind)?, node)?;
        let make = |values: &ParamValues| {
            let next = catalog.prepare_instance(node, &model.id, values)?;
            taken(c, &next, values)?;
            Ok(next)
        };
        let (next, dropped) = fit(ParamValues::new(), values, make)?;
        self.next = next;
        let labels = model.parameters.schema.params.iter().map(|spec| (spec.name.clone(), crate::recipe::shown(&spec.label))).collect();
        self.drop(dropped, &labels, owner);
        Ok(())
    }

    /// The prompt, unless a wire brings it.
    fn prompt(&mut self, model: &GenerationModel) -> Result<(), Error> {
        let typed = model.modes.iter().flat_map(|mode| &mode.inputs).any(|role| role.role == PROMPT && role.inline);
        let then = prompt(self.job);
        let now = match self.node.params.get(PROMPT) {
            Some(Value::Text(text)) => text.as_str(),
            _ => "",
        };
        if self.canvas.edges().values().any(|edge| edge.to.node == self.node.id && edge.to.port == PROMPT) {
            if then.is_some() && self.wired_prompt().as_deref() != then {
                self.notes.push("The prompt comes from a wired card, which stays as it is, so this result\u{2019}s prompt wasn\u{2019}t put back.".into());
            }
            return Ok(());
        }
        let Some(then) = then.filter(|_| typed) else {
            if !now.is_empty() {
                self.notes.push("No prompt was recorded with this result, so the card\u{2019}s own was left alone.".into());
            }
            return Ok(());
        };
        if then.len() > MAX_PROMPT_BYTES {
            return Err(Error::new(ErrorKind::InvalidInput, "the recorded prompt is too long for a card"));
        }
        if now == then || self.written_out(now).as_deref() == Some(then) {
            return Ok(());
        }
        if !mention::tokens(now).is_empty() {
            self.notes.push("The prompt mentioned other cards; it is back with their text written out.".into());
        }
        self.next.params.insert(PROMPT.into(), Value::Text(then.to_owned()));
        Ok(())
    }

    /// `prompt` with the text of the cards it mentions, as a run would send it now.
    fn written_out(&self, prompt: &str) -> Option<String> {
        let mut texts: BTreeMap<NodeId, String> = BTreeMap::new();
        for id in mention::ids(prompt) {
            let node = self.canvas.nodes().get(&id)?;
            let port = nodecraft_exec::node_mentions::text_output(node)?;
            let Value::Text(text) = value_without_running(self.c.kinds, node, port)? else { return None };
            texts.insert(id, text);
        }
        if texts.is_empty() {
            return None;
        }
        mention::substitute(prompt, &texts.iter().map(|(id, text)| (*id, text.as_str())).collect()).ok()
    }

    /// The text a wire brings now, when it is a single one.
    fn wired_prompt(&self) -> Option<String> {
        let fed: Vec<_> = feeds(self.c, self.canvas, self.node.id).into_iter().filter(|feed| feed.port == PROMPT).collect();
        match fed.as_slice() {
            [Feed { value: Some(Value::Text(text)), .. }] => Some(text.clone()),
            _ => None,
        }
    }

    /// Says when the card's wires bring other files than this result was made from.
    fn files(&mut self) {
        let mut now = HashSet::new();
        for feed in feeds(self.c, self.canvas, self.node.id) {
            files(feed.value.as_ref(), &mut now);
        }
        let other = self.job.inputs.iter().any(|input| matches!(&input.value, Value::Media(asset) if !now.contains(&asset.hash)));
        if other {
            self.notes.push("The card\u{2019}s wires stay as they are, and bring other files than this result was made from.".into());
        }
    }

    /// The change from the card as it is, naming what is different.
    fn finish(self, canvas: CanvasId) -> Result<(Changeset, Restored), Error> {
        let Self { c, node, next, left_out, notes, .. } = self;
        let before = c.kinds.get(&node.kind)?.instance_contract(node)?;
        let after = c.kinds.get(&next.kind)?.instance_contract(&next)?;
        let default = |contract: &NodeContract, name: &str| specs(contract).find(|spec| spec.name == name).and_then(|spec| spec.default.clone());
        let labels = labels(&after);
        // As the card shows them: the model, the prompt, then its settings in their order.
        let order: Vec<&str> = specs(&after).map(|spec| spec.name.as_str()).collect();
        let place = |name: &String| match name.as_str() {
            MODEL => 0,
            PROMPT => 1,
            name => order.iter().position(|spec| *spec == name).map_or(usize::MAX, |at| at.saturating_add(2)),
        };
        let names: BTreeSet<&String> = node.params.keys().chain(next.params.keys()).collect();
        let mut names: Vec<&String> = names.into_iter().collect();
        names.sort_by_key(|name| place(name));
        let same_model = node.params.get(MODEL) == next.params.get(MODEL);
        let mut changed = Vec::new();
        let mut changes = Vec::new();
        for name in names {
            let (then, now) = (node.params.get(name), next.params.get(name));
            // A value that is the setting's own default anyway is no change.
            if then == now || then.cloned().or_else(|| default(&before, name)) == now.cloned().or_else(|| default(&after, name)) {
                continue;
            }
            // What another model has no setting for isn't something that was put back.
            if now.is_some() || same_model {
                changed.push(match name.as_str() {
                    MODEL => "Model".into(),
                    PROMPT => "Prompt".into(),
                    _ => labels.get(name).cloned().unwrap_or_else(|| words(name)),
                });
            }
            changes.push(Change::SetParam { canvas, id: node.id, name: name.clone(), value: now.cloned() });
        }
        if !same_model {
            changes = vec![Change::SetNode { canvas, node: next }];
        }
        let restored = Restored { id: node.id, changed, left_out, notes, sources: Vec::new() };
        Ok((Changeset::new(changes), restored))
    }
}

/// Whether the workflow setting `name` exists and wasn't sent with `job`.
fn param_unsent(job: &JobSettings, mapping: &comfy_workflow::Mapping, name: &str) -> bool {
    let values = job.inputs.iter().find(|input| input.role == comfy_workflow::VALUES_ROLE);
    let Some(Value::Text(values)) = values.map(|input| &input.value) else { return false };
    let sent: BTreeSet<String> =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(values).unwrap_or_default().into_iter().map(|(name, _)| name).collect();
    mapping.params.iter().find(|param| param.spec.name == name).is_some_and(|param| !sent.contains(&format!("{}.{}", param.node, param.input)))
}

/// Refuses a value in `values` that isn't on the list the host fetched for it, or that the others
/// switch off.
fn taken(c: &Context<'_>, node: &Node, values: &ParamValues) -> Result<(), Error> {
    let contract = c.kinds.get(&node.kind)?.instance_contract(node)?;
    let resolution = contract.resolve_with(&node.params, false, crate::option_cmds::lookup(c.resources))?;
    let bad = resolution.issues.iter().find(|issue| issue.code == IssueCode::NotAnOption && issue.param.as_ref().is_some_and(|name| values.contains_key(name)));
    if let Some(issue) = bad {
        return Err(Error::new(ErrorKind::InvalidInput, issue.message.clone()));
    }
    if resolution.params.iter().any(|state| !state.enabled && values.contains_key(&state.name)) {
        return Err(Error::new(ErrorKind::InvalidInput, "the setting isn\u{2019}t used with the others"));
    }
    Ok(())
}

fn specs(contract: &NodeContract) -> impl Iterator<Item = &ParamSpec> {
    contract.parameter_groups().flat_map(|group| &group.schema.params)
}

fn labels(contract: &NodeContract) -> BTreeMap<String, String> {
    specs(contract).map(|spec| (spec.name.clone(), crate::recipe::shown(&spec.label))).collect()
}

/// What one wire (or mention) brings to a card now.
struct Feed {
    port: String,
    from: (NodeId, String),
    value: Option<Value>,
}

fn feeds(c: &Context<'_>, canvas: &Canvas, id: NodeId) -> Vec<Feed> {
    let Ok(incoming) = nodecraft_exec::routing::incoming(canvas, c.kinds) else { return Vec::new() };
    let feeds = incoming.feeds.get(&id).map(Vec::as_slice).unwrap_or_default();
    feeds
        .iter()
        .map(|(port, _, from, output)| Feed {
            port: (*port).to_owned(),
            from: (*from, (*output).to_owned()),
            value: canvas.nodes().get(from).and_then(|node| value_without_running(c.kinds, node, output)),
        })
        .collect()
}

/// The files in `value`, one list deep.
fn files(value: Option<&Value>, out: &mut HashSet<Blake3>) {
    let items = match value {
        Some(Value::List(items)) => items.as_slice(),
        Some(value) => std::slice::from_ref(value),
        None => &[],
    };
    out.extend(items.iter().filter_map(|item| if let Value::Media(asset) = item { Some(asset.hash) } else { None }));
}

/// A new card on the recorded model, wired to what fed the old one where that still gives the same
/// file, else to source cards for the files the project has.
#[allow(clippy::too_many_arguments)]
fn new_card(
    c: &Context<'_>,
    canvas: &Canvas,
    node: &Node,
    job: &JobSettings,
    model: Option<(&'static str, &GenerationModel)>,
    kept: Vec<Kept>,
    what: What,
    id: NodeId,
    pos: Position,
) -> Result<(Changeset, Restored), Error> {
    let (kind, model) = model.ok_or_else(|| gone(job))?;
    in_use(c, model)?;
    let owner = name(c, model);
    let Wanted { values, mut left_out, mut notes, .. } = wanted(kept, what, &owner);
    for (chosen, said) in [
        (Chosen::Run, "The seed was drawn for this result, so the new card draws its own."),
        (Chosen::Unknown, "This result doesn\u{2019}t say whether its seed was set or drawn, so the new card draws its own."),
    ] {
        notes.iter_mut().filter(|note| *note == seed_note(chosen)).for_each(|note| *note = said.into());
    }
    let mut wired = Feeds::new();
    for feed in feeds(c, canvas, node.id) {
        if let Some(Value::Media(asset)) = &feed.value {
            wired.entry((feed.port, asset.hash)).or_insert(feed.from);
        }
    }
    let Made { changes, sources, dropped, notes: more } =
        again(c, Again { canvas: canvas.id(), id, at: pos, kind, model, job, settings: values, feeds: wired })?;
    let label =
        |name: &str| model.parameters.schema.params.iter().find(|spec| spec.name == name).map_or_else(|| words(name), |spec| crate::recipe::shown(&spec.label));
    left_out.extend(dropped.into_iter().map(|name| LeftOut { label: label(&name), name, why: format!("{owner} doesn\u{2019}t take the value it had now") }));
    notes.extend(more);
    if prompt(job).is_none() && job.inputs.is_empty() {
        notes.push("No prompt or inputs were stored with this result, so the new card has none.".into());
    }
    Ok((changes, Restored { id, changed: Vec::new(), left_out, notes, sources }))
}

/// A copy of a ComfyUI workflow card with the recorded values and the same wires.
#[allow(clippy::too_many_arguments)]
fn workflow_copy(
    c: &Context<'_>,
    canvas: &Canvas,
    node: &Node,
    job: &JobSettings,
    kept: Vec<Kept>,
    what: What,
    id: NodeId,
    pos: Position,
) -> Result<(Changeset, Restored), Error> {
    if node.kind != comfy_workflow::ID {
        return Err(refuse("these settings belong to a ComfyUI workflow inside the Technique; open the Technique to change them"));
    }
    if canvas.nodes().contains_key(&id) {
        return Err(Error::new(ErrorKind::Conflict, "a new card id is already taken; choose a fresh id"));
    }
    let mut edit = Edit::new(c, canvas, node, job);
    edit.workflow(kept, what)?;
    let Edit { next, left_out, notes, .. } = edit;
    let card = Node { id, pos, history: Vec::new(), active: None, tag: None, field: None, ..next };
    let mut changes = vec![Change::AddNode { canvas: canvas.id(), node: card }];
    let wires = canvas.edges().values().filter(|edge| edge.to.node == node.id).enumerate();
    changes.extend(wires.map(|(at, edge)| Change::Connect {
        canvas: canvas.id(),
        edge: Edge {
            id: EdgeId::from_bytes(derive(id, "settings wire", at)),
            from: edge.from.clone(),
            to: Endpoint { node: id, port: edge.to.port.clone() },
            order: edge.order,
        },
    }));
    Ok((Changeset::new(changes), Restored { id, changed: Vec::new(), left_out, notes, sources: Vec::new() }))
}

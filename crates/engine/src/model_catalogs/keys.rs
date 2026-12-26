//! Which LiteLLM key a card with a listed model runs on (#1282). A card says so in its config, as for
//! every provider with several keys ([`crate::named_keys`]); without a word it is the main key.
//!
//! - **When a model is given to a card**, by whatever command, and the card's key doesn't offer it,
//!   the same edit records one that does: the main one if it can, else the first in settings order
//!   ([`recording`]). A copy of a card keeps the key of that card. The session does this for every edit made here, so that one undo takes both
//!   back. Edits of other people in a shared project, undo and redo are left as they are.
//! - **When a run is asked for**, nothing is picked: who pays isn't decided there. A card whose key
//!   doesn't offer its model is refused before anything is sent, with the keys that do ([`wrong_keys`]).
//!
//! A published Technique never holds a choice of key, so its cards run on the main one. Where that
//! doesn't offer a model, the refusal says how to go on.
use super::{ACCOUNT, Known, Listed, State};
use crate::commands::Resources;
use crate::named_keys::{KEY_CONFIG, asked_of};
use crate::session::Session;
use nodecraft_exec::technique::Expanded;
use nodecraft_graph::{Canvas, CanvasKind, Change, Changeset, Node, Project};
use nodecraft_nodes::generation::MODEL;
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Most keys named in a refusal.
const MAX_NAMED: usize = 5;

fn model_of(node: &Node) -> Option<&str> {
    match node.params.get(MODEL) {
        Some(Value::Text(model)) => Some(model),
        _ => None,
    }
}

/// The key to record: a named one, or `None` for the main one.
type Choice = Option<String>;

/// Whether `document` has a card with the model and the key of `node`. Those of a Technique hold no choice.
fn copied(document: &Project, node: &Node) -> bool {
    let canvases = document.canvases().values().filter(|canvas| canvas.kind() != CanvasKind::Technique);
    let same = |other: &Node| model_of(other) == model_of(node) && asked_of(ACCOUNT, other) == asked_of(ACCOUNT, node);
    canvases.flat_map(|canvas| canvas.nodes().values()).any(same)
}

impl Listed {
    fn source(&self, key: Option<&str>) -> Option<&Known> {
        self.known.iter().find(|known| known.source.key.as_deref() == key)
    }

    /// The key to record on `node`, which was `before` this edit of `document`; `None` where its key stays.
    fn choice(&self, document: &Project, before: Option<&Node>, node: &Node) -> Option<Choice> {
        let model = model_of(node)?;
        let offers = self.offers.get(model)?;
        if before.is_some_and(|before| model_of(before) == Some(model)) {
            return None;
        }
        let asked = asked_of(ACCOUNT, node);
        if offers.contains(&asked) {
            return None;
        }
        let known = self.source(asked.as_deref());
        let unread = known.is_some_and(|known| known.models.is_none());
        let stays = match (&asked, before) {
            // A choice isn't given up while its server hasn't said what it offers.
            (Some(_), _) if unread => true,
            // Both were set by this edit.
            (Some(_), Some(before)) => before.config.get(KEY_CONFIG) != node.config.get(KEY_CONFIG),
            // A key that isn't here, or a copy of a card: it runs where that one does. A new card may have
            // its key from one with another model, as rows of a table do.
            (Some(_), None) => known.is_none() || copied(document, node),
            // Whatever the main server says later, a card given its model now can run on the key found.
            (None, None) => unread && copied(document, node),
            (None, Some(_)) => false,
        };
        if stays {
            return None;
        }
        // The main key is the first of the sources.
        offers.first().cloned()
    }

    /// Why `node` can't run on the key it has; `None` when it can, or when only the server can tell.
    /// `technique` is the name of the Technique that runs it; a row of a `sheet` has no card menu.
    fn refusal(&self, node: &Node, technique: Option<&str>, sheet: bool, label: &str) -> Option<String> {
        let offers = self.offers.get(model_of(node)?)?;
        let asked = asked_of(ACCOUNT, node);
        if offers.contains(&asked) {
            return None;
        }
        let known = self.source(asked.as_deref());
        // A named key that isn't here, or whose server didn't answer: setting it up, or the run, says more.
        if asked.is_some() && known.is_none_or(|known| known.models.is_none()) {
            return None;
        }
        let main = offers.contains(&None);
        let mut names: Vec<String> = offers.iter().flatten().take(MAX_NAMED).map(|name| format!("“{name}”")).collect();
        if offers.iter().flatten().count() > MAX_NAMED {
            names.push("others".into());
        }
        let keys = names.join(" or ");
        let whose = match (&asked, known) {
            (Some(name), _) => format!("your LiteLLM key “{name}” doesn't offer {label}"),
            (None, None) => format!("no main LiteLLM server is set up, and {label} is offered by a named key"),
            (None, Some(known)) if known.models.is_some() => format!("your main LiteLLM server doesn't offer {label}"),
            (None, Some(known)) if known.state == State::Pending => format!("your main LiteLLM server hasn't said yet whether it offers {label}"),
            (None, Some(_)) => format!("your main LiteLLM server couldn't be read, so it isn't known whether it offers {label}"),
        };
        Some(match technique {
            Some(name) => format!(
                "{whose}. The Technique “{name}” runs it on the main key: in API keys, make the server of the key {keys} the main one, or detach the Technique, \
                 whose card then runs on that key"
            ),
            None if sheet => {
                let keys = if main { "the main key".to_owned() } else { keys };
                format!("{whose}. A row's key comes with its model: give it another model and then this one again to run it on {keys}")
            }
            None => {
                let way = match (main, names.is_empty()) {
                    (true, true) => "the main key".to_owned(),
                    (true, false) => format!("the main key or {keys}"),
                    _ => keys,
                };
                format!("{whose}. Choose {way} in the card's menu, under API key")
            }
        })
    }
}

/// `changes`, which make `after` out of `before`, with a key recorded on each card that they give a listed
/// model its key doesn't offer; `None` when there is no such card.
pub(crate) fn recording(resources: &Resources, before: &Project, after: &Project, changes: &Changeset) -> Option<Changeset> {
    let listed = resources.get::<Listed>().filter(|listed| !listed.offers.is_empty())?;
    let mut touched: BTreeSet<(CanvasId, NodeId)> = BTreeSet::new();
    for change in &changes.changes {
        match change {
            Change::AddNode { canvas, node } | Change::SetNode { canvas, node } => {
                touched.insert((*canvas, node.id));
            }
            Change::SetParam { canvas, id, name, .. } if name == MODEL => {
                touched.insert((*canvas, *id));
            }
            Change::AddCanvas { canvas } => touched.extend(canvas.nodes().keys().map(|id| (canvas.id(), *id))),
            _ => {}
        }
    }
    let mut made: Option<Changeset> = None;
    for (canvas, id) in touched {
        // A published version holds no choice of key.
        let Some(node) = after.canvases().get(&canvas).filter(|on| on.kind() != CanvasKind::Technique).and_then(|on| on.nodes().get(&id)) else { continue };
        let was = before.canvases().get(&canvas).and_then(|on| on.nodes().get(&id));
        if let Some(choice) = listed.choice(before, was, node) {
            record(made.get_or_insert_with(|| changes.clone()), canvas, node, choice);
        }
    }
    made
}

/// Has `changes` leave `node` with `choice`, in the change that sets the card if there is one.
fn record(changes: &mut Changeset, canvas: CanvasId, node: &Node, choice: Choice) {
    let write = |node: &mut Node| match &choice {
        Some(name) => {
            node.config.insert(KEY_CONFIG.into(), Value::Text(format!("{ACCOUNT}:{name}")));
        }
        None => {
            node.config.remove(KEY_CONFIG);
        }
    };
    let set = changes.changes.iter_mut().rev().find_map(|change| match change {
        Change::AddNode { canvas: on, node: set } | Change::SetNode { canvas: on, node: set } if *on == canvas && set.id == node.id => Some(set),
        _ => None,
    });
    match set {
        Some(set) => write(set),
        None => {
            let mut node = node.clone();
            write(&mut node);
            changes.changes.push(Change::SetNode { canvas, node });
        }
    }
}

/// The cards among `nodes` of `expanded` that can't run on the key they have, and why.
pub(crate) fn wrong_keys(
    resources: &Resources,
    canvases: &BTreeMap<CanvasId, Canvas>,
    expanded: &Expanded<'_>,
    nodes: impl IntoIterator<Item = NodeId>,
) -> BTreeMap<NodeId, String> {
    let Some(listed) = resources.get::<Listed>().filter(|listed| !listed.offers.is_empty()) else { return BTreeMap::new() };
    let catalog = resources.get::<crate::generation_catalog::GenerationCatalog>().map(|catalog| catalog.run_catalog());
    let refused = |id: NodeId| {
        let node = expanded.canvas.nodes().get(&id)?;
        let technique = expanded.inner.get(&id).map(|owner| {
            let owner = expanded.canvas.nodes().get(owner).or_else(|| canvases.values().find_map(|canvas| canvas.nodes().get(owner)));
            let interface = owner.and_then(|owner| nodecraft_nodes::technique::interface(owner).ok());
            let version = interface.and_then(|interface| canvases.get(&interface.canvas)?.technique_info().map(|info| info.name.as_str()));
            version.unwrap_or("Technique")
        });
        let label = catalog.as_ref().and_then(|catalog| Some(catalog.catalog().get(model_of(node)?)?.label.clone()));
        let label = label.map_or_else(|| "this model".to_owned(), |label| format!("“{label}”"));
        Some((id, listed.refusal(node, technique, expanded.canvas.kind() == CanvasKind::Sheet, &label)?))
    };
    nodes.into_iter().filter_map(refused).collect()
}

/// Refuses a run of `nodes` on `canvas` when one of them has a listed model and a key that doesn't offer
/// it. A host asks before it sets providers up, which could only say that the main server is missing.
pub fn check_keys(session: &Session, canvas: CanvasId, nodes: &BTreeSet<NodeId>) -> Result<(), Error> {
    if session.resource::<Listed>().is_none_or(|listed| listed.offers.is_empty()) {
        return Ok(());
    }
    let canvases = session.document().canvases();
    let Some(canvas) = canvases.get(&canvas) else { return Ok(()) };
    let expanded = nodecraft_exec::technique::expand(canvases, canvas, session.kinds()).unwrap_or_else(|_| Expanded::plain(canvas));
    let runs = |id: &NodeId| expanded.canvas.nodes().get(id).is_some_and(|node| !nodecraft_nodes::bypass::is_on(&expanded.canvas, session.kinds(), node));
    let wrong = wrong_keys(&session.resources, canvases, &expanded, nodes.iter().copied().filter(runs));
    match wrong.values().next() {
        None => Ok(()),
        Some(first) => {
            let more = match wrong.len().saturating_sub(1) {
                0 => String::new(),
                1 => " (one more card has the same trouble)".to_owned(),
                n => format!(" ({n} more cards have the same trouble)"),
            };
            Err(Error::new(ErrorKind::Unsupported, format!("nothing was sent: {first}{more}")))
        }
    }
}

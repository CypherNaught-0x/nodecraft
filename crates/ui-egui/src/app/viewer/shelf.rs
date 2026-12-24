//! What a card has to look at: every picture of every result it keeps, oldest first.
use nodecraft_engine::continue_cmds::Chosen;
use nodecraft_engine::export_leaves::{Budget, iter};
use nodecraft_engine::result_settings::call_of;
use nodecraft_engine::split::preview_image;
use nodecraft_graph::{Generation, Node};
use nodecraft_types::{AssetRef, GenerationId, NodeId, Value};

/// The most a card's results are walked through for; the newest come first when there are more.
const MAX_ENTRIES: usize = 10_000;

/// One picture on the open canvas. It stays the same one while its card and its result are there,
/// whatever else changes, so that a choice of several can be a list of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) struct Spot {
    pub node: NodeId,
    /// `None` on a card that holds a picture of its own.
    pub result: Option<GenerationId>,
    /// Which of the result's values, over all its outputs.
    pub at: usize,
}

pub(super) struct Entry {
    pub spot: Spot,
    /// "Result 2 of 3, picture 1 of 4".
    pub name: String,
    /// The picture, or what the result is instead ("a video").
    pub picture: Result<AssetRef, &'static str>,
    /// The item of a batch it is of.
    pub fan: Option<usize>,
    /// The model call that made it.
    pub call: usize,
    pub in_use: bool,
    /// The value it is, to go on with; none of an imported picture.
    pub value: Option<Chosen>,
}

/// A card's pictures, read once for each state of the project.
pub(super) struct Shelf {
    pub node: NodeId,
    pub revision: u64,
    pub title: String,
    pub entries: Vec<Entry>,
}

impl Shelf {
    pub(super) fn of(node: &Node, title: String, revision: u64) -> Self {
        let mut entries = Vec::new();
        if node.kind == "source.image" {
            if let Some(asset) = node.params.get("asset").and_then(preview_image) {
                let spot = Spot { node: node.id, result: None, at: 0 };
                entries.push(Entry { spot, name: "Imported picture".into(), picture: Ok(asset.clone()), fan: None, call: 0, in_use: true, value: None });
            }
        } else {
            let count = node.history.len();
            let mut budget = Budget::default();
            for (n, result) in node.history.iter().enumerate().rev() {
                if entries.len() >= MAX_ENTRIES {
                    break;
                }
                of_result(node, result, &format!("Result {} of {count}", n.saturating_add(1)), &mut budget, &mut entries);
            }
            entries.reverse();
        }
        Self { node: node.id, revision, title, entries }
    }

    /// The first picture of the result the card uses, or that result when it has none.
    pub(super) fn in_use(&self) -> Option<&Entry> {
        self.entries.iter().find(|entry| entry.in_use)
    }

    pub(super) fn find(&self, spot: Spot) -> Option<usize> {
        self.entries.iter().position(|entry| entry.spot == spot)
    }

    /// The picture before (-1) or after (1) `from`: with `any`, also a result that isn't one.
    pub(super) fn beside(&self, from: Spot, by: i32, any: bool) -> Option<&Entry> {
        let at = self.find(from)?;
        let wanted = |entry: &&Entry| any || entry.picture.is_ok();
        if by < 0 { self.entries.get(..at)?.iter().rev().find(wanted) } else { self.entries.get(at.saturating_add(1)..)?.iter().find(wanted) }
    }
}

/// Adds what `result` has, last first.
fn of_result(node: &Node, result: &Generation, name: &str, budget: &mut Budget, entries: &mut Vec<Entry>) {
    let in_use = node.active == Some(result.id);
    let (mut at, mut found) = (0usize, Vec::new());
    let mut instead = None;
    'outputs: for (n, value) in result.outputs.iter().enumerate() {
        for leaf in iter(value, !result.items.is_empty(), budget) {
            let Ok(leaf) = leaf else { break 'outputs };
            if let Some(asset) = preview_image(leaf.value) {
                found.push((at, asset, n, leaf.item, leaf.fan));
            } else {
                instead = instead.or(Some(kind(leaf.value)));
            }
            at = at.saturating_add(1);
        }
    }
    let spot = |at| Spot { node: node.id, result: Some(result.id), at };
    if found.is_empty() {
        let picture = Err(instead.unwrap_or("empty"));
        entries.push(Entry { spot: spot(0), name: name.to_owned(), picture, fan: None, call: 0, in_use, value: None });
        return;
    }
    let several = found.len();
    for (n, (at, asset, output, item, fan)) in found.into_iter().enumerate().rev() {
        let name = if several > 1 { format!("{name}, picture {} of {several}", n.saturating_add(1)) } else { name.to_owned() };
        let port = node.outputs.get(output).map(|port| port.name.as_str());
        let call = port.map_or(0, |port| call_of(node, result.id, port, item));
        let value = port.map(|port| Chosen { node: node.id, generation: result.id, port: Some(port.to_owned()), item });
        entries.push(Entry { spot: spot(at), name, picture: Ok(asset.clone()), fan, call, in_use, value });
    }
}

/// What a value is that can't be looked at here, after "is".
fn kind(value: &Value) -> &'static str {
    match value {
        Value::Text(_) => "text",
        Value::Media(asset) => match asset.mime.essence().split('/').next() {
            Some("image") => "a kind of picture that can\u{2019}t be shown",
            Some("video") => "a video",
            Some("audio") => "a sound",
            Some("model") => "a 3D model",
            _ => "a document",
        },
        _ => "a value",
    }
}

//! The files wired into an editor card now (the Timeline, the Layer Editor), one entry for each value
//! a run receives, so what the editor lists and what a run plays are named alike.
use nodecraft_exec::routing::Incoming;
use nodecraft_graph::{Canvas, Node};
use nodecraft_nodes::{Registry, batch};
use nodecraft_types::{AssetRef, NodeId, Value};

/// The file in a value, where the editor takes files of its type.
type Accepts<'a> = &'a dyn Fn(&Value) -> Option<&AssetRef>;

/// The files wired into `port` of the card `id`, in input order, each with the card it counts as coming
/// from and the one that has it; stops once there are more than `most`. A run reads past routers and bypassed cards, and so does
/// this. What comes past a bypassed card counts as that card's (#1258), as clips and layers stay with it.
pub(crate) fn wired_media(
    canvas: &Canvas,
    kinds: &Registry,
    (incoming, id): (&Incoming<'_>, NodeId),
    port: &str,
    most: usize,
    accepts: Accepts<'_>,
) -> Vec<(String, Option<AssetRef>, NodeId)> {
    let mut out = Vec::new();
    for (_, position, from, from_port) in incoming.feeds.get(&id).into_iter().flatten().filter(|(to, ..)| *to == port) {
        let room = most.saturating_add(1).saturating_sub(out.len());
        let files = canvas.nodes().get(from).and_then(|node| given(canvas, kinds, node, from_port, room, accepts));
        // A card that gives nothing yet has a place all the same.
        let origin = incoming.passed_by(id, port, *position).unwrap_or(from).to_string();
        out.extend(files.unwrap_or_else(|| vec![None]).into_iter().map(|file| (origin.clone(), file, *from)));
        if out.len() > most {
            break;
        }
    }
    out
}

/// What `node` sends on `port` now, one entry for each value a run receives and at most `room`: a source
/// card's file, a batch's items, or the result in use with its lists opened as the planner opens them.
pub(crate) fn given(canvas: &Canvas, kinds: &Registry, node: &Node, port: &str, room: usize, accepts: Accepts<'_>) -> Option<Vec<Option<AssetRef>>> {
    let file = |value: &Value| accepts(value).cloned();
    if node.kind == batch::ID {
        let items = nodecraft_exec::planner::batch_items(canvas, kinds, node.id).ok()?;
        return Some(items.iter().take(room).map(|(_, value)| file(value)).collect());
    }
    if matches!(node.kind.as_str(), "source.image" | "source.video" | "source.audio") {
        return Some(vec![node.params.get("asset").and_then(file)]);
    }
    let result = node.history.iter().find(|result| Some(result.id) == node.active)?;
    Some(match result.outputs.get(node.outputs.iter().position(|output| output.name == port)?)? {
        Value::List(items) => crate::history_cmds::list_items(items, !result.items.is_empty()).take(room).map(file).collect(),
        value => vec![file(value)],
    })
}

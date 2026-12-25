//! Bypassing a card (#1258): a run leaves it out and what is wired into it goes on past it.
//!
//! The switch is [`BYPASS_CONFIG`]. It is for cards with work of their own: a generation, an action,
//! a technique, or a card whose kind isn't installed here. Sources and Elements hold what a person
//! put in, routers and batches only pass values on, and notes, decks and exports are never run, so
//! on those the switch means nothing and a file that sets it changes nothing.
//!
//! Which input an output passes on is a fixed rule a person can see on the card ([`passages`]):
//! only wired inputs count, from the top. Each output, from the top too, takes the first of its
//! type that no output above it took; when all are taken, the first again. A mask is not a
//! picture: a port called `mask` is only ever paired with another one called that.
use crate::{Category, Registry, element, technique};
pub use nodecraft_graph::BYPASS_CONFIG;
use nodecraft_graph::{Canvas, CanvasKind, Node, Port};

/// The `config` key under which a bypassed card keeps which results the cards after it showed before
/// (#1258), as `node.bypass_set` wrote it. Only a bypassed card has it.
pub const SHOWN_CONFIG: &str = "nodecraft.bypass.shown";

const MASK: &str = "mask";

/// Switches bypass off on `node`, leaving nothing of it behind.
pub fn clear(node: &mut Node) {
    node.config.remove(BYPASS_CONFIG);
    node.config.remove(SHOWN_CONFIG);
}

/// Whether the switch means something on `node`.
pub fn offered(kinds: &Registry, node: &Node) -> bool {
    node.kind == technique::ID
        || (node.kind != element::ID
            && kinds.get(&node.kind).map_or(true, |kind| matches!(kind.descriptor().category, Category::Generation | Category::Action)))
}

/// Whether `node` of `canvas` is bypassed: its switch is on and means something. On a sheet it doesn't:
/// a row is run by being chosen and nothing follows it.
pub fn is_on(canvas: &Canvas, kinds: &Registry, node: &Node) -> bool {
    node.bypass_switch() && canvas.kind() != CanvasKind::Sheet && offered(kinds, node)
}

/// What one output of a bypassed card gives: everything wired into `input`, as it is, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Passage<'a> {
    pub output: &'a Port,
    pub input: Option<&'a Port>,
}

/// Where each output of `node` gets what it passes on, in output order. `wired` says whether
/// something is wired into an input.
pub fn passages<'a>(node: &'a Node, wired: impl Fn(&str) -> bool) -> Vec<Passage<'a>> {
    let inputs: Vec<&Port> = node.inputs.iter().filter(|input| wired(&input.name)).collect();
    let mut taken = vec![false; inputs.len()];
    node.outputs
        .iter()
        .map(|output| {
            let fits = |input: &Port| input.port_type.modality == output.port_type.modality && (input.name == MASK) == (output.name == MASK);
            let mut fitting = inputs.iter().enumerate().filter(|(_, input)| fits(input));
            let first = fitting.clone().next();
            let chosen = fitting.find(|(index, _)| !taken.get(*index).copied().unwrap_or(false)).or(first);
            if let Some(taken) = chosen.and_then(|(index, _)| taken.get_mut(index)) {
                *taken = true;
            }
            Passage { output, input: chosen.map(|(_, input)| *input) }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use nodecraft_types::{CanvasId, Modality, NodeId, PortType, Value};

    fn port(name: &str, modality: Modality) -> Port {
        Port { name: name.into(), port_type: PortType { modality, many: false } }
    }
    fn paired(inputs: &[(&str, Modality)], outputs: &[(&str, Modality)], wired: &[&str]) -> Vec<Option<String>> {
        let mut node = Node::new(NodeId::from_bytes([1; 16]), "x");
        node.inputs = inputs.iter().map(|(name, modality)| port(name, *modality)).collect();
        node.outputs = outputs.iter().map(|(name, modality)| port(name, *modality)).collect();
        passages(&node, |name| wired.contains(&name)).into_iter().map(|passage| passage.input.map(|input| input.name.clone())).collect()
    }

    #[test]
    fn an_output_takes_the_first_wired_input_of_its_type() {
        use Modality::{Image, Text, Video};
        let inputs = [("prompt", Text), ("first", Image), ("last", Image), ("mask", Image)];
        let some = |name: &str| Some(name.to_owned());
        assert_eq!(paired(&inputs, &[("out", Image)], &["prompt", "first", "last"]), [some("first")]);
        assert_eq!(paired(&inputs, &[("out", Image)], &["prompt", "last"]), [some("last")], "what isn't wired doesn't count");
        assert_eq!(paired(&inputs, &[("out", Image)], &["prompt", "mask"]), [None], "a mask isn't a picture to go on with");
        assert_eq!(paired(&inputs, &[("mask", Image)], &["first", "mask"]), [some("mask")], "nor a picture a mask");
        assert_eq!(paired(&inputs, &[("out", Video)], &["prompt", "first"]), [None]);
        assert_eq!(paired(&inputs, &[("a", Image), ("t", Text), ("b", Image)], &["prompt", "first", "last"]), [some("first"), some("prompt"), some("last")]);
        assert_eq!(paired(&inputs, &[("a", Image), ("b", Image)], &["last"]), [some("last"), some("last")]);
        assert_eq!(paired(&[], &[("a", Image)], &[]), [None]);
    }

    #[test]
    fn the_switch_is_for_cards_with_work() {
        let kinds = Registry::builtins().unwrap();
        let id = CanvasId::from_bytes([2; 16]);
        let (canvas, sheet) = (Canvas::new(id, "Canvas"), Canvas::sheet(id, "Sheet"));
        let on = |kind: &str| {
            let mut node = Node::new(NodeId::from_bytes([1; 16]), kind);
            assert!(!is_on(&canvas, &kinds, &node), "{kind}: off unless it is switched on");
            node.config.insert(BYPASS_CONFIG.into(), Value::Bool(true));
            assert!(!is_on(&sheet, &kinds, &node), "{kind}: a sheet's row is never bypassed");
            is_on(&canvas, &kinds, &node)
        };
        for kind in ["generation.image", "generation.comfy_workflow", "image.adjust", "image.layers", "video.timeline", technique::ID, "plugin.gone"] {
            assert!(on(kind), "{kind}");
        }
        for kind in
            ["source.image", "source.folder", crate::element::ID, crate::router::ID, crate::batch::ID, crate::export::ID, crate::deck::ID, "structure.note"]
        {
            assert!(!on(kind), "{kind}");
        }
    }
}

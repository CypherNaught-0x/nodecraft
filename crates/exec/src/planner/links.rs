//! What feeds what on a canvas as a plan reads it: routers resolved, the cards a prompt mentions
//! included, and techniques by what their inlined nodes read. It answers which nodes lie between
//! those of a run ([`Links::between`]), for a run of the whole canvas and for a window that goes on
//! after a run that failed.
use super::Graph;
use nodecraft_graph::Canvas;
use nodecraft_nodes::Registry;
use nodecraft_types::{Error, NodeId};
use std::collections::{BTreeMap, BTreeSet};

/// Which nodes of a canvas feed which.
pub struct Links {
    down: BTreeMap<NodeId, Vec<NodeId>>,
    up: BTreeMap<NodeId, Vec<NodeId>>,
    /// Each inlined node's technique node on the real canvas.
    inner: BTreeMap<NodeId, NodeId>,
    /// The nodes with work of their own.
    work: BTreeSet<NodeId>,
}

impl Links {
    /// The links of `canvas`, a technique node standing for all that is in it.
    pub fn of(canvas: &Canvas, kinds: &Registry) -> Result<Self, Error> {
        let (collects, inner) = (BTreeMap::new(), BTreeMap::new());
        Ok(Graph::new(canvas, kinds, &nodecraft_types::EMPTY_TARGET_SELECTION, &collects, &inner, &nodecraft_types::NoOptions)?.links())
    }

    /// Every node made from one of `from`, directly or not; one of `from` only if it is reached.
    pub fn after(&self, from: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
        self.reach(from, &self.down)
    }

    /// Every node one of `from` is made from, directly or not; one of `from` only if it is reached.
    pub fn before(&self, from: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
        self.reach(from, &self.up)
    }

    /// The nodes with work of their own that aren't in `run` but lie between two of its nodes: made
    /// from one and read by the other. A run that leaves one out feeds the later node a result made
    /// from what the earlier one had before.
    pub fn between(&self, run: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
        let after = self.after(run);
        self.before(run).into_iter().filter(|id| after.contains(id) && !run.contains(id) && self.work.contains(id)).collect()
    }

    /// The walk goes through techniques' inlined nodes and the outputs their technique nodes
    /// collect; an inlined node reached stands for its technique node. The canvas may hold cycles:
    /// a seen-set ends the walk.
    fn reach(&self, from: &BTreeSet<NodeId>, next: &BTreeMap<NodeId, Vec<NodeId>>) -> BTreeSet<NodeId> {
        let mut seen = BTreeSet::new();
        let mut stack: Vec<NodeId> = from.iter().copied().collect();
        while let Some(id) = stack.pop() {
            for to in next.get(&id).into_iter().flatten() {
                if seen.insert(*to) {
                    stack.push(*to);
                }
            }
        }
        let owners: Vec<NodeId> = seen.iter().filter_map(|id| self.inner.get(id).copied()).collect();
        seen.extend(owners);
        seen.retain(|id| !self.inner.contains_key(id));
        seen
    }
}

impl Graph<'_> {
    pub(super) fn links(&self) -> Links {
        let (mut down, mut up) = (BTreeMap::<NodeId, Vec<NodeId>>::new(), BTreeMap::<NodeId, Vec<NodeId>>::new());
        let collected = self.collects.iter().flat_map(|(owner, collects)| collects.iter().map(move |collect| (collect.node, *owner)));
        for (from, to) in self.into.iter().flat_map(|(to, feeds)| feeds.iter().map(move |(_, from, _, _)| (*from, *to))).chain(collected) {
            down.entry(from).or_default().push(to);
            up.entry(to).or_default().push(from);
        }
        let work = self.canvas.nodes().values().filter(|node| self.has_work(node)).map(|node| node.id).collect();
        Links { down, up, inner: self.inner.clone(), work }
    }
}

//! What feeds what on a canvas as a plan reads it: routers resolved, the cards a prompt mentions
//! included, and techniques by what their inlined nodes read. It answers which nodes lie between
//! those of a run ([`Links::between`]) and which have to wait for a later one, for a run of the whole
//! canvas and for a window that goes on after a run that failed ([`Links::going_on`]).
use super::Graph;
use nodecraft_graph::Canvas;
use nodecraft_nodes::{Registry, batch};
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
    /// What each batch collects results of: every node wired into it that has to make one.
    batches: BTreeMap<NodeId, Vec<NodeId>>,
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

    /// Going on with `cards` after a run that failed: them and every node between them, in the first
    /// of the two sets. In the second those of all of these that are left for a later run, being
    /// after a batch that this one feeds.
    pub fn going_on(&self, cards: &BTreeSet<NodeId>) -> (BTreeSet<NodeId>, BTreeSet<NodeId>) {
        let mut all = self.between(cards);
        all.extend(cards);
        let (run, mut waiting) = self.run_of(cards.clone(), BTreeSet::clone);
        waiting.retain(|id| all.contains(id));
        (run, waiting)
    }

    /// The run that `wanted` asks for, with whatever `needs` adds to it, and the nodes with work it
    /// leaves for a later one. A node with work between two nodes of the run runs too, in order: a
    /// fresh action between two generators would otherwise feed the later one a result made from the
    /// earlier one's old result. Everything after a batch fed by the run waits, since a batch
    /// collects existing results only (#92).
    pub(super) fn run_of(&self, mut wanted: BTreeSet<NodeId>, needs: impl Fn(&BTreeSet<NodeId>) -> BTreeSet<NodeId>) -> (BTreeSet<NodeId>, BTreeSet<NodeId>) {
        // Every node found waiting so far. It never joins the run again, so each node enters
        // `wanted` at most once and leaves it at most once: the loop ends.
        let mut waiting: BTreeSet<NodeId> = BTreeSet::new();
        loop {
            let mut run = needs(&wanted);
            waiting.extend(self.after_batches(&run));
            // A technique node's inlined nodes wait with it (`inner` maps to the top-level owner).
            let waits = |id: &NodeId| waiting.contains(id) || self.inner.get(id).is_some_and(|owner| waiting.contains(owner));
            if wanted.iter().any(waits) {
                // Asked for what waits: plan again without it, so nothing joins the run only to
                // feed a node that waits.
                wanted.retain(|id| !waits(id));
                continue;
            }
            run.retain(|id| !waits(id));
            let between: BTreeSet<NodeId> = self.between(&run).into_iter().filter(|id| !waits(id)).collect();
            if between.is_empty() {
                waiting.retain(|id| self.work.contains(id));
                return (run, waiting);
            }
            wanted.extend(between);
        }
    }

    /// Everything after a batch that `run` feeds (#965), on the real canvas: a batch collects
    /// existing results only (#92), so it waits for this run to make them.
    pub(super) fn after_batches(&self, run: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
        let fed: BTreeSet<NodeId> = self.batches.iter().filter(|(_, feeds)| feeds.iter().any(|id| run.contains(id))).map(|(id, _)| *id).collect();
        if fed.is_empty() { fed } else { self.after(&fed) }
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
        let makes = |id: &NodeId| !self.canvas.nodes().get(id).is_some_and(|node| self.is_source(node));
        let feeds = |id: &NodeId| self.into.get(id).into_iter().flatten().map(|(_, from, _, _)| *from).filter(makes).collect();
        let batches = self.canvas.nodes().values().filter(|node| node.kind == batch::ID).map(|node| (node.id, feeds(&node.id))).collect();
        Links { down, up, inner: self.inner.clone(), work, batches }
    }
}

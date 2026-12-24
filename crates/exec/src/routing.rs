//! Routers (#72) are resolved away: a consumer fed through a router (or a chain of routers) is
//! treated as fed by the routers' own sources, in order. So are bypassed cards (#1258), each output
//! by what is wired into the input it passes on ([`nodecraft_nodes::bypass::passages`]). The planner
//! and staleness both read inputs through [`incoming`], so neither adds a step, a cost or a hash of
//! its own.

use nodecraft_graph::Canvas;
use nodecraft_nodes::{Registry, bypass, element, mention, router};
use nodecraft_types::{Error, ErrorKind, NodeId};
use std::collections::{BTreeMap, BTreeSet};

mod output;
pub use output::{OutputResolver, OutputSource, ValueSources, output_sources, output_type, value_sources};

/// Most feeds one input port resolves to. Just past the planner's list limit, so an oversized
/// fan-in is still reported (not silently cut), while chains of routers fanning into each other
/// can't multiply into millions of feeds.
pub const MAX_FEEDS_PER_PORT: usize = crate::planner::MAX_LIST_ITEMS + 1;

/// Most source entries resolution may build in total (routers' resolved lists and consumers'
/// feeds together). Real graphs need a handful per consumer; a hostile file whose routers fan
/// into each other is refused instead of using unbounded time or memory.
pub const MAX_RESOLUTION_STEPS: usize = 4_000_000;

/// One resolved feed into a port: (target port, position, upstream node, upstream port). The
/// position orders feeds within the port.
pub type Feed<'a> = (&'a str, u32, NodeId, &'a str);

/// Resolved inputs and validation facts, shared by planning and hashing.
#[derive(Debug)]
pub struct Incoming<'a> {
    pub feeds: BTreeMap<NodeId, Vec<Feed<'a>>>,
    /// Original wired ports, indexed once even when resolution produces no feeds.
    pub wired: BTreeSet<(NodeId, &'a str)>,
    /// One deterministic invalid router, or bypassed card with nothing to pass on, per affected
    /// consumer port. Valid feeds on the same port must not hide this failure. Reasons are
    /// fixed-size and stored once per router.
    pub invalid: BTreeMap<(NodeId, &'a str), NodeId>,
    pub invalid_routers: BTreeMap<NodeId, &'static str>,
    /// The bypassed cards (#1258). Nothing reads them; their own feeds are listed for views of them.
    pub bypassed: BTreeSet<NodeId>,
    /// Consumer ports something reaches through a bypassed card, and the nearest such card.
    pub through: BTreeMap<(NodeId, &'a str), NodeId>,
    /// Consumers whose prompt mentions a name several Elements share (#104).
    pub ambiguous: BTreeSet<NodeId>,
    /// Consumers blocked by an `@node` mention (#505), with the reason.
    pub mention_problems: BTreeMap<NodeId, String>,
    /// (consumer, mentioned card) pairs left unfed because the card is made from the consumer.
    pub mention_loops: BTreeSet<(NodeId, NodeId)>,
    /// The feeds that come past a bypassed card (#1258), with that card (the nearest to the
    /// consumer) instead of their source: per consumer, by port and position.
    pub passed: BTreeMap<NodeId, Vec<Feed<'a>>>,
}

impl Incoming<'_> {
    /// The card the feed at `position` of `port` counts as coming from, if that isn't its source: the
    /// one it would come from if nothing were bypassed. A prompt mentions that card, and a Timeline's
    /// clips and a Layers card's layers are stored for it.
    pub fn passed_by(&self, node: NodeId, port: &str, position: u32) -> Option<&NodeId> {
        let feeds = self.passed.get(&node)?;
        let at = feeds.partition_point(|feed| (feed.0, feed.1) < (port, position));
        feeds.get(at).filter(|feed| (feed.0, feed.1) == (port, position)).map(|feed| &feed.2)
    }
}

/// The nodes each node reads: past routers and bypassed cards, or along its own wires on a canvas that
/// can't be resolved.
pub fn reads(canvas: &Canvas, kinds: &Registry) -> BTreeMap<NodeId, Vec<NodeId>> {
    let mut reads: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    let mut read = |to: NodeId, from: NodeId| reads.entry(to).or_default().push(from);
    match incoming(canvas, kinds) {
        Ok(incoming) => incoming.feeds.iter().for_each(|(to, feeds)| feeds.iter().for_each(|feed| read(*to, feed.2))),
        Err(_) => canvas.edges().values().for_each(|edge| read(edge.to.node, edge.from.node)),
    }
    reads
}

/// Whether `id` is a router.
pub fn is_router(canvas: &Canvas, id: NodeId) -> bool {
    canvas.nodes().get(&id).is_some_and(|node| node.kind == router::ID)
}

fn too_large() -> Error {
    Error::new(ErrorKind::InvalidInput, "routers are chained too deeply or too widely to resolve")
}

/// An output: a node, and the port's name.
type Out<'a> = (NodeId, &'a str);

/// An output a gate gives, and the bypassed card it came past last, if any.
type Source<'a> = (Out<'a>, Option<NodeId>);

fn in_order(a: &Feed<'_>, b: &Feed<'_>) -> std::cmp::Ordering {
    (a.0, a.1, a.2, a.3).cmp(&(b.0, b.1, b.2, b.3))
}

/// What a gate passes on.
#[derive(Clone, Copy)]
enum Takes<'a> {
    /// Everything wired into the node: a router.
    All,
    /// Everything wired into one input: a bypassed card ([`bypass::passages`]).
    Input(&'a str),
    /// A bypassed card with nothing of the output's type wired into it.
    Nothing,
}

impl Takes<'_> {
    fn takes(self, port: &str) -> bool {
        match self {
            Self::All => true,
            Self::Input(input) => input == port,
            Self::Nothing => false,
        }
    }
}

/// One output of a node that passes values on instead of making them: a router's, or a bypassed
/// card's (#1258).
struct Gate<'a> {
    node: NodeId,
    /// `None` is every port of a router, which all give the same. That holds for a port only a wire
    /// knows too: a router's stored ports may not be its kind's, and it still has to fail by name.
    port: Option<&'a str>,
    takes: Takes<'a>,
    /// Gates that feed it and aren't resolved yet.
    waiting: usize,
    /// The gates it feeds.
    next: Vec<usize>,
    /// What it gives. Nothing until it is resolved.
    sources: Vec<Source<'a>>,
    /// The invalid router, or the bypassed card with nothing to pass on, because of which it can't
    /// be resolved.
    failure: Option<NodeId>,
    /// The nearest bypassed card something passes through on its way to this output.
    through: Option<NodeId>,
}

/// Incoming feeds of every node that isn't a router, with routers and bypassed cards upstream of it
/// resolved to their sources. Positions are renumbered 0.. per port in the resolved order. `Err`
/// when resolving would take more than [`MAX_RESOLUTION_STEPS`] entries.
///
/// Each gate's sources are resolved once, gates before the gates they feed (Kahn's order), so the
/// cost is linear in the entries built, not in the number of paths through them.
struct Routes<'a> {
    wired: BTreeSet<(NodeId, &'a str)>,
    raw: BTreeMap<NodeId, Vec<Feed<'a>>>,
    routers: BTreeSet<NodeId>,
    bypassed: BTreeSet<NodeId>,
    invalid_routers: BTreeMap<NodeId, &'static str>,
    /// Those of one node stand together.
    gates: Vec<Gate<'a>>,
    /// Where the first gate of each node is in `gates`.
    index: BTreeMap<NodeId, usize>,
    steps: usize,
}

impl<'a> Routes<'a> {
    fn at(&self, (node, port): Out<'_>) -> Option<usize> {
        let first = *self.index.get(&node)?;
        let own = self.gates.get(first..)?.iter().take_while(|gate| gate.node == node);
        own.enumerate().find(|(_, gate)| gate.port.is_none_or(|name| name == port)).map(|(after, _)| first.saturating_add(after))
    }

    fn gate(&self, out: Out<'_>) -> Option<&Gate<'a>> {
        self.gates.get(self.at(out)?)
    }

    fn passes_on(&self, id: NodeId) -> bool {
        self.routers.contains(&id) || self.bypassed.contains(&id)
    }

    fn add(&mut self, node: NodeId, port: Option<&'a str>, takes: Takes<'a>) {
        self.index.entry(node).or_insert(self.gates.len());
        self.gates.push(Gate { node, port, takes, waiting: 0, next: Vec::new(), sources: Vec::new(), failure: None, through: None });
    }

    /// What the gate at `at` reads, in input order, each with the gate it is, if it is one.
    fn taken(&self, at: usize) -> Vec<(Out<'a>, Option<usize>)> {
        let Some(gate) = self.gates.get(at) else { return Vec::new() };
        let feeds = self.raw.get(&gate.node).map(Vec::as_slice).unwrap_or_default();
        feeds.iter().filter(|feed| gate.takes.takes(feed.0)).map(|(_, _, from, port)| ((*from, *port), self.at((*from, *port)))).collect()
    }
}

/// `bypassing` is false for what can be wired where: switching a card off for now changes nothing
/// about that.
fn routes<'a>(canvas: &'a Canvas, kinds: &Registry, bypassing: bool) -> Result<Routes<'a>, Error> {
    if canvas.nodes().len() > nodecraft_graph::MAX_NODES || canvas.edges().len() > nodecraft_graph::MAX_EDGES {
        return Err(too_large());
    }
    let mut wired = BTreeSet::new();
    let mut raw: BTreeMap<NodeId, Vec<Feed<'_>>> = BTreeMap::new();
    for edge in canvas.edges().values() {
        wired.insert((edge.to.node, edge.to.port.as_str()));
        raw.entry(edge.to.node).or_default().push((edge.to.port.as_str(), edge.order, edge.from.node, edge.from.port.as_str()));
    }
    for feeds in raw.values_mut() {
        feeds.sort_by(in_order);
    }
    let routers: BTreeSet<NodeId> = canvas.nodes().values().filter(|n| n.kind == router::ID).map(|n| n.id).collect();
    let bypassed: BTreeSet<NodeId> =
        canvas.nodes().values().filter(|n| bypassing && !routers.contains(&n.id) && bypass::is_on(canvas, kinds, n)).map(|n| n.id).collect();
    let mut invalid_routers: BTreeMap<NodeId, &'static str> = BTreeMap::new();
    invalid_routers.extend(routers.iter().filter_map(|id| {
        let node = canvas.nodes().get(id)?;
        let reason = match kinds.get(&node.kind) {
            Err(_) => "router kind is not installed",
            Ok(kind) if kind.validate_instance(node, true).is_err() => "router configuration or stored ports do not match its installed kind",
            Ok(_) => return None,
        };
        Some((*id, reason))
    }));
    let mut routes = Routes { wired, raw, routers, bypassed, invalid_routers, gates: Vec::new(), index: BTreeMap::new(), steps: 0 };
    for node in canvas.nodes().values() {
        if routes.routers.contains(&node.id) {
            routes.add(node.id, None, Takes::All);
        } else if routes.bypassed.contains(&node.id) {
            for passage in bypass::passages(node, |port| routes.wired.contains(&(node.id, port))) {
                routes.add(node.id, Some(&passage.output.name), passage.input.map_or(Takes::Nothing, |input| Takes::Input(&input.name)));
            }
        }
    }
    // Kahn's order over gate → gate edges. Gates on a cycle (not valid graphs) never become
    // ready and resolve to nothing.
    for at in 0..routes.gates.len() {
        for from in routes.taken(at).into_iter().filter_map(|(_, from)| from) {
            if let Some(from) = routes.gates.get_mut(from) {
                from.next.push(at);
            }
            if let Some(gate) = routes.gates.get_mut(at) {
                gate.waiting = gate.waiting.saturating_add(1);
            }
        }
    }
    let mut ready: Vec<usize> = (0..routes.gates.len()).filter(|at| routes.gates.get(*at).is_some_and(|gate| gate.waiting == 0)).collect();
    while let Some(at) = ready.pop() {
        let Some(gate) = routes.gates.get(at) else { continue };
        let own = |found: bool| found.then_some(gate.node);
        let mut failure = own(routes.invalid_routers.contains_key(&gate.node) || matches!(gate.takes, Takes::Nothing));
        let bypassed = own(routes.bypassed.contains(&gate.node));
        let mut through = bypassed;
        let mut sources: Vec<Source<'_>> = Vec::new();
        // Inspect every upstream gate even after the feed cap: invalid tails cannot vanish.
        for (out, from) in routes.taken(at) {
            let room = MAX_FEEDS_PER_PORT.saturating_sub(sources.len());
            match from.and_then(|from| routes.gates.get(from)) {
                Some(from) => {
                    failure = failure.or(from.failure);
                    through = through.or(from.through);
                    sources.extend(from.sources.iter().take(room).map(|(source, past)| (*source, bypassed.or(*past))));
                }
                None if room > 0 => sources.push((out, bypassed)),
                None => {}
            }
        }
        routes.steps = routes.steps.saturating_add(sources.len().max(1));
        if routes.steps > MAX_RESOLUTION_STEPS {
            return Err(too_large());
        }
        let Some(gate) = routes.gates.get_mut(at) else { continue };
        (gate.failure, gate.through, gate.sources) = (failure, through, sources);
        for next in std::mem::take(&mut gate.next) {
            if let Some(gate) = routes.gates.get_mut(next) {
                gate.waiting = gate.waiting.saturating_sub(1);
                if gate.waiting == 0 {
                    ready.push(next);
                }
            }
        }
    }
    Ok(routes)
}

/// Resolves explicit wires and implicit mentions for planning and staleness.
pub fn incoming<'a>(canvas: &'a Canvas, kinds: &Registry) -> Result<Incoming<'a>, Error> {
    let mut routes = routes(canvas, kinds, true)?;
    let mut steps = routes.steps;
    let mut resolved = BTreeMap::new();
    let mut invalid = BTreeMap::new();
    let mut through = BTreeMap::new();
    let mut passed: BTreeMap<NodeId, Vec<Feed<'_>>> = BTreeMap::new();
    for (target, feeds) in &routes.raw {
        // Routers never run, so nothing reads their own inputs.
        if routes.routers.contains(target) {
            continue;
        }
        let mut out: Vec<Feed<'_>> = Vec::new();
        let mut current_port = None;
        let (mut position, mut in_port) = (0u32, 0usize);
        for (port, _, from, from_port) in feeds {
            let gate = routes.gate((*from, *from_port));
            if let Some(failure) = gate.and_then(|gate| gate.failure) {
                steps = steps.saturating_add(1);
                if steps > MAX_RESOLUTION_STEPS {
                    return Err(too_large());
                }
                // An Element whose sheet is a bypassed card with nothing to pass on uses its images.
                let optional =
                    *port == element::SHEET && routes.bypassed.contains(&failure) && canvas.nodes().get(target).is_some_and(|node| node.kind == element::ID);
                if !optional {
                    invalid.entry((*target, *port)).or_insert(failure);
                }
            }
            if let Some(card) = gate.and_then(|gate| gate.through) {
                through.entry((*target, *port)).or_insert(card);
            }
            if current_port != Some(*port) {
                current_port = Some(*port);
                position = 0;
                in_port = 0;
            }
            let sources: Vec<Source<'_>> = if routes.passes_on(*from) {
                gate.into_iter().flat_map(|gate| &gate.sources).take(MAX_FEEDS_PER_PORT.saturating_sub(in_port)).copied().collect()
            } else if in_port < MAX_FEEDS_PER_PORT {
                vec![((*from, *from_port), None)]
            } else {
                Vec::new()
            };
            steps = steps.saturating_add(sources.len().max(1));
            if steps > MAX_RESOLUTION_STEPS {
                return Err(too_large());
            }
            for ((source, source_port), past) in sources {
                out.push((port, position, source, source_port));
                if let Some(card) = past {
                    passed.entry(*target).or_default().push((port, position, card, source_port));
                }
                position = position.saturating_add(1);
                in_port = in_port.saturating_add(1);
            }
        }
        resolved.insert(*target, out);
    }
    let mut wired = std::mem::take(&mut routes.wired);
    // An Element's sheet card that hasn't run yet feeds nothing, so the Element uses its images
    // and planning it doesn't pull in the paid sheet run (#104).
    for (target, feeds) in resolved.iter_mut() {
        if canvas.nodes().get(target).is_some_and(|node| node.kind == element::ID) {
            feeds.retain(|feed| feed.0 != element::SHEET || canvas.nodes().get(&feed.2).is_some_and(|from| from.active.is_some()));
            if !feeds.iter().any(|feed| feed.0 == element::SHEET) {
                wired.remove(&(*target, element::SHEET));
            }
        }
    }
    // Elements a prompt mentions feed in after the wires (#104), unless a wire (perhaps through
    // routers) already brings that Element's references.
    let mentioned = crate::mentions::feeds(canvas, kinds);
    for (target, feeds) in mentioned.feeds {
        let out = resolved.entry(target).or_default();
        for (port, from, from_port) in feeds {
            if out.iter().any(|feed| feed.2 == from && feed.3 == from_port) {
                continue;
            }
            let in_port = out.iter().filter(|feed| feed.0 == port).count();
            if in_port >= MAX_FEEDS_PER_PORT {
                continue;
            }
            steps = steps.saturating_add(1);
            if steps > MAX_RESOLUTION_STEPS {
                return Err(too_large());
            }
            out.push((port, u32::try_from(in_port).unwrap_or(u32::MAX), from, from_port));
        }
    }
    // Cards a prompt `@mentions` feed their text on a port of their own (#505), unless the card is
    // made from the consumer: that would be a loop.
    let mentioned_nodes = crate::node_mentions::feeds(canvas);
    let mut mention_problems: BTreeMap<NodeId, String> = BTreeMap::new();
    mention_problems.extend(mentioned_nodes.problems.iter().map(|(id, (title, problem))| (*id, crate::node_mentions::reason(title, *problem))));
    let mut mention_loops = BTreeSet::new();
    // What each mention feeds: the consumer, the card it mentions, and the output its text comes
    // from. A card that is bypassed gives the text it passes on, under its own name.
    let mut mention_feeds: Vec<(NodeId, NodeId, Out<'_>)> = Vec::new();
    for (target, feeds) in mentioned_nodes.feeds {
        for (card, port) in feeds {
            let problem = match routes.gate((card, port)) {
                None => {
                    mention_feeds.push((target, card, (card, port)));
                    continue;
                }
                Some(gate) if gate.failure.is_some() => crate::node_mentions::Problem::Bypassed,
                Some(gate) => match gate.sources.as_slice() {
                    [(source, _)] => {
                        mention_feeds.push((target, card, *source));
                        continue;
                    }
                    [] => crate::node_mentions::Problem::Bypassed,
                    _ => crate::node_mentions::Problem::Several,
                },
            };
            let title = canvas.nodes().get(&target).map_or("", |node| crate::node_mentions::title_of(node, card));
            mention_problems.entry(target).or_insert_with(|| crate::node_mentions::reason(title, problem));
        }
    }
    if !mention_feeds.is_empty() {
        let mut next: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
        let wires = resolved.iter().flat_map(|(target, feeds)| feeds.iter().map(|feed| (feed.2, *target)));
        for (from, target) in wires.chain(mention_feeds.iter().map(|(target, _, source)| (source.0, *target))) {
            next.entry(from).or_default().insert(target);
        }
        // A mention is a loop when the mentioning card is downstream of the card it mentions:
        // with the mention's own edge, both are then in one component.
        let components = crate::node_mentions::components(&next);
        for (target, card, (from, from_port)) in mention_feeds {
            if from == target || components.get(&from).is_some_and(|c| components.get(&target) == Some(c)) {
                mention_loops.insert((target, card));
                continue;
            }
            let out = resolved.entry(target).or_default();
            let in_port = u32::try_from(out.iter().filter(|feed| feed.0 == mention::PORT).count()).unwrap_or(u32::MAX);
            out.push((mention::PORT, in_port, from, from_port));
            if card != from {
                passed.entry(target).or_default().push((mention::PORT, in_port, card, from_port));
            }
        }
        for (target, card) in &mention_loops {
            // The first of a prompt's is said.
            if mention_problems.contains_key(target) {
                continue;
            }
            let found = canvas.nodes().get(target).map(|node| crate::node_mentions::of(canvas, node, &mention_loops)).unwrap_or_default();
            let title = found.into_iter().find(|found| found.id == *card).map_or("", |found| found.title);
            mention_problems.insert(*target, crate::node_mentions::reason(title, crate::node_mentions::Problem::Loop));
        }
    }
    // Mentions came last, whatever their port is called.
    passed.values_mut().for_each(|feeds| feeds.sort_by(in_order));
    let Routes { invalid_routers, bypassed, .. } = routes;
    Ok(Incoming {
        feeds: resolved,
        wired,
        invalid,
        invalid_routers,
        bypassed,
        through,
        ambiguous: mentioned.ambiguous,
        mention_problems,
        mention_loops,
        passed,
    })
}

/// Where what comes into some inputs goes on to.
#[derive(Default)]
pub struct Onward<'a> {
    /// The inputs that take it.
    pub inputs: BTreeSet<(NodeId, &'a str)>,
    /// What stands between and only passes it on, or, bypassed with nothing to give for it, ends it.
    pub passed: BTreeSet<NodeId>,
}

/// Where what comes into the inputs `open` goes on to: past routers, past cards while they are bypassed, from
/// the outputs that pass that input on, and with `batches` past those as well.
pub fn onward<'a>(canvas: &'a Canvas, kinds: &Registry, mut open: Vec<(NodeId, &'a str)>, batches: bool) -> Onward<'a> {
    let mut found = Onward::default();
    // The wires out of each node: from which port, and where to.
    let mut out: BTreeMap<NodeId, Vec<Feed<'_>>> = BTreeMap::new();
    let mut wired = BTreeSet::new();
    for edge in canvas.edges().values() {
        out.entry(edge.from.node).or_default().push((&edge.from.port, edge.order, edge.to.node, &edge.to.port));
        wired.insert((edge.to.node, edge.to.port.as_str()));
    }
    let mut seen = BTreeSet::new();
    // From which input to which output each bypassed card passes on, once for all of its inputs. As wires, whose
    // map the browser module has already.
    let mut passages: BTreeMap<NodeId, Vec<Feed<'_>>> = BTreeMap::new();
    while let Some((id, port)) = open.pop() {
        let Some(node) = canvas.nodes().get(&id) else { continue };
        let all = node.kind == router::ID || (batches && node.kind == nodecraft_nodes::batch::ID);
        if !all && !bypass::is_on(canvas, kinds, node) {
            found.inputs.insert((id, port));
            continue;
        }
        found.passed.insert(id);
        // Every input of a router or a batch goes the same way.
        if !seen.insert((id, if all { "" } else { port })) {
            continue;
        }
        if !all && !passages.contains_key(&id) {
            let passes = bypass::passages(node, |input| wired.contains(&(id, input)));
            passages.insert(id, passes.iter().filter_map(|passage| Some((passage.input?.name.as_str(), 0, id, passage.output.name.as_str()))).collect());
        }
        let passes = passages.get(&id);
        let gives = |output: &str| all || passes.into_iter().flatten().any(|passage| (passage.0, passage.3) == (port, output));
        open.extend(out.get(&id).into_iter().flatten().filter(|wire| gives(wire.0)).map(|wire| (wire.2, wire.3)));
    }
    found
}

/// The nodes that read something through the routers and bypassed cards among `from`, whatever
/// stands between them that also only passes values on. `incoming` is [`incoming`] of this canvas.
pub(crate) fn consumers_past(canvas: &Canvas, kinds: &Registry, incoming: &Incoming<'_>, from: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
    let mut found = BTreeSet::new();
    let passes_on = |id: &NodeId| from.contains(id) && (is_router(canvas, *id) || incoming.bypassed.contains(id));
    let open: Vec<_> = canvas.edges().values().filter(|edge| passes_on(&edge.from.node)).map(|edge| (edge.to.node, edge.to.port.as_str())).collect();
    let past = if open.is_empty() { Onward::default() } else { onward(canvas, kinds, open, false) };
    found.extend(past.inputs.iter().map(|(id, _)| *id));
    let mentions = |feeds: &[Feed<'_>]| feeds.iter().any(|feed| feed.0 == mention::PORT && (from.contains(&feed.2) || past.passed.contains(&feed.2)));
    found.extend(incoming.passed.iter().filter(|(_, feeds)| mentions(feeds)).map(|(consumer, _)| *consumer));
    found
}

/// Every node after any of `from`: along the wires, whatever stands on the way, and where a prompt
/// mentions one of them.
pub fn after(canvas: &Canvas, kinds: &Registry, from: &BTreeSet<NodeId>) -> Result<BTreeSet<NodeId>, Error> {
    let incoming = incoming(canvas, kinds)?;
    let mut next: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
    for edge in canvas.edges().values() {
        next.entry(edge.from.node).or_default().insert(edge.to.node);
    }
    for (to, feeds) in &incoming.feeds {
        for (_, _, up, _) in feeds {
            next.entry(*up).or_default().insert(*to);
        }
    }
    for (to, title) in
        canvas.nodes().values().flat_map(|node| crate::node_mentions::of(canvas, node, &incoming.mention_loops).into_iter().map(|m| (node.id, m.id)))
    {
        next.entry(title).or_default().insert(to);
    }
    let mut seen = BTreeSet::new();
    let mut stack: Vec<NodeId> = from.iter().copied().collect();
    while let Some(id) = stack.pop() {
        for to in next.get(&id).into_iter().flatten() {
            if seen.insert(*to) {
                stack.push(*to);
            }
        }
    }
    Ok(seen)
}

#[cfg(test)]
mod tests;

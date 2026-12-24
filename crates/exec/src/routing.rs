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
pub use output::{OutputResolver, OutputSource, output_sources, output_type, value_sources};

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
    /// The mentioned card of a mention's feed (consumer, position on [`mention::PORT`]) that gives
    /// another card's text, because the mentioned one is bypassed.
    pub mentioned_as: BTreeMap<(NodeId, u32), NodeId>,
}

/// The nodes each node reads: past routers and bypassed cards, or along its own wires on a canvas that
/// can't be resolved.
pub fn reads(canvas: &Canvas, kinds: &Registry) -> BTreeMap<NodeId, Vec<NodeId>> {
    if let Ok(incoming) = incoming(canvas, kinds) {
        return incoming.feeds.into_iter().map(|(to, feeds)| (to, feeds.into_iter().map(|feed| feed.2).collect())).collect();
    }
    let mut reads: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for edge in canvas.edges().values() {
        reads.entry(edge.to.node).or_default().push(edge.from.node);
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

/// One output of a node that passes values on instead of making them: a router's, or a bypassed
/// card's (#1258).
type Gate<'a> = (NodeId, &'a str);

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

/// What a gate of `id` that takes `takes` reads, in input order.
fn taken<'r, 'a: 'r>(raw: &'r BTreeMap<NodeId, Vec<Feed<'a>>>, id: NodeId, takes: Takes<'a>) -> impl Iterator<Item = Gate<'a>> + 'r {
    raw.get(&id).into_iter().flatten().filter(move |feed| takes.takes(feed.0)).map(|(_, _, from, from_port)| (*from, *from_port))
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
    /// Gates that can't be resolved, and the invalid router, or the bypassed card with nothing to
    /// pass on, that is the reason.
    failures: BTreeMap<Gate<'a>, NodeId>,
    memo: BTreeMap<Gate<'a>, Vec<Gate<'a>>>,
    /// The bypassed card nearest to each gate that something passes through on its way, if any.
    through: BTreeMap<Gate<'a>, NodeId>,
    steps: usize,
}

impl Routes<'_> {
    fn passes_on(&self, id: NodeId) -> bool {
        self.routers.contains(&id) || self.bypassed.contains(&id)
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
        feeds.sort_by(|a, b| (a.0, a.1, a.2, a.3).cmp(&(b.0, b.1, b.2, b.3)));
    }
    let routers: BTreeSet<NodeId> = canvas.nodes().values().filter(|n| n.kind == router::ID).map(|n| n.id).collect();
    let bypassed: BTreeSet<NodeId> =
        canvas.nodes().values().filter(|n| bypassing && !routers.contains(&n.id) && bypass::is_on(kinds, n)).map(|n| n.id).collect();
    let invalid_routers: BTreeMap<NodeId, &'static str> = routers
        .iter()
        .filter_map(|id| {
            let node = canvas.nodes().get(id)?;
            let reason = match kinds.get(&node.kind) {
                Err(_) => "router kind is not installed",
                Ok(kind) if kind.validate_instance(node, true).is_err() => "router configuration or stored ports do not match its installed kind",
                Ok(_) => return None,
            };
            Some((*id, reason))
        })
        .collect();
    let mut gates: BTreeMap<Gate<'_>, Takes<'_>> = BTreeMap::new();
    for node in canvas.nodes().values() {
        if routers.contains(&node.id) {
            gates.extend(node.outputs.iter().map(|output| ((node.id, output.name.as_str()), Takes::All)));
        } else if bypassed.contains(&node.id) {
            let passages = bypass::passages(node, |port| wired.contains(&(node.id, port)));
            gates.extend(passages.into_iter().map(|p| ((node.id, p.output.name.as_str()), p.input.map_or(Takes::Nothing, |input| Takes::Input(&input.name)))));
        }
    }
    // A router's stored ports may not be its kind's (it is then invalid): what is wired out of it
    // still has to fail by name.
    gates.extend(canvas.edges().values().filter(|edge| routers.contains(&edge.from.node)).map(|edge| ((edge.from.node, edge.from.port.as_str()), Takes::All)));
    let mut failures: BTreeMap<Gate<'_>, NodeId> = BTreeMap::new();
    let mut through: BTreeMap<Gate<'_>, NodeId> = BTreeMap::new();
    // Kahn's order over gate → gate edges. Gates on a cycle (not valid graphs) never become
    // ready and resolve to nothing.
    let mut waiting: BTreeMap<Gate<'_>, usize> = gates.keys().map(|gate| (*gate, 0)).collect();
    let mut feeds_into: BTreeMap<Gate<'_>, Vec<Gate<'_>>> = BTreeMap::new();
    for (gate, takes) in &gates {
        for from in taken(&raw, gate.0, *takes).filter(|from| gates.contains_key(from)) {
            feeds_into.entry(from).or_default().push(*gate);
            if let Some(count) = waiting.get_mut(gate) {
                *count = count.saturating_add(1);
            }
        }
    }
    let mut ready: Vec<Gate<'_>> = waiting.iter().filter(|(_, n)| **n == 0).map(|(gate, _)| *gate).collect();
    let mut memo: BTreeMap<Gate<'_>, Vec<Gate<'_>>> = BTreeMap::new();
    let mut steps = 0usize;
    while let Some(gate) = ready.pop() {
        let takes = gates.get(&gate).copied().unwrap_or(Takes::Nothing);
        // Inspect every upstream gate even after the feed cap: invalid tails cannot vanish.
        let failure = (invalid_routers.contains_key(&gate.0) || matches!(takes, Takes::Nothing))
            .then_some(gate.0)
            .or_else(|| taken(&raw, gate.0, takes).find_map(|from| failures.get(&from).copied()));
        if let Some(failure) = failure {
            failures.insert(gate, failure);
        }
        let passed = if bypassed.contains(&gate.0) { Some(gate.0) } else { taken(&raw, gate.0, takes).find_map(|from| through.get(&from).copied()) };
        if let Some(passed) = passed {
            through.insert(gate, passed);
        }
        let mut list: Vec<Gate<'_>> = Vec::new();
        for from in taken(&raw, gate.0, takes) {
            if list.len() >= MAX_FEEDS_PER_PORT {
                break;
            }
            let room = MAX_FEEDS_PER_PORT.saturating_sub(list.len());
            if gates.contains_key(&from) {
                list.extend(memo.get(&from).into_iter().flatten().take(room).copied());
            } else {
                list.push(from);
            }
        }
        steps = steps.saturating_add(list.len().max(1));
        if steps > MAX_RESOLUTION_STEPS {
            return Err(too_large());
        }
        memo.insert(gate, list);
        for next in feeds_into.get(&gate).into_iter().flatten() {
            if let Some(count) = waiting.get_mut(next) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    ready.push(*next);
                }
            }
        }
    }
    Ok(Routes { wired, raw, routers, bypassed, invalid_routers, failures, memo, through, steps })
}

/// Resolves explicit wires and implicit mentions for planning and staleness.
pub fn incoming<'a>(canvas: &'a Canvas, kinds: &Registry) -> Result<Incoming<'a>, Error> {
    let routes = routes(canvas, kinds, true)?;
    let mut steps = routes.steps;
    let mut resolved = BTreeMap::new();
    let mut invalid = BTreeMap::new();
    let mut through = BTreeMap::new();
    for (target, feeds) in &routes.raw {
        // Routers never run, so nothing reads their own inputs.
        if routes.routers.contains(target) {
            continue;
        }
        let mut out: Vec<Feed<'_>> = Vec::new();
        let mut current_port = None;
        let (mut position, mut in_port) = (0u32, 0usize);
        for (port, _, from, from_port) in feeds {
            let gate = (*from, *from_port);
            if let Some(failure) = routes.failures.get(&gate) {
                steps = steps.saturating_add(1);
                if steps > MAX_RESOLUTION_STEPS {
                    return Err(too_large());
                }
                invalid.entry((*target, *port)).or_insert(*failure);
            }
            if let Some(passed) = routes.through.get(&gate) {
                through.entry((*target, *port)).or_insert(*passed);
            }
            if current_port != Some(*port) {
                current_port = Some(*port);
                position = 0;
                in_port = 0;
            }
            let sources: Vec<Gate<'_>> = if routes.passes_on(*from) {
                routes.memo.get(&gate).into_iter().flatten().take(MAX_FEEDS_PER_PORT.saturating_sub(in_port)).copied().collect()
            } else if in_port < MAX_FEEDS_PER_PORT {
                vec![gate]
            } else {
                Vec::new()
            };
            steps = steps.saturating_add(sources.len().max(1));
            if steps > MAX_RESOLUTION_STEPS {
                return Err(too_large());
            }
            for (source, source_port) in sources {
                out.push((port, position, source, source_port));
                position = position.saturating_add(1);
                in_port = in_port.saturating_add(1);
            }
        }
        resolved.insert(*target, out);
    }
    let Routes { mut wired, bypassed, invalid_routers, failures, memo, .. } = routes;
    // An Element's sheet card that hasn't run yet feeds nothing, so the Element uses its images
    // and planning it doesn't pull in the paid sheet run (#104).
    for (target, feeds) in resolved.iter_mut() {
        if canvas.nodes().get(target).is_some_and(|node| node.kind == element::ID) {
            feeds.retain(|feed| feed.0 != element::SHEET || canvas.nodes().get(&feed.2).is_some_and(|from| from.active.is_some()));
            // Nor does a bypassed one with nothing to pass on.
            if invalid.get(&(*target, element::SHEET)).is_some_and(|failure| bypassed.contains(failure)) {
                invalid.remove(&(*target, element::SHEET));
            }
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
    let mut mention_problems: BTreeMap<NodeId, String> =
        mentioned_nodes.problems.iter().map(|(id, (title, problem))| (*id, crate::node_mentions::reason(title, *problem))).collect();
    let mut mention_loops = BTreeSet::new();
    let mut mentioned_as = BTreeMap::new();
    // A mentioned card that is bypassed gives the text it passes on, under its own name.
    let mut mention_feeds: BTreeMap<NodeId, Vec<MentionFeed<'_>>> = BTreeMap::new();
    for (target, feeds) in mentioned_nodes.feeds {
        for (card, port) in feeds {
            let passed = match memo.get(&(card, port)) {
                Some(_) if failures.contains_key(&(card, port)) => Err(crate::node_mentions::Problem::Bypassed),
                Some(sources) => match sources.as_slice() {
                    [source] => Ok(*source),
                    [] => Err(crate::node_mentions::Problem::Bypassed),
                    _ => Err(crate::node_mentions::Problem::Several),
                },
                None => Ok((card, port)),
            };
            match passed {
                Ok(source) => mention_feeds.entry(target).or_default().push(MentionFeed { card, source }),
                Err(problem) => {
                    let title = canvas.nodes().get(&target).map_or("", |node| crate::node_mentions::title_of(node, card));
                    mention_problems.entry(target).or_insert_with(|| crate::node_mentions::reason(title, problem));
                }
            }
        }
    }
    if !mention_feeds.is_empty() {
        let mut next: BTreeMap<NodeId, BTreeSet<NodeId>> = BTreeMap::new();
        for (target, feeds) in &resolved {
            for feed in feeds {
                next.entry(feed.2).or_default().insert(*target);
            }
        }
        for (target, feeds) in &mention_feeds {
            for feed in feeds {
                next.entry(feed.source.0).or_default().insert(*target);
            }
        }
        // A mention is a loop when the mentioning card is downstream of the card it mentions:
        // with the mention's own edge, both are then in one component.
        let components = crate::node_mentions::components(&next);
        for (target, feeds) in mention_feeds {
            let out = resolved.entry(target).or_default();
            for MentionFeed { card, source: (from, from_port) } in feeds {
                if from == target || components.get(&from).is_some_and(|c| components.get(&target) == Some(c)) {
                    mention_loops.insert((target, card));
                    continue;
                }
                let in_port = u32::try_from(out.iter().filter(|feed| feed.0 == mention::PORT).count()).unwrap_or(u32::MAX);
                if card != from {
                    mentioned_as.insert((target, in_port), card);
                }
                out.push((mention::PORT, in_port, from, from_port));
            }
            if let Some(from) = mention_loops.iter().find(|pair| pair.0 == target).map(|pair| pair.1) {
                let node = canvas.nodes().get(&target);
                let title = node
                    .and_then(|node| crate::node_mentions::of(canvas, node, &mention_loops).into_iter().find(|found| found.id == from))
                    .map_or("", |found| found.title);
                mention_problems.entry(target).or_insert_with(|| crate::node_mentions::reason(title, crate::node_mentions::Problem::Loop));
            }
        }
    }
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
        mentioned_as,
    })
}

/// The nodes that read something through the routers and bypassed cards among `from`, whatever
/// stands between them that also only passes values on. `incoming` is [`incoming`] of this canvas.
pub(crate) fn consumers_past(canvas: &Canvas, incoming: &Incoming<'_>, from: &BTreeSet<NodeId>) -> BTreeSet<NodeId> {
    let passes_on = |id: NodeId| is_router(canvas, id) || incoming.bypassed.contains(&id);
    let mut stack: Vec<Gate<'_>> = from
        .iter()
        .filter(|id| passes_on(**id))
        .filter_map(|id| canvas.nodes().get(id))
        .flat_map(|node| node.outputs.iter().map(|output| (node.id, output.name.as_str())))
        .collect();
    let mut found = BTreeSet::new();
    if stack.is_empty() {
        return found;
    }
    let mut out: BTreeMap<Gate<'_>, Vec<Gate<'_>>> = BTreeMap::new();
    for edge in canvas.edges().values() {
        out.entry((edge.from.node, edge.from.port.as_str())).or_default().push((edge.to.node, edge.to.port.as_str()));
    }
    let mut seen = BTreeSet::new();
    while let Some(gate) = stack.pop() {
        if !seen.insert(gate) {
            continue;
        }
        for (to, port) in out.get(&gate).into_iter().flatten() {
            match canvas.nodes().get(to) {
                Some(node) if is_router(canvas, *to) => stack.extend(node.outputs.iter().map(|output| (*to, output.name.as_str()))),
                Some(node) if incoming.bypassed.contains(to) => {
                    let passages = bypass::passages(node, |input| incoming.wired.contains(&(*to, input)));
                    let taken = passages.into_iter().filter(|passage| passage.input.is_some_and(|input| input.name == *port));
                    stack.extend(taken.map(|passage| (*to, passage.output.name.as_str())));
                }
                _ => {
                    found.insert(*to);
                }
            }
        }
    }
    let reached: BTreeSet<NodeId> = seen.into_iter().map(|gate| gate.0).collect();
    found.extend(incoming.mentioned_as.iter().filter(|(_, card)| reached.contains(card)).map(|((consumer, _), _)| *consumer));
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

/// A card a prompt mentions, and the output its text comes from: its own, or what is passed on
/// past it while it is bypassed.
struct MentionFeed<'a> {
    card: NodeId,
    source: Gate<'a>,
}

#[cfg(test)]
mod tests;

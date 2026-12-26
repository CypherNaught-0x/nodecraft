//! A canvas copied whole. Everything on it gets an id of its own, derived from the copy's, and
//! whatever names something on the canvas (a prompt's `@mention`, a deck's or a layer's source, a
//! batch in a result's item tags) names the copy of it.
use std::collections::{BTreeMap, BTreeSet};

use nodecraft_exec::chosen;
use nodecraft_exec::fanout;
use nodecraft_exec::planner::batch_items;
use nodecraft_exec::staleness::{InputHasher, MAX_QUERY_BYTES};
use nodecraft_graph::{Canvas, CanvasContents, Comment, CommentReply, Edge, Endpoint, Field, Generation, ItemKey, Node, Tag};
use nodecraft_nodes::Registry;
use nodecraft_types::{CanvasId, CommentId, EdgeId, Error, ErrorKind, FieldId, GenerationId, ItemId, NodeId, TagId, Value};

/// A new id for the `n`th `what` of the copy `canvas`.
fn derive(canvas: CanvasId, what: &str, n: usize) -> [u8; 16] {
    let mut hash = blake3::Hasher::new_derive_key("nodecraft canvas copy ids 2026-12-22");
    hash.update(canvas.as_bytes());
    hash.update(what.as_bytes());
    hash.update(&(n as u64).to_le_bytes());
    let mut bytes = [0; 16];
    if let Some(head) = hash.finalize().as_bytes().first_chunk::<16>() {
        bytes = *head;
    }
    bytes
}

/// New ids for `old` in the same order as theirs, so what is sorted by id stays in its order.
fn renewed<T: Ord + Copy>(canvas: CanvasId, what: &str, old: &BTreeSet<T>, make: impl Fn([u8; 16]) -> T) -> Result<BTreeMap<T, T>, Error> {
    let fresh: BTreeSet<T> = (0..old.len()).map(|n| make(derive(canvas, what, n))).collect();
    if fresh.len() != old.len() {
        return Err(Error::new(ErrorKind::Conflict, "the copy's ids clash; use another copy id"));
    }
    Ok(old.iter().copied().zip(fresh).collect())
}

/// The ids of the canvas's own things, and their copies'.
struct Ids {
    canvas: (CanvasId, CanvasId),
    nodes: BTreeMap<NodeId, NodeId>,
    edges: BTreeMap<EdgeId, EdgeId>,
    fields: BTreeMap<FieldId, FieldId>,
    tags: BTreeMap<TagId, TagId>,
    comments: BTreeMap<CommentId, CommentId>,
    generations: BTreeMap<GenerationId, GenerationId>,
    /// The items of the canvas's batches and folders, which their ids are made from.
    items: BTreeMap<(NodeId, ItemId), ItemId>,
}

/// The copy of `id`, which its canvas holds.
fn new<T: Ord + Copy>(ids: &BTreeMap<T, T>, id: T) -> Result<T, Error> {
    ids.get(&id).copied().ok_or_else(|| Error::new(ErrorKind::Internal, "the canvas names something it doesn't hold"))
}

impl Ids {
    fn of(canvas: &Canvas, copy: CanvasId, kinds: &Registry) -> Result<Self, Error> {
        let comments = canvas.comments().values().flat_map(|root| std::iter::once(root.id).chain(root.replies.iter().map(|reply| reply.id))).collect();
        let generations = canvas.nodes().values().flat_map(|node| node.history.iter().map(|generation| generation.id)).collect();
        let nodes = renewed(copy, "node", &canvas.nodes().keys().copied().collect(), NodeId::from_bytes)?;
        let mut items = BTreeMap::new();
        for (old, fresh) in &nodes {
            // One that can't list its items now has its results' tags renewed all the same (`item`).
            let gives = canvas.nodes().get(old).is_some_and(|node| node.kind == nodecraft_nodes::batch::ID || node.kind == nodecraft_nodes::folder::ID);
            let Some(now) = gives.then(|| batch_items(canvas, kinds, *old).ok()).flatten() else { continue };
            let (tags, values): (Vec<ItemId>, Vec<Value>) = now.into_iter().unzip();
            let renewed = fanout::batch_tags(*fresh, &values);
            items.extend(tags.into_iter().zip(renewed).filter_map(|(tag, renewed)| Some(((*old, tag), renewed.first()?.item))));
        }
        Ok(Self {
            canvas: (canvas.id(), copy),
            nodes,
            edges: renewed(copy, "wire", &canvas.edges().keys().copied().collect(), EdgeId::from_bytes)?,
            fields: renewed(copy, "group", &canvas.fields().keys().copied().collect(), FieldId::from_bytes)?,
            tags: renewed(copy, "tag", &canvas.tags().keys().copied().collect(), TagId::from_bytes)?,
            comments: renewed(copy, "message", &comments, CommentId::from_bytes)?,
            generations: renewed(copy, "result", &generations, GenerationId::from_bytes)?,
            items,
        })
    }

    /// An item of a fanned result, under its batch's new id. One the batch no longer gives keeps an
    /// identity of its own there, told from the old one.
    fn item(&self, key: ItemKey) -> ItemKey {
        let Some(batch) = self.nodes.get(&key.batch).copied() else { return key };
        let gone = || ItemId::from_bytes(derive(CanvasId::from_bytes(*batch.as_bytes()), &key.item.to_string(), 0));
        ItemKey { batch, item: self.items.get(&(key.batch, key.item)).copied().unwrap_or_else(gone) }
    }

    /// The new form of the id written as `word`, if it names something of this canvas.
    fn named(&self, word: &str) -> Option<String> {
        let id: NodeId = word.parse().ok()?;
        // Only as the app writes ids; in any other form it is just text.
        if id.to_string() != word {
            return None;
        }
        let bytes = *id.as_bytes();
        let node = self.nodes.get(&id).map(ToString::to_string);
        let generation = || self.generations.get(&GenerationId::from_bytes(bytes)).map(ToString::to_string);
        let canvas = || (self.canvas.0 == CanvasId::from_bytes(bytes)).then(|| self.canvas.1.to_string());
        node.or_else(generation).or_else(canvas)
    }

    /// `text` with every id of this canvas's things written in it replaced by the copy's: `@mentions`
    /// and the documents some kinds keep as text name cards that way.
    fn text(&self, text: &mut String) {
        const LEN: usize = 36;
        const FIRST_HYPHEN: usize = 8;
        let mut from = 0usize;
        while let Some(hyphen) = text.get(from..).and_then(|rest| rest.find('-')).map(|at| at.saturating_add(from)) {
            from = hyphen.saturating_add(1);
            let Some(start) = hyphen.checked_sub(FIRST_HYPHEN) else { continue };
            let end = start.saturating_add(LEN);
            let Some(fresh) = text.get(start..end).and_then(|word| self.named(word)) else { continue };
            // As long as the old one, so the places after it stay where they are.
            text.replace_range(start..end, &fresh);
            from = end;
        }
    }

    fn value(&self, value: &mut Value) {
        // A stored value nests at most `MAX_VALUE_DEPTH` deep; walked without recursion all the same.
        let mut pending = vec![value];
        while let Some(value) = pending.pop() {
            match value {
                Value::Text(text) => self.text(text),
                Value::List(values) => pending.extend(values),
                _ => {}
            }
        }
    }

    fn generation(&self, old: &Generation) -> Result<Generation, Error> {
        let mut generation = old.clone().without_charges();
        generation.id = new(&self.generations, old.id)?;
        for tag in &mut generation.items {
            for key in tag.iter_mut() {
                *key = self.item(*key);
            }
            tag.sort_by_key(|key| key.batch);
        }
        for value in generation.settings.iter_mut().flat_map(|job| job.params.values_mut()) {
            self.value(value);
        }
        // The keys of jobs that may have been charged belong to the card that sent them: sent by
        // two cards they would ask for one job twice.
        for missing in generation.incomplete.iter_mut().flat_map(|incomplete| &mut incomplete.missing) {
            missing.keys.clear();
        }
        Ok(generation)
    }

    fn node(&self, old: &Node) -> Result<Node, Error> {
        let mut node = old.clone();
        node.id = new(&self.nodes, old.id)?;
        node.field = old.field.map(|id| new(&self.fields, id)).transpose()?;
        node.tag = old.tag.map(|id| new(&self.tags, id)).transpose()?;
        node.active = old.active.map(|id| new(&self.generations, id)).transpose()?;
        node.history = old.history.iter().map(|generation| self.generation(generation)).collect::<Result<_, _>>()?;
        for value in node.params.values_mut().chain(node.config.values_mut()) {
            self.value(value);
        }
        Ok(node)
    }

    fn comment(&self, old: &Comment) -> Result<Comment, Error> {
        let replies = old.replies.iter().map(|reply| Ok(CommentReply { id: new(&self.comments, reply.id)?, ..reply.clone() })).collect::<Result<_, Error>>()?;
        let node = old.node.map(|id| new(&self.nodes, id)).transpose()?;
        Ok(Comment { id: new(&self.comments, old.id)?, node, replies, ..old.clone() })
    }

    fn contents(&self, canvas: &Canvas) -> Result<CanvasContents, Error> {
        let wire = |edge: &Edge| {
            let end = |at: &Endpoint| Ok::<_, Error>(Endpoint { node: new(&self.nodes, at.node)?, port: at.port.clone() });
            Ok(Edge { id: new(&self.edges, edge.id)?, from: end(&edge.from)?, to: end(&edge.to)?, order: edge.order })
        };
        Ok(CanvasContents {
            nodes: canvas.nodes().values().map(|node| self.node(node)).collect::<Result<_, _>>()?,
            edges: canvas.edges().values().map(wire).collect::<Result<_, Error>>()?,
            fields: canvas.fields().values().map(|field| Ok(Field { id: new(&self.fields, field.id)?, ..field.clone() })).collect::<Result<_, Error>>()?,
            comments: canvas.comments().values().map(|comment| self.comment(comment)).collect::<Result<_, _>>()?,
            tags: canvas.tags().values().map(|tag| Ok(Tag { id: new(&self.tags, tag.id)?, ..tag.clone() })).collect::<Result<_, Error>>()?,
            private: canvas.is_private(),
            variation_cards: canvas.variation_cards(),
            card_layout: canvas.card_layout(),
        })
    }
}

/// `canvas` copied as `copy`, called `title`.
pub(super) fn copy(canvas: &Canvas, copy: CanvasId, title: &str, kinds: &Registry) -> Result<Canvas, Error> {
    let ids = Ids::of(canvas, copy, kinds)?;
    let contents = ids.contents(canvas)?;
    let made = Canvas::holding(copy, title, canvas.kind(), contents.clone())?;
    let Some(contents) = still_current(canvas, &made, &ids, contents, kinds) else { return Ok(made) };
    Canvas::holding(copy, title, canvas.kind(), contents)
}

/// `contents` with its up-to-date results recorded as up to date there too, if any needs it: a card
/// that names another in its settings hashes differently once it names that card's copy, though it
/// would make the same thing. `None` when nothing has to change, or the canvas is too large to tell.
fn still_current(canvas: &Canvas, made: &Canvas, ids: &Ids, mut contents: CanvasContents, kinds: &Registry) -> Option<CanvasContents> {
    let mut before = InputHasher::new(canvas, kinds, MAX_QUERY_BYTES).ok()?;
    let mut after = InputHasher::new(made, kinds, MAX_QUERY_BYTES).ok()?;
    let none = BTreeMap::new();
    let mut hashes = BTreeMap::new();
    for (old, node) in canvas.nodes().iter().filter(|(_, node)| node.history.iter().any(|generation| generation.input_hash.is_some())) {
        let copied = ids.nodes.get(old).copied()?;
        let (Some(then), Some(now)) = (before.hash(canvas, kinds, node.id, &none).ok()?, after.hash(made, kinds, copied, &none).ok()?) else { continue };
        if then != now {
            hashes.insert(copied, (then, now));
        }
    }
    if hashes.is_empty() {
        return None;
    }
    for node in &mut contents.nodes {
        let Some((then, now)) = hashes.get(&node.id) else { continue };
        for generation in node.history.iter_mut().filter(|generation| generation.input_hash == Some(*then)) {
            generation.input_hash = Some(*now);
        }
        // A result chosen on it (#1285), which its config names by its new id already, stays chosen too.
        if let Some(active) = node.active.filter(|_| chosen::holds(kinds, node, *then)) {
            node.config.insert(chosen::CHOSEN_CONFIG.into(), chosen::entry(active, *now));
        }
    }
    Some(contents)
}

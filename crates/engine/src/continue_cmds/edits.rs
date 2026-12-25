//! A Timeline's clips and a Layer Editor's image layers are stored by the card their file comes from, so
//! those cut from a result in use would lose their place, trims and look once a Batch takes its wire over.
//! They go on with a chosen result instead: the same file where it is among the chosen, else the next one
//! of the same card. That is what they do too when another result of the card is put in use.
//!
//! Behind a Batch they are stored by its places, and past a bypassed card (#1258) under that one's name. While a card in that Batch has no result, nobody can say
//! which file has which place, so they stay as they are and the answer says so.
use super::{Piece, about};
use crate::commands::Context;
use crate::wired_media::wired_media;
use crate::{layer_cmds, timeline_cmds};
use nodecraft_actions::layers::Content;
use nodecraft_exec::planner::batch_items;
use nodecraft_graph::{Canvas, Change, Changeset, Node};
use nodecraft_nodes::timeline::{self, MAX_STRUCTURAL_CLIPS};
use nodecraft_nodes::{Registry, batch, layers};
use nodecraft_types::{AssetRef, Blake3, Error, NodeId, Value};
use serde_json::Value as Json;

/// A file wired into an editor: its port, the card it is stored under, its place among that card's.
struct Slot<'a> {
    port: &'a str,
    origin: String,
    nth: u32,
    file: Option<Blake3>,
    /// The card that has the file: another one where a bypassed card stands between.
    from: NodeId,
    /// It comes from a Batch whose items can't be told now.
    unread: bool,
}

impl Slot<'_> {
    fn is(&self, port: &str, origin: &str, nth: u32) -> bool {
        self.port == port && self.origin == origin && self.nth == nth
    }
}

fn file_of(value: &Value) -> Option<&AssetRef> {
    if let Value::Media(asset) = value { Some(asset) } else { None }
}

fn slots<'a>(canvas: &Canvas, kinds: &Registry, node: &'a Node) -> Result<Vec<Slot<'a>>, Error> {
    let incoming = nodecraft_exec::routing::incoming(canvas, kinds)?;
    let mut slots: Vec<Slot<'a>> = Vec::new();
    for port in node.inputs.iter().map(|input| input.name.as_str()) {
        for (origin, file, from) in wired_media(canvas, kinds, (&incoming, node.id), port, MAX_STRUCTURAL_CLIPS, &file_of) {
            let before = slots.iter().filter(|slot| slot.port == port && slot.origin == origin).count();
            let unread = |id| canvas.nodes().get(&id).is_some_and(|node| node.kind == batch::ID) && batch_items(canvas, kinds, id).is_err();
            let unread = file.is_none() && unread(from);
            slots.push(Slot { port, origin, nth: u32::try_from(before).unwrap_or(u32::MAX), file: file.map(|asset| asset.hash), from, unread });
        }
    }
    Ok(slots)
}

fn holds(value: &Value, file: Blake3) -> bool {
    match value {
        Value::Media(asset) => asset.hash == file,
        Value::List(values) => values.iter().any(|value| holds(value, file)),
        _ => false,
    }
}

/// The chosen card whose result in use fills `slot`, wired in directly, past a bypassed card or through a batch;
/// or the bypassed card that `slot` counts as, whose results were chosen themselves.
fn card_of(slot: &Slot<'_>, canvas: &Canvas, pieces: &[Piece<'_>]) -> Option<NodeId> {
    pieces.iter().map(|piece| piece.from.node).find(|card| {
        let in_use = canvas.nodes().get(card).and_then(|node| node.history.iter().find(|result| Some(result.id) == node.active));
        let gives = |file| in_use.is_some_and(|result| result.outputs.iter().any(|value| holds(value, file)));
        *card == slot.from || card.to_string() == slot.origin || slot.file.is_some_and(gives)
    })
}

/// Where each of `before` goes among `after`: the same file first, then what is new of the same card.
fn follow(before: &[Slot<'_>], after: &[Slot<'_>], canvas: &Canvas, pieces: &[Piece<'_>]) -> Vec<Option<usize>> {
    let mut to = vec![None; before.len()];
    for pass in 0..3 {
        for (at, slot) in before.iter().enumerate().filter(|(at, _)| pass == 0 || to.get(*at) == Some(&None)).collect::<Vec<_>>() {
            let card = if pass == 2 { card_of(slot, canvas, pieces) } else { None };
            let found = after.iter().enumerate().position(|(place, new)| {
                new.port == slot.port
                    && !to.contains(&Some(place))
                    && match pass {
                        0 => new.file == slot.file && new.is(slot.port, &slot.origin, slot.nth),
                        1 => new.file == slot.file && new.file.is_some(),
                        _ => new.file.is_some_and(|file| pieces.iter().any(|piece| Some(piece.from.node) == card && holds(piece.value, file))),
                    }
            });
            if let Some(slot) = to.get_mut(at) {
                *slot = found;
            }
        }
    }
    to
}

/// Adds to `changes` what keeps the edits of each of `those` cards that stores them by where a file comes
/// from. One that is bypassed keeps them too, for when it is back. Answers for each of its inputs whether
/// clips or layers `moved` to a chosen result, whether some are `left` without one, and whether some are
/// `unfollowed`: behind a Batch that can't be read now.
pub(super) fn carry(
    c: &Context<'_>,
    canvas: &Canvas,
    those: &dyn Fn(&NodeId) -> bool,
    pieces: &[Piece<'_>],
    changes: &mut Vec<Change>,
) -> Result<Vec<Json>, Error> {
    let mut said = Vec::new();
    let mut project = None;
    let editors = canvas.nodes().values().filter(|node| [timeline::ID, layers::ID].contains(&node.kind.as_str()));
    for node in editors.filter(|node| those(&node.id)) {
        if project.is_none() {
            project = Some(Changeset::new(changes.clone()).stage(c.document)?.0);
        }
        let Some(new) = project.as_ref().and_then(|project| project.canvases().get(&canvas.id())) else { continue };
        let (before, after) = (slots(canvas, c.kinds, node)?, slots(new, c.kinds, node)?);
        // What counts as coming from a card whose items can't be told, before the change or after it.
        let unread = |origin: &str| before.iter().chain(&after).any(|slot| slot.unread && slot.origin == origin);
        let to = follow(&before, &after, canvas, pieces);
        let mut words: Vec<(&str, &str)> = Vec::new();
        let mut changed = false;
        // Renames the file a clip or layer is stored under; one that wasn't connected stays as it is.
        let mut rename = |port: &'static str, origin: &mut String, nth: &mut u32| {
            if unread(origin) {
                if !words.contains(&(port, "unfollowed")) {
                    words.push((port, "unfollowed"));
                }
                return;
            }
            let Some((slot, to)) = before.iter().zip(&to).find(|(slot, _)| slot.is(port, origin, *nth)) else { return };
            let word = match to.and_then(|to| after.get(to)) {
                Some(new) if new.is(port, origin, *nth) => return,
                Some(new) => {
                    (*origin, *nth) = (new.origin.clone(), new.nth);
                    changed = true;
                    "moved"
                }
                None => {
                    // Another file may have its place in a batch now; it keeps its own card's name.
                    if let Some(card) = card_of(slot, canvas, pieces) {
                        *origin = card.to_string();
                        changed = true;
                    }
                    "left"
                }
            };
            if !words.contains(&(slot.port, word)) {
                words.push((slot.port, word));
            }
        };
        // What can't be read has no edits to keep; the editor says so itself.
        let (config, stored) = if node.kind == timeline::ID {
            let Ok(mut stored) = timeline_cmds::stored(node) else { continue };
            for clip in &mut stored.clips {
                rename(clip.input.port(), &mut clip.origin, &mut clip.nth);
            }
            (timeline::CONFIG, stored.encode()?)
        } else {
            let Ok(mut stored) = layer_cmds::stored(node) else { continue };
            for layer in &mut stored.layers {
                if let Content::Source { origin, nth, .. } = &mut layer.content {
                    rename(layers::INPUT, origin, nth);
                }
            }
            (layers::CONFIG, stored.encode().map_err(layer_cmds::unusable)?)
        };
        if changed {
            let mut node = node.clone();
            node.config.insert(config.into(), Value::Text(stored));
            changes.push(Change::SetNode { canvas: canvas.id(), node });
        }
        said.extend(words.into_iter().map(|(port, word)| about(node.id, port, "edits", word)));
    }
    Ok(said)
}

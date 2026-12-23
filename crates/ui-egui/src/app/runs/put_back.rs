//! What cards said about their last run, after a kept state of the project took its place
//! (`version.restore`, or a version or an earlier save opened as a copy). A failure or a stop is said
//! about what the card asked for then. On a card that asks for something else again, beside a result
//! it had before, it would be untrue. Whatever may have cost something stays said.
use super::Runs;
use nodecraft_engine::{Session, run_jobs::says_may_be_billed};
use nodecraft_graph::{Node, Project};
use nodecraft_types::{CanvasId, NodeId};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hasher as _};

/// The commands that put a kept state in the project's place.
const PUT_BACK: [&str; 4] = ["version.restore", "version.open", "file.restore_version", "recovery.open_copy"];

/// What the cards whose last run failed or was stopped held then.
#[derive(Default)]
pub(super) struct Asked {
    cards: BTreeMap<(CanvasId, NodeId), Option<u64>>,
    /// The revision looked at last.
    revision: u64,
}

fn card(document: &Project, (canvas, node): (CanvasId, NodeId)) -> Option<&Node> {
    document.canvases().get(&canvas)?.nodes().get(&node)
}

/// Everything of a card that a run reads or makes; not its place or its name.
fn held(node: &Node) -> Option<u64> {
    let holds = (&node.kind, &node.params, &node.config, &node.inputs, &node.outputs, node.active, node.history.len());
    let mut hasher = DefaultHasher::new();
    hasher.write(&serde_json::to_vec(&holds).ok()?);
    Some(hasher.finish())
}

impl Runs {
    /// Once a frame, after the host's news: notes what the cards that ended without a result held, and
    /// after a kept state took the project's place, lets go of what no longer fits its card.
    pub(super) fn follow_document(&mut self, session: &Session) {
        let document = session.document();
        let (failed, stopped) = (&self.failed, &self.stopped);
        self.asked_for.cards.retain(|at, _| failed.contains_key(at) || stopped.contains_key(at));
        for at in failed.keys().chain(stopped.keys()) {
            self.asked_for.cards.entry(*at).or_insert_with(|| card(document, *at).and_then(held));
        }
        let (seen, now) = (std::mem::replace(&mut self.asked_for.revision, session.revision()), session.revision());
        // Nothing to say, nothing new, or another session's numbers.
        if self.asked_for.cards.is_empty() || seen == now {
            return;
        }
        if !session.events_since(seen).is_ok_and(|events| events.iter().any(|event| PUT_BACK.contains(&event.command))) {
            return;
        }
        let changed = |at: &(CanvasId, NodeId), then: &Option<u64>| card(document, *at).is_some_and(|node| held(node) != *then);
        let outdated = self.asked_for.cards.iter().filter(|(at, then)| changed(at, then) && !self.may_have_cost(**at));
        let outdated: Vec<_> = outdated.map(|(at, _)| *at).collect();
        for at in outdated {
            self.failed.remove(&at);
            self.stopped.remove(&at);
            self.asked_for.cards.remove(&at);
        }
    }

    /// Whether anything sent for the card was billed, or may have been.
    fn may_have_cost(&self, at: (CanvasId, NodeId)) -> bool {
        self.charged.contains(&at)
            || self.card(at.0, at.1).maybe_charged
            || self.failed.get(&at).is_some_and(|failure| says_may_be_billed(&failure.reason))
            || self.jobs.iter().any(|job| (job.canvas, job.node) == at && job.priced && job.sent)
    }
}

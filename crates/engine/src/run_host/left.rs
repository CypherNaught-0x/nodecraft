//! What is left to make of a card's variations (#81), for going on after a run that made only some of
//! them (#1239). A run that goes on may make nothing, or be followed by another, so what the last one
//! was asked for isn't what the card lacks. That is read off the project instead: a result's id is made
//! from its run ([`result_id`]), so the results these runs put on the card are found there, and only
//! those made from what the card asks for now count. One that was undone, deleted or made from another
//! prompt is missing. Where that can't be told, it is said so, and nobody is promised that finished ones
//! aren't made again.
use crate::Session;
use nodecraft_exec::run::{ResumeRecipe, job_behind, result_id};
use nodecraft_exec::staleness::input_hash;
use nodecraft_exec::variations::{MAX_VARIATIONS, requested};
use nodecraft_types::{Blake3, CanvasId, NodeId, ProjectId};
use std::collections::BTreeMap;

/// What a run that goes on with a card has to make of its variations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VariationsLeft {
    /// All the card asks for: its last runs left it none that it could keep.
    All,
    /// This many, fewer than the card asks for. 0 when nothing is missing.
    Missing(usize),
    /// Some may be finished, and nothing says how many. A run makes all of them.
    Unknown,
}

impl VariationsLeft {
    /// Whether a run can go on with exactly what is missing: something is, and it is known what.
    pub fn is_known(self) -> bool {
        !matches!(self, Self::Unknown | Self::Missing(0))
    }
}

/// How many results `node` holds that were made from what it asks for now, by any run.
pub fn made_as_it_is(session: &Session, canvas: CanvasId, node: NodeId) -> usize {
    let on = session.document().canvases().get(&canvas);
    let Some((on, card)) = on.and_then(|on| Some((on, on.nodes().get(&node)?))).filter(|(_, card)| !card.history.is_empty()) else { return 0 };
    let Ok(now) = input_hash(on, session.kinds(), node) else { return 0 };
    card.history.iter().filter(|made| made.input_hash == Some(now)).count()
}

/// The runs that made a card's variations since it was last run for all of them.
struct Making {
    /// How many results they were to make together.
    wanted: usize,
    /// How many variations the card asked for then.
    asked: usize,
    runs: Vec<[u8; 16]>,
    /// What the card asked for when the last of them began, if nothing before it was to change that.
    input: Option<Blake3>,
}

/// The cards with variations that were run.
#[derive(Default)]
pub(super) struct Makings(BTreeMap<(ProjectId, CanvasId, NodeId), Making>);

/// How many results of its runs a card holds.
#[derive(Clone, Copy, Default)]
struct Kept {
    /// Made from what it asks for now.
    current: usize,
    /// Of which that isn't known.
    unsure: usize,
}

impl Making {
    /// How many are wanted by now: as many more or fewer as the card asks for since.
    fn wanted_of(&self, requested: usize) -> usize {
        self.wanted.saturating_add(requested).saturating_sub(self.asked)
    }

    /// The results `run` made that `node` holds, or a card beside it (#808).
    fn made<'a>(canvas: &'a nodecraft_graph::Canvas, node: &'a nodecraft_graph::Node, run: &'a [u8; 16]) -> impl Iterator<Item = Option<Blake3>> + 'a {
        (0..MAX_VARIATIONS).filter_map(move |variant| {
            let id = result_id(run, node.id, variant);
            let beside = canvas.nodes().get(&crate::variation_cmds::card_id(id));
            [Some(node), beside].into_iter().flatten().flat_map(|card| &card.history).find(|made| made.id == id).map(|made| made.input_hash)
        })
    }

    fn kept(&self, canvas: &nodecraft_graph::Canvas, node: &nodecraft_graph::Node, now: Option<Blake3>) -> Kept {
        let mut kept = Kept::default();
        for hash in self.runs.iter().flat_map(|run| Self::made(canvas, node, run)) {
            match (hash, now) {
                (Some(hash), Some(now)) if hash == now => kept.current = kept.current.saturating_add(1),
                (Some(_), Some(_)) => {}
                _ => kept.unsure = kept.unsure.saturating_add(1),
            }
        }
        kept
    }
}

impl Makings {
    /// Run `run` began on `canvas`. `cards` are how many variations it makes of each of its cards, and
    /// how many the card asks for. `fed` says which cards wait for another one of the run.
    pub(super) fn begun(
        &mut self,
        session: &Session,
        canvas: CanvasId,
        run: [u8; 16],
        cards: impl Iterator<Item = (NodeId, usize, usize)>,
        fed: impl Fn(NodeId) -> bool,
    ) {
        let project = session.document().id();
        let Some(on) = session.document().canvases().get(&canvas) else { return };
        for (node, makes, asked) in cards {
            let at = (project, canvas, node);
            let before = self.0.remove(&at);
            let Some(card) = on.nodes().get(&node).filter(|_| asked > 1) else { continue };
            let input = input_hash(on, session.kinds(), node).ok();
            let making = match before.filter(|_| makes < asked) {
                Some(mut before) => {
                    let kept = before.kept(on, card, input);
                    let made = kept.current.saturating_add(kept.unsure);
                    before.wanted = before.wanted_of(asked).max(made.saturating_add(makes));
                    // One that left nothing here has nothing to be found by.
                    before.runs.retain(|run| Making::made(on, card, run).next().is_some());
                    before.runs.push(run);
                    before
                }
                None => Making { wanted: makes, asked, runs: vec![run], input: None },
            };
            self.0.insert(at, Making { asked, input: input.filter(|_| !fed(node)), ..making });
        }
    }

    /// A job of an earlier launch is followed: `key` is its scheduler's, which names its run.
    pub(super) fn restored(&mut self, at: (ProjectId, CanvasId), key: &str, recipe: Option<&ResumeRecipe>) {
        let Some((recipe, variations)) = recipe.and_then(|recipe| Some((recipe, recipe.variations?))) else { return };
        // A job sent again under the key of an earlier run doesn't say which run it was.
        let Some((run, _)) = job_behind(key, recipe.node, recipe.generation) else { return };
        let bounded = |count: u32| usize::try_from(count).unwrap_or(MAX_VARIATIONS).clamp(1, MAX_VARIATIONS);
        let making = Making { wanted: bounded(variations.run), asked: bounded(variations.card), runs: vec![run], input: recipe.input_hash };
        self.0.insert((at.0, at.1, recipe.node), making);
    }

    pub(super) fn left(&self, session: &Session, canvas: CanvasId, node: NodeId) -> VariationsLeft {
        let document = session.document();
        let Some((on, card)) = document.canvases().get(&canvas).and_then(|on| Some((on, on.nodes().get(&node)?))) else { return VariationsLeft::All };
        let requested = requested(card);
        let now = || input_hash(on, session.kinds(), node).ok();
        let Some(making) = self.0.get(&(document.id(), canvas, node)) else {
            // Not run since NodeCraft started, as far as is known: what it holds may be some of them.
            let known = requested < 2
                || card.history.is_empty()
                || now().is_some_and(|now| card.history.iter().all(|made| made.input_hash.is_some_and(|made| made != now)));
            return if known { VariationsLeft::All } else { VariationsLeft::Unknown };
        };
        let now = now();
        let kept = making.kept(on, card, now);
        if kept.unsure > 0 {
            return VariationsLeft::Unknown;
        }
        let left = making.wanted_of(requested).saturating_sub(kept.current);
        if left >= requested {
            return VariationsLeft::All;
        }
        // Fewer than it asks for although none of these runs' is there: others were finished before
        // them, for what the card asked then.
        if kept.current == 0 && left > 0 {
            return match (making.input, now) {
                (Some(then), Some(now)) if then == now => VariationsLeft::Missing(left),
                (Some(_), Some(_)) => VariationsLeft::All,
                _ => VariationsLeft::Unknown,
            };
        }
        VariationsLeft::Missing(left)
    }
}

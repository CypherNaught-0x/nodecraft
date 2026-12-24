//! Going on with several results at once (#1248): what is ticked in a card's results, in the image
//! viewer and among a batch's items, and the source cards and Batch it becomes (`history.continue`).
//!
//! Ticks are view state, kept for each canvas until they went on or were let go. Going on is one undo
//! step and runs nothing: what comes next is priced by the read-only quote the cards use, said with the
//! number of jobs, and its button asks the question every run asks.
use super::generate::{Quote, RunKind};
use super::notices::{NoticeKind, Target};
use super::*;
use crate::history::Choosing;
use nodecraft_engine::continue_cmds::{Chosen, origin, output_of, values_of, values_of_item};
use nodecraft_engine::library_attach_cmds::MAX_ITEMS;
use nodecraft_engine::result_settings::{Recorded, call_of};
use nodecraft_engine::run_cmds::quote_ahead;
use nodecraft_types::GenerationId;

/// Names a sentence lists before it only counts.
const NAMED: usize = 3;

/// The ticks of every canvas looked at, and what is shown of those on the open one.
#[derive(Default)]
pub(super) struct ChosenResults {
    ticks: BTreeMap<CanvasId, Vec<Chosen>>,
    /// What [`Self::shown`] was worked out for.
    key: Option<(CanvasId, u64, usize, bool, usize)>,
    /// Counts what the person changed.
    changed: usize,
    open: Option<(CanvasId, NodeId)>,
    shown: Arc<Choosing>,
}

impl ChosenResults {
    pub(super) fn shown(&self) -> Arc<Choosing> {
        self.shown.clone()
    }
}

/// What `history.continue` answers, as far as it is said.
#[derive(serde::Deserialize)]
struct Answer {
    batch: Option<NodeId>,
    sources: Vec<Source>,
    feeds: Vec<Feed>,
    kept: Vec<Kept>,
}

#[derive(serde::Deserialize)]
struct Source {
    id: NodeId,
    kind: String,
}

#[derive(serde::Deserialize)]
struct Feed {
    node: NodeId,
    takes: String,
}

#[derive(serde::Deserialize)]
struct Kept {
    node: NodeId,
    reason: String,
}

/// "4 pictures".
fn several(kind: &str, count: usize) -> String {
    let [one, many] = match kind {
        "source.text" => ["text", "texts"],
        "source.image" => ["picture", "pictures"],
        "source.video" => ["video", "videos"],
        "source.audio" => ["sound", "sounds"],
        "source.mesh" => ["3D model", "3D models"],
        _ => ["document", "documents"],
    };
    format!("{count} {}", if count == 1 { one } else { many })
}

/// "“Clip”, “Board” and 2 more cards".
fn list(names: &[String]) -> String {
    let quoted: Vec<String> = names.iter().take(NAMED).map(|name| format!("“{name}”")).collect();
    let more = names.len().saturating_sub(quoted.len());
    match quoted.as_slice() {
        _ if more > 0 => format!("{} and {more} more {}", quoted.join(", "), if more == 1 { "card" } else { "cards" }),
        [first @ .., last] if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => quoted.concat(),
    }
}

/// The values of a result, or of one `item` of a batch, on the output that feeds other cards.
fn values(canvas: &Canvas, node: NodeId, generation: GenerationId, item: Option<usize>) -> Vec<Chosen> {
    let Some(node) = canvas.nodes().get(&node) else { return Vec::new() };
    let Some((result, port)) = node.history.iter().find(|result| result.id == generation).zip(output_of(canvas, node)) else { return Vec::new() };
    match item {
        Some(item) => values_of_item(node, result, port, item),
        None => values_of(node, result, port),
    }
}

/// The values of several results, card by card from the oldest result to the newest.
pub(super) fn values_of_all(canvas: &Canvas, results: &[(NodeId, GenerationId)]) -> Vec<Chosen> {
    let mut placed: Vec<(NodeId, Option<usize>, GenerationId)> = results
        .iter()
        .map(|(id, generation)| {
            let at = canvas.nodes().get(id).and_then(|node| node.history.iter().position(|result| result.id == *generation));
            (*id, at, *generation)
        })
        .collect();
    placed.sort();
    placed.into_iter().flat_map(|(node, _, generation)| values(canvas, node, generation, None)).collect()
}

/// Why `results` can't go on as they are, if there are any.
pub(super) fn why_not(session: &Session, canvas: CanvasId, results: &[Chosen]) -> Option<String> {
    if results.is_empty() {
        return None;
    }
    let id = NodeId::from_bytes([0xfe; 16]);
    let error = session.enabled("history.continue", &json!({"canvas": canvas, "results": results, "id": id, "at": {"x": 0, "y": 0}})).err()?;
    Some(crate::palette::sentence(&error.message))
}

impl NodeCraftApp {
    /// Follows the open canvas: ticks of results that are gone go, and whether the rest can go on is
    /// asked again when something changed.
    pub(super) fn keep_chosen(&mut self) {
        let edits = self.session.access().role.edits();
        // A file that arrives in a shared project changes no revision.
        let key = (self.canvas, self.session.revision(), self.session.assets().len(), edits, self.chosen.changed);
        if self.chosen.key == Some(key) {
            return;
        }
        self.chosen.key = Some(key);
        let canvas = self.session.document().canvases().get(&self.canvas);
        let there = |node: NodeId, generation: GenerationId| {
            canvas.and_then(|canvas| canvas.nodes().get(&node)).is_some_and(|node| node.history.iter().any(|result| result.id == generation))
        };
        let picks = self.chosen.ticks.entry(self.canvas).or_default();
        picks.retain(|pick| there(pick.node, pick.generation));
        let picks = picks.clone();
        let has_several = |node: &NodeId| canvas.and_then(|canvas| canvas.nodes().get(node)).is_some_and(|node| node.history.len() > 1);
        let open = self.chosen.open.filter(|(canvas, node)| *canvas == self.canvas && has_several(node)).map(|(_, node)| node);
        let why_not = if edits { why_not(&self.session, self.canvas, &picks) } else { None };
        let shown = Choosing { picks, open, why_not, edits };
        if *self.chosen.shown != shown {
            self.chosen.shown = Arc::new(shown);
        }
    }

    /// Gives the results of `node` boxes to tick; with none, lets go of every tick.
    pub(super) fn choose_results(&mut self, node: Option<NodeId>) {
        self.chosen.changed = self.chosen.changed.wrapping_add(1);
        self.chosen.open = node.map(|node| (self.canvas, node));
        if node.is_none() {
            self.chosen.ticks.remove(&self.canvas);
        }
        self.keep_chosen();
    }

    /// Ticks all of a result, or takes away whatever is ticked of it.
    pub(super) fn tick_result(&mut self, node: NodeId, generation: GenerationId) {
        let ticked: Vec<Chosen> = self.chosen.shown.picks.iter().filter(|pick| pick.node == node && pick.generation == generation).cloned().collect();
        if !ticked.is_empty() {
            return self.tick_values(&ticked);
        }
        let values = self.values_on(node, generation, None);
        self.tick_values(&values);
    }

    /// The values of a result, or of one `item` of a batch, on the output that feeds other cards.
    pub(super) fn values_on(&self, node: NodeId, generation: GenerationId, item: Option<usize>) -> Vec<Chosen> {
        self.session.document().canvases().get(&self.canvas).map_or_else(Vec::new, |canvas| values(canvas, node, generation, item))
    }

    /// Ticks `values`, or takes their ticks away when all of them have one.
    pub(super) fn tick_values(&mut self, values: &[Chosen]) {
        if !self.session.access().role.edits() {
            return;
        }
        let ticks = self.chosen.ticks.entry(self.canvas).or_default();
        if values.iter().all(|value| ticks.contains(value)) {
            ticks.retain(|tick| !values.contains(tick));
        } else {
            let new: Vec<Chosen> = values.iter().filter(|value| !ticks.contains(value)).cloned().collect();
            if ticks.len().saturating_add(new.len()) > MAX_ITEMS {
                self.notice = self.notices.warning(format!("{}. This would make it {}.", crate::history::choose::FULL, ticks.len().saturating_add(new.len())));
                return;
            }
            ticks.extend(new);
        }
        self.chosen.changed = self.chosen.changed.wrapping_add(1);
        self.keep_chosen();
    }

    /// Goes on with everything that is ticked, or with all of one result.
    pub(super) fn continue_chosen(&mut self, only: Option<(NodeId, GenerationId)>, t: &Tokens) {
        let results = match only {
            Some((node, generation)) => self.values_on(node, generation, None),
            None => self.chosen.shown.picks.clone(),
        };
        let done = self.continue_with(&results, t);
        if done && only.is_none() {
            self.choose_results(None);
        }
    }

    /// `history.continue`: the new cards go in a free place right of the first result's card, selected.
    /// Returns whether they are there.
    pub(super) fn continue_with(&mut self, results: &[Chosen], t: &Tokens) -> bool {
        match self.place_chosen(results, t) {
            Ok(answer) => {
                self.say_continued(&answer);
                true
            }
            Err(error) => {
                self.notice = self.notices.error(crate::palette::sentence(&error.message));
                false
            }
        }
    }

    fn place_chosen(&mut self, results: &[Chosen], t: &Tokens) -> Result<Answer, Error> {
        let document = self.session.document();
        let id = ids::node_id(document, ("continue", self.canvas, self.session.revision(), results))
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "Couldn’t allocate a node id; try again."))?;
        let step = t.card_width + t.card_padding * 4.0;
        let mut params = json!({"canvas": self.canvas, "results": results, "id": id, "at": {"x": 0, "y": 0}, "step": step});
        let rects: Vec<Rect> =
            self.session.preview_created_nodes("history.continue", &params)?.iter().map(|node| payload_rect(&self.session, self.canvas, node, t)).collect();
        let block = rects.into_iter().reduce(|a, b| a.union(b)).ok_or_else(|| Error::new(ErrorKind::Internal, "no card would be made"))?;
        let from = results.first().and_then(|result| document.canvases().get(&self.canvas)?.nodes().get(&result.node));
        let from = from.map(|node| payload_rect(&self.session, self.canvas, node, t)).ok_or_else(|| Error::new(ErrorKind::NotFound, "The card is gone."))?;
        // Where the cards behind it are, there is mostly no room; then it goes near that.
        let wanted = Pos2::new(from.right() + t.layout_gap + block.width() / 2.0, from.top() + block.height() / 2.0);
        let by = self.free_spot(wanted, block.size()) - block.center();
        params["at"] = json!({"x": by.x, "y": by.y});
        let answer = self.session.dispatch("history.continue", &params)?;
        let answer: Answer =
            serde_json::from_value(answer).map_err(|_| Error::new(ErrorKind::Internal, "what was made couldn’t be read; it is on the canvas"))?;
        let made: Vec<NodeId> = answer.sources.iter().map(|source| source.id).chain(answer.batch).collect();
        // What was made is to be seen.
        self.viewer = None;
        self.bring_into_view(&made);
        // The one card the rest is about: all of them together have nothing to set.
        if let Some(giver) = answer.batch.or_else(|| made.first().copied()) {
            self.selection.only(giver);
        }
        Ok(answer)
    }

    /// Says what goes on where, how many jobs that will be and what they cost.
    fn say_continued(&mut self, answer: &Answer) {
        let count = answer.sources.len();
        let what = answer.sources.first().map(|source| several(&source.kind, count)).unwrap_or_default();
        let goes = if count == 1 { "goes" } else { "go" };
        let canvas = self.session.document().canvases().get(&self.canvas);
        let named = |id: &NodeId| {
            let node = canvas.and_then(|canvas| canvas.nodes().get(id));
            node.map_or_else(String::new, |node| {
                let title = crate::card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor()));
                sheet_view::line(&title)
            })
        };
        let unique = |ids: &mut dyn Iterator<Item = NodeId>| {
            let mut seen = Vec::new();
            ids.for_each(|id| {
                if !seen.contains(&id) {
                    seen.push(id);
                }
            });
            seen
        };
        let nodes = unique(&mut answer.feeds.iter().map(|feed| feed.node));
        let (mut kind, mut action) = (NoticeKind::Success, None);
        let mut text = if nodes.is_empty() {
            let them = if count == 1 { "it" } else { "them" };
            match answer.batch {
                Some(_) => format!("{what} are in a Batch now. Connect it to the card that should go on with {them}."),
                None => format!("{what} is on a card of its own now. Connect it to the card that should go on with {them}."),
            }
        } else {
            let into = list(&nodes.iter().map(named).collect::<Vec<_>>());
            let request = json!({"canvas": self.canvas, "mode": RunKind::Generate.mode(), "nodes": nodes});
            let quote = quote_ahead(&self.session, &request, &self.provider_settings()).ok().as_ref().and_then(Quote::read);
            match quote {
                Some(quote) if quote.runs() => {
                    let jobs = quote.jobs().map(|jobs| if jobs == 1 { "1 job, ".into() } else { format!("{jobs} jobs, ") }).unwrap_or_default();
                    let price = quote.price();
                    let free = price == "No charge";
                    let price = match price.as_str() {
                        "No charge" => "no charge".into(),
                        "Unknown price" => "price unknown".into(),
                        price => price.strip_prefix("Up to ").map_or_else(|| price.to_owned(), |most| format!("up to {most}")),
                    };
                    action = Some(("Review and run", Target::Run(self.canvas, nodes)));
                    let rest = if free { "" } else { " Nothing has run yet." };
                    format!("{what} {goes} on into {into}: {jobs}{price}.{rest}")
                }
                Some(quote) if quote.refusal().is_some() => {
                    kind = NoticeKind::Warning;
                    action = nodes.first().map(|node| ("Show card", Target::Card(self.canvas, *node)));
                    let why = quote.refusal().unwrap_or_default();
                    format!("{what} {goes} on into {into}, but that can’t run yet: {}", crate::palette::sentence(why))
                }
                _ => format!("{what} {goes} on into {into}."),
            }
        };
        let together = unique(&mut answer.feeds.iter().filter(|feed| feed.takes == "together").map(|feed| feed.node));
        if count > 1 && !together.is_empty() {
            let takes = if together.len() == 1 { "takes" } else { "take" };
            text.push_str(&format!(" {} {takes} all {count} together, in one job.", list(&together.iter().map(named).collect::<Vec<_>>())));
        }
        if let Some(first) = answer.kept.first() {
            kind = NoticeKind::Warning;
            let kept = unique(&mut answer.kept.iter().map(|kept| kept.node));
            let names = list(&kept.iter().map(named).collect::<Vec<_>>());
            text.push_str(&if kept.len() == 1 {
                format!(" {names} keeps the result in use: {}.", first.reason)
            } else {
                format!(" {names} keep the result in use.")
            });
        }
        self.notice = match action {
            Some((label, target)) => self.notices.with_target(kind, text, label, target),
            None if kind == NoticeKind::Warning => self.notices.warning(text),
            None => self.notices.success(text),
        };
    }

    /// The result a card made this way holds, while that is there.
    pub(super) fn result_held(&self, id: NodeId) -> Option<Recorded> {
        let nodes = self.session.document().canvases().get(&self.canvas)?.nodes();
        let holder = nodes.get(&id)?;
        let from = origin(holder)?;
        let card = nodes.get(&from.node)?;
        let result = card.history.iter().find(|result| result.id == from.generation)?;
        let port = from.port.as_deref()?;
        let value = card.outputs.iter().position(|output| output.name == port).and_then(|at| result.outputs.get(at))?;
        let mut budget = nodecraft_engine::export_leaves::Budget::default();
        let mut leaves = nodecraft_engine::export_leaves::iter(value, !result.items.is_empty(), &mut budget).flatten();
        let value = leaves.find(|leaf| leaf.item == from.item)?.value;
        // Another file or text may have been put into it since.
        holder.params.values().find(|held| *held == value)?;
        let call = call_of(card, from.generation, port, from.item);
        Some(Recorded { canvas: self.canvas, id: from.node, generation: from.generation, call })
    }
}

#[cfg(test)]
#[path = "chosen_tests.rs"]
mod tests;

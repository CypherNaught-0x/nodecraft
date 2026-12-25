//! Going on with several results at once (#1248): what is ticked in a card's results, in the image
//! viewer and among a batch's items, and the source cards and Batch it becomes (`history.continue`).
//!
//! Ticks are view state, kept for each canvas until they went on or were let go. Going on is one undo
//! step and runs nothing: what comes next is priced by the read-only quote the cards use, said with the
//! number of jobs, and its button asks the question every run asks.
use super::generate::{Quote, RunKind};
use super::notices::{NoticeAction, NoticeKind, Sent, Target};
use super::*;
use crate::controls;
use crate::history::Choosing;
use nodecraft_engine::continue_cmds::{Chosen, holds, origin, output_of, value_of, values_of, values_of_item};
use nodecraft_engine::library_attach_cmds::MAX_ITEMS;
use nodecraft_engine::result_settings::{Recorded, call_of};
use nodecraft_engine::run_cmds::quote_ahead;
use nodecraft_types::GenerationId;

/// Names a sentence lists before it only counts.
const NAMED: usize = 3;

/// The ticks of every canvas looked at, and what is shown of those on the open one.
#[derive(Default)]
pub(super) struct ChosenResults {
    ticks: Vec<(CanvasId, Vec<Chosen>)>,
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

    /// Changes the ticks of `canvas`; one without any is forgotten.
    fn change(&mut self, canvas: CanvasId, change: impl FnOnce(&mut Vec<Chosen>)) {
        let at = self.ticks.iter().position(|(of, _)| *of == canvas);
        let mut ticks = at.map(|at| self.ticks.swap_remove(at).1).unwrap_or_default();
        change(&mut ticks);
        if !ticks.is_empty() {
            self.ticks.push((canvas, ticks));
        }
    }
}

/// The cards `history.continue` names under `list` in its answer, by the word it says about each.
fn cards(answer: &serde_json::Value, list: &str, card: &str, about: &str) -> Vec<(NodeId, String)> {
    let entries = answer.get(list).and_then(serde_json::Value::as_array);
    let read = |entry: &serde_json::Value| Some((entry.get(card)?.as_str()?.parse().ok()?, entry.get(about)?.as_str()?.to_owned()));
    entries.into_iter().flatten().filter_map(read).collect()
}

/// Each card once, in the order they are named.
fn once(cards: impl Iterator<Item = NodeId>) -> Vec<NodeId> {
    let mut seen = Vec::new();
    for id in cards {
        if !seen.contains(&id) {
            seen.push(id);
        }
    }
    seen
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
    let cards: BTreeSet<NodeId> = results.iter().map(|(node, _)| *node).collect();
    let history = cards.iter().filter_map(|id| canvas.nodes().get(id)).flat_map(|node| node.history.iter().map(|result| (node.id, result.id)));
    history.filter(|result| results.contains(result)).flat_map(|(node, generation)| values(canvas, node, generation, None)).collect()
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
        let canvases = self.session.document().canvases();
        self.notices.follow(|(canvas, card)| canvases.get(&canvas).is_some_and(|canvas| canvas.nodes().contains_key(&card)), &mut self.notice);
        let canvas = self.session.document().canvases().get(&self.canvas);
        let there = |node: NodeId, generation: GenerationId| {
            canvas.and_then(|canvas| canvas.nodes().get(&node)).is_some_and(|node| node.history.iter().any(|result| result.id == generation))
        };
        let mut picks = Vec::new();
        self.chosen.change(self.canvas, |ticks| {
            ticks.retain(|pick| there(pick.node, pick.generation));
            picks.clone_from(ticks);
        });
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
            self.chosen.change(self.canvas, Vec::clear);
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
        // What is shown then is what is ticked here.
        self.keep_chosen();
        let mut ticks = self.chosen.shown.picks.clone();
        if values.iter().all(|value| ticks.contains(value)) {
            ticks.retain(|tick| !values.contains(tick));
        } else {
            for value in values {
                if !ticks.contains(value) {
                    ticks.push(value.clone());
                }
            }
            if ticks.len() > MAX_ITEMS {
                // Not how many it would be: what doesn't fit isn't counted to the end.
                self.notice =
                    self.notices.warning(format!("{}, and this would be more. A batch’s items can be ticked one by one.", crate::history::choose::FULL));
                return;
            }
        }
        self.chosen.change(self.canvas, |old| *old = ticks);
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

    fn place_chosen(&mut self, results: &[Chosen], t: &Tokens) -> Result<serde_json::Value, Error> {
        let document = self.session.document();
        let id = ids::node_id(document, ("continue", self.canvas, self.session.revision(), results))
            .ok_or_else(|| Error::new(ErrorKind::Conflict, "Couldn’t make an id for the new card; try again."))?;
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
        let mut made = once(cards(&answer, "sources", "id", "kind").into_iter().map(|(id, _)| id));
        // The first one's id is the one asked for where there is no Batch.
        if !made.contains(&id) {
            made.push(id);
        }
        // What was made is to be seen.
        self.viewer = None;
        self.bring_into_view(&made);
        // The one card the rest is about: all of them together have nothing to set.
        self.selection.only(id);
        Ok(answer)
    }

    /// Says what goes on where, how many jobs that will be and what they cost.
    fn say_continued(&mut self, answer: &serde_json::Value) {
        let sources = cards(answer, "sources", "id", "kind");
        let feeds = cards(answer, "feeds", "node", "takes");
        let kept = cards(answer, "kept", "node", "reason");
        let count = sources.len();
        let what = sources.first().map(|(_, kind)| several(kind, count)).unwrap_or_default();
        let goes = if count == 1 { "goes" } else { "go" };
        let canvas = self.session.document().canvases().get(&self.canvas);
        let named = |id: &NodeId| {
            let node = canvas.and_then(|canvas| canvas.nodes().get(id));
            node.map_or_else(String::new, |node| {
                let title = crate::card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor()));
                sheet_view::line(&title)
            })
        };
        let names = |nodes: &[NodeId]| list(&nodes.iter().map(named).collect::<Vec<_>>());
        let nodes = once(feeds.iter().map(|(node, _)| *node));
        // Batches and routers with nothing behind them yet.
        let wired = once(cards(answer, "wired", "node", "port").into_iter().map(|(node, _)| node));
        let (mut kind, mut action) = (NoticeKind::Success, None);
        let them = if count == 1 { "it" } else { "them" };
        let mut text = if nodes.is_empty() && !wired.is_empty() {
            // The way goes on through routers and Batches to the card that takes them: one that is bypassed there
            // is why nothing does.
            let into = answer.get("wired").and_then(serde_json::Value::as_array).into_iter().flatten();
            let into = into.filter_map(|wire| Some((serde_json::from_value(wire.get("node")?.clone()).ok()?, wire.get("port")?.as_str()?)));
            let off: Vec<NodeId> = canvas.map_or_else(Vec::new, |canvas| {
                let on_the_way = nodecraft_exec::routing::onward(canvas, self.session.kinds(), into.collect(), true).passed;
                on_the_way.into_iter().filter(|id| canvas.nodes().get(id).is_some_and(|node| node.bypass_switch())).collect()
            });
            if off.is_empty() {
                format!("{what} {goes} on into {}. No card is connected behind that yet.", names(&wired))
            } else {
                kind = NoticeKind::Warning;
                action = off.first().map(|node| ("Show card", Target::Card(self.canvas, *node)));
                let is = if off.len() == 1 { "is" } else { "are" };
                format!("{what} {goes} on into {}. No card takes {them} now, as {} {is} bypassed.", names(&wired), names(&off))
            }
        } else if nodes.is_empty() {
            let are = if count == 1 { "is on a card of its own" } else { "are in a Batch" };
            format!("{what} {are} now. Connect it to the card that should go on with {them}.")
        } else {
            let into = names(&nodes);
            let request = json!({"canvas": self.canvas, "mode": RunKind::Generate.mode(), "nodes": nodes});
            let quote = quote_ahead(&self.session, &request, &self.provider_settings()).ok().as_ref().and_then(Quote::read);
            match quote {
                Some(quote) if quote.runs() => {
                    let jobs = quote.jobs().map(|jobs| if jobs == 1 { "1 job, ".into() } else { format!("{jobs} jobs, ") }).unwrap_or_default();
                    let price = quote.price();
                    let free = price == controls::FREE;
                    let price = match price.as_str() {
                        controls::FREE => controls::FREE.to_lowercase(),
                        "Unknown price" => "price unknown".into(),
                        price => price.strip_prefix("Up to ").map_or_else(|| price.to_owned(), |most| format!("up to {most}")),
                    };
                    action = Some(("Review and run", Target::Run(self.canvas, nodes.clone())));
                    let rest = if free { "" } else { " Nothing has run yet." };
                    format!("{what} {goes} on into {into}: {jobs}{price}.{rest}")
                }
                quote => match quote.and_then(|quote| self.refusal(&quote)) {
                    Some(why) => {
                        kind = NoticeKind::Warning;
                        action = nodes.first().map(|node| ("Show card", Target::Card(self.canvas, *node)));
                        format!("{what} {goes} on into {into}, but that can’t run yet: {}", super::card_states::sentence(&why))
                    }
                    None => format!("{what} {goes} on into {into}."),
                },
            }
        };
        let together = once(feeds.iter().filter(|(_, takes)| takes == "together").map(|(node, _)| *node));
        if count > 1 && !together.is_empty() {
            let takes = if together.len() == 1 { "takes" } else { "take" };
            text.push_str(&format!(" {} {takes} all {count} together, in one job.", names(&together)));
        }
        // Timelines and Layer Editors, which keep what was cut and placed there.
        let edits = cards(answer, "edits", "node", "edits");
        for (word, before, after) in [
            ("moved", "What you cut or placed in", " is kept, now with chosen results"),
            ("left", "Fewer were chosen than you used in", ", so some of it shows nothing now"),
        ] {
            let nodes = once(edits.iter().filter(|(_, edits)| edits == word).map(|(node, _)| *node));
            if !nodes.is_empty() {
                text.push_str(&format!(" {before} {}{after}.", names(&nodes)));
            }
        }
        let unfollowed = once(edits.iter().filter(|(_, edits)| edits == "unfollowed").map(|(node, _)| *node));
        if !unfollowed.is_empty() {
            text.push_str(&format!(
                " A Batch before {} has no result for one of its cards, so what you cut or placed there couldn’t be followed. Check it before you run it.",
                names(&unfollowed)
            ));
        }
        if edits.iter().any(|(_, edits)| edits != "moved") {
            kind = NoticeKind::Warning;
        }
        if let Some((_, reason)) = kept.first() {
            kind = NoticeKind::Warning;
            let kept = once(kept.iter().map(|(node, _)| *node));
            let names = names(&kept);
            text.push_str(&if kept.len() == 1 { format!(" {names} keeps the result in use: {reason}.") } else { format!(" {names} keep the result in use.") });
        }
        let action = action.map(|(label, target)| NoticeAction { label, target });
        // Only the first of several is looked for: one press made them, and one takes them back.
        let on = cards(answer, "sources", "id", "kind").first().map(|(on, _)| *on);
        self.notice = self.notices.sent_on(kind, text, on.map(|on| Sent { canvas: self.canvas, on, into: nodes }), action, !unfollowed.is_empty());
    }

    /// The result a card made this way holds, while that is there.
    pub(super) fn result_held(&self, id: NodeId) -> Option<Recorded> {
        let nodes = self.session.document().canvases().get(&self.canvas)?.nodes();
        let holder = nodes.get(&id)?;
        let from = origin(holder)?;
        let card = nodes.get(&from.node)?;
        let value = value_of(card, &from)?;
        // Another file or text may have been put into it since.
        holds(holder, value).then_some(())?;
        let call = call_of(card, from.generation, from.port.as_deref()?, from.item);
        Some(Recorded { canvas: self.canvas, id: from.node, generation: from.generation, call })
    }
}

#[cfg(test)]
#[path = "chosen_tests.rs"]
mod tests;

//! What a run costs: of each card in sight, for its run button, and of everything that changed, for
//! **Run changed** in the bar. The price is that of the request the button makes, from the local,
//! read-only quote behind `run.quote` ([`quote_ahead`]); never from `run.estimate`, which sends inputs to
//! providers. The confirmation quotes again and decides: nothing is spent on what is shown here.
//!
//! A quote reads the whole document, so at most one is made per frame, none until the document has
//! been left alone for [`QUIET`], for the selected cards first, then for the bar and then for the
//! other cards in sight. Only a canvas just opened has the bar's at once: until then the button would
//! offer to run what may be nothing. Once they are known nothing is asked and nothing repaints until something
//! changes.
use super::generate::{Quote, RunKind};
use super::shell::changed_price::Changed;
use super::*;
use crate::card::states::Cost;
use crate::controls::{self, Price};
use nodecraft_catalog::{Catalog, Pricing};
use nodecraft_engine::run_cmds::{LastAsked, LastCost, StillGoing, last_asked, last_costs, quote_ahead, still_going};
use nodecraft_engine::{generation_catalog::GenerationCatalogStamp, provider_routing::RoutingStamp};
use nodecraft_exec::cost::UsageLog;
use nodecraft_graph::Node;
use std::{
    hash::{DefaultHasher, Hash as _, Hasher as _},
    time::Duration,
};

/// How long the document is left alone before anything is quoted, in seconds.
const QUIET: f64 = 0.25;
/// Between two quotes: the next frame, asked for in a way that lets the shell rest in between.
const NEXT: Duration = Duration::from_millis(1);

/// What a price was worked out for.
struct Key {
    session: Arc<()>,
    canvas: CanvasId,
    revision: u64,
    catalog: Option<GenerationCatalogStamp>,
    /// Changes when a key, a server or an address does.
    routing: RoutingStamp,
}

/// The confirmation's words for a price as the run button says them, before the run and while it goes on.
/// An amount that is neither the most it can be nor a part of the whole is an estimate, and says so.
pub(super) fn on_card(price: &str) -> Cost {
    match price {
        controls::FREE => Cost::Free,
        "Unknown price" => Cost::Unknown,
        price if price.ends_with(" so far") || price.starts_with("Up to ") => {
            Cost::Said(price.strip_prefix("Up to ").map_or_else(|| price.to_owned(), |most| format!("up to {most}")))
        }
        price => Cost::Said(format!("{price} est.")),
    }
}

struct Entry {
    price: Cost,
    /// What of the document the price depends on, where that is cheap to tell.
    basis: Option<u64>,
    /// It is from before the last change of the document, which it doesn't depend on, or from before
    /// a question about a run closed.
    old: bool,
}

/// What everything that changed on the canvas costs together.
#[derive(Default)]
struct Whole {
    said: Changed,
    /// It is about what is on the canvas now.
    known: bool,
    /// Jobs that end change what is left to run without an edit of their own.
    jobs: usize,
}

/// What the last run of each card cost, read again once the log, the cards' models or what is still going changes.
#[derive(Default)]
struct LastRuns {
    log: Option<Arc<UsageLog>>,
    /// The session, canvas, revision and catalog `asked` was read from.
    read: Option<(Arc<()>, CanvasId, u64, Option<GenerationCatalogStamp>)>,
    asked: LastAsked,
    going: StillGoing,
    cost: BTreeMap<NodeId, LastCost>,
}

#[derive(Default)]
pub(super) struct PriceCache {
    key: Option<Key>,
    last: LastRuns,
    /// When the document last changed, in the frame clock's seconds.
    since: f64,
    entries: BTreeMap<NodeId, Entry>,
    /// Whether the price last worked out for a card came to nothing known, and the model it had then.
    unknown: BTreeMap<NodeId, (String, bool)>,
    whole: Whole,
    /// The confirmation was open last frame: while it is, providers may say their prices.
    asked: bool,
    #[cfg(test)]
    pub(super) quoted: Vec<NodeId>,
    #[cfg(test)]
    pub(super) wholes: usize,
}

impl PriceCache {
    /// What `node`'s run button says.
    pub(super) fn shown(&self, node: NodeId) -> Price<'_> {
        self.entries.get(&node).map_or(Price::Pending, |entry| entry.price.price())
    }

    /// Whether `node`'s price isn't known, or isn't expected to be while it is worked out: as it was last
    /// time with this model, or else where that is billed by usage. A card says then what there is to go by, and mustn't
    /// say it for a moment after every edit where its price is known.
    pub(super) fn unknown(&self, node: &Node, models: Option<&Catalog>) -> bool {
        match self.shown(node.id) {
            Price::Unknown => return true,
            Price::Pending => {}
            _ => return false,
        }
        let Some(model) = model_of(node) else { return false };
        match self.unknown.get(&node.id).filter(|(of, _)| of == model) {
            Some((_, unknown)) => *unknown,
            None => models.and_then(|models| models.get(model)).is_some_and(|model| matches!(model.pricing, Pricing::ByUsage { .. })),
        }
    }

    /// What `node`'s last run cost, if it said so. It isn't what the next one will.
    pub(super) fn last(&self, node: NodeId) -> Option<LastCost> {
        self.last.cost.get(&node).copied()
    }

    /// What the button that runs what changed says.
    pub(super) fn changed(&self) -> &Changed {
        &self.whole.said
    }

    /// Whether [`Self::changed`] is about what is on the canvas now. Until it is, the button keeps what
    /// it said, so that it doesn't jump with every edit, but faint.
    pub(super) fn settled(&self) -> bool {
        self.whole.known
    }
}

impl NodeCraftApp {
    /// Reads what the last runs cost, where that may have changed. Call before the cards are drawn.
    pub(super) fn refresh_last_runs(&mut self) {
        let Some(canvas) = self.session.document().canvases().get(&self.canvas) else { return };
        let identity = self.session.view_identity();
        let now = (identity, self.canvas, self.session.revision(), self.session.generation_catalog_stamp().ok());
        let last = &mut self.prices.last;
        let same_place = last.read.as_ref().is_some_and(|read| Arc::ptr_eq(&read.0, &now.0) && read.1 == now.1);
        let mut same = same_place;
        if !same_place || last.read.as_ref().is_none_or(|read| (read.2, &read.3) != (now.2, &now.3)) {
            let asked = last_asked(&self.session, canvas);
            same &= asked == last.asked;
            (last.asked, last.read) = (asked, Some(now));
        }
        let log = self.session.usage_log();
        same &= match (&last.log, log) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (old, new) => old.is_none() && new.is_none(),
        };
        // A run that goes on isn't the last one yet: what it has cost so far is said on the button.
        let going = still_going(&self.session);
        if same && going == last.going {
            return;
        }
        (last.cost, last.going, last.log) = (last_costs(&self.session, &last.asked), going, log.cloned());
    }

    /// Lets go of the prices the document has moved on from. Call before the cards are drawn.
    pub(super) fn refresh_prices(&mut self, now: f64) {
        let (session, revision) = (self.session.view_identity(), self.session.revision());
        let catalog = self.session.generation_catalog_stamp().ok();
        let routing = self.session.provider_routing_stamp();
        let jobs = self.runs.as_ref().map_or(0, |runs| runs.jobs().iter().filter(|job| !job.state.is_final()).count());
        let prices = &mut self.prices;
        if !prices.key.as_ref().is_some_and(|key| Arc::ptr_eq(&key.session, &session) && key.canvas == self.canvas) {
            prices.whole = Whole::default();
            prices.unknown.clear();
        }
        if std::mem::replace(&mut prices.whole.jobs, jobs) != jobs {
            prices.whole.known = false;
        }
        let same_place = prices.key.as_ref().is_some_and(|key| Arc::ptr_eq(&key.session, &session) && key.canvas == self.canvas && key.catalog == catalog);
        if !same_place {
            prices.entries.clear();
        } else if prices.key.as_ref().is_some_and(|key| key.revision == revision) {
            if prices.key.as_ref().is_some_and(|key| key.routing == routing) {
                return;
            }
            for entry in prices.entries.values_mut() {
                entry.old = true;
            }
        } else if let Some(canvas) = self.session.document().canvases().get(&self.canvas) {
            // A card that only moved, or was renamed, keeps its price while it is worked out again.
            let basis = Basis::of(canvas, &self.session);
            prices.entries.retain(|id, entry| entry.basis.is_some() && basis.for_card(*id) == entry.basis);
            for entry in prices.entries.values_mut() {
                entry.old = true;
            }
        }
        prices.whole.known = false;
        prices.key = Some(Key { session, canvas: self.canvas, revision, catalog, routing });
        prices.since = now;
    }

    /// Works out one price that isn't known yet: of one of `cards`, the ones in sight with a run
    /// button, or of everything that changed.
    pub(super) fn quote_one(&mut self, ctx: &egui::Context, cards: &[NodeId]) {
        let asking = self.run_confirm.is_some();
        if std::mem::replace(&mut self.prices.asked, asking) && !asking {
            for entry in self.prices.entries.values_mut() {
                entry.old = true;
            }
            self.prices.whole.known = false;
        }
        let due = |id: &&NodeId| self.prices.entries.get(*id).is_none_or(|entry| entry.old);
        let first = self.prices.whole.said == Changed::Pending;
        let selected = cards.iter().filter(due).find(|id| self.selection.contains(**id)).filter(|_| !first);
        let id = selected.or_else(|| cards.iter().find(due).filter(|_| self.prices.whole.known)).copied();
        if id.is_none() && self.prices.whole.known {
            return;
        }
        // The end of a gesture, and closing the question, bring a frame of their own.
        if asking || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let wait = QUIET - (ctx.input(|i| i.time) - self.prices.since);
        if wait > 0.0 && !first {
            ctx.request_repaint_after(Duration::from_secs_f64(wait.min(QUIET)).max(NEXT));
            return;
        }
        let Some(id) = id else {
            // The bar is drawn after this, in the same frame: only what is still due needs another.
            if cards.iter().any(|id| due(&id)) {
                ctx.request_repaint_after(NEXT);
            }
            (self.prices.whole.said, self.prices.whole.known) = (self.quote_changed(), true);
            #[cfg(test)]
            {
                self.prices.wholes += 1;
            }
            return;
        };
        // To show it, and for the next one.
        ctx.request_repaint_after(NEXT);
        // The request the run button makes, as if its provider were set up: that is only done when a
        // run is asked for.
        let request = json!({"canvas": self.canvas, "mode": RunKind::Generate.mode(), "nodes": [id]});
        let quote = quote_ahead(&self.session, &request, &self.provider_settings()).ok();
        let price = quote.as_ref().and_then(Quote::read).map_or(Cost::Unknown, |quote| on_card(&quote.price()));
        let canvas = self.session.document().canvases().get(&self.canvas);
        let basis = canvas.and_then(|canvas| Basis::of(canvas, &self.session).for_card(id));
        if let Some(model) = canvas.and_then(|canvas| canvas.nodes().get(&id)).and_then(model_of) {
            self.prices.unknown.insert(id, (model.to_owned(), matches!(price, Cost::Unknown)));
        }
        self.prices.entries.insert(id, Entry { price, basis, old: false });
        #[cfg(test)]
        self.prices.quoted.push(id);
    }
}

/// What the price of a card depends on in its document.
pub(super) struct Basis<'a> {
    canvas: &'a Canvas,
    session: &'a Session,
    feeds: BTreeMap<NodeId, Vec<&'a nodecraft_graph::Edge>>,
    known: std::cell::RefCell<BTreeMap<NodeId, u64>>,
}

impl<'a> Basis<'a> {
    pub(super) fn of(canvas: &'a Canvas, session: &'a Session) -> Self {
        let mut feeds: BTreeMap<NodeId, Vec<&nodecraft_graph::Edge>> = BTreeMap::new();
        for edge in canvas.edges().values() {
            feeds.entry(edge.to.node).or_default().push(edge);
        }
        Self { canvas, session, feeds, known: Default::default() }
    }

    /// A number that changes with anything the price of `id` depends on; `None` where that may be
    /// anything in the document.
    fn for_card(&self, id: NodeId) -> Option<u64> {
        let card = self.canvas.nodes().get(&id)?;
        // A result made anywhere may be reused for free, and an Element is mentioned by its name.
        if nodecraft_engine::cache::enabled(card, self.session.kinds()) || prompt(card).is_some_and(|prompt| prompt.contains('#')) {
            return None;
        }
        self.asked(id)
    }

    /// A number that changes with anything `id` holds or takes in, however far up its wires.
    pub(super) fn asked(&self, id: NodeId) -> Option<u64> {
        self.canvas.nodes().get(&id)?;
        let mut seen = BTreeSet::from([id]);
        let mut next = vec![id];
        while let Some(at) = next.pop() {
            let Some(node) = self.canvas.nodes().get(&at) else { continue };
            let wired = self.feeds.get(&at).into_iter().flatten().map(|edge| edge.from.node);
            let mentioned = prompt(node).map(nodecraft_nodes::mention::ids).unwrap_or_default();
            next.extend(wired.chain(mentioned).filter(|from| seen.insert(*from)));
        }
        let mut hasher = DefaultHasher::new();
        for id in seen {
            self.node(id)?.hash(&mut hasher);
        }
        Some(hasher.finish())
    }

    /// The same for one card and the wires into it.
    fn node(&self, id: NodeId) -> Option<u64> {
        if let Some(known) = self.known.borrow().get(&id) {
            return Some(*known);
        }
        // A mention may name a card that is gone.
        let node = self.canvas.nodes().get(&id);
        let wires: Vec<_> = self.feeds.get(&id).into_iter().flatten().map(|edge| (&edge.from, &edge.to.port, edge.order)).collect();
        let holds = node.map(|node| (&node.kind, &node.params, &node.config, &node.inputs, &node.outputs, node.active, node.history.len()));
        let mut hasher = Written(DefaultHasher::new());
        serde_json::to_writer(&mut hasher, &(id, holds, wires)).ok()?;
        let hash = hasher.0.finish();
        self.known.borrow_mut().insert(id, hash);
        Some(hash)
    }
}

fn prompt(node: &Node) -> Option<&str> {
    text(node, nodecraft_nodes::generation::PROMPT)
}

fn model_of(node: &Node) -> Option<&str> {
    text(node, nodecraft_nodes::generation::MODEL)
}

fn text<'a>(node: &'a Node, param: &str) -> Option<&'a str> {
    match node.params.get(param) {
        Some(nodecraft_types::Value::Text(text)) => Some(text),
        _ => None,
    }
}

/// Hashes what is written to it.
struct Written(DefaultHasher);

impl std::io::Write for Written {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.write(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

//! Generate from a card (#83). Generate quotes a run of exactly that card, shows its price and
//! anything blocking it, and starts it only when the person accepts. `run.start` carries the
//! quote's token and totals, so a canvas or price that changed after the quote is refused by
//! the engine rather than charged.
use super::provider_guide::Missing;
use super::*;
use crate::controls::{self, Look};
use crate::feedback::{Tone, remark};
use nodecraft_engine::run_host::VariationsLeft;
use serde_json::Value as Json;

mod reads;
mod start_at_once;
mod stop_at;
pub(super) use start_at_once::StartAtOnce;
use stop_at::StopAt;

const MAX_LINES: usize = 8;
const MAX_LINE_CHARS: usize = 240;

/// The queue's button that runs a failed card and what was waiting for it.
pub(super) const CONTINUE: &str = "Retry and continue";
/// The button of a card whose run stopped at the most it was allowed to cost.
pub(super) const CONTINUE_HIGHER: &str = "Continue with a higher limit";

/// What a run from a card does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunKind {
    /// Generate: the card alone.
    Generate,
    /// Retry and continue: a card that failed and the cards that were waiting for it, exactly
    /// these.
    Continue,
    /// Continue with a higher limit: what a run that stopped at its limit left out.
    Further,
    /// Try again, Run again or Retry: what the last run of the cards left out.
    Again,
    /// Refresh a stale result (#211): the card with whatever upstream is stale or has no result.
    Refresh,
    /// Run from here (#1258): the cards, and everything after them that has to be made again.
    FromHere,
    /// Run changed (#965, Command+Enter): every card on the canvas whose result is stale,
    /// part-made or missing, with the upstream it needs.
    Changed,
    /// Run workflow (#965): every generation and technique card on the canvas, and whatever
    /// Run changed would run.
    Workflow,
}

impl RunKind {
    pub(super) fn mode(self) -> &'static str {
        match self {
            Self::Generate | Self::Continue | Self::Further | Self::Again => "selected",
            Self::Refresh => "with_upstream",
            Self::FromHere => nodecraft_engine::run_cmds::FROM_HERE_MODE,
            Self::Changed => nodecraft_engine::run_cmds::CHANGED_MODE,
            Self::Workflow => nodecraft_engine::run_cmds::WORKFLOW_MODE,
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Generate | Self::Again => "Generate",
            Self::Continue => CONTINUE,
            Self::Further => "Continue",
            Self::Refresh => "Refresh",
            Self::FromHere => bypass::FROM_HERE,
            Self::Changed => "Run changed",
            Self::Workflow => "Run workflow",
        }
    }

    /// A run of the whole canvas, which names no cards.
    pub(super) fn whole(self) -> bool {
        matches!(self, Self::Changed | Self::Workflow)
    }

    /// Whether it finds more cards to run than the ones it names, which its question then lists.
    fn finds_cards(self) -> bool {
        self.whole() || self == Self::FromHere
    }

    /// The command that quotes this run of `nodes` on `canvas`, and its parameters. A run of the
    /// whole canvas is quoted by its own command (`run.changed`, `run.workflow`), the one the
    /// palette and CLI run too.
    fn quote_request(self, canvas: CanvasId, nodes: &[NodeId], left: &Left, between: &[NodeId]) -> (&'static str, Json) {
        match self {
            Self::Changed => ("run.changed", json!({"canvas": canvas})),
            Self::Workflow => ("run.workflow", json!({"canvas": canvas})),
            Self::FromHere => (bypass::RUN, json!({"canvas": canvas, "nodes": nodes})),
            Self::Generate | Self::Continue | Self::Further | Self::Again | Self::Refresh => ("run.quote", self.named(canvas, nodes, left, between)),
        }
    }

    /// `run.start` parameters for this run, accepting `accept`.
    fn start_request(self, canvas: CanvasId, nodes: &[NodeId], left: &Left, between: &[NodeId], accept: Json) -> Json {
        let mut request = self.estimate_request(canvas, nodes, left, between);
        if let Some(request) = request.as_object_mut() {
            request.insert("accept".into(), accept);
        }
        request
    }

    /// `run.estimate` takes the parameters of `run.quote`.
    fn estimate_request(self, canvas: CanvasId, nodes: &[NodeId], left: &Left, between: &[NodeId]) -> Json {
        if self.whole() { json!({"canvas": canvas, "mode": self.mode()}) } else { self.named(canvas, nodes, left, between) }
    }

    /// The parameters of a run of `nodes`, making only what is `left` of their variations and those
    /// `between` the others only when what they have is out of date by then.
    fn named(self, canvas: CanvasId, nodes: &[NodeId], left: &Left, between: &[NodeId]) -> Json {
        let mut request = json!({"canvas": canvas, "mode": self.mode(), "nodes": nodes});
        if !left.is_empty()
            && let Some(request) = request.as_object_mut()
        {
            request.insert("variations".into(), json!(left));
        }
        if !between.is_empty()
            && let Some(request) = request.as_object_mut()
        {
            request.insert("if_outdated".into(), json!(between));
        }
        request
    }

    /// Whether it goes on after a run that made some of a card's variations: those aren't made, and
    /// paid for, again.
    fn goes_on(self) -> bool {
        matches!(self, Self::Continue | Self::Further | Self::Again)
    }
}

/// How many variations are left to make of the cards whose last runs made only some.
pub(super) type Left = std::collections::BTreeMap<NodeId, usize>;

/// What Command+Enter and Run workflow say when the canvas has nothing to run (#965).
pub(super) const NOTHING_TO_RUN: &str = "Nothing to run: every card's result is up to date.";
/// What Run from here says when nothing it would run is out of date.
pub(super) const NOTHING_FROM_HERE: &str = "Nothing to run from here: this has no run of its own, and what follows it is up to date.";
/// The same for a canvas with no generation, action or technique cards at all.
pub(super) const NO_WORKFLOW: &str = "Nothing to run: this canvas has no cards that generate or compute a result.";

pub(super) struct RunConfirm {
    session: Arc<()>,
    canvas: CanvasId,
    kind: RunKind,
    nodes: Vec<NodeId>,
    left: Left,
    /// Those of `nodes` that are here only because they lie between others.
    between: Vec<NodeId>,
    /// The cards it would go on with too, if they weren't after a batch that it feeds.
    later: Vec<NodeId>,
    /// What it makes of cards some of whose variations are finished.
    makes: Vec<String>,
    pub(super) revision: u64,
    quote: Quote,
    /// Unsaved edits on the card, which the quoted run does not include.
    drafts: bool,
    /// Explicit consent to the unknown part of an incomplete price.
    partial: bool,
    /// The most it may cost altogether, for an incomplete price.
    stop_at: StopAt,
    error: Option<String>,
    /// The `run.estimate` request asking its providers to price its by-usage jobs (#663), until
    /// they answer.
    estimating: Option<u64>,
    /// What the providers couldn't price, once they answered.
    estimate_note: Option<String>,
    /// Which providers it needs aren't set up.
    lacks: Option<Missing>,
    /// A provider's key was saved or removed since: the price was asked for with the keys before that.
    rekeyed: bool,
}

impl RunConfirm {
    /// Whether it asks for a key or a server, and not about the run: it can't start before that.
    fn asks_for_setup(&self) -> bool {
        self.lacks.as_ref().is_some_and(Missing::explains)
    }

    /// What its button and its window are called: a run that leaves finished variations alone goes on.
    fn title(&self) -> &'static str {
        if self.left.is_empty() { self.kind.title() } else { RunKind::Further.title() }
    }

    /// A key was saved or removed: what the open question says goes for the one before.
    pub(super) fn keys_changed(&mut self) {
        self.rekeyed = true;
    }

    /// Whether it waits for the person alone, and not for its providers' prices too.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn is_answerable(&self) -> bool {
        self.estimating.is_none()
    }
}

#[cfg(test)]
impl RunConfirm {
    /// The nodes this confirmation would run, in order.
    pub(super) fn nodes(&self) -> &[NodeId] {
        &self.nodes
    }

    /// The cards the quote says run, in order.
    pub(super) fn steps(&self) -> &[NodeId] {
        &self.quote.steps
    }

    pub(super) fn unpriced_jobs(&self) -> u64 {
        self.quote.unpriced_jobs
    }

    /// What it was quoted, for a failing test to print.
    pub(super) fn told(&self) -> &Quote {
        &self.quote
    }

    /// Whether it warns that unsaved edits are not part of the run.
    pub(super) fn drafts(&self) -> bool {
        self.drafts
    }

    /// Whether it waits for its providers' prices.
    pub(super) fn estimating(&self) -> bool {
        self.estimating.is_some()
    }

    pub(super) fn set_quote(&mut self, value: &Json) {
        self.quote = Quote::read(value).expect("test quote must be readable");
        self.stop_at = StopAt::read(value, &str::to_owned);
    }
}

/// What the confirmation shows and `run.start` needs, read from a `run.quote` result.
#[derive(Debug, PartialEq)]
pub(super) struct Quote {
    token: String,
    amounts: serde_json::Map<String, Json>,
    totals: Vec<String>,
    complete: bool,
    allowed: bool,
    reasons: Vec<String>,
    /// Jobs whose price is only known during the run, counted as the engine counts them.
    unpriced_jobs: u64,
    /// Every step is listed, so the count above covers the run.
    listed: bool,
    /// Some batch is priced for every item but may run only those its partial result lacks.
    resumable: bool,
    /// Requests of the cards' last runs that may have been charged, brought no result and are bought anew.
    pay_again: u64,
    /// For how many of them nobody knows whether they were sent from the account in use now.
    account_unknown: u64,
    /// Cards whose last run's requests may have been charged and are asked for again, not bought again.
    asked_again: Vec<NodeId>,
    /// Steps priced by their provider before running (#663).
    quoted: usize,
    /// Some step's price is the most it can cost.
    up_to: bool,
    /// Cards asking for several variations with a pinned seed (#808).
    alike: usize,
    /// Nodes whose cached results are reused without a step or charge.
    reused: usize,
    /// What it reads of cards it doesn't run, and can't or shouldn't be read unseen (#1258).
    reads: Vec<reads::Read>,
    /// The nodes of the listed steps, in run order.
    steps: Vec<NodeId>,
    /// What each card of the listed steps costs, in run order: a technique's steps are its card's.
    cards: Vec<CardCost>,
    /// How many steps the run has, listed or not.
    steps_total: usize,
    /// Nodes a whole-canvas run (#965), or one that goes on after another (#1256), leaves for the next
    /// one, after a batch it feeds.
    waiting: usize,
    /// Whether applying cached results is the only work in this quote.
    cached_only: bool,
    /// The planner found nothing in the way; a budget may still refuse the price.
    planned: bool,
    /// A budget cap refuses the price; the Budgets panel can change it.
    capped: bool,
    /// The project has no room for the media it makes; the Project storage panel can make some.
    no_room: bool,
    /// Some of the price is an estimate, or what such jobs usually cost.
    loose: bool,
}

/// How many cards a question about a run names.
const NAMED: usize = 6;

/// What one card of a run costs, as far as it is known.
#[derive(Clone, Debug, PartialEq)]
struct CardCost {
    node: NodeId,
    /// How many jobs it runs, once that is known.
    jobs: Option<u64>,
    models: Vec<String>,
    totals: std::collections::BTreeMap<nodecraft_types::Currency, u64>,
    /// Some of it is only known while it runs.
    unknown: bool,
    up_to: bool,
}

impl Quote {
    /// The models its cards run, as the catalog names them.
    pub(super) fn models(&self) -> impl Iterator<Item = &str> {
        self.cards.iter().flat_map(|card| card.models.iter().map(String::as_str))
    }
}

impl CardCost {
    /// The cost of every card in `steps`; none of them when a step says nothing usable, since a
    /// list that leaves something out would look like the whole price. `estimated` are the cards
    /// priced for one job because how many they run isn't known yet.
    fn read(steps: &[Json], up_to: &[NodeId], estimated: &[NodeId]) -> Vec<Self> {
        let mut cards: Vec<Self> = Vec::new();
        let mut uncounted = Vec::new();
        for step in steps {
            let Some(node) = step.get("node").and_then(|node| serde_json::from_value(node.clone()).ok()) else { return Vec::new() };
            let at = cards.iter().position(|card| card.node == node).unwrap_or_else(|| {
                cards.push(Self {
                    node,
                    jobs: Some(0),
                    models: Vec::new(),
                    totals: Default::default(),
                    unknown: estimated.contains(&node),
                    up_to: up_to.contains(&node),
                });
                cards.len().saturating_sub(1)
            });
            let Some(card) = cards.get_mut(at) else { return Vec::new() };
            for model in step.get("models").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).map(line) {
                if !card.models.contains(&model) {
                    card.models.push(model);
                }
            }
            let jobs = step.get("jobs").and_then(Json::as_u64);
            // A free step whose jobs come later, as a technique's own that hands on what its steps made,
            // doesn't hide how many jobs its card asks a provider for.
            if jobs.is_none() && ["price", "unpriced"].iter().all(|field| step.get(field).is_none_or(Json::is_null)) {
                uncounted.push(node);
            } else {
                card.jobs = card.jobs.zip(jobs).and_then(|(sum, jobs)| sum.checked_add(jobs));
            }
            // A step that runs nothing costs nothing, whatever its price would have been.
            card.unknown |= jobs != Some(0) && step.get("unpriced").is_some_and(Json::is_string);
            if let Some(price) = step.get("price").filter(|price| !price.is_null()) {
                // It is one job's price until the number of jobs is known.
                card.unknown |= jobs.is_none();
                let currency = price.get("currency").and_then(|currency| serde_json::from_value(currency.clone()).ok());
                let (Some(currency), Some(micros)) = (currency, price.get("micros").and_then(Json::as_u64)) else { return Vec::new() };
                let total = card.totals.entry(currency).or_insert(0);
                let Some(sum) = total.checked_add(micros) else { return Vec::new() };
                *total = sum;
            }
        }
        for card in cards.iter_mut().filter(|card| card.jobs == Some(0) && uncounted.contains(&card.node)) {
            card.jobs = None;
        }
        cards
    }

    /// Its models by `name`, after how many jobs it runs when they are several.
    fn work(&self, name: &dyn Fn(&str) -> String) -> String {
        let jobs = self.jobs.filter(|jobs| *jobs > 1).map(|jobs| format!("{jobs} jobs"));
        jobs.into_iter()
            .chain((!self.models.is_empty()).then(|| self.models.iter().map(|id| name(id)).collect::<Vec<_>>().join(", ")))
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn price(&self) -> String {
        let totals = self.totals.iter().map(|(currency, micros)| nodecraft_types::Money { currency: *currency, micros: *micros });
        price_words(&amounts(totals, !self.unknown), !self.unknown, self.up_to)
    }
}

/// `totals` in words, for [`price_words`]. Nothing is no amount where it is known to be all of the price;
/// where more may come it still says how much is known.
pub(super) fn amounts(totals: impl Iterator<Item = nodecraft_types::Money>, complete: bool) -> Vec<String> {
    totals.filter(|total| !complete || total.micros > 0).map(nodecraft_exec::cost::format_money).collect()
}

/// What amounts come to: all of the price when it is `complete`, and at most that when it is `up_to`.
pub(super) fn price_words(totals: &[String], complete: bool, up_to: bool) -> String {
    match (totals.is_empty(), complete) {
        (true, true) => controls::FREE.into(),
        (true, false) => "Unknown price".into(),
        (false, true) if up_to => format!("Up to {}", totals.join(" + ")),
        (false, true) => totals.join(" + "),
        // What is known is the most those steps can cost, not what they will cost.
        (false, false) if up_to => format!("Up to {} so far", totals.join(" + ")),
        (false, false) => format!("{} so far", totals.join(" + ")),
    }
}

/// One line of what a run costs: a card, its model below, and its price at the right edge.
struct CostRow {
    name: String,
    model: String,
    price: String,
}

impl CostRow {
    fn show(&self, ui: &mut egui::Ui, t: &Tokens) {
        use crate::type_roles::Role;
        let price = controls::width_of(ui, &self.price, Role::Name.weight(500.0));
        ui.spacing_mut().interact_size.y = Role::Name.line_height();
        ui.horizontal_top(|ui| {
            let room = (ui.available_width() - price - t.space_m).max(t.control_height);
            ui.vertical(|ui| {
                ui.set_max_width(room);
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add(egui::Label::new(Role::Name.text(&self.name, t.text)).truncate());
                if !self.model.is_empty() {
                    ui.add(egui::Label::new(Role::Hint.text(&self.model, t.text_muted)).truncate());
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| ui.label(Role::Name.text(&self.price, t.text)));
        });
    }
}

/// What a quote says when a card asks for several variations with a pinned seed (#808).
pub(super) const ALIKE: &str =
    "A card asks for several variations with a fixed seed: a model that follows its seed returns the same result each time, and each is charged.";

/// Before what stands in the way of a run besides a provider it lacks.
const ALSO: &str = "This is in the way as well:";

/// What a run does with paid results that wait in the queue. `reuse`: a technique's, which it uses where
/// it asks for exactly the same.
fn paid_waits(held: usize, reuse: bool) -> String {
    match (held, reuse) {
        (1, true) => "A paid result waits in the queue panel. This run uses it unless something before it changed; then it may be charged again.".into(),
        (1, false) => "A paid result waits in the queue panel. This run doesn't use it, so it may be charged again.".into(),
        (_, true) => {
            format!("{held} paid results wait in the queue panel. This run uses them unless something before them changed; then they may be charged again.")
        }
        (_, false) => format!("{held} paid results wait in the queue panel. This run doesn't use them, so they may be charged again."),
    }
}

/// What is said before a run buys what may already have been paid for: its provider can't be asked for it.
fn pays_again(requests: u64, account_unknown: u64) -> String {
    let (what, it, is) = if requests == 1 { ("1 request".to_owned(), "it", "is") } else { (format!("{requests} requests"), "them", "are") };
    let they = if requests == 1 { "It" } else { "They" };
    let whose = match (requests, account_unknown) {
        (_, 0) => String::new(),
        (1, _) => " NodeCraft can't tell whether it was sent from the account whose key you use now.".to_owned(),
        _ => " NodeCraft can't tell whether they were all sent from the account whose key you use now.".to_owned(),
    };
    format!(
        "{what} of the last run may already have been charged, without bringing a result.{whose} {they} {is} sent anew here, and charged again. Look for {it} in your account at the provider first."
    )
}

fn priced_by_quote(steps: usize) -> String {
    if steps == 1 { "1 step is priced by its provider's quote.".into() } else { format!("{steps} steps are priced by their provider's quote.") }
}

fn priced_while_running(jobs: u64) -> String {
    if jobs == 1 { "1 job is priced only while it runs.".into() } else { format!("{jobs} jobs are priced only while they run.") }
}

/// `again`: the run is one of the whole canvas already. `makes`: it makes results, so there are some to
/// wait for; one that only uses those that are there leaves the cards out all the same.
fn wait_for_batch(cards: usize, shortcut: &str, again: bool, makes: bool) -> String {
    let (one, again) = (cards == 1, if again { " again" } else { "" });
    let who = if one { "1 card after a batch".to_owned() } else { format!("{cards} cards after a batch") };
    if makes {
        format!("{who} {} for this run's results: press {shortcut} (Run changed){again} once it finishes.", if one { "waits" } else { "wait" })
    } else {
        let (are, them) = if one { ("isn't", "it") } else { ("aren't", "them") };
        format!("{who} {are} part of this: press {shortcut} (Run changed){again} to run {them}.")
    }
}

fn still_running(cards: usize) -> String {
    if cards == 1 {
        "1 card in this run is still running from an earlier run. Wait for it to finish, then quote again, so it isn't generated and charged twice.".into()
    } else {
        format!(
            "{cards} cards in this run are still running from an earlier run. Wait for them to finish, then quote again, so they aren't generated and charged twice."
        )
    }
}

fn line(text: &str) -> String {
    let mut chars = text.chars();
    let mut out: String = chars.by_ref().take(MAX_LINE_CHARS).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

impl Quote {
    pub(super) fn read(value: &Json) -> Option<Self> {
        let token = value.get("token")?.as_str()?.to_owned();
        let complete = value.get("complete")?.as_bool()?;
        let allowed = value.get("allowed")?.as_bool()?;
        let mut amounts = serde_json::Map::new();
        let mut totals = Vec::new();
        for (code, total) in value.get("totals")?.as_object()? {
            let micros = total.get("micros")?.as_u64()?;
            amounts.insert(code.clone(), json!(micros));
            if complete && micros == 0 {
                continue;
            }
            totals.push(line(total.get("text").and_then(Json::as_str).unwrap_or(code)));
        }
        let strings = |key: &str| value.get(key).and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).map(line);
        let room = value.get("no_room").and_then(Json::as_str).map(line);
        let no_room = room.is_some();
        let reads = reads::Read::all(value);
        // First, so that a long list of others never drops it. What a card can't read is said by name.
        let blocked = strings("blocked").filter(|reason| !reads.iter().any(|read| read.is_said_by(reason)));
        // A provider that isn't there is told in another way, and mustn't push out what is only told here.
        let (unrouted, blocked): (Vec<_>, Vec<_>) = blocked.partition(|reason| reads::is_no_provider(reason));
        let reasons = room.into_iter().chain(blocked).chain(unrouted).chain(strings("blocks")).take(MAX_LINES).collect();
        let steps = value.get("steps")?.as_array()?;
        let listed = value.get("steps_total").and_then(Json::as_u64).is_none_or(|total| u64::try_from(steps.len()).is_ok_and(|n| n == total));
        let mut unpriced_jobs = 0u64;
        for step in steps.iter().filter(|step| step.get("unpriced").is_some_and(Json::is_string)) {
            // A step whose job count is unknown counts as one job, as it does for its price.
            unpriced_jobs = unpriced_jobs.checked_add(step.get("jobs").and_then(Json::as_u64).unwrap_or(1))?;
        }
        let resumable = value.get("resumable").and_then(Json::as_array).is_some_and(|nodes| !nodes.is_empty());
        let again = |key: &str| {
            let cards = value.get("may_pay_again").and_then(Json::as_array).into_iter().flatten();
            cards.filter_map(|card| card.get(key)?.as_u64()).fold(0, u64::saturating_add)
        };
        let (pay_again, account_unknown) = (again("requests"), again("account_unknown"));
        let quoted = value.get("quoted").and_then(Json::as_array).map_or(0, Vec::len);
        let nodes = |key: &str| -> Vec<NodeId> {
            value.get(key).and_then(Json::as_array).into_iter().flatten().filter_map(|node| serde_json::from_value(node.clone()).ok()).collect()
        };
        let cards = CardCost::read(steps, &nodes("up_to"), &nodes("estimated"));
        let loose = ["provisional", "estimated", "usual"].iter().any(|key| value.get(key).and_then(Json::as_array).is_some_and(|nodes| !nodes.is_empty()));
        let up_to = value.get("up_to").and_then(Json::as_array).is_some_and(|nodes| !nodes.is_empty());
        let alike = value.get("alike").and_then(Json::as_array).map_or(0, Vec::len);
        let reused = value.get("reused").and_then(Json::as_array).map_or(0, Vec::len);
        let cached_only = reused > 0 && steps.is_empty() && listed;
        let planned = value.get("blocked").and_then(Json::as_array).is_none_or(Vec::is_empty);
        let capped = value.get("blocks").and_then(Json::as_array).is_some_and(|blocks| !blocks.is_empty());
        let steps_total = value.get("steps_total").and_then(Json::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(steps.len());
        let steps = steps.iter().filter_map(|step| serde_json::from_value(step.get("node")?.clone()).ok()).collect();
        let listed_waiting = value.get("waiting").and_then(Json::as_array).map_or(0, Vec::len);
        let waiting = value.get("waiting_total").and_then(Json::as_u64).and_then(|n| usize::try_from(n).ok()).unwrap_or(listed_waiting);
        Some(Self {
            token,
            amounts,
            totals,
            complete,
            allowed,
            reasons,
            unpriced_jobs,
            listed,
            resumable,
            pay_again,
            account_unknown,
            asked_again: nodes("asked_again"),
            quoted,
            up_to,
            alike,
            reused,
            reads,
            steps,
            cards,
            steps_total,
            waiting,
            cached_only,
            planned,
            capped,
            no_room,
            loose,
        })
    }

    /// The quote of a run that goes on, with the cards the window left out of it for `later`.
    fn leaving(mut self, later: &[NodeId]) -> Self {
        self.waiting = self.waiting.saturating_add(later.len());
        self
    }

    /// Nothing runs and nothing is reused, and nothing is in the way: every result is current.
    pub(super) fn nothing(&self) -> bool {
        self.planned && self.allowed && self.listed && self.steps.is_empty() && self.reused == 0
    }

    /// Something runs, and nothing is in the way of it.
    pub(super) fn runs(&self) -> bool {
        self.planned && self.allowed && !self.cards.is_empty()
    }

    /// How many jobs run, once that is known.
    pub(super) fn jobs(&self) -> Option<u64> {
        self.cards.iter().filter(|_| self.listed).try_fold(0u64, |sum, card| sum.checked_add(card.jobs?)).filter(|jobs| *jobs > 0)
    }

    /// Whether the quote can be accepted as shown, given the consent collected so far.
    fn acceptable(&self, partial: bool) -> bool {
        self.allowed && self.listed && (self.complete || partial)
    }

    /// [`Self::price`] inside a sentence: "Generate for up to 0.08 USD".
    fn price_after_for(&self) -> String {
        let price = self.price();
        price.strip_prefix("Up to ").map_or_else(|| price.clone(), |most| format!("up to {most}"))
    }

    pub(super) fn price(&self) -> String {
        price_words(&self.totals, self.complete, self.up_to)
    }
}

impl NodeCraftApp {
    /// The person pressed for a run of one card, on it: it is quoted, and asked about unless
    /// [`Self::press_run`] may start it at once. Selection alone never starts a run.
    pub(super) fn request_generate(&mut self, id: NodeId) -> Result<(), Error> {
        self.press_run(vec![id], RunKind::Generate)
    }

    /// Keeps or discards the partial answer a cancelled or failed run left on text card `id` (#504).
    pub(super) fn partial_intent(&mut self, id: NodeId, keep: bool) {
        if let Some(runs) = &mut self.runs {
            let done = if keep { runs.keep_partial(&mut self.session, self.canvas, id) } else { runs.discard_partial(self.canvas, id) };
            self.notice = done.err().and_then(|error| self.notices.error(error.message));
        }
    }

    /// Runs and option fetches read the same native or per-origin provider settings.
    pub(super) fn provider_settings(&self) -> nodecraft_engine::settings::ProviderSettings {
        if let Some(providers) = &self.browser_providers {
            return providers.store.settings().unwrap_or_default();
        }
        #[cfg(not(target_arch = "wasm32"))]
        return self.store.as_ref().map(|store| store.get().providers.clone()).unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        nodecraft_engine::settings::ProviderSettings::default()
    }

    /// Quote a run from card `id` and ask before starting it.
    pub(super) fn request_run(&mut self, id: NodeId, kind: RunKind) -> Result<(), Error> {
        self.request_runs(vec![id], kind)
    }

    /// The person pressed for a run of the whole canvas (#965), Run changed or Run workflow: it is
    /// quoted, and asked about unless [`Self::press_run`] may start it at once. A canvas with nothing to
    /// run says so. What isn't a person's own press calls [`Self::request_runs`], which always asks.
    pub(super) fn request_whole(&mut self, kind: RunKind) -> Result<(), Error> {
        self.press_run(Vec::new(), kind)
    }

    /// Quote one run of the cards `nodes` together and ask before starting it. A run of the
    /// whole canvas finds its own cards, and `nodes` is ignored.
    pub(super) fn request_runs(&mut self, mut nodes: Vec<NodeId>, kind: RunKind) -> Result<(), Error> {
        if nodes.is_empty() && !kind.whole() {
            return Err(Error::new(ErrorKind::InvalidInput, "nothing to run"));
        }
        if self.run_confirm.is_some() {
            return Ok(());
        }
        if !kind.finds_cards()
            && let Some(canvas) = self.session.document().canvases().get(&self.canvas)
        {
            let off = |id: &NodeId| canvas.nodes().get(id).filter(|node| nodecraft_nodes::bypass::is_on(canvas, self.session.kinds(), node));
            // Going on is with what is left of the run: a card that was bypassed since is out of it.
            if kind.goes_on() && nodes.iter().any(|id| off(id).is_none()) {
                nodes.retain(|id| off(id).is_none());
            }
            if let Some(node) = nodes.iter().find_map(off) {
                let who = bypass::named(node, self.session.kinds());
                return Err(Error::new(ErrorKind::Conflict, format!("“{who}” is bypassed. Switch bypass off to run it.")));
            }
        }
        if kind.whole() {
            // What the run starts from, for its providers; the engine plans the run itself.
            self.refresh_stale_badges();
            let stale = self.stale_badges.as_ref().map(|badges| &badges.nodes).cloned().unwrap_or_default();
            nodes = super::runs::whole_roots(&self.session, self.canvas, kind == RunKind::Workflow, &stale, &self.provider_settings());
        }
        let mut later = Vec::new();
        if kind.goes_on() && nodes.len() > 1 {
            // A card that has its result by now may still be read by one of these after another of them
            // ran again: left out, it would hand on what it made from the old result.
            let canvas = self.session.document().canvases().get(&self.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "the canvas is gone"))?;
            let links = nodecraft_exec::planner::Links::of(canvas, self.session.kinds())?;
            let (run, waiting) = links.going_on(&nodes.iter().copied().collect());
            // Nothing is left only where the wires go in circles: the quote says what is wrong.
            if !run.is_empty() {
                nodes.retain(|id| run.contains(id));
                nodes.extend(run.into_iter().filter(|id| !nodes.contains(id)).collect::<Vec<_>>());
                later.extend(waiting);
            }
        }
        let mut lacks = None;
        if self.runs.is_some() {
            // A synchronous browser key command can finish later in this same UI frame.
            #[cfg(any(test, target_arch = "wasm32"))]
            self.take_key_changes();
            if kind == RunKind::Refresh {
                self.refresh_stale_badges();
            }
            let settings = self.provider_settings();
            let stale = self.stale_badges.as_ref().map(|badges| &badges.nodes).cloned().unwrap_or_default();
            if let Some(runs) = &mut self.runs {
                match runs.route(&mut self.session, self.canvas, &nodes, kind, &stale, &settings)? {
                    super::runs::Route::Ready => {}
                    super::runs::Route::Waiting => {
                        runs.leaves(&later);
                        self.notice = Some(super::runs::SETTING_UP.into());
                        return Ok(());
                    }
                    super::runs::Route::NotReady(unready) => {
                        lacks = self.run_lacks_providers((&nodes, &later), kind, &unready);
                        if lacks.is_none() {
                            return Ok(());
                        }
                    }
                }
            }
        }
        // Asked for are the cards whose last run failed or was stopped; what the others have stays
        // unless it is out of date by then.
        let between: Vec<NodeId> = match &self.runs {
            Some(runs) if kind.goes_on() && nodes.len() > 1 => nodes.iter().copied().filter(|node| !runs.fell_out(self.canvas, *node)).collect(),
            _ => Vec::new(),
        };
        let (left, mut makes) = if kind == RunKind::FromHere { Default::default() } else { self.part_made(&nodes, &between, kind) };
        let (command, request) = kind.quote_request(self.canvas, &nodes, &left, &between);
        let value = self.session.dispatch(command, &request)?;
        let mut quote = Quote::read(&value)
            .map(|quote| quote.leaving(&later))
            .ok_or_else(|| Error::new(ErrorKind::Internal, "the run's price could not be read; nothing was started"))?;
        if kind.finds_cards() && quote.nothing() {
            self.notice = self.notices.warning(match kind {
                RunKind::Workflow if nodes.is_empty() => NO_WORKFLOW,
                RunKind::FromHere => NOTHING_FROM_HERE,
                _ => NOTHING_TO_RUN,
            });
            return Ok(());
        }
        if kind == RunKind::FromHere {
            // Only its price says which cards it runs.
            let mut runs = quote.steps.clone();
            runs.sort();
            runs.dedup();
            (_, makes) = self.part_made(&runs, &[], kind);
        }
        let lacks = lacks.or_else(|| self.run_lacks(&nodes, kind, &quote));
        if lacks.is_some() {
            quote.reasons.retain(|reason| !reads::is_no_provider(reason));
        }
        let request = kind.estimate_request(self.canvas, &nodes, &left, &between);
        // Jobs priced only while they run may have a price their provider can give now (#663),
        // which may also be what a budget needs to allow them; a host that can't ask refuses the
        // command.
        let estimating = (quote.planned && quote.unpriced_jobs > 0 && !lacks.as_ref().is_some_and(Missing::explains))
            .then(|| self.session.dispatch("run.estimate", &request).ok())
            .flatten()
            .and_then(|answer| answer.get("request").and_then(Json::as_u64));
        let drafts = if kind.whole() {
            let canvas = self.session.document().canvases().get(&self.canvas);
            canvas.is_some_and(|canvas| {
                canvas.nodes().keys().any(|id| self.editors.get(id).is_some_and(EditorState::has_uncommitted) || self.sheet_draft_pending(*id))
            })
        } else {
            nodes.iter().chain(&quote.steps).any(|id| self.editors.get(id).is_some_and(EditorState::has_uncommitted) || self.sheet_draft_pending(*id))
        };
        self.run_is_asked();
        self.start_at_once.asks = None;
        self.run_confirm = Some(RunConfirm {
            session: self.session.view_identity(),
            canvas: self.canvas,
            kind,
            nodes,
            left,
            between,
            later,
            makes,
            revision: self.session.revision(),
            quote,
            drafts,
            partial: false,
            stop_at: StopAt::read(&value, &model_names(&self.session)),
            error: None,
            estimating,
            estimate_note: None,
            lacks,
            rekeyed: false,
        });
        Ok(())
    }

    /// Which variations a run of `nodes` leaves out because they are finished (#1239), and what is said
    /// about cards that have some: those are never bought again without a word.
    fn part_made(&self, nodes: &[NodeId], between: &[NodeId], kind: RunKind) -> (Left, Vec<String>) {
        let (mut left, mut said) = (Left::new(), Vec::new());
        let Some(runs) = self.runs.as_ref() else { return (left, said) };
        let Some(canvas) = self.session.document().canvases().get(&self.canvas) else { return (left, said) };
        let mut say = |node: &nodecraft_graph::Node, about: String| {
            if said.len() < NAMED {
                let title = || line(&card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor())));
                said.push(if nodes.len() > 1 { format!("“{}”: {about}", title()) } else { about });
            }
        };
        // What was paid for but isn't on its card is no part of what the card has: a run makes it anew.
        for node in nodes.iter().filter_map(|id| canvas.nodes().get(id)) {
            let of_it = runs.held().iter().filter(|held| held.canvas == self.canvas && held.node == node.id && held.paid);
            let (used, unused): (Vec<_>, Vec<_>) = of_it.partition(|held| held.reuse);
            for (held, reuse) in [(used.len(), true), (unused.len(), false)] {
                if held > 0 {
                    say(node, paid_waits(held, reuse));
                }
            }
        }
        if kind.mode() != RunKind::Generate.mode() && kind != RunKind::FromHere {
            return (left, said);
        }
        let goes_on = if kind.goes_on() { runs.variations_left(&self.session, self.canvas, nodes) } else { Default::default() };
        for node in nodes.iter().filter(|id| !between.contains(id)).filter_map(|id| canvas.nodes().get(id)) {
            let all = nodecraft_exec::variations::requested(node);
            let about = match goes_on.iter().find(|(id, _)| *id == node.id).map(|(_, left)| left) {
                Some(VariationsLeft::Missing(missing)) if *missing > 0 => {
                    left.insert(node.id, *missing);
                    let (them, are) = if *missing == 1 { ("variation", "is") } else { ("variations", "are") };
                    format!("Makes the {missing} {them} that {are} missing. What is finished stays and isn't charged again.")
                }
                Some(VariationsLeft::Missing(_)) => format!("No variation is missing: this makes {all} more."),
                Some(VariationsLeft::Unknown) => format!("It isn't known which variations are finished: this makes all {all} again."),
                _ if all < 2 => continue,
                _ => match nodecraft_engine::run_host::made_as_it_is(&self.session, self.canvas, node.id) {
                    made if (1..all).contains(&made) => {
                        let results = if made == 1 { "result" } else { "results" };
                        format!("The card has {made} {results} made this way already. This makes {all} more.")
                    }
                    _ => continue,
                },
            };
            say(node, about);
        }
        (left, said)
    }

    /// Prices the open confirmation again once its providers answered a `run.estimate`.
    fn estimated(&mut self, estimated: super::runs::Estimated) {
        let request = match &estimated {
            super::runs::Estimated::Answered { request, .. } | super::runs::Estimated::Failed { request, .. } => *request,
        };
        // An answer to another confirmation's request is late; it priced nothing shown here.
        let Some(confirm) = self.run_confirm.as_mut().filter(|confirm| confirm.estimating == Some(request)) else {
            return;
        };
        confirm.estimating = None;
        let unquoted = match estimated {
            super::runs::Estimated::Answered { unquoted, .. } => unquoted,
            super::runs::Estimated::Failed { reason, .. } => {
                confirm.estimate_note = Some(format!("The provider couldn't give a price before running: {}", line(&reason)));
                return;
            }
        };
        if unquoted > 0 {
            confirm.estimate_note = Some("The provider couldn't price every job before it runs.".into());
        }
        // A canvas edited since is quoted again by hand, from the stale notice.
        if confirm.revision != self.session.revision() || confirm.error.is_some() {
            return;
        }
        let (command, request) = confirm.kind.quote_request(confirm.canvas, &confirm.nodes, &confirm.left, &confirm.between);
        let names = model_names(&self.session);
        match self.session.dispatch(command, &request).ok().and_then(|value| Some((Quote::read(&value)?.leaving(&confirm.later), StopAt::read(&value, &names))))
        {
            Some((quote, stop_at)) => {
                confirm.quote = quote;
                // Consent was to the price shown before.
                confirm.partial = false;
                confirm.stop_at = stop_at;
            }
            None => confirm.estimate_note = Some("The run couldn't be priced again; quote it again to see the providers' prices.".into()),
        }
    }

    /// Pumps the runs once a frame, and quotes a card whose provider just became ready.
    pub(super) fn tick_runs(&mut self, ctx: &egui::Context) {
        // Not while the recovery dialog decides which document is open: a result recorded now
        // would be lost if the person then recovers the other one.
        #[cfg(not(target_arch = "wasm32"))]
        let deciding = self.recovery_deciding();
        #[cfg(target_arch = "wasm32")]
        let deciding = false;
        let settings = self.runs.as_ref().is_some_and(|runs| runs.has_waiting() && !deciding).then(|| self.provider_settings());
        let Some(runs) = &mut self.runs else {
            return;
        };
        if let Some(settings) = settings {
            runs.resume_waiting(&self.session, &settings);
        }
        if !deciding {
            runs.put_back(&self.session);
        }
        let tick = runs.tick(&mut self.session, self.canvas);
        if runs.is_busy() || runs.is_waiting() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        if (tick.ready.is_some() || tick.abandoned) && self.notice.as_deref() == Some(super::runs::SETTING_UP) {
            self.notice = None;
        }
        if let Some((kind, notice)) = tick.notice {
            self.notice = match tick.show {
                Some((canvas, node)) => {
                    let show = super::notices::NoticeAction { label: "Show card", target: super::notices::Target::Card(canvas, node) };
                    self.notices.failure(kind, notice, tick.failed, Some(show))
                }
                None => self.notices.notify(kind, notice),
            };
        }
        for estimated in tick.estimated {
            self.estimated(estimated);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !deciding {
            self.run_converted();
        }
        // A new Soul ID can be picked once the list is fetched again; a fetch already running
        // refuses as busy and the person can refresh later.
        if tick.trained {
            let _ = self.session.dispatch("options.refresh", &serde_json::json!({}));
        }
        // Quoted last: if it can't be, that is the newest thing to say.
        #[cfg(not(target_arch = "wasm32"))]
        let waited = tick.ready.is_some();
        if tick.ready.is_some() {
            self.renew_run_settings();
        }
        if let Some((nodes, kind)) = tick.ready
            && let Err(error) = self.request_runs(nodes, kind)
        {
            self.notice = self.notices.error(error.message);
        }
        #[cfg_attr(target_arch = "wasm32", expect(unused_variables, reason = "only a desktop calls for attention"))]
        let started = self.start_pressed();
        // The canvas may need another provider by now: then the run waits on, for that one.
        #[cfg(not(target_arch = "wasm32"))]
        let unquoted = waited && !started && self.run_confirm.is_none() && !self.runs.as_ref().is_some_and(super::runs::Runs::is_waiting);
        #[cfg(not(target_arch = "wasm32"))]
        self.attention_frame(ctx, &tick.news, unquoted);
    }

    /// The open price confirmation. Returns whether it owns this frame's input.
    pub(super) fn run_overlay(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(mut confirm) = self.run_confirm.take() else {
            return false;
        };
        let t = *self.theme.tokens();
        // One that asks for a key says nothing of the canvas; the run is quoted anew once there is one.
        let setup = confirm.asks_for_setup();
        let stale = !Arc::ptr_eq(&confirm.session, &self.session.view_identity())
            || confirm.canvas != self.canvas
            || !setup && (confirm.rekeyed || confirm.revision != self.session.revision());
        let mut close = false;
        let mut start = false;
        let mut requote = false;
        let mut change_caps = false;
        let mut make_room = false;
        let costs = if stale { Vec::new() } else { self.cost_rows(&confirm.quote, &confirm.nodes) };
        // What it says of the canvas is of the one that was quoted.
        let (reads, blocks) = if stale || confirm.revision != self.session.revision() {
            Default::default()
        } else {
            (self.read_lines(&confirm.quote.reads), self.block_lines(&confirm.quote.reasons))
        };
        // Which cards it runs (#965, #1261); one card's own run is that card, named with its price.
        let several = || confirm.quote.steps.iter().any(|card| Some(card) != confirm.quote.steps.first());
        let runs = (!stale && (confirm.kind.finds_cards() || several())).then(|| self.steps_line(&confirm.quote)).flatten();
        // A card still running from an earlier run would be generated, and charged, twice: a
        // whole-canvas run waits until it finishes (#965). Only listed steps are checked; a quote
        // with more steps than are listed can't be started from here at all.
        let busy = match &self.runs {
            Some(host) if confirm.kind.finds_cards() => {
                let mut cards: Vec<NodeId> = confirm.quote.steps.iter().copied().filter(|id| host.is_running(confirm.canvas, *id)).collect();
                cards.sort();
                cards.dedup();
                cards.len()
            }
            _ => 0,
        };
        let mut set_up = None;
        let modal = crate::floating::ask(ui.ctx(), egui::Id::new("run_confirm"), confirm.title(), &t, |ui| {
            // Nothing can generate until a provider is set up (#1119): say so, with the way there.
            if let Some(lacks) = &confirm.lacks {
                set_up = lacks.show(ui, &t);
            }
            let quote = &confirm.quote;
            if stale {
                let what = if confirm.rekeyed { "A provider's key" } else { "The canvas" };
                ui.label(format!("{what} changed after this price was quoted. Nothing was started."));
            } else if setup || !quote.allowed {
                // What it lacks is said above, with the way there; this is the rest.
                let rest: Vec<&String> = reads.iter().chain(&blocks).filter(|_| !quote.allowed).collect();
                if !rest.is_empty() {
                    ui.label(if setup { ALSO } else { "This run can't start:" });
                }
                for line in rest {
                    ui.label(line);
                }
                if confirm.estimating.is_some() {
                    ui.label(
                        "Asking the provider for a price, which sends it this run's inputs (nothing is charged). The run is checked again when it answers.",
                    );
                }
                if let Some(note) = &confirm.estimate_note {
                    ui.label(note);
                }
            } else {
                if let Some(runs) = &runs {
                    ui.label(runs);
                }
                crate::floating::facts(ui, &t, |ui| {
                    for row in &costs {
                        row.show(ui, &t);
                    }
                    if costs.len() > 1 {
                        ui.add_space(t.space_xs);
                        let (line, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), t.stroke_hairline), Sense::hover());
                        ui.painter().rect_filled(line, 0.0, t.hairline);
                        ui.add_space(t.space_xs);
                        CostRow { name: "Total".into(), model: String::new(), price: quote.price() }.show(ui, &t);
                    }
                    if quote.reused > 0 {
                        ui.label(format!("{} reused, free", quote.reused));
                    }
                    if quote.quoted > 0 {
                        ui.label(priced_by_quote(quote.quoted));
                    }
                });
                for line in &reads {
                    remark(ui, &t, Tone::Warning, line);
                }
                for line in &confirm.makes {
                    ui.label(line);
                }
                if quote.waiting > 0 {
                    let shortcut = crate::shortcut::format_shortcut(ui.ctx(), "Command+Enter");
                    ui.label(wait_for_batch(quote.waiting, &shortcut, confirm.kind.whole(), !quote.cached_only));
                }
                if busy > 0 {
                    remark(ui, &t, Tone::Error, still_running(busy));
                }
                if quote.cached_only {
                    ui.label("Uses cached results where needed; results already active stay in place. No generation runs.");
                }
                if !quote.complete {
                    if quote.unpriced_jobs > 0 {
                        ui.label(priced_while_running(quote.unpriced_jobs));
                    }
                    ui.label("Part of the price is unknown or estimated.");
                    confirm.stop_at.show(ui, &t);
                    if !confirm.stop_at.is_given() && confirm.stop_at.problem().is_none() {
                        ui.label(match quote.unpriced_jobs {
                            0 => "Without an amount, the run stops at the price shown above.",
                            1 => "Without an amount, that job runs whatever it turns out to cost.",
                            _ => "Without an amount, those jobs run whatever they turn out to cost.",
                        });
                    }
                    controls::checkbox(ui, &t, "Accept the unknown part of the price", &mut confirm.partial);
                }
                if confirm.estimating.is_some() {
                    ui.label("Asking the provider for a price, which sends it this run's inputs (nothing is charged)…");
                }
                if let Some(note) = &confirm.estimate_note {
                    ui.label(note);
                }
                if quote.alike > 0 {
                    remark(ui, &t, Tone::Warning, ALIKE);
                }
                if quote.pay_again > 0 {
                    remark(ui, &t, Tone::Warning, pays_again(quote.pay_again, quote.account_unknown));
                }
                if quote.resumable {
                    ui.label("A batch is priced for every item. Items it finished before aren't charged again if its inputs come out the same.");
                }
                if !quote.listed {
                    ui.label("This run has more steps than can be reviewed here. Run it from the CLI or select fewer cards.");
                }
                for reason in &blocks {
                    ui.label(reason);
                }
            }
            if confirm.drafts && !setup {
                ui.label(if confirm.kind.finds_cards() {
                    "Unsaved edits on cards are not part of this run."
                } else {
                    "Unsaved edits on this card are not part of this run."
                });
            }
            if let Some(asks) = self.start_at_once.asks.as_ref().filter(|_| !stale && confirm.error.is_none()) {
                controls::note(ui, &t, asks);
            }
            if let Some(error) = &confirm.error {
                remark(ui, &t, Tone::Error, error);
                // The host may have taken the run before it failed, so the same price is never
                // offered again from here; generating again quotes afresh.
                ui.label("The run may have started. Check its results before generating again.");
            }
            // Enter answers nothing here and no button has the keyboard: a run starts with a click, or
            // with the Tab key and then Enter.
            crate::floating::answers(ui, &t, |ui| {
                let failed = confirm.error.is_some();
                if stale && !failed {
                    requote = controls::button("Quote again").look(Look::Primary).show(ui, &t).clicked();
                } else if setup {
                    // The run starts from the question that comes after, with its price.
                } else if quote.allowed && !failed {
                    let title = confirm.title();
                    let label = if quote.cached_only {
                        "Continue without generating".to_owned()
                    } else if quote.totals.is_empty() {
                        format!("{title} now")
                    } else {
                        format!("{title} for {}", quote.price_after_for())
                    };
                    let why_not = if busy > 0 {
                        Some("Some of these cards are still running")
                    } else if !quote.listed {
                        Some("This run has more steps than can be reviewed here")
                    } else {
                        confirm.stop_at.problem().or_else(|| (!quote.acceptable(confirm.partial)).then_some("Accept the unknown part of the price first"))
                    };
                    start = controls::button(label).look(Look::Primary).enabled(why_not).show(ui, &t).clicked();
                }
                if quote.no_room && !quote.allowed && !stale && !setup {
                    let button = controls::button("Project storage…").show(ui, &t);
                    make_room = button.on_hover_text("See what the project holds and make room for this run").clicked();
                }
                if quote.capped && !quote.allowed && !stale && !setup {
                    let button = controls::button("Change budgets…").show(ui, &t);
                    change_caps = button.on_hover_text("Raise or remove the cap that blocks this run").clicked();
                }
                close |= controls::button(if failed { "Close" } else { "Cancel" }).look(Look::Quiet).show(ui, &t).clicked();
            });
        });
        if change_caps {
            // Generating again after changing a cap quotes afresh.
            self.budgets.open();
            close = true;
        }
        if make_room {
            self.project_storage.open();
            close = true;
        }
        if let (Some(way), Some(lacks)) = (set_up, &confirm.lacks) {
            self.set_up_for((confirm.nodes.clone(), confirm.later.clone()), confirm.kind, lacks, way);
            close = true;
        }
        close |= modal.should_close();
        if start && !setup && busy == 0 && !stale && confirm.error.is_none() {
            match self.start_quoted(&confirm) {
                Ok(()) => close = true,
                Err(error) => confirm.error = Some(error.message),
            }
        }
        if requote {
            // What it leaves for later as well: the canvas may be wired differently by now.
            let cards = confirm.nodes.into_iter().chain(confirm.later).collect();
            if let Err(error) = self.request_runs(cards, confirm.kind) {
                self.notice = self.notices.error(error.message);
            }
            return true;
        }
        if !close {
            self.run_confirm = Some(confirm);
        }
        true
    }

    /// Starts the run `confirm` quotes, accepting exactly its price.
    fn start_quoted(&mut self, confirm: &RunConfirm) -> Result<(), Error> {
        let quote = &confirm.quote;
        let mut accept = json!({"token": quote.token, "amounts": quote.amounts});
        if !quote.complete {
            accept["partial"] = json!(true);
        }
        if quote.unpriced_jobs > 0 {
            accept["unpriced_jobs"] = json!(quote.unpriced_jobs);
        }
        if let Ok(Some(amounts)) = confirm.stop_at.accept() {
            accept["stop_at"] = amounts;
        }
        self.session.dispatch("run.start", &confirm.kind.start_request(confirm.canvas, &confirm.nodes, &confirm.left, &confirm.between, accept))?;
        self.notice = None;
        self.form_awaits(confirm.canvas, &confirm.nodes);
        let cards: Vec<NodeId> = quote.steps.iter().chain(&confirm.nodes).copied().collect();
        self.notices.started(confirm.canvas, &cards, confirm.kind.goes_on(), &mut self.notice);
        Ok(())
    }

    /// What a quoted run costs, card by card, and in one line with all of it when its cards can't be
    /// told apart: a quote that doesn't list every step, or more of them than are worth reading.
    fn cost_rows(&self, quote: &Quote, asked: &[NodeId]) -> Vec<CostRow> {
        let canvas = self.session.document().canvases().get(&self.canvas);
        let named = |id: &NodeId| {
            canvas
                .and_then(|canvas| canvas.nodes().get(id))
                .map(|node| line(&card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor()))))
                .unwrap_or_else(|| "A card that is gone".to_owned())
        };
        let names = model_names(&self.session);
        if quote.listed && (2..=NAMED).contains(&quote.cards.len()) {
            return quote.cards.iter().map(|card| CostRow { name: named(&card.node), model: card.work(&names), price: card.price() }).collect();
        }
        let (name, model) = match (quote.cards.as_slice(), asked) {
            ([card], _) if quote.listed => (named(&card.node), card.work(&names)),
            ([], [card]) => (named(card), String::new()),
            (_, _) if !quote.listed => (format!("{} steps", quote.steps_total), String::new()),
            // Of those asked for, some may have nothing to run: bypassed cards, or sources to run from.
            (cards, _) => (format!("{} cards", if cards.is_empty() { asked.len() } else { cards.len() }), String::new()),
        };
        vec![CostRow { name, model, price: quote.price() }]
    }

    /// Which cards a quoted run runs, in run order: the first few by title.
    fn steps_line(&self, quote: &Quote) -> Option<String> {
        let canvas = self.session.document().canvases().get(&self.canvas)?;
        let mut cards: Vec<NodeId> = Vec::new();
        // A technique card's inlined steps are listed under it, once.
        for id in &quote.steps {
            if !cards.contains(id) {
                cards.push(*id);
            }
        }
        if cards.is_empty() {
            return None;
        }
        let names: Vec<String> = cards
            .iter()
            .take(NAMED)
            .filter_map(|id| canvas.nodes().get(id))
            .map(|node| card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor())))
            .collect();
        let more = cards.len().saturating_sub(names.len());
        // Past the listed steps the count is of steps, as a technique's inlined steps aren't told
        // apart from cards there.
        let count = if !quote.listed {
            format!("{} steps", quote.steps_total)
        } else if cards.len() == 1 {
            "1 card".to_owned()
        } else {
            format!("{} cards", cards.len())
        };
        let tail = if more > 0 { format!(" and {more} more") } else { String::new() };
        Some(line(&format!("Runs {count}: {}{tail}.", names.join(", "))))
    }

    /// Puts a text card that rewrites `id`'s prompt in front of it (#582), selects it, and reports
    /// a refusal as a notice. Nothing runs until the person runs the new card.
    pub(super) fn improve_prompt(&mut self, id: NodeId) {
        let document = self.session.document();
        let seed = ("prompt-assist", id, self.session.revision());
        let (Some(node), Some(edge)) = (ids::node_id(document, seed), ids::edge_id(document, seed)) else {
            self.notice = self.notices.error("Couldn't make an ID for the new card; try again.");
            return;
        };
        match self.session.dispatch("node.prompt_assist", &json!({"canvas": self.canvas, "node": id, "id": node, "edge": edge})) {
            Ok(_) => {
                self.notice = None;
                self.selection.only(node);
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }
}

/// What a model is called on its card and in the model picker, by the id a quote names it with; the id
/// itself where the catalog has no such model.
pub(super) fn model_names(session: &Session) -> impl Fn(&str) -> String + use<> {
    let catalog = session.generation_catalog().ok().map(|snapshot| snapshot.run_catalog());
    move |id| catalog.as_ref().and_then(|catalog| catalog.catalog().get(id)).map_or_else(|| line(id), |model| line(&model.label))
}

/// Whether Improve prompt can act on `node`, or why not, cheaply enough for every frame; the
/// command checks the rest (the model takes a prompt, a text model is installed) when clicked.
pub(super) fn assistable(canvas: &Canvas, node: &Node) -> Result<(), &'static str> {
    use nodecraft_nodes::generation::PROMPT;
    if canvas.edges().values().any(|edge| edge.to.node == node.id && edge.to.port == PROMPT) {
        return Err("The prompt comes from a connected card");
    }
    match node.params.get(PROMPT) {
        Some(Value::Text(text)) if text.trim().is_empty() => Err("Write a prompt first"),
        Some(Value::Text(text)) if !nodecraft_engine::assist_cmds::fits(&node.kind, text) => Err("The prompt is too long to improve"),
        Some(Value::Text(_)) => Ok(()),
        _ => Err("Write a prompt first"),
    }
}

/// The mode `node`'s inputs choose, counted as the planner counts them: the items each wired
/// output holds now, or one for an output with no result yet. `None` for a single-mode model, or
/// one the card can't read (the card says why).
pub(super) fn mode_of(session: &Session, canvas: &Canvas, node: &Node) -> Option<card::generate::Mode> {
    let contract = session.kinds().get(&node.kind).and_then(|kind| kind.instance_contract(node)).ok()?;
    if contract.modes.len() < 2 {
        return None;
    }
    let counts = match admission::wire_counts(canvas, session.kinds(), &contract, node) {
        Ok(counts) => counts,
        Err(error) => return Some(card::generate::Mode::NoFit(error.message)),
    };
    let media = |port: &str| node.inputs.iter().any(|input| input.name == port && input.port_type.modality != nodecraft_types::Modality::Text);
    let references = contract.modes.iter().any(|mode| mode.inputs.iter().any(|input| media(&input.port)));
    match contract.resolve_mode(&counts, false) {
        Ok(Some(mode)) => {
            let words = mode.as_str().replace(['-', '_'], " ");
            let mut chars = words.chars();
            let label = chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect());
            Some(card::generate::Mode::Chosen { label, references })
        }
        Ok(None) => None,
        Err(error) => Some(card::generate::Mode::NoFit(error.message)),
    }
}

/// Why no mode of a multi-mode model would take what is wired into `node`, with one more source
/// on `extra` when given (#163): a quote refuses the node then. Unlike the card's [`mode_of`],
/// a wiring that fits no mode yet counts as not fitting, since a sheet row runs as it is wired.
pub(super) fn misfit<'a>(
    session: &Session,
    canvas: &'a Canvas,
    contract: &nodecraft_nodes::NodeContract,
    node: &Node,
    extra: Option<&'a str>,
) -> Option<String> {
    if contract.modes.len() < 2 {
        return None;
    }
    let mut counts = match admission::wire_counts(canvas, session.kinds(), contract, node) {
        Ok(counts) => counts,
        Err(error) => return Some(error.message),
    };
    if let Some(port) = extra {
        let count = counts.entry(port).or_default();
        *count = count.saturating_add(1);
    }
    match contract.resolve_mode(&counts, false) {
        Ok(Some(_)) => None,
        Ok(None) => Some("no mode of this model accepts these inputs".into()),
        Err(error) => Some(error.message),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(steps: Json, complete: bool) -> Json {
        json!({"token": "t", "complete": complete, "allowed": true, "blocks": [], "blocked": null,
            "totals": {"USD": {"currency": "USD", "micros": 80_000, "text": "$0.08"}}, "steps": steps})
    }

    #[test]
    fn a_quote_says_what_each_card_costs_or_nothing_of_it() {
        let node = |n: u8| NodeId::from_bytes([n; 16]);
        let step = |n: u8, model: &str, micros: Option<u64>, unpriced: Option<&str>| {
            let price = micros.map(|micros| json!({"currency": "USD", "micros": micros, "text": "x"}));
            json!({"node": node(n), "jobs": 1, "models": [model], "price": price, "unpriced": unpriced})
        };
        // A technique's steps are its card's.
        let steps = json!([
            step(1, "a", Some(40_000), None),
            step(2, "b", Some(10_000), None),
            step(1, "c", Some(1_000_000), None),
            step(3, "d", None, Some("by usage")),
            step(2, "b", None, Some("by usage")),
            step(4, "e", None, None)
        ]);
        let mut value = quote(steps, false);
        value["up_to"] = json!([node(1)]);
        let cards = Quote::read(&value).unwrap().cards;
        let read: Vec<_> = cards.iter().map(|card| (card.node, card.models.join(", "), card.price())).collect();
        let expected = [(1, "a, c", "Up to 1.04 USD"), (2, "b", "0.01 USD so far"), (3, "d", "Unknown price"), (4, "e", "Free")];
        assert_eq!(read, expected.map(|(n, models, price)| (node(n), models.to_owned(), price.to_owned())));
        // A list that leaves something out, or an amount no one can add, would look like the whole price.
        for broken in [json!({"jobs": 1}), json!({"node": node(1), "price": {"micros": 5}}), step(1, "a", Some(u64::MAX), None)] {
            let steps = json!([step(1, "a", Some(1), None), broken]);
            assert!(Quote::read(&quote(steps, true)).unwrap().cards.is_empty());
        }
    }

    /// The price of one job isn't the card's while no one knows how many it runs.
    #[test]
    fn a_card_whose_jobs_are_not_counted_yet_shows_its_price_so_far() {
        let node = |n: u8| NodeId::from_bytes([n; 16]);
        let price = json!({"currency": "USD", "micros": 40_000, "text": "x"});
        let step = |n: u8, jobs: Json, price: &Json, unpriced: Json| json!({"node": node(n), "jobs": jobs, "price": price, "unpriced": unpriced});
        let steps = json!([
            step(1, json!(null), &price, json!(null)),
            step(2, json!(null), &price, json!(null)),
            // Known here, but another step of the same card is estimated.
            step(3, json!(1), &price, json!(null)),
            step(4, json!(0), &json!(null), json!("by usage")),
            step(5, json!(1), &price, json!(null)),
            step(5, json!(0), &json!(null), json!("by usage")),
            // Free, however many there are.
            step(6, json!(null), &json!(null), json!(null)),
            step(7, json!(null), &json!(null), json!("by usage")),
            // A technique: its steps are counted, and its own sends nothing.
            step(8, json!(3), &price, json!(null)),
            step(8, json!(3), &json!(null), json!("by usage")),
            step(8, json!(null), &json!(null), json!(null)),
        ]);
        let mut value = quote(steps, false);
        value["estimated"] = json!([node(3)]);
        value["up_to"] = json!([node(2)]);
        let cards = Quote::read(&value).unwrap().cards;
        let read: Vec<_> = cards.iter().map(|card| (card.node, card.price())).collect();
        let expected = [
            (1, "0.04 USD so far"),
            (2, "Up to 0.04 USD so far"),
            (3, "0.04 USD so far"),
            (4, "Free"),
            (5, "0.04 USD"),
            (6, "Free"),
            (7, "Unknown price"),
            (8, "0.04 USD so far"),
        ];
        let jobs: Vec<_> = cards.iter().map(|card| card.jobs).collect();
        assert_eq!(jobs, [None, None, Some(1), Some(0), Some(1), None, None, Some(6)]);
        assert_eq!(read, expected.map(|(n, price)| (node(n), price.to_owned())));
    }

    #[test]
    fn what_the_dialog_counts_is_said_as_a_person_would() {
        assert_eq!(priced_while_running(1), "1 job is priced only while it runs.");
        assert_eq!(priced_while_running(2), "2 jobs are priced only while they run.");
        assert_eq!(priced_by_quote(1), "1 step is priced by its provider's quote.");
        assert_eq!(priced_by_quote(3), "3 steps are priced by their provider's quote.");
        assert_eq!(
            wait_for_batch(1, "Ctrl+Enter", true, true),
            "1 card after a batch waits for this run's results: press Ctrl+Enter (Run changed) again once it finishes."
        );
        assert!(wait_for_batch(2, "Ctrl+Enter", true, true).starts_with("2 cards after a batch wait for this run's results"));
        assert_eq!(
            wait_for_batch(2, "Ctrl+Enter", false, true),
            "2 cards after a batch wait for this run's results: press Ctrl+Enter (Run changed) once it finishes."
        );
        assert_eq!(wait_for_batch(1, "Ctrl+Enter", false, false), "1 card after a batch isn't part of this: press Ctrl+Enter (Run changed) to run it.");
        assert_eq!(
            wait_for_batch(2, "Ctrl+Enter", true, false),
            "2 cards after a batch aren't part of this: press Ctrl+Enter (Run changed) again to run them."
        );
        assert!(still_running(1).starts_with("1 card in this run is still running") && still_running(1).contains("so it isn't generated"));
        assert!(still_running(2).starts_with("2 cards in this run are still running") && still_running(2).contains("so they aren't generated"));
        for (held, reuse) in [(1, true), (1, false), (2, true), (2, false)] {
            let said = paid_waits(held, reuse);
            assert_eq!(said.contains("uses"), reuse, "{said}");
            assert!(said.contains("may be charged again") && said.contains(if held == 1 { "A paid result waits" } else { "2 paid results wait" }), "{said}");
        }
    }

    /// The engine gives a card that runs on a ComfyUI of one's own a price of nothing.
    #[test]
    fn a_price_of_nothing_is_free_only_where_it_is_the_whole_price() {
        let node = |n: u8| NodeId::from_bytes([n; 16]);
        let nothing = json!({"currency": "USD", "micros": 0, "text": "0.00 USD"});
        let step = |n: u8, unpriced: Json| json!({"node": node(n), "jobs": 1, "price": nothing, "unpriced": unpriced});
        let read = |steps: Json, complete: bool| {
            let mut value = quote(steps, complete);
            value["totals"]["USD"] = nothing.clone();
            Quote::read(&value).unwrap()
        };
        let free = read(json!([step(1, json!(null))]), true);
        assert_eq!((free.price(), free.cards[0].price(), free.totals.len()), ("Free".into(), "Free".into(), 0));
        assert_eq!(free.amounts["USD"], 0, "it is accepted as it was quoted");
        let open = read(json!([step(1, json!(null)), step(2, json!("by usage"))]), false);
        assert_eq!((open.price(), open.cards[0].price()), ("0.00 USD so far".into(), "Free".into()));
        assert_eq!(open.cards[1].price(), "0.00 USD so far");
    }

    #[test]
    fn a_quote_counts_unpriced_jobs_as_the_engine_does() {
        let read = Quote::read(&quote(json!([{"jobs": 2, "price": {"micros": 80_000}, "unpriced": null}]), true)).unwrap();
        assert_eq!((read.unpriced_jobs, read.price(), read.acceptable(false)), (0, "$0.08".into(), true));
        assert_eq!(read.amounts["USD"], 80_000);
        let free = Quote::read(&quote(json!([{"jobs": 3, "price": null, "unpriced": null}]), true)).unwrap();
        assert_eq!(free.unpriced_jobs, 0, "a free step is not an unknown price");
        let partial =
            Quote::read(&quote(json!([{"jobs": 3, "price": null, "unpriced": "by usage"}, {"jobs": null, "price": null, "unpriced": "x"}]), false)).unwrap();
        assert_eq!(partial.unpriced_jobs, 4);
        assert!(!partial.acceptable(false), "unknown cost needs its own consent");
        assert!(partial.acceptable(true));
        assert_eq!(partial.price(), "$0.08 so far");
        let mut bounded = quote(json!([{"jobs": 1, "price": {"micros": 80_000}, "unpriced": null}, {"jobs": 1, "price": null, "unpriced": "by usage"}]), false);
        bounded["up_to"] = json!(["00000000-0000-0000-0000-000000000003"]);
        let bounded = Quote::read(&bounded).unwrap();
        assert_eq!((bounded.price(), bounded.price_after_for()), ("Up to $0.08 so far".into(), "up to $0.08 so far".into()));
        assert!(!partial.resumable);
        let mut v = quote(json!([]), false);
        v["resumable"] = json!(["00000000-0000-0000-0000-000000000003"]);
        assert!(Quote::read(&v).unwrap().resumable, "a batch that may keep finished items is said so");
        assert_eq!(Quote::read(&v).unwrap().alike, 0);
        v["alike"] = json!([{"node": "00000000-0000-0000-0000-000000000003", "variations": 3, "seeds": ["seed"]}]);
        assert_eq!(Quote::read(&v).unwrap().alike, 1, "variations with a pinned seed are said so");
    }

    #[test]
    fn an_unreadable_or_unreviewable_quote_is_never_accepted() {
        assert_eq!(Quote::read(&json!({"token": "t"})), None);
        let mut v = quote(json!([]), true);
        v["totals"]["USD"]["micros"] = json!(-1);
        assert_eq!(Quote::read(&v), None, "a malformed amount is not read as zero");
        let mut v = quote(json!([{"jobs": u64::MAX, "unpriced": "x"}, {"jobs": 1, "unpriced": "x"}]), false);
        assert_eq!(Quote::read(&v), None, "an overflowing job count is refused");
        v = quote(json!([]), true);
        v["steps_total"] = json!(300);
        assert!(!Quote::read(&v).unwrap().acceptable(true), "steps beyond the listed ones can't be reviewed");
        v["allowed"] = json!(false);
        v["steps_total"] = Json::Null;
        assert!(!Quote::read(&v).unwrap().acceptable(true));
        let long = "x".repeat(MAX_LINE_CHARS * 2);
        assert_eq!(line(&long).chars().count(), MAX_LINE_CHARS + 1);
    }
}

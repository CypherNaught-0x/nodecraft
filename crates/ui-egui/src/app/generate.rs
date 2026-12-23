//! Generate from a card (#83). Generate quotes a run of exactly that card, shows its price and
//! anything blocking it, and starts it only when the person accepts. `run.start` carries the
//! quote's token and totals, so a canvas or price that changed after the quote is refused by
//! the engine rather than charged. The toolbar over a selected generation card and the image
//! viewer it opens live here too.
use super::*;
use crate::controls::{self, Look, Size};
use crate::feedback::{Tone, remark};
use crate::icons::Icon;
use crate::stock::StockChoice as _;
use crate::type_roles::Role as Type;
use nodecraft_types::ParamControl;
use serde_json::Value as Json;

const MAX_LINES: usize = 8;
const MAX_LINE_CHARS: usize = 240;
const MAX_MODEL_CHARS: usize = 32;

/// The queue's button that runs a failed card and what was waiting for it.
pub(super) const CONTINUE: &str = "Retry and continue";

/// What a run from a card does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RunKind {
    /// Generate: the card alone.
    Generate,
    /// Retry and continue: a card that failed and the cards that were waiting for it, exactly
    /// these.
    Continue,
    /// Refresh a stale result (#211): the card with whatever upstream is stale or has no result.
    Refresh,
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
            Self::Generate | Self::Continue => "selected",
            Self::Refresh => "with_upstream",
            Self::Changed => nodecraft_engine::run_cmds::CHANGED_MODE,
            Self::Workflow => nodecraft_engine::run_cmds::WORKFLOW_MODE,
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Generate => "Generate",
            Self::Continue => CONTINUE,
            Self::Refresh => "Refresh",
            Self::Changed => "Run changed",
            Self::Workflow => "Run workflow",
        }
    }

    /// A run of the whole canvas, which names no cards.
    pub(super) fn whole(self) -> bool {
        matches!(self, Self::Changed | Self::Workflow)
    }

    /// The command that quotes this run of `nodes` on `canvas`, and its parameters. A run of the
    /// whole canvas is quoted by its own command (`run.changed`, `run.workflow`), the one the
    /// palette and CLI run too.
    fn quote_request(self, canvas: CanvasId, nodes: &[NodeId]) -> (&'static str, Json) {
        match self {
            Self::Changed => ("run.changed", json!({"canvas": canvas})),
            Self::Workflow => ("run.workflow", json!({"canvas": canvas})),
            Self::Generate | Self::Continue | Self::Refresh => ("run.quote", json!({"canvas": canvas, "mode": self.mode(), "nodes": nodes})),
        }
    }

    /// `run.start` parameters for this run, accepting `accept`.
    fn start_request(self, canvas: CanvasId, nodes: &[NodeId], accept: Json) -> Json {
        if self.whole() {
            json!({"canvas": canvas, "mode": self.mode(), "accept": accept})
        } else {
            json!({"canvas": canvas, "mode": self.mode(), "nodes": nodes, "accept": accept})
        }
    }

    /// `run.estimate` takes the parameters of `run.quote`.
    fn estimate_request(self, canvas: CanvasId, nodes: &[NodeId]) -> Json {
        if self.whole() { json!({"canvas": canvas, "mode": self.mode()}) } else { json!({"canvas": canvas, "mode": self.mode(), "nodes": nodes}) }
    }
}

/// What Command+Enter and Run workflow say when the canvas has nothing to run (#965).
pub(super) const NOTHING_TO_RUN: &str = "Nothing to run: every card's result is up to date.";
/// The same for a canvas with no generation, action or technique cards at all.
pub(super) const NO_WORKFLOW: &str = "Nothing to run: this canvas has no cards that generate or compute a result.";

pub(super) struct RunConfirm {
    session: Arc<()>,
    canvas: CanvasId,
    kind: RunKind,
    nodes: Vec<NodeId>,
    pub(super) revision: u64,
    quote: Quote,
    /// Unsaved edits on the card, which the quoted run does not include.
    drafts: bool,
    /// Explicit consent to the unknown part of an incomplete price.
    partial: bool,
    error: Option<String>,
    /// The `run.estimate` request asking its providers to price its by-usage jobs (#663), until
    /// they answer.
    estimating: Option<u64>,
    /// What the providers couldn't price, once they answered.
    estimate_note: Option<String>,
}

#[cfg(test)]
impl RunConfirm {
    /// The nodes this confirmation would run, in order.
    pub(super) fn nodes(&self) -> &[NodeId] {
        &self.nodes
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
    /// Steps priced by their provider before running (#663).
    quoted: usize,
    /// Some step's price is the most it can cost.
    up_to: bool,
    /// Cards asking for several variations with a pinned seed (#808).
    alike: usize,
    /// Nodes whose cached results are reused without a step or charge.
    reused: usize,
    /// The nodes of the listed steps, in run order.
    steps: Vec<NodeId>,
    /// What each card of the listed steps costs, in run order: a technique's steps are its card's.
    cards: Vec<CardCost>,
    /// How many steps the run has, listed or not.
    steps_total: usize,
    /// Nodes a whole-canvas run leaves for the next one, after a batch it feeds (#965).
    waiting: usize,
    /// Whether applying cached results is the only work in this quote.
    cached_only: bool,
    /// The planner found nothing in the way; a budget may still refuse the price.
    planned: bool,
    /// A budget cap refuses the price; the Budgets panel can change it.
    capped: bool,
    /// The project has no room for the media it makes; the Project storage panel can make some.
    no_room: bool,
}

/// How many cards a question about a run names.
const NAMED: usize = 6;

/// What one card of a run costs, as far as it is known.
#[derive(Clone, Debug, PartialEq)]
struct CardCost {
    node: NodeId,
    models: Vec<String>,
    totals: std::collections::BTreeMap<nodecraft_types::Currency, u64>,
    /// Some of it is only known while it runs.
    unknown: bool,
    up_to: bool,
}

impl CardCost {
    /// The cost of every card in `steps`; none of them when a step says nothing usable, since a
    /// list that leaves something out would look like the whole price. `estimated` are the cards
    /// priced for one job because how many they run isn't known yet.
    fn read(steps: &[Json], up_to: &[NodeId], estimated: &[NodeId]) -> Vec<Self> {
        let mut cards: Vec<Self> = Vec::new();
        for step in steps {
            let Some(node) = step.get("node").and_then(|node| serde_json::from_value(node.clone()).ok()) else { return Vec::new() };
            let at = cards.iter().position(|card| card.node == node).unwrap_or_else(|| {
                cards.push(Self { node, models: Vec::new(), totals: Default::default(), unknown: estimated.contains(&node), up_to: up_to.contains(&node) });
                cards.len().saturating_sub(1)
            });
            let Some(card) = cards.get_mut(at) else { return Vec::new() };
            for model in step.get("models").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).map(line) {
                if !card.models.contains(&model) {
                    card.models.push(model);
                }
            }
            let jobs = step.get("jobs").and_then(Json::as_u64);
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
        cards
    }

    fn price(&self) -> String {
        let totals: Vec<String> = self
            .totals
            .iter()
            .map(|(currency, micros)| nodecraft_exec::cost::format_money(nodecraft_types::Money { currency: *currency, micros: *micros }))
            .collect();
        price_words(&totals, !self.unknown, self.up_to)
    }
}

/// What amounts come to: all of the price when it is `complete`, and at most that when it is `up_to`.
pub(super) fn price_words(totals: &[String], complete: bool, up_to: bool) -> String {
    match (totals.is_empty(), complete) {
        (true, true) => "No charge".into(),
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
            amounts.insert(code.clone(), json!(total.get("micros")?.as_u64()?));
            totals.push(line(total.get("text").and_then(Json::as_str).unwrap_or(code)));
        }
        let strings = |key: &str| value.get(key).and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).map(line);
        let room = value.get("no_room").and_then(Json::as_str).map(line);
        let no_room = room.is_some();
        // First, so that a long list of others never drops it.
        let reasons = room.into_iter().chain(strings("blocked")).chain(strings("blocks")).take(MAX_LINES).collect();
        let steps = value.get("steps")?.as_array()?;
        let listed = value.get("steps_total").and_then(Json::as_u64).is_none_or(|total| u64::try_from(steps.len()).is_ok_and(|n| n == total));
        let mut unpriced_jobs = 0u64;
        for step in steps.iter().filter(|step| step.get("unpriced").is_some_and(Json::is_string)) {
            // A step whose job count is unknown counts as one job, as it does for its price.
            unpriced_jobs = unpriced_jobs.checked_add(step.get("jobs").and_then(Json::as_u64).unwrap_or(1))?;
        }
        let resumable = value.get("resumable").and_then(Json::as_array).is_some_and(|nodes| !nodes.is_empty());
        let quoted = value.get("quoted").and_then(Json::as_array).map_or(0, Vec::len);
        let nodes = |key: &str| -> Vec<NodeId> {
            value.get(key).and_then(Json::as_array).into_iter().flatten().filter_map(|node| serde_json::from_value(node.clone()).ok()).collect()
        };
        let cards = CardCost::read(steps, &nodes("up_to"), &nodes("estimated"));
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
            quoted,
            up_to,
            alike,
            reused,
            steps,
            cards,
            steps_total,
            waiting,
            cached_only,
            planned,
            capped,
            no_room,
        })
    }

    /// Nothing runs and nothing is reused, and nothing is in the way: every result is current.
    pub(super) fn nothing(&self) -> bool {
        self.planned && self.allowed && self.listed && self.steps.is_empty() && self.reused == 0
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
    /// Quote a run of one card and ask before starting it. Selection alone never starts a run.
    pub(super) fn request_generate(&mut self, id: NodeId) -> Result<(), Error> {
        self.request_run(id, RunKind::Generate)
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

    /// Quote a run of the whole canvas (#965), Run changed or Run workflow, and ask before
    /// starting it. Nothing starts from here; a canvas with nothing to run says so.
    pub(super) fn request_whole(&mut self, kind: RunKind) -> Result<(), Error> {
        self.request_runs(Vec::new(), kind)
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
        if kind.whole() {
            // What the run starts from, for its providers; the engine plans the run itself.
            self.refresh_stale_badges();
            let stale = self.stale_badges.as_ref().map(|badges| &badges.nodes).cloned().unwrap_or_default();
            nodes = super::runs::whole_roots(&self.session, self.canvas, kind == RunKind::Workflow, &stale);
        }
        if self.runs.is_some() {
            // A synchronous browser key command can finish later in this same UI frame.
            #[cfg(any(test, target_arch = "wasm32"))]
            if self.key_changes.as_ref().is_some_and(|changed| changed.take()) {
                self.forget_key_adapters();
            }
            if kind == RunKind::Refresh {
                self.refresh_stale_badges();
            }
            let settings = self.provider_settings();
            let stale = self.stale_badges.as_ref().map(|badges| &badges.nodes).cloned().unwrap_or_default();
            if let Some(runs) = &mut self.runs {
                match runs.route(&mut self.session, self.canvas, &nodes, kind, &stale, &settings)? {
                    super::runs::Route::Ready => {}
                    super::runs::Route::Waiting => {
                        self.notice = Some(super::runs::SETTING_UP.into());
                        return Ok(());
                    }
                    super::runs::Route::NotReady(unready) => {
                        self.providers_not_ready(&unready);
                        return Ok(());
                    }
                }
            }
        }
        let (command, request) = kind.quote_request(self.canvas, &nodes);
        let value = self.session.dispatch(command, &request)?;
        let quote = Quote::read(&value).ok_or_else(|| Error::new(ErrorKind::Internal, "the run's price could not be read; nothing was started"))?;
        if kind.whole() && quote.nothing() {
            self.notice = self.notices.warning(if nodes.is_empty() && kind == RunKind::Workflow { NO_WORKFLOW } else { NOTHING_TO_RUN });
            return Ok(());
        }
        let request = kind.estimate_request(self.canvas, &nodes);
        // Jobs priced only while they run may have a price their provider can give now (#663),
        // which may also be what a budget needs to allow them; a host that can't ask refuses the
        // command.
        let estimating = (quote.planned && quote.unpriced_jobs > 0)
            .then(|| self.session.dispatch("run.estimate", &request).ok())
            .flatten()
            .and_then(|answer| answer.get("request").and_then(Json::as_u64));
        let drafts = if kind.whole() {
            let canvas = self.session.document().canvases().get(&self.canvas);
            canvas.is_some_and(|canvas| {
                canvas.nodes().keys().any(|id| self.editors.get(id).is_some_and(EditorState::has_uncommitted) || self.sheet_draft_pending(*id))
            })
        } else {
            nodes.iter().any(|id| self.editors.get(id).is_some_and(EditorState::has_uncommitted) || self.sheet_draft_pending(*id))
        };
        self.run_confirm = Some(RunConfirm {
            session: self.session.view_identity(),
            canvas: self.canvas,
            kind,
            nodes,
            revision: self.session.revision(),
            quote,
            drafts,
            partial: false,
            error: None,
            estimating,
            estimate_note: None,
        });
        Ok(())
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
            confirm.estimate_note = Some(format!("The provider couldn't price {unquoted} job(s) before they run."));
        }
        // A canvas edited since is quoted again by hand, from the stale notice.
        if confirm.revision != self.session.revision() || confirm.error.is_some() {
            return;
        }
        let (command, request) = confirm.kind.quote_request(confirm.canvas, &confirm.nodes);
        match self.session.dispatch(command, &request).ok().as_ref().and_then(Quote::read) {
            Some(quote) => {
                confirm.quote = quote;
                // Consent was to the price shown before.
                confirm.partial = false;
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
        let tick = runs.tick(&mut self.session, self.canvas);
        if runs.is_busy() || runs.is_waiting() {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
        if (tick.ready.is_some() || tick.abandoned) && self.notice.as_deref() == Some(super::runs::SETTING_UP) {
            self.notice = None;
        }
        if let Some((kind, notice)) = tick.notice {
            self.notice = match tick.failed {
                Some((canvas, node)) => self.notices.with_target(kind, notice, "Show card", super::notices::Target::Card(canvas, node)),
                None => self.notices.notify(kind, notice),
            };
        }
        for estimated in tick.estimated {
            self.estimated(estimated);
        }
        // A new Soul ID can be picked once the list is fetched again; a fetch already running
        // refuses as busy and the person can refresh later.
        if tick.trained {
            let _ = self.session.dispatch("options.refresh", &serde_json::json!({}));
        }
        // Quoted last: if it can't be, that is the newest thing to say.
        if let Some((nodes, kind)) = tick.ready
            && let Err(error) = self.request_runs(nodes, kind)
        {
            self.notice = self.notices.error(error.message);
        }
    }

    /// The open price confirmation. Returns whether it owns this frame's input.
    pub(super) fn run_overlay(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(mut confirm) = self.run_confirm.take() else {
            return false;
        };
        let t = *self.theme.tokens();
        let stale =
            !Arc::ptr_eq(&confirm.session, &self.session.view_identity()) || confirm.canvas != self.canvas || confirm.revision != self.session.revision();
        let mut close = false;
        let mut start = false;
        let mut requote = false;
        let mut change_caps = false;
        let mut make_room = false;
        let costs = if stale { Vec::new() } else { self.cost_rows(&confirm.quote, &confirm.nodes) };
        // A run of the whole canvas names the cards it runs (#965); a card's own run is that card.
        let runs = (confirm.kind.whole() && !stale).then(|| self.steps_line(&confirm.quote)).flatten();
        // A card still running from an earlier run would be generated, and charged, twice: a
        // whole-canvas run waits until it finishes (#965). Only listed steps are checked; a quote
        // with more steps than are listed can't be started from here at all.
        let busy = match &self.runs {
            Some(host) if confirm.kind.whole() => {
                let mut cards: Vec<NodeId> = confirm.quote.steps.iter().copied().filter(|id| host.is_running(confirm.canvas, *id)).collect();
                cards.sort();
                cards.dedup();
                cards.len()
            }
            _ => 0,
        };
        let providers_ready = self.providers_ready();
        let (mut open_keys, mut open_comfy) = (false, false);
        let modal = crate::floating::ask(ui.ctx(), egui::Id::new("run_confirm"), confirm.kind.title(), &t, |ui| {
            // Nothing can generate until a provider is set up (#1119): say so, with the way there.
            if !providers_ready {
                remark(ui, &t, Tone::Warning, super::empty_canvas::NO_PROVIDER);
                ui.horizontal(|ui| {
                    open_keys = controls::button("Open API keys").show(ui, &t).clicked();
                    open_comfy = controls::button("Open ComfyUI").show(ui, &t).clicked();
                });
            }
            let quote = &confirm.quote;
            if stale {
                ui.label("The canvas changed after this price was quoted. Nothing was started.");
            } else if !quote.allowed {
                ui.label("This run can't start:");
                for reason in &quote.reasons {
                    ui.label(reason);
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
                        ui.label(format!("{} step(s) are priced by their provider's quote.", quote.quoted));
                    }
                });
                if quote.waiting > 0 {
                    ui.label(format!(
                        "{} card(s) after a batch wait for this run's results: press {} (Run changed) again once it finishes.",
                        quote.waiting,
                        crate::shortcut::format_shortcut(ui.ctx(), "Command+Enter")
                    ));
                }
                if busy > 0 {
                    remark(
                        ui,
                        &t,
                        Tone::Error,
                        format!(
                            "{busy} card(s) in this run are still running from an earlier run. Wait for them to finish, then quote again, so they aren't generated and charged twice."
                        ),
                    );
                }
                if quote.cached_only {
                    ui.label("Uses cached results where needed; results already active stay in place. No generation runs.");
                }
                if !quote.complete {
                    if quote.unpriced_jobs > 0 {
                        ui.label(format!("{} job(s) are priced only while they run.", quote.unpriced_jobs));
                    }
                    ui.label("Part of the price is unknown or estimated. The run stops at the amount shown above.");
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
                if quote.resumable {
                    ui.label("A batch is priced for every item. Items it finished before aren't charged again if its inputs come out the same.");
                }
                if !quote.listed {
                    ui.label("This run has more steps than can be reviewed here. Run it from the CLI or select fewer nodes.");
                }
                for reason in &quote.reasons {
                    ui.label(reason);
                }
            }
            if confirm.drafts {
                ui.label(if confirm.kind.whole() {
                    "Unsaved edits on cards are not part of this run."
                } else {
                    "Unsaved edits on this card are not part of this run."
                });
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
                } else if quote.allowed && !failed {
                    let title = confirm.kind.title();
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
                        (!quote.acceptable(confirm.partial)).then_some("Accept the unknown part of the price first")
                    };
                    start = controls::button(label).look(Look::Primary).enabled(why_not).show(ui, &t).clicked();
                }
                if quote.no_room && !quote.allowed && !stale {
                    let button = controls::button("Project storage…").show(ui, &t);
                    make_room = button.on_hover_text("See what the project holds and make room for this run").clicked();
                }
                if quote.capped && !quote.allowed && !stale {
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
        if open_keys || open_comfy {
            self.keys.open |= open_keys;
            if open_comfy {
                self.open_comfy_setup();
            }
            close = true;
        }
        close |= modal.should_close();
        if start && busy == 0 && !stale && confirm.error.is_none() {
            let quote = &confirm.quote;
            let mut accept = json!({"token": quote.token, "amounts": quote.amounts});
            if !quote.complete {
                accept["partial"] = json!(true);
            }
            if quote.unpriced_jobs > 0 {
                accept["unpriced_jobs"] = json!(quote.unpriced_jobs);
            }
            match self.session.dispatch("run.start", &confirm.kind.start_request(confirm.canvas, &confirm.nodes, accept)) {
                Ok(_) => {
                    self.notice = None;
                    close = true;
                }
                Err(error) => confirm.error = Some(error.message),
            }
        }
        if requote {
            if let Err(error) = self.request_runs(confirm.nodes, confirm.kind) {
                self.notice = self.notices.error(error.message);
            }
            return true;
        }
        if !close {
            self.run_confirm = Some(confirm);
        }
        true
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
        if quote.listed && (2..=NAMED).contains(&quote.cards.len()) {
            return quote.cards.iter().map(|card| CostRow { name: named(&card.node), model: card.models.join(", "), price: card.price() }).collect();
        }
        let (name, model) = match (quote.cards.as_slice(), asked) {
            ([card], _) if quote.listed => (named(&card.node), card.models.join(", ")),
            ([], [card]) => (named(card), String::new()),
            (_, _) if !quote.listed => (format!("{} steps", quote.steps_total), String::new()),
            (cards, _) => (format!("{} cards", cards.len().max(asked.len())), String::new()),
        };
        vec![CostRow { name, model, price: quote.price() }]
    }

    /// Which cards a quoted run of the whole canvas runs, in run order: the first few by title.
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

    /// The toolbar over the one selected generation card: its model and mode, aspect ratio,
    /// strengths, Improve prompt and the image viewer. Edits go through the card intents, so they
    /// share the card's dispatch path.
    pub(super) fn generation_toolbar(&mut self, ui: &mut egui::Ui, viewport: Rect, interactive: bool) -> Vec<(NodeId, Intent)> {
        let mut intents = Vec::new();
        let ids = self.selection.nodes();
        let (Some(&id), 1, true) = (ids.first(), ids.len(), self.selection.edges().is_empty()) else {
            return intents;
        };
        if self.drag.is_some() || self.marquee.is_some() || self.wiring.is_some() {
            return intents;
        }
        let (Some(rect), Some(node), Some(cached)) = (
            self.painted.get(&id).copied(),
            self.session.document().canvases().get(&self.canvas).and_then(|canvas| canvas.nodes().get(&id)),
            self.schemas.get(&id),
        ) else {
            return intents;
        };
        if !card::generate::has_composer(node, &cached.descriptor) {
            return intents;
        }
        let t = self.theme.tokens();
        let screen = self.view.rect_to_screen(viewport.min, rect);
        // Painted includes the cull margin; a card out of view, or behind what stands beside the canvas or
        // fills it, gets no floating toolbar.
        let frame = self.shell_frame();
        let free = frame.content;
        if !screen.intersects(free) || (frame.dock.is_some() && !frame.beside) {
            return intents;
        }
        let above = card::outer_insets(t, self.view.zoom, false).1 * self.view.zoom + t.toolbar_gap + t.toolbar_height;
        // Held below the bars (#1115), and between the rail and the dock or the window's edge. It is as
        // wide as it was last drawn: the first time it is only measured.
        let area = egui::Id::new(("generation_toolbar", id));
        let width = egui::AreaState::load(ui.ctx(), area).map_or(0.0, |state| state.rect().width());
        let left = screen.left().min(free.right() - width).max(free.left());
        let pos = Pos2::new(left, (screen.top() - above).max(free.top()));
        let shown = |name: &str| cached.visible.contains(name);
        let editable = |name: &str| cached.enabled.as_ref().is_none_or(|names| names.contains(name));
        let canvas = self.session.document().canvases().get(&self.canvas);
        let mode = canvas.and_then(|canvas| mode_of(&self.session, canvas, node));
        // A Generate audio card says its prompt as written, so it has nothing to improve (#672).
        let assist = canvas.filter(|_| node.kind != nodecraft_nodes::generation::AUDIO_KIND).map(|canvas| assistable(canvas, node));
        let retiring = match node.params.get(nodecraft_nodes::generation::MODEL) {
            Some(Value::Text(id)) => self.session.retiring(id),
            _ => None,
        };
        let mut expand = false;
        let mut improve = false;
        // The shown result's media, for Download (#581).
        let shown_result = node.history.iter().find(|generation| Some(generation.id) == node.active);
        let result = shown_result.map(|generation| crate::history::export_targets(node, generation)).transpose();
        let downloads = result.as_ref().ok().and_then(Option::as_deref).unwrap_or_default();
        let mut download_all = false;
        let mut save_intent = None;
        egui::Area::new(area).fixed_pos(pos).order(egui::Order::Middle).show(ui.ctx(), |ui| {
            crate::stock::live_ui(ui, interactive, |ui| {
                crate::theme::bar_frame(t).inner_margin(t.control_gap)
                    .show(ui, |ui| {
                        crate::stock::compact(ui, t);
                        ui.set_min_height(t.toolbar_height - 2.0 * t.control_gap);
                        ui.horizontal(|ui| {
                            let model = match node.params.get(nodecraft_nodes::generation::MODEL) {
                                Some(Value::Text(id)) => line(id),
                                _ => "Choose model".into(),
                            };
                            let mut short: String = model.chars().take(MAX_MODEL_CHARS).collect();
                            if model.chars().nth(MAX_MODEL_CHARS).is_some() {
                                short.push('…');
                            }
                            let editable_model = editable(nodecraft_nodes::generation::MODEL);
                            let tool = |words: &str| controls::button(words).look(Look::Quiet).size(Size::Card);
                            let (name, why_not) = (format!("Model {short}"), format!("Model: {model}. It can't be changed here right now."));
                            let r = tool(&short).name(&name).enabled((!editable_model).then_some(why_not.as_str())).show(ui, t);
                            if r.on_hover_text(format!("Model: {model}. Click to change it.")).clicked() {
                                intents.push((id, Intent::Model));
                            }
                            if let Some(retiring) = &retiring {
                                let (text, look) = if retiring.over { ("Model switched off", Look::Danger) } else { ("Model ending soon", Look::Secondary) };
                                let off = (!editable_model).then_some(retiring.notice.as_str());
                                let r = controls::button(text).look(look).icon(Icon::Warning).size(Size::Card).enabled(off).show(ui, t);
                                let r = r.on_hover_text(format!("{} Click to review the change.", retiring.notice));
                                if r.clicked() {
                                    // Without a named replacement the person chooses one.
                                    intents.push((id, retiring.replacement.clone().map_or(Intent::Model, Intent::ReplaceModel)));
                                }
                            }
                            match &mode {
                                Some(Mode::Chosen { label, references }) => {
                                    let hover = if *references {
                                        "The model's mode, chosen by what is wired in: connect reference images to edit from them"
                                    } else {
                                        "The model's mode, chosen by what is wired in"
                                    };
                                    ui.label(Type::Label.text(label, t.text_muted)).on_hover_text(hover);
                                }
                                Some(Mode::NoFit(why)) => {
                                    controls::mark(ui, t, Icon::Error, t.danger, Type::Label.line_height());
                                    ui.label(Type::Label.text("No mode fits", t.text)).on_hover_text(why);
                                }
                                None => {}
                            }
                            if let Some(spec) = cached
                                .roles
                                .aspect
                                .as_deref()
                                .filter(|name| shown(name))
                                .and_then(|name| cached.descriptor.params.params.iter().find(|spec| spec.name == name))
                                && let ParamControl::Choice { options } = &spec.control
                            {
                                let current = match node.params.get(&spec.name).or(spec.default.as_ref()) {
                                    Some(Value::Text(value)) => value.as_str(),
                                    _ => "",
                                };
                                let mut selected = current.to_owned();
                                ui.add_enabled_ui(editable(&spec.name), |ui| {
                                    let label = ui.label(Type::Label.text(&spec.label, t.text_muted));
                                    egui::ComboBox::from_id_salt(("toolbar_aspect", id))
                                        .selected_text(options.iter().find(|o| o.value == current).map_or("Choose…", |o| o.label.as_str()))
                                        .show_choice(ui, |ui| {
                                            for option in options {
                                                let row = controls::MenuRow { name: &option.label, chosen: Some(option.value == current), ..Default::default() };
                                                if row.show(ui, t).clicked() {
                                                    selected = option.value.clone();
                                                }
                                            }
                                        })
                                        .response
                                        .labelled_by(label.id);
                                });
                                if selected != current {
                                    intents.push((id, Intent::Parameter { name: spec.name.clone(), value: Some(Value::Text(selected)) }));
                                }
                            }
                            for name in [&cached.roles.strength, &cached.roles.style_strength].into_iter().flatten().filter(|name| shown(name)) {
                                if let Some(spec) = cached.descriptor.params.params.iter().find(|spec| spec.name == *name)
                                    && let Some(value) = strength(ui, id, node, spec, editable(name), t)
                                {
                                    intents.push((id, Intent::Parameter { name: spec.name.clone(), value: Some(value) }));
                                }
                            }
                            if let Some(assist) = &assist {
                                let r = tool("Improve prompt").icon(Icon::Wand).enabled(assist.err()).show(ui, t);
                                let hint = "Add a text card that rewrites this prompt and feeds the rewrite in. Run it to see the rewrite; edit the prompt there from then on";
                                improve = r.on_hover_text(hint).clicked();
                            }
                            if nodecraft_engine::split::preview_image_of(node).is_some() {
                                expand = tool("Expand").icon(Icon::Expand).show(ui, t).on_hover_text("Show this image larger").clicked();
                            }
                            match downloads {
                                [] => {
                                    if let Err(error) = &result {
                                        tool("Download").icon(Icon::Download).enabled(Some(error.message.as_str())).show(ui, t);
                                    }
                                }
                                [(_, port, item, name)] => {
                                    if tool("Download").icon(Icon::Download).show(ui, t).on_hover_text("Save this result to a file").clicked() {
                                        save_intent = shown_result.map(|generation| crate::result_save::Target {
                                            generation: generation.id, port: port.clone(), item: *item, label: name.clone(), name: name.clone(), image: false,
                                        }.file());
                                    }
                                }
                                many => {
                                    let button = tool("Download").icon(Icon::Download).show(ui, t);
                                    crate::stock::menu_popup(egui::Popup::menu(&button)).show(|ui| {
                                        let targets = crate::result_save::active(node);
                                        save_intent = crate::result_save::menu(ui, &targets, self.recipes.include, t);
                                        ui.separator();
                                        if ui.menu_row(Icon::Open, &format!("All {} to a folder…", many.len()), None).clicked() {
                                            download_all = true;
                                            ui.close();
                                        }
                                    });
                                }
                            }
                        });
                    });
            });
        });
        if expand && interactive {
            self.viewer = Some(id);
        }
        if let Some(intent) = save_intent.filter(|_| interactive) {
            intents.push((id, Intent::History(intent)));
        }
        if let (true, Some(generation), true) = (download_all, node.active, interactive) {
            let targets = downloads.iter().map(|(_, port, item, name)| (port.clone(), *item, name.clone())).collect();
            self.start_export_all(self.canvas, id, generation, targets);
        }
        if improve && interactive {
            self.improve_prompt(id);
        }
        if interactive { intents } else { Vec::new() }
    }

    /// Puts a text card that rewrites `id`'s prompt in front of it (#582), selects it, and reports
    /// a refusal as a notice. Nothing runs until the person runs the new card.
    fn improve_prompt(&mut self, id: NodeId) {
        let document = self.session.document();
        let seed = ("prompt-assist", id, self.session.revision());
        let (Some(node), Some(edge)) = (ids::node_id(document, seed), ids::edge_id(document, seed)) else {
            self.notice = self.notices.error("Couldn't allocate a node id; try again.");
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

    /// The image viewer the toolbar's Expand opens. It closes when its node or image goes.
    pub(super) fn image_viewer(&mut self, ctx: &egui::Context) {
        let Some(id) = self.viewer else {
            return;
        };
        let t = *self.theme.tokens();
        let Some(asset) = self
            .session
            .document()
            .canvases()
            .get(&self.canvas)
            .and_then(|canvas| canvas.nodes().get(&id))
            .and_then(nodecraft_engine::split::preview_image_of)
            .cloned()
        else {
            self.viewer = None;
            return;
        };
        let edge = t.viewer_width * ctx.pixels_per_point();
        let hash = asset.hash;
        let assets = self.session.assets();
        let preview = self.previews.request_asset(ctx, hash, edge, || assets.preview_read(&asset));
        let mut open = true;
        // A tall image is shown smaller rather than past the bottom of the window (#959).
        let room = crate::floating::body_room(ctx, egui::Id::new("image_viewer"), &t);
        crate::floating::panel(ctx, "Image", egui::Id::new("image_viewer"), crate::floating::Home::CenterTop, &t)
            .open(&mut open)
            .default_width(t.viewer_width)
            .vscroll(false)
            .show(ctx, |ui| {
                let width = ui.available_width();
                let height = match (&preview, asset.meta.width, asset.meta.height) {
                    (_, Some(w), Some(h)) if w > 0 && h > 0 => width * h as f32 / w as f32,
                    (crate::preview::Preview::Ready { size, .. }, ..) if size[0] > 0 => width * size[1] as f32 / size[0] as f32,
                    _ => width,
                };
                let height = if height.is_finite() { height.clamp(1.0, width.max(1.0) * 4.0) } else { width };
                // No taller than the room left; `show_image` fits the picture in, keeping its shape.
                let height = if room >= 1.0 { height.min(room) } else { height };
                let (area, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
                card::show_image(ui, area, &preview, None, &t);
            });
        if !open {
            self.viewer = None;
        }
    }
}

/// A multi-mode model's mode, as the toolbar names it.
enum Mode {
    /// The mode the wired inputs choose, humanised; `references` when some mode reads media.
    Chosen { label: String, references: bool },
    /// No mode takes what is wired, and why.
    NoFit(String),
}

/// Whether Improve prompt can act on `node`, or why not, cheaply enough for every frame; the
/// command checks the rest (the model takes a prompt, a text model is installed) when clicked.
fn assistable(canvas: &Canvas, node: &Node) -> Result<(), &'static str> {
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
fn mode_of(session: &Session, canvas: &Canvas, node: &Node) -> Option<Mode> {
    let contract = session.kinds().get(&node.kind).and_then(|kind| kind.instance_contract(node)).ok()?;
    if contract.modes.len() < 2 {
        return None;
    }
    let counts = match admission::wire_counts(canvas, session.kinds(), &contract, node) {
        Ok(counts) => counts,
        Err(error) => return Some(Mode::NoFit(error.message)),
    };
    let media = |port: &str| node.inputs.iter().any(|input| input.name == port && input.port_type.modality != nodecraft_types::Modality::Text);
    let references = contract.modes.iter().any(|mode| mode.inputs.iter().any(|input| media(&input.port)));
    match contract.resolve_mode(&counts, false) {
        Ok(Some(mode)) => {
            let words = mode.as_str().replace(['-', '_'], " ");
            let mut chars = words.chars();
            let label = chars.next().map_or_else(String::new, |first| first.to_uppercase().chain(chars).collect());
            Some(Mode::Chosen { label, references })
        }
        Ok(None) => None,
        Err(error) => Some(Mode::NoFit(error.message)),
    }
}

/// Why no mode of a multi-mode model would take what is wired into `node`, with one more source
/// on `extra` when given (#163): a quote refuses the node then. Unlike the toolbar's [`mode_of`],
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

/// A strength slider in the toolbar. A drag is one edit, made when it ends: the value being
/// dragged lives in egui memory until then, with the value it started from, and is dropped if
/// that value changes meanwhile (an undo, an agent) or Escape is pressed. Only a drag or a key
/// on the focused slider sets a value: the slider snapping a stored value to its step never does.
/// Returns the value to set.
fn strength(ui: &mut egui::Ui, id: NodeId, node: &Node, spec: &nodecraft_types::ParamSpec, editable: bool, t: &Tokens) -> Option<Value> {
    let ParamControl::Slider { min: Some(min), max: Some(max), step } = &spec.control else { return None };
    let (low, high) = (min.get(), max.get());
    if !(low.is_finite() && high.is_finite() && low < high) {
        return None;
    }
    let stored = match node.params.get(&spec.name).or(spec.default.as_ref()) {
        Some(Value::Number(n)) => n.get(),
        _ => low,
    };
    let memory = egui::Id::new(("toolbar_strength", id, spec.name.as_str()));
    // (the stored value the drag started from, the dragged value)
    let draft: Option<(f64, f64)> = ui.data(|data| data.get_temp(memory)).filter(|(from, _): &(f64, f64)| *from == stored);
    let mut value = draft.map_or(stored, |(_, value)| value);
    let mut out = None;
    ui.add_enabled_ui(editable, |ui| {
        let label = ui.label(egui::RichText::new(&spec.label).color(t.text_muted));
        let step = step.get();
        let mut slider = egui::Slider::new(&mut value, low..=high).show_value(true).update_while_editing(false);
        if step.is_finite() && step > 0.0 {
            slider = slider.step_by(step);
        }
        let r = ui.add(slider).labelled_by(label.id);
        let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
        if r.dragged() && !cancelled {
            ui.data_mut(|data| data.insert_temp(memory, (stored, value)));
            return;
        }
        ui.data_mut(|data| data.remove::<(f64, f64)>(memory));
        let by_user = (r.drag_stopped() && draft.is_some()) || (r.changed() && (r.has_focus() || r.lost_focus()));
        // Snapping to the step moves a value by a rounding error, not a step.
        let moved = (value - stored).abs() > (high - low) * 1e-9;
        if by_user && !cancelled && moved {
            out = nodecraft_types::Number::new(value).ok().map(Value::Number);
        }
    });
    out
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
        let expected = [(1, "a, c", "Up to 1.04 USD"), (2, "b", "0.01 USD so far"), (3, "d", "Unknown price"), (4, "e", "No charge")];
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
            (4, "No charge"),
            (5, "0.04 USD"),
            (6, "No charge"),
            (7, "Unknown price"),
        ];
        assert_eq!(read, expected.map(|(n, price)| (node(n), price.to_owned())));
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

//! Start without asking (#1261): a run the person starts by their own press in this window begins at
//! once when its price is fully known and small enough. The run is quoted and accepted exactly as from
//! the question, by its token and its amounts, so a price that changes is refused the same way.
//!
//! [`NodeCraftApp::press_run`] is the only way in: what asks for a run by itself, an agent, a script or
//! an app form calls `request_runs`, which always asks. Whatever the question would warn about still
//! asks, and so does anything here that isn't sure. See the decision of 2026-12-24.
use super::super::notices::Target;
use super::*;
use nodecraft_engine::run_cmds::is_far_from_caps;
use nodecraft_engine::settings::RunSettings;
use nodecraft_types::{Currency, Money};

/// The same run asked for again this soon is a held key or a double click, not another run.
const SAME_PRESS_MS: u64 = 1_000;
/// How long a press waits for its provider to be set up; after that the person looks elsewhere.
const PRESS_LASTS_MS: u64 = 30_000;
/// Runs that started without a question cost at most this many times the amount of one, together…
const TIMES: u64 = 10;
/// …in this long.
const WINDOW_MS: u64 = 60 * 60 * 1_000;

/// The run a person pressed for, until it started or a question is asked.
struct Press {
    session: Arc<()>,
    canvas: CanvasId,
    kind: RunKind,
    nodes: Vec<NodeId>,
    revision: u64,
    at_ms: u64,
}

/// A run that was started without a question.
struct Started {
    canvas: CanvasId,
    kind: RunKind,
    nodes: Vec<NodeId>,
    /// When it was last pressed for.
    pressed_ms: u64,
}

/// Why a run asks although small ones start by themselves. The question says so where its own words
/// don't.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asks {
    /// The question says it: a warning, a choice, or something that stands in the way.
    Plain,
    /// The last run of this card may have been charged, and there is no result of it.
    Unfinished(NodeId),
    /// This card is still running.
    Running(NodeId),
    /// A result of this card waits for a decision.
    Waits(NodeId),
    Outdated,
    /// The project isn't this person's.
    Guest,
    /// The canvas is being published as a Technique.
    Publishing,
    /// Between the press and the price.
    Changed,
    Over(Money),
    /// What the runs of the last hour that didn't ask come to.
    Often(Money),
    NearCap,
    Currency,
}

impl Asks {
    /// `card`: what a sentence calls a card.
    fn words(self, card: impl Fn(NodeId) -> String) -> Option<String> {
        use nodecraft_exec::cost::format_money;
        Some(match self {
            Self::Plain => return None,
            Self::Unfinished(id) => format!("You are asked because the last run of {} failed or was stopped.", card(id)),
            Self::Running(id) => format!("You are asked because {} is still running.", card(id)),
            Self::Waits(id) => format!("You are asked because a result of {} waits in the queue panel.", card(id)),
            Self::Outdated => "You are asked because this would use an outdated result.".into(),
            Self::Guest => "You are asked because someone else shares this project with you.".into(),
            Self::Publishing => "You are asked because this canvas is being published as a Technique.".into(),
            Self::Changed => "You are asked because something changed since you pressed, or it took too long.".into(),
            Self::Over(most) if most.micros == 0 => "You are asked because only free runs start without asking.".into(),
            Self::Over(most) => format!("You are asked because only runs up to {} start without asking.", format_money(most)),
            Self::Often(spent) => format!("You are asked because runs started without asking in the last hour already come to {}.", format_money(spent)),
            Self::NearCap => "You are asked because this comes close to one of your spending caps.".into(),
            Self::Currency => "You are asked because only prices in US dollars are compared with your amount.".into(),
        })
    }
}

/// What this window started without a question, and may.
#[derive(Default)]
pub(in crate::app) struct StartAtOnce {
    /// The settings in use.
    pub(in crate::app) settings: RunSettings,
    pressed: Option<Press>,
    last: Option<Started>,
    /// When runs that cost something started, and the most each costs, for [`WINDOW_MS`].
    paid: Vec<(u64, u64)>,
    /// Why the open question is asked.
    pub(in crate::app) asks: Option<String>,
}

impl StartAtOnce {
    /// Another project was opened in this window: what was spent still counts.
    pub(in crate::app) fn carry(&mut self, before: &mut Self) {
        self.settings = before.settings.clone();
        self.paid = std::mem::take(&mut before.paid);
    }

    /// Something the run depends on changed since the press: it asks.
    pub(in crate::app) fn forget_press(&mut self) {
        self.pressed = None;
    }

    /// What was started without a question in the last hour comes to.
    fn spent(&mut self, now_ms: u64) -> u64 {
        self.paid.retain(|(at, _)| now_ms.saturating_sub(*at) < WINDOW_MS);
        self.paid.iter().fold(0, |sum, (_, micros)| sum.saturating_add(*micros))
    }

    /// Whether a run that costs up to `price` may start for `most`, by the price alone.
    fn allows(&mut self, price: Money, most: Money, now_ms: u64) -> Result<(), Asks> {
        if price.micros == 0 {
            return Ok(());
        }
        if price.currency != most.currency {
            return Err(Asks::Currency);
        }
        if price.micros > most.micros {
            return Err(Asks::Over(most));
        }
        let spent = self.spent(now_ms);
        if spent.saturating_add(price.micros) > most.micros.saturating_mul(TIMES) {
            return Err(Asks::Often(Money::new(price.currency, spent)));
        }
        Ok(())
    }

    /// Whether this press only goes on with the one that started a run: a key held down, or the second
    /// click of a double click.
    fn goes_on(&mut self, canvas: CanvasId, kind: RunKind, nodes: &[NodeId], now_ms: u64) -> bool {
        let same = self.last.as_mut().filter(|last| last.canvas == canvas && last.kind == kind && (kind.whole() || last.nodes == nodes));
        let Some(last) = same.filter(|last| now_ms.saturating_sub(last.pressed_ms) < SAME_PRESS_MS) else { return false };
        last.pressed_ms = now_ms;
        true
    }
}

impl NodeCraftApp {
    /// Runs `nodes` because the person pressed for it here: at once if the settings and the price allow
    /// it, else after a question, as [`Self::request_runs`].
    pub(in crate::app) fn press_run(&mut self, nodes: Vec<NodeId>, kind: RunKind) -> Result<(), Error> {
        if self.run_confirm.is_some() {
            return Ok(());
        }
        self.start_at_once.pressed = None;
        self.renew_run_settings();
        if self.start_at_once.settings.at_most().is_some()
            && let Some(now_ms) = self.runs.as_ref().map(super::super::runs::Runs::now_ms)
        {
            if self.start_at_once.goes_on(self.canvas, kind, &nodes, now_ms) {
                return Ok(());
            }
            self.start_at_once.pressed = Some(Press {
                session: self.session.view_identity(),
                canvas: self.canvas,
                kind,
                nodes: nodes.clone(),
                revision: self.session.revision(),
                at_ms: now_ms,
            });
        }
        let asked = self.request_runs(nodes, kind);
        self.start_pressed();
        asked
    }

    /// Before a run may start without a question: whether another window took that back since this one
    /// was last in front. One that is off here stays off until this window follows the others.
    pub(super) fn renew_run_settings(&mut self) {
        if !self.start_at_once.settings.start_without_asking {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Some(store) = &mut self.store {
                store.refresh();
            }
            self.use_merged();
        }
        #[cfg(target_arch = "wasm32")]
        self.renew_browser_run_settings();
    }

    /// The run that was pressed for is quoted, or waits for its provider: starts it if it may, and
    /// leaves the question open if not. Returns whether it started.
    pub(super) fn start_pressed(&mut self) -> bool {
        let Some(press) = self.start_at_once.pressed.take() else { return false };
        let Some(mut confirm) = self.run_confirm.take() else {
            if self.runs.as_ref().is_some_and(super::super::runs::Runs::is_waiting) {
                self.start_at_once.pressed = Some(press);
            }
            return false;
        };
        let price = match self.may_start(&press, &confirm) {
            Ok(price) => price,
            Err(asks) => {
                self.start_at_once.asks = asks.words(|card| self.cards_words(&BTreeSet::from([card])));
                self.run_confirm = Some(confirm);
                return false;
            }
        };
        if let Err(error) = self.start_quoted(&confirm) {
            // The question says it, and that the run may have started all the same.
            confirm.error = Some(error.message);
            self.run_confirm = Some(confirm);
            return false;
        }
        let now_ms = self.runs.as_ref().map_or(press.at_ms, super::super::runs::Runs::now_ms);
        if price.micros > 0 {
            self.start_at_once.paid.push((now_ms, price.micros));
        }
        self.start_at_once.last = Some(Started { canvas: press.canvas, kind: press.kind, nodes: press.nodes, pressed_ms: now_ms });
        let cards = run_cards(&confirm);
        let what = self.cards_words(&cards);
        let text =
            if price.micros == 0 { format!("Started {what}. Nothing is charged.") } else { format!("Started {what} for {}.", confirm.quote.price_after_for()) };
        self.notice = self.notices.with_target(NoticeKind::Info, text, "Stop", Target::Stop(confirm.canvas, cards.into_iter().collect()));
        true
    }

    /// The most the run costs if it may start without a question.
    fn may_start(&mut self, press: &Press, confirm: &RunConfirm) -> Result<Money, Asks> {
        let Some(most) = self.start_at_once.settings.at_most() else { return Err(Asks::Plain) };
        let Some(now_ms) = self.runs.as_ref().map(super::super::runs::Runs::now_ms) else { return Err(Asks::Plain) };
        if confirm.lacks.is_some() {
            return Err(Asks::Plain);
        }
        // Another run was asked for while this one waited for its provider: nothing changed about that one.
        if press.kind != confirm.kind || !press.kind.whole() && press.nodes != confirm.nodes {
            return Err(Asks::Plain);
        }
        let same = Arc::ptr_eq(&press.session, &confirm.session)
            && press.canvas == confirm.canvas
            && press.revision == confirm.revision
            && now_ms.saturating_sub(press.at_ms) < PRESS_LASTS_MS;
        if !same {
            return Err(Asks::Changed);
        }
        if !confirm.is_plain() {
            return Err(Asks::Plain);
        }
        if let Some(asks) = self.warns_of(confirm) {
            return Err(asks);
        }
        let price = confirm.quote.known_price()?;
        self.start_at_once.allows(price, most, now_ms)?;
        if !is_far_from_caps(&self.session, price) {
            return Err(Asks::NearCap);
        }
        Ok(price)
    }

    /// Whether runs on `canvas` ask whatever they cost: in a shared project that someone else opened to
    /// this person, whose cards aren't their own, and on one with a Technique being filled in to publish.
    pub(in crate::app) fn always_asks_on(&self, canvas: CanvasId) -> bool {
        self.shared_from_here() == Some(false) || self.publishes_from(canvas)
    }

    /// What about the cards or the window is worth a question.
    fn warns_of(&mut self, confirm: &RunConfirm) -> Option<Asks> {
        if self.always_asks_on(confirm.canvas) {
            return Some(if self.publishes_from(confirm.canvas) { Asks::Publishing } else { Asks::Guest });
        }
        let cards = run_cards(confirm);
        let Some(runs) = &self.runs else { return Some(Asks::Plain) };
        if let Some(card) = cards.iter().find(|card| runs.card(confirm.canvas, **card).live || runs.is_running(confirm.canvas, **card)) {
            // The question of a whole canvas counts them itself.
            return Some(if confirm.kind.whole() { Asks::Plain } else { Asks::Running(*card) });
        }
        let waits = |card: NodeId| {
            let jobs = runs.card(confirm.canvas, card);
            jobs.held || jobs.kept || runs.held().iter().any(|held| held.canvas == confirm.canvas && held.node == card)
        };
        if let Some(card) = cards.iter().find(|card| waits(**card)) {
            return Some(Asks::Waits(*card));
        }
        // What was asked for in an earlier session is known from the account of charges alone.
        let open = |card: NodeId| confirm.quote.asked_again.contains(&card) || unfinished(runs, confirm, card);
        if let Some(card) = cards.iter().find(|card| open(**card)) {
            return Some(Asks::Unfinished(*card));
        }
        // It would take an outdated result that the run leaves as it is.
        self.refresh_stale_badges();
        let (Some(canvas), Some(stale)) = (self.session.document().canvases().get(&confirm.canvas), &self.stale_badges) else { return Some(Asks::Plain) };
        // Read as the run reads it: past routers and bypassed cards, out of a batch and by a mention.
        match nodecraft_exec::planner::outdated_inputs(canvas, self.session.kinds(), &cards, &stale.nodes) {
            Ok(outdated) => (!outdated.is_empty()).then_some(Asks::Outdated),
            Err(_) => Some(Asks::Plain),
        }
    }

    /// What a sentence calls `cards`.
    fn cards_words(&self, cards: &BTreeSet<NodeId>) -> String {
        let canvas = self.session.document().canvases().get(&self.canvas);
        match (cards.len(), cards.first().and_then(|card| canvas?.nodes().get(card))) {
            (1, Some(node)) => format!("“{}”", line(&card::title(node, self.session.kinds().get(&node.kind).ok().map(|kind| kind.descriptor())))),
            (count, _) => format!("{count} cards"),
        }
    }

    /// Stop on the notice about a run that started without a question.
    pub(in crate::app) fn stop_started(&mut self, canvas: CanvasId, cards: Vec<NodeId>) {
        let cards = cards.into_iter().collect();
        let stopped = self.runs.as_mut().is_some_and(|runs| runs.stop_cards(canvas, &cards));
        self.notice = if stopped {
            self.notices.notify(NoticeKind::Info, "Stopped. A job its provider already took may still be charged.")
        } else {
            self.notices.notify(NoticeKind::Info, "It had already finished, so there was nothing to stop.")
        };
    }
}

/// Whether the last run of `card` gave no result, or not every one, and was charged or may have been: what
/// [`nodecraft_engine::run_jobs::JobView::billed`] says of its jobs. A charge that turned out never to have
/// been billed is no reason to ask, nor is work that was free or never sent. Where none of its jobs is left
/// to tell, it asks if the card costs something now.
fn unfinished(runs: &super::super::runs::Runs, confirm: &RunConfirm, card: NodeId) -> bool {
    let canvas = confirm.canvas;
    let ended = || runs.failure(canvas, card).is_some() || runs.stopped(canvas, card).is_some();
    let sent = || !runs.failed_unsent(canvas, card) && runs.stopped(canvas, card) != Some(true);
    let costs = || sent() && confirm.quote.cards.iter().any(|cost| cost.node == card && cost.totals.values().any(|micros| *micros > 0));
    runs.may_be_charged(canvas, card) || ended() && runs.last_run_billed(canvas, card).unwrap_or_else(costs)
}

/// The cards a quoted run runs.
fn run_cards(confirm: &RunConfirm) -> BTreeSet<NodeId> {
    let asked = if confirm.kind.whole() { &[][..] } else { &confirm.nodes };
    confirm.quote.steps.iter().chain(asked).copied().collect()
}

impl RunConfirm {
    /// Whether the question has nothing to say but the cards and their price.
    fn is_plain(&self) -> bool {
        // Run from here is none of these: it takes in cards nobody chose and uses what is outdated before them.
        let new = matches!(self.kind, RunKind::Generate | RunKind::Refresh | RunKind::Changed | RunKind::Workflow);
        let alone = self.between.is_empty() && self.later.is_empty();
        let nothing_said = alone && self.left.is_empty() && self.makes.is_empty() && !self.drafts && self.error.is_none() && self.estimate_note.is_none();
        new && nothing_said && self.estimating.is_none() && !self.stop_at.is_given() && self.stop_at.problem().is_none() && self.quote.is_plain()
    }
}

impl Quote {
    /// Whether it lists a run that nothing stands in the way of, at a price that nothing can change.
    fn is_plain(&self) -> bool {
        let open = self.loose || self.unpriced_jobs > 0 || self.resumable || self.quoted > 0 || self.cards.iter().any(|card| card.unknown);
        let warns = self.pay_again > 0 || self.alike > 0 || self.waiting > 0 || !self.reasons.is_empty() || self.no_room || self.capped;
        self.planned && self.allowed && self.listed && self.complete && !open && !warns && !self.nothing()
    }

    /// Its whole price, the most it can be.
    fn known_price(&self) -> Result<Money, Asks> {
        let mut price = Money::new(Currency::USD, 0);
        for (code, micros) in &self.amounts {
            match micros.as_u64() {
                Some(0) => {}
                Some(micros) if code == "USD" => price.micros = micros,
                Some(_) => return Err(Asks::Currency),
                None => return Err(Asks::Plain),
            }
        }
        Ok(price)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usd(cents: u64) -> Money {
        Money::new(Currency::USD, cents * 10_000)
    }

    #[test]
    fn a_price_is_held_against_the_amount_and_the_last_hour() {
        let mut once = StartAtOnce::default();
        assert_eq!(once.allows(usd(0), usd(0), 0), Ok(()), "a free run");
        assert_eq!(once.allows(usd(1), usd(0), 0), Err(Asks::Over(usd(0))));
        assert_eq!(once.allows(usd(10), usd(10), 0), Ok(()));
        assert_eq!(once.allows(usd(11), usd(10), 0), Err(Asks::Over(usd(10))));
        assert_eq!(once.allows(Money::new(Currency::EUR, 1), usd(10), 0), Err(Asks::Currency));
        for n in 0..9 {
            once.paid.push((n, usd(10).micros));
        }
        assert_eq!(once.allows(usd(10), usd(10), 9), Ok(()), "the tenth");
        once.paid.push((9, usd(10).micros));
        assert_eq!(once.allows(usd(1), usd(10), 10), Err(Asks::Often(usd(100))));
        assert_eq!(once.allows(usd(0), usd(10), 10), Ok(()), "a free run adds nothing");
        assert_eq!(once.allows(usd(1), usd(10), WINDOW_MS), Ok(()), "the first is an hour old");
        assert_eq!(once.paid.len(), 9);
    }

    #[test]
    fn a_held_key_goes_on_with_its_run_until_it_is_let_go() {
        let (canvas, card) = (CanvasId::from_bytes([1; 16]), NodeId::from_bytes([2; 16]));
        let mut once = StartAtOnce::default();
        assert!(!once.goes_on(canvas, RunKind::Generate, &[card], 0));
        once.last = Some(Started { canvas, kind: RunKind::Generate, nodes: vec![card], pressed_ms: 0 });
        for ms in (500..10_000).step_by(500) {
            assert!(once.goes_on(canvas, RunKind::Generate, &[card], ms), "{ms}");
        }
        assert!(!once.goes_on(canvas, RunKind::Changed, &[], 9_600) && !once.goes_on(canvas, RunKind::Generate, &[], 9_600), "another run");
        assert!(!once.goes_on(canvas, RunKind::Generate, &[card], 10_500), "pressed again a second later");
    }

    #[test]
    fn only_a_plain_quote_at_a_whole_price_goes_without_a_question() {
        let node = NodeId::from_bytes([1; 16]);
        let good = json!({"token": "t", "complete": true, "allowed": true, "blocks": [], "blocked": null, "steps_total": 1,
            "totals": {"USD": {"currency": "USD", "micros": 80_000, "text": "0.08 USD"}},
            "steps": [{"node": node, "jobs": 1, "models": ["m"], "price": {"currency": "USD", "micros": 80_000, "text": "x"}, "unpriced": null}],
            "provisional": [], "estimated": [], "resumable": [], "quoted": [], "up_to": [node], "usual": [], "reused": [], "waiting": [], "waiting_total": 0, "alike": []});
        let read = |change: &dyn Fn(&mut Json)| {
            let mut value = good.clone();
            change(&mut value);
            Quote::read(&value).unwrap()
        };
        let quote = read(&|_| {});
        assert!(quote.is_plain(), "a price that is a most is known");
        assert_eq!(quote.known_price(), Ok(usd(8)));
        for field in ["provisional", "estimated", "resumable", "quoted", "alike", "waiting", "usual"] {
            let quote = read(&|value| {
                value[field] = json!([node]);
                if field == "waiting" {
                    value["waiting_total"] = json!(1);
                }
            });
            assert!(!quote.is_plain(), "{field}");
        }
        for (field, value) in [
            ("complete", json!(false)),
            ("allowed", json!(false)),
            ("steps_total", json!(2)),
            ("blocks", json!(["over"])),
            ("blocked", json!(["no input"])),
            ("no_room", json!("full")),
        ] {
            assert!(!read(&|quote| quote[field] = value.clone()).is_plain(), "{field}");
        }
        assert!(!read(&|value| value["steps"][0]["unpriced"] = json!("by usage")).is_plain());
        assert!(!read(&|value| value["steps"][0]["jobs"] = json!(null)).is_plain(), "how many jobs isn't known");
        assert_eq!(read(&|value| value["totals"]["EUR"] = json!({"micros": 1})).known_price(), Err(Asks::Currency));
        assert_eq!(read(&|value| value["totals"] = json!({})).known_price(), Ok(usd(0)));
    }
}

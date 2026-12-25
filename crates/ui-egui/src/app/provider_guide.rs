//! From a run whose provider isn't set up to that run again (#1261).
//!
//! The run is remembered while the person makes a key or starts a server. Once that is done the run
//! is asked for anew, so its price is a new one: it never starts because a key was saved, and nothing
//! is sent to a provider to find out what the key opens. All of it is view state of this window.
use super::generate::{Quote, RunKind};
use super::notices::Target;
use super::*;
use crate::controls;
use crate::feedback::{Tone, remark};
use nodecraft_engine::provider_names::provider_name;
use nodecraft_engine::provider_setup::{Readiness, key_account, slot_adapter};

/// A run that waits until its providers are set up.
struct Waiting {
    session: Arc<()>,
    canvas: CanvasId,
    nodes: Vec<NodeId>,
    /// Those it leaves for the run after it, behind a batch that it feeds.
    later: Vec<NodeId>,
    kind: RunKind,
    /// The accounts whose keys it needs.
    keys: BTreeSet<String>,
    /// It needs a ComfyUI server.
    comfy: bool,
    /// Which provider it needs isn't known: any key or server may be it.
    any: bool,
}

#[derive(Default)]
pub(super) struct Guide {
    waiting: Option<Waiting>,
    /// The run is being asked for again: whatever else it still needs is shown at once.
    again: bool,
}

/// What a run lacks, and where that is set up. With nothing in it, no provider is set up at all and
/// which one the run is about isn't known.
#[derive(Default)]
pub(super) struct Missing {
    /// The accounts whose keys are missing, each with the name of its provider.
    keys: Vec<(String, String)>,
    /// A ComfyUI server.
    comfy: bool,
    /// Why the other providers can't run.
    also: Vec<String>,
}

/// Where a button of the question leads.
#[derive(Clone)]
pub(super) enum Way {
    /// API keys, for this account where it is known.
    Keys(Option<String>),
    Comfy,
}

impl Missing {
    /// What `unready` providers lack.
    pub(super) fn of(unready: &[(String, Readiness)]) -> Self {
        let mut missing = Self::default();
        for (slot, ready) in unready {
            let adapter = slot_adapter(slot);
            match ready {
                Readiness::NeedsKey { account } => missing.key(account, adapter),
                Readiness::NotSetUp(_) if adapter == "comfyui" => missing.comfy = true,
                _ => missing.also.extend(ready.message(adapter).filter(|text| !missing.also.contains(text))),
            }
        }
        missing
    }

    /// Two adapters of one service that lack the same key lack it once.
    fn key(&mut self, account: &str, adapter: &str) {
        if !self.keys.iter().any(|(there, _)| there == account) {
            self.keys.push((account.to_owned(), provider_name(adapter).to_owned()));
        }
    }

    /// It says why the run can't start, better than the planner, which knows of no key.
    pub(super) fn explains(&self) -> bool {
        !self.keys.is_empty() || self.comfy
    }

    /// Where the first thing that is missing is set up.
    pub(super) fn way(&self) -> Option<Way> {
        match self.keys.first() {
            Some((account, _)) => Some(Way::Keys(Some(account.clone()))),
            None => self.comfy.then_some(Way::Comfy),
        }
    }

    /// What is missing: the first thing, which the button is about, and a word on the others.
    pub(super) fn says(&self) -> (String, Option<String>) {
        let Some(((_, first), others)) = self.keys.split_first() else {
            let first = if self.comfy { "ComfyUI needs a server before this can run" } else { super::empty_canvas::NO_PROVIDER };
            return (first.to_owned(), self.others(None));
        };
        let names: Vec<&str> = others.iter().map(|(_, name)| name.as_str()).collect();
        let others = match names.split_last() {
            None => None,
            Some((one, [])) => Some(format!("{one} needs one too.")),
            Some((last, names)) => Some(format!("{} and {last} need one too.", names.join(", "))),
        };
        (format!("{first} needs an API key before this can run"), self.others(others))
    }

    fn others(&self, keys: Option<String>) -> Option<String> {
        let comfy = (self.comfy && !self.keys.is_empty()).then(|| "ComfyUI needs a server too.".to_owned());
        let said: Vec<String> = keys.into_iter().chain(comfy).chain(self.also.iter().cloned()).collect();
        (!said.is_empty()).then(|| said.join(" "))
    }

    /// Says what is missing, with the buttons that lead there. Returns the one pressed.
    pub(super) fn show(&self, ui: &mut egui::Ui, t: &Tokens) -> Option<Way> {
        let ways = match self.keys.first() {
            Some((account, name)) => vec![(format!("Add a key for {name}"), Way::Keys(Some(account.clone())))],
            None if self.comfy => vec![("Set up ComfyUI".to_owned(), Way::Comfy)],
            None => vec![("Open API keys".to_owned(), Way::Keys(None)), ("Open ComfyUI".to_owned(), Way::Comfy)],
        };
        let (says, others) = self.says();
        remark(ui, t, Tone::Warning, says);
        if let Some(others) = others {
            ui.label(others);
        }
        let mut way = None;
        ui.horizontal_wrapped(|ui| {
            for (label, to) in ways {
                if controls::button(label).show(ui, t).clicked() {
                    way = Some(to);
                }
            }
        });
        way
    }
}

impl NodeCraftApp {
    /// What the run of `nodes` quoted as `quote` lacks, as far as the settings and the names of the
    /// accounts tell. A run that asks no provider lacks nothing.
    pub(super) fn run_lacks(&self, nodes: &[NodeId], kind: RunKind, quote: &Quote) -> Option<Missing> {
        if self.providers_ready() {
            return None;
        }
        // The card a run starts from may be one that never runs itself, as a bypassed one.
        let nodes = if kind == RunKind::FromHere {
            nodecraft_engine::run_cmds::from_here_steps(&self.session, self.canvas, nodes, &self.provider_settings()).unwrap_or_default()
        } else {
            nodes.iter().copied().collect()
        };
        let snapshot = self.session.generation_catalog().ok().map(|snapshot| snapshot.run_catalog());
        let provider = |model: &str| snapshot.as_ref()?.catalog().get(model).map(|model| model.provider.as_str());
        let canvas = self.session.document().canvases().get(&self.canvas);
        // A quote of a run that can't start lists no models.
        let of_card = |id: &NodeId| match canvas?.nodes().get(id)?.params.get(nodecraft_nodes::generation::MODEL)? {
            Value::Text(model) => Some(model.as_str()),
            _ => None,
        };
        let (mut missing, mut unknown) = (Missing::default(), false);
        for adapter in quote.models().chain(nodes.iter().filter_map(of_card)).map(provider) {
            match adapter {
                // The run host has built its adapter by now, so what this one needs is there, in the
                // keychain or on a server, although this window lists no account.
                Some(adapter) if self.runs.is_some() && (adapter == "comfyui" || key_account(adapter).is_some()) => {}
                Some("comfyui") => missing.comfy = true,
                Some(adapter) => match key_account(adapter) {
                    Some(account) => missing.key(account, adapter),
                    None => unknown = true,
                },
                None => unknown = true,
            }
        }
        (unknown || missing.explains()).then_some(missing)
    }

    /// Follows a button of the question about `cards`, which lack what is `missing`: the run waits until
    /// it is set up. With its cards come those it leaves for the run after it.
    pub(super) fn set_up_for(&mut self, cards: (Vec<NodeId>, Vec<NodeId>), kind: RunKind, missing: &Missing, way: Way) {
        self.guide.waiting = Some(self.waits(cards, kind, missing, matches!(way, Way::Comfy)));
        self.open_way(way);
    }

    fn open_way(&mut self, way: Way) {
        match way {
            Way::Keys(Some(account)) => self.keys.open_for(&account),
            Way::Keys(None) => self.keys.open = true,
            Way::Comfy => self.open_comfy_setup(),
        }
    }

    fn waits(&self, (nodes, later): (Vec<NodeId>, Vec<NodeId>), kind: RunKind, missing: &Missing, comfy: bool) -> Waiting {
        Waiting {
            session: self.session.view_identity(),
            canvas: self.canvas,
            nodes,
            later,
            kind,
            keys: missing.keys.iter().map(|(account, _)| account.clone()).collect(),
            comfy: missing.comfy || comfy,
            any: !missing.explains(),
        }
    }

    /// A run of `cards` can't start because `unready` providers aren't set up. Returns what the question
    /// about it names. `None` when there is no question: something else is wrong, which a notice says, or
    /// the person is in the middle of setting it up and the next panel is open.
    pub(super) fn run_lacks_providers(&mut self, cards: (&[NodeId], &[NodeId]), kind: RunKind, unready: &[(String, Readiness)]) -> Option<Missing> {
        let missing = Missing::of(unready);
        let again = std::mem::take(&mut self.guide.again);
        let Some(way) = missing.way() else {
            self.guide = Guide::default();
            self.notice = self.notices.error(missing.also.join(" "));
            return None;
        };
        if !again {
            return Some(missing);
        }
        self.set_up_for((cards.0.to_vec(), cards.1.to_vec()), kind, &missing, way);
        None
    }

    /// The run is asked about, or another one is: nothing waits any more.
    pub(super) fn run_is_asked(&mut self) {
        self.guide = Guide::default();
        self.notices.withdraw(&Target::AskAgain, &mut self.notice);
    }

    /// What the API keys panel says of the run that waits, and for which accounts.
    pub(super) fn waits_for_keys(&self) -> Option<crate::keys::WaitingRun> {
        let waiting = self.guide.waiting.as_ref().filter(|waiting| !waiting.keys.is_empty() || waiting.any && !waiting.comfy)?;
        Some(crate::keys::WaitingRun { accounts: waiting.keys.clone(), says: self.waits_words(waiting, "this key", "Once it is saved")? })
    }

    /// What the ComfyUI panel says of the run that waits for a server.
    pub(super) fn waits_for_comfy(&self) -> Option<String> {
        // The browser can save an address without asking the server there.
        let once = if self.browser_providers.is_some() { "Once its address is saved" } else { "Once it answers" };
        self.guide.waiting.as_ref().filter(|waiting| waiting.comfy).and_then(|waiting| self.waits_words(waiting, "a ComfyUI server", once))
    }

    fn waits_words(&self, waiting: &Waiting, for_what: &str, once: &str) -> Option<String> {
        if !Arc::ptr_eq(&waiting.session, &self.session.view_identity()) {
            return None;
        }
        let canvas = self.session.document().canvases().get(&waiting.canvas)?;
        let (who, wait) = match waiting.nodes.as_slice() {
            _ if waiting.kind.whole() => ("The canvas's run".to_owned(), "waits"),
            // Those named may have nothing to run themselves.
            cards if waiting.kind == RunKind::FromHere && cards.len() > 1 => (format!("The run from {} cards", cards.len()), "waits"),
            [card] => {
                let card = canvas.nodes().get(card)?;
                let kind = self.session.kinds().get(&card.kind).ok();
                let title: String = crate::card::title(card, kind.map(|kind| kind.descriptor())).chars().filter(|c| !c.is_control()).take(80).collect();
                (if waiting.kind == RunKind::FromHere { format!("The run from “{title}”") } else { format!("“{title}”") }, "waits")
            }
            cards => (format!("{} cards", cards.len()), "wait"),
        };
        Some(format!("{who} {wait} for {for_what}. {once} you are asked again, with the price. Nothing runs before that."))
    }

    /// Keys were saved for `accounts`: a run that waited for one is asked for again.
    pub(super) fn keys_saved(&mut self, accounts: &[String]) {
        self.start_at_once.forget_press();
        let wanted = |waiting: &Waiting| accounts.iter().any(|saved| waiting.keys.iter().any(|key| crate::keys::goes_with(saved, key)));
        if self.guide.waiting.as_ref().is_some_and(|waiting| waiting.any || wanted(waiting)) {
            self.keys.finished();
            self.ask_run_again();
        }
    }

    /// A ComfyUI server answered, or its address was saved where only a run can tell.
    pub(super) fn comfy_set_up(&mut self) {
        self.start_at_once.forget_press();
        if self.guide.waiting.as_ref().is_some_and(|waiting| waiting.comfy || waiting.any) {
            self.ask_run_again();
        }
    }

    /// Asks for the run that waited anew: a new price, and a question as for any other.
    pub(super) fn ask_run_again(&mut self) {
        let Some(waiting) = &self.guide.waiting else { return };
        let canvas = self.session.document().canvases().get(&waiting.canvas).filter(|_| Arc::ptr_eq(&waiting.session, &self.session.view_identity()));
        let there =
            canvas.is_some_and(|canvas| waiting.kind.whole() || waiting.nodes.iter().chain(&waiting.later).all(|node| canvas.nodes().contains_key(node)));
        if !there {
            self.guide = Guide::default();
            return;
        }
        // Not over something else the person began meanwhile, nor by taking them to another canvas.
        if waiting.canvas != self.canvas || self.run_confirm.is_some() || self.model_choice.is_some() {
            self.notice = self.notices.offer("The provider is set up. The run that waited for it can be asked for again.", "Show price", Target::AskAgain);
            return;
        }
        let (nodes, kind) = (waiting.nodes.iter().chain(&waiting.later).copied().collect(), waiting.kind);
        self.guide.again = true;
        if let Err(error) = self.request_runs(nodes, kind) {
            self.guide = Guide::default();
            self.notice = self.notices.error(error.message);
        } else if self.run_confirm.is_none() && !self.runs.as_ref().is_some_and(super::runs::Runs::is_waiting) && self.guide.again {
            // There is nothing to run any more.
            self.guide = Guide::default();
        }
    }

    /// The button of the notice that offers it.
    pub(super) fn show_and_ask_again(&mut self) {
        if let Some(canvas) = self.guide.waiting.as_ref().map(|waiting| waiting.canvas).filter(|canvas| *canvas != self.canvas) {
            self.show_canvas(canvas);
        }
        self.ask_run_again();
    }
}

/// What is said of a card whose provider has no such model for this account, instead of an error that
/// reads as if a job had got lost. `None` for any other failure. It doesn't claim that nothing was
/// charged, and says so where that isn't known.
pub(super) fn not_offered(session: &nodecraft_engine::Session, card: &nodecraft_graph::Node, title: &str, reason: &str) -> Option<String> {
    if !nodecraft_engine::run_jobs::is_model_refused(reason) {
        return None;
    }
    let catalog = session.generation_catalog().ok()?.run_catalog();
    let Some(Value::Text(id)) = card.params.get(nodecraft_nodes::generation::MODEL) else { return None };
    let model = catalog.catalog().get(id)?;
    let provider = provider_name(&model.provider);
    let charge = if nodecraft_engine::run_jobs::says_may_be_billed(reason) { " The request may still be billed." } else { "" };
    let label = &model.label;
    Some(format!("“{title}” failed: {label} isn't offered to your {provider} account.{charge} Choose another model, or ask {provider} for access to it."))
}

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

/// What a quoted run lacks, and where that is set up.
pub(super) enum Lack {
    /// The key of this account.
    Key(String),
    Comfy,
    /// Nothing is set up, and which provider it is about isn't known.
    Any,
}

/// Where a button of the question leads.
#[derive(Clone)]
pub(super) enum Way {
    /// API keys, for this account where it is known.
    Keys(Option<String>),
    Comfy,
}

impl Lack {
    /// It says why the run can't start, better than the planner, which knows of no key.
    pub(super) fn explains(&self) -> bool {
        !matches!(self, Self::Any)
    }

    /// Says what is missing, with the buttons that lead there. Returns the one pressed.
    pub(super) fn show(&self, ui: &mut egui::Ui, t: &Tokens) -> Option<Way> {
        let (says, ways) = match self {
            Self::Key(account) => {
                let name = provider_name(account);
                let (says, add) = (format!("{name} needs an API key before this can run"), format!("Add a key for {name}"));
                (says, vec![(add, Way::Keys(Some(account.clone())))])
            }
            Self::Comfy => ("ComfyUI needs a server before this can run".to_owned(), vec![("Set up ComfyUI".to_owned(), Way::Comfy)]),
            Self::Any => {
                (super::empty_canvas::NO_PROVIDER.to_owned(), vec![("Open API keys".to_owned(), Way::Keys(None)), ("Open ComfyUI".to_owned(), Way::Comfy)])
            }
        };
        remark(ui, t, Tone::Warning, says);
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
    pub(super) fn run_lacks(&self, nodes: &[NodeId], quote: &Quote) -> Option<Lack> {
        if self.providers_ready() {
            return None;
        }
        let snapshot = self.session.generation_catalog().ok().map(|snapshot| snapshot.run_catalog());
        let provider = |model: &str| snapshot.as_ref()?.catalog().get(model).map(|model| model.provider.as_str());
        let canvas = self.session.document().canvases().get(&self.canvas);
        // A quote of a run that can't start lists no models.
        let of_card = |id: &NodeId| match canvas?.nodes().get(id)?.params.get(nodecraft_nodes::generation::MODEL)? {
            Value::Text(model) => Some(model.as_str()),
            _ => None,
        };
        let mut unknown = false;
        for adapter in quote.models().chain(nodes.iter().filter_map(of_card)).map(provider) {
            match adapter {
                // The run host has built its adapter by now, so what this one needs is there, in the
                // keychain or on a server, although this window lists no account.
                Some(adapter) if self.runs.is_some() && (adapter == "comfyui" || key_account(adapter).is_some()) => {}
                Some("comfyui") => return Some(Lack::Comfy),
                Some(adapter) => match key_account(adapter) {
                    Some(account) => return Some(Lack::Key(account.to_owned())),
                    None => unknown = true,
                },
                None => unknown = true,
            }
        }
        unknown.then_some(Lack::Any)
    }

    /// Follows a button of the question about `cards`, as [`Self::run_waits`] takes them: the run waits
    /// for what is set up there.
    pub(super) fn set_up_for(&mut self, cards: (Vec<NodeId>, Vec<NodeId>), kind: RunKind, way: Way) {
        let keys = match &way {
            Way::Keys(Some(account)) => BTreeSet::from([account.clone()]),
            _ => BTreeSet::new(),
        };
        let comfy = matches!(way, Way::Comfy);
        self.guide.waiting = Some(Waiting { any: keys.is_empty(), keys, comfy, ..self.waits(cards, kind) });
        self.open_way(way);
    }

    fn open_way(&mut self, way: Way) {
        match way {
            Way::Keys(Some(account)) => self.keys.open_for(&account),
            Way::Keys(None) => self.keys.open = true,
            Way::Comfy => self.open_comfy_setup(),
        }
    }

    fn waits(&self, (nodes, later): (Vec<NodeId>, Vec<NodeId>), kind: RunKind) -> Waiting {
        Waiting { session: self.session.view_identity(), canvas: self.canvas, nodes, later, kind, keys: BTreeSet::new(), comfy: false, any: false }
    }

    /// A run of `cards` can't start because `unready` providers aren't set up: it waits until they are.
    /// With its cards come those it leaves for the run after it.
    pub(super) fn run_waits(&mut self, cards: (Vec<NodeId>, Vec<NodeId>), kind: RunKind, unready: &[(String, Readiness)]) {
        let mut waiting = self.waits(cards, kind);
        for (slot, ready) in unready {
            match ready {
                Readiness::NeedsKey { account } => {
                    waiting.keys.insert(account.clone());
                }
                Readiness::NotSetUp(_) if slot_adapter(slot) == "comfyui" => waiting.comfy = true,
                _ => {}
            }
        }
        let next = match waiting.keys.first() {
            Some(account) => Some(Way::Keys(Some(account.clone()))),
            None => waiting.comfy.then_some(Way::Comfy),
        };
        self.guide.waiting = next.is_some().then_some(waiting);
        self.providers_not_ready(unready);
        // In the middle of setting it up: on to the next thing it needs.
        if std::mem::take(&mut self.guide.again)
            && let Some(next) = next
        {
            self.open_way(next);
        }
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
            [card] => {
                let card = canvas.nodes().get(card)?;
                let kind = self.session.kinds().get(&card.kind).ok();
                let title: String = crate::card::title(card, kind.map(|kind| kind.descriptor())).chars().filter(|c| !c.is_control()).take(80).collect();
                (format!("“{title}”"), "waits")
            }
            cards => (format!("{} cards", cards.len()), "wait"),
        };
        Some(format!("{who} {wait} for {for_what}. {once} you are asked again, with the price. Nothing runs before that."))
    }

    /// Keys were saved for `accounts`: a run that waited for one is asked for again.
    pub(super) fn keys_saved(&mut self, accounts: &[String]) {
        self.start_at_once.forget_press();
        for account in accounts {
            self.notices.withdraw(&Target::Keys(account.clone()), &mut self.notice);
        }
        let wanted = |waiting: &Waiting| accounts.iter().any(|saved| waiting.keys.iter().any(|key| crate::keys::goes_with(saved, key)));
        if self.guide.waiting.as_ref().is_some_and(|waiting| waiting.any || wanted(waiting)) {
            self.keys.finished();
            self.ask_run_again();
        }
    }

    /// A ComfyUI server answered, or its address was saved where only a run can tell.
    pub(super) fn comfy_set_up(&mut self) {
        self.start_at_once.forget_press();
        self.notices.withdraw(&Target::Comfy, &mut self.notice);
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

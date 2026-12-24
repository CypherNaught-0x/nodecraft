//! Bypassing the selected cards and running from them on (#1258): the shortcuts, the palette, a card's
//! menu and its toolbar all come here. What a bypassed card can't pass on is said on it, and on what
//! waits for it, before anything runs.
use super::*;
use crate::card::states::{Act, Kind, Mark, Message};
use nodecraft_engine::bypass_cmds;
use nodecraft_types::Modality;

pub(super) const SET: &str = "node.bypass_set";
pub(super) const RUN: &str = "run.from_here";

pub(crate) const FROM_HERE: &str = "Run from here";
pub(crate) const ABOUT_FROM_HERE: &str = "Run this card and everything after it that has to be made again. Nothing before it runs. The price is shown first";
pub(super) const BYPASS: &str = "Bypass";
pub(super) const UNBYPASS: &str = "Switch bypass off";
pub(super) const ABOUT_BYPASS: &str = "Leave it out of runs for now: what goes in goes on past it, and it costs nothing";
pub(super) const ABOUT_UNBYPASS: &str = "Runs use it again; earlier results that still fit come back";

const SELECT_FIRST: &str = "Select the cards to run from first";
const NOTHING_TO_BYPASS: &str = "Select a card that makes or changes something first";

/// The wires that lead nowhere because a bypassed card has nothing for them.
#[derive(Default)]
pub(super) struct Stuck {
    bypassed: BTreeSet<NodeId>,
    /// Bypassed cards something waits for: that card, how many more there are, and what it needs.
    gives: BTreeMap<NodeId, (String, usize, Modality)>,
    /// Cards that wait, and the title of the bypassed card.
    gets: BTreeMap<NodeId, String>,
}

impl Stuck {
    pub(super) fn of(canvas: &Canvas, kinds: &nodecraft_nodes::Registry) -> Self {
        // Few canvases have one: those pay for nothing else.
        if !canvas.nodes().values().any(|node| nodecraft_nodes::bypass::is_on(kinds, node)) {
            return Self::default();
        }
        let Ok(incoming) = nodecraft_exec::routing::incoming(canvas, kinds) else { return Self::default() };
        let title = |id: &NodeId| canvas.nodes().get(id).map(|node| named(node, kinds)).unwrap_or_default();
        let (mut gives, mut gets) = (BTreeMap::<NodeId, (String, usize, Modality)>::new(), BTreeMap::new());
        for ((to, port), from) in incoming.invalid.iter().filter(|((to, _), from)| incoming.bypassed.contains(from) && !incoming.bypassed.contains(to)) {
            // A card with several such inputs is named once.
            if gets.contains_key(to) {
                continue;
            }
            gets.insert(*to, title(from));
            let input = canvas.nodes().get(to).and_then(|node| node.inputs.iter().find(|input| input.name == *port));
            let modality = input.map_or(Modality::Image, |input| input.port_type.modality);
            gives.entry(*from).and_modify(|(_, more, _)| *more = more.saturating_add(1)).or_insert_with(|| (title(to), 0, modality));
        }
        Self { bypassed: incoming.bypassed, gives, gets }
    }

    pub(super) fn bypassed(&self, node: NodeId) -> bool {
        self.bypassed.contains(&node)
    }

    /// What a bypassed card says when something waits for what it doesn't have.
    pub(super) fn gives_nothing(&self, node: NodeId) -> Option<Message> {
        let (first, more, modality) = self.gives.get(&node)?;
        let who = match more {
            0 => format!("“{first}” needs"),
            1 => format!("“{first}” and 1 more card need"),
            more => format!("“{first}” and {more} more cards need"),
        };
        let what = thing(*modality);
        Some(Message {
            title: "Nothing to pass on".into(),
            about: format!("{who} {what} from here, and no wire brings one in. Connect {what}, or switch bypass off."),
            main: Some((UNBYPASS, ABOUT_UNBYPASS, Act::Unbypass, None)),
            more: None,
        })
    }

    /// What a card says that waits for a bypassed one.
    pub(super) fn gets_nothing(&self, node: NodeId) -> Option<Mark> {
        let from = self.gets.get(&node)?;
        Some(Mark {
            kind: Kind::Unchecked,
            word: "No input".into(),
            said: "An input gets nothing".into(),
            about: format!("“{from}” is bypassed and has nothing to pass on, so this card can't run. Switch bypass off there, or connect something else.")
                .into(),
            act: None,
        })
    }
}

/// `modality` in a sentence.
fn thing(modality: Modality) -> &'static str {
    match modality {
        Modality::Text => "a text",
        Modality::Image => "an image",
        Modality::Video => "a video",
        Modality::Audio => "a sound",
        Modality::Mesh => "a 3D model",
        Modality::Document => "a document",
        Modality::Style => "a style",
    }
}

/// A card's title as a sentence has it.
pub(super) fn named(node: &Node, kinds: &nodecraft_nodes::Registry) -> String {
    const MOST: usize = 60;
    let title = card::title(node, kinds.get(&node.kind).ok().map(|kind| kind.descriptor()));
    let mut short: String = title.chars().take(MOST).collect();
    if short.len() < title.len() {
        short.push('…');
    }
    short
}

/// What the switch would do to `chosen`: the cards it is for, and whether it bypasses them. It switches
/// them off only when all of them are bypassed.
pub(super) fn switch(canvas: &Canvas, kinds: &nodecraft_nodes::Registry, chosen: &BTreeSet<NodeId>) -> Option<(Vec<NodeId>, bool)> {
    let cards = chosen.iter().filter_map(|id| canvas.nodes().get(id)).filter(|node| bypass_cmds::offered(canvas, kinds, node));
    let (nodes, on): (Vec<NodeId>, Vec<bool>) = cards.map(|node| (node.id, node.bypass_switch())).unzip();
    (!nodes.is_empty()).then(|| (nodes, on.contains(&false)))
}

/// What a row that does `what` to this many cards is called.
pub(super) fn row(what: &str, cards: usize) -> String {
    if cards > 1 { format!("{what} ({cards} cards)") } else { what.to_owned() }
}

impl NodeCraftApp {
    /// What Bypass does to the selection.
    fn bypass_switch(&self) -> Option<(Vec<NodeId>, bool)> {
        switch(self.session.document().canvases().get(&self.canvas)?, self.session.kinds(), self.selection.nodes())
    }

    /// The parameters the palette lists and runs `id` with; `None` for any other command.
    pub(super) fn selected_run_params(&self, id: &str) -> Option<serde_json::Value> {
        match id {
            SET => {
                Some(self.bypass_switch().map_or_else(|| json!({}), |(nodes, bypassed)| json!({"canvas": self.canvas, "nodes": nodes, "bypassed": bypassed})))
            }
            RUN if self.selection.nodes().is_empty() => Some(json!({})),
            RUN => Some(json!({"canvas": self.canvas, "nodes": self.selection.nodes()})),
            _ => None,
        }
    }

    /// Does what the shortcut or the palette asked of the selection; `None` for any other command.
    /// Whether it was done: the notice says why not.
    pub(super) fn selected_run_command(&mut self, id: &str) -> Option<bool> {
        match id {
            SET => Some(match self.bypass_switch() {
                Some((nodes, bypassed)) => self.set_bypass(nodes, bypassed),
                None => {
                    self.notice = self.notices.warning(NOTHING_TO_BYPASS);
                    false
                }
            }),
            RUN => Some(self.run_from_here()),
            _ => None,
        }
    }

    pub(super) fn set_bypass(&mut self, nodes: Vec<NodeId>, bypassed: bool) -> bool {
        match self.session.dispatch(SET, &json!({"canvas": self.canvas, "nodes": nodes, "bypassed": bypassed})) {
            Ok(_) => {
                self.notice = None;
                true
            }
            Err(error) => {
                self.notice = self.notices.error(error.message);
                false
            }
        }
    }

    /// Asks for the price of a run of the selected cards and what follows them.
    pub(super) fn run_from_here(&mut self) -> bool {
        let nodes: Vec<NodeId> = self.selection.nodes().iter().copied().collect();
        if nodes.is_empty() {
            self.notice = self.notices.warning(SELECT_FIRST);
            return false;
        }
        match self.request_runs(nodes, generate::RunKind::FromHere) {
            Ok(()) => true,
            Err(error) => {
                self.notice = self.notices.error(error.message);
                false
            }
        }
    }
}

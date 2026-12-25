//! Offering to convert a video that can't be played or edited as it is, and doing it. Natively only:
//! a browser can't convert one, and doesn't say what it is.
use super::card_states::sentence;
use super::runs::Runs;
use super::{NodeCraftApp, generate, ids};
use crate::card::states::{Act, Message};
use crate::video::{Videos, video_of};
use egui::Vec2;
use nodecraft_engine::{Session, action_exec, convert_cmds};
use nodecraft_exec::routing::{ValueSources, onward};
use nodecraft_graph::{Canvas, Edge};
use nodecraft_nodes::{Registry, batch, bypass, video_convert};
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId};
use serde_json::json;
use std::collections::BTreeSet;

const CONVERT: (&str, &str, Act, Option<&str>) = (
    "Convert for editing",
    "Makes a WebM of it with your FFmpeg, on a card beside it, and gives that to the cards that edit it; the original stays as it is",
    Act::Convert,
    None,
);

/// What the card of a video that can't be played or edited as it is says, until it is converted.
pub(super) fn foreign_video(session: &Session, videos: &Videos, canvas: CanvasId, node: NodeId) -> Option<Message> {
    let canvas = session.document().canvases().get(&canvas)?;
    let name = videos.foreign(&video_of(canvas.nodes().get(&node)?)?.hash)?;
    convert_cmds::conversion(canvas, node).is_none().then(|| Message {
        title: "This video needs converting".into(),
        about: format!("It is {name}, which can't be played or edited as it is."),
        main: Some(CONVERT),
        more: None,
    })
}

/// The cards whose videos a card is given, also through batches, routers and bypassed cards, in the order
/// they are wired.
#[derive(Default)]
struct Given {
    /// Those with one known to need converting.
    foreign: Vec<NodeId>,
    /// Those with one nothing is known against.
    other: Vec<NodeId>,
    /// The Convert for editing cards that have made theirs, and those that haven't.
    converted: Vec<NodeId>,
    unmade: Vec<NodeId>,
    /// Whether a Batch is in between, which collects only results there are already.
    batch: bool,
}

impl Given {
    fn to(canvas: &Canvas, kinds: &Registry, videos: &Videos, node: NodeId) -> Self {
        let (mut open, mut seen, mut given) = (vec![node], BTreeSet::from([node]), Self::default());
        let mut sources = ValueSources::new(canvas, kinds);
        while let Some(id) = open.pop() {
            let Some(card) = canvas.nodes().get(&id) else { continue };
            if id != node && card.kind != batch::ID {
                let video = video_of(card);
                let kind = match video {
                    _ if card.kind == video_convert::ID => {
                        if video.is_some() {
                            &mut given.converted
                        } else {
                            &mut given.unmade
                        }
                    }
                    Some(video) if videos.foreign(&video.hash).is_some() => &mut given.foreign,
                    Some(_) => &mut given.other,
                    None => continue,
                };
                kind.push(id);
                continue;
            }
            given.batch |= card.kind == batch::ID;
            let mut wires: Vec<&Edge> = canvas.edges().values().filter(|edge| edge.to.node == id).collect();
            // The first is looked at first, so it goes on last.
            wires.sort_by(|a, b| (&b.to.port, b.order, b.id).cmp(&(&a.to.port, a.order, a.id)));
            for wire in wires {
                let from = sources.of(&wire.from, true).unwrap_or_default();
                open.extend(from.iter().rev().map(|source| source.node.id).filter(|from| seen.insert(*from)));
            }
        }
        given
    }

    /// The cards whose videos have to be converted: those known to need it, or the only one there is.
    /// Which of several it is can't be told, nor whether it is the one beside a converted one.
    fn to_convert(&self) -> &[NodeId] {
        match self {
            Self { foreign, .. } if !foreign.is_empty() => foreign,
            Self { other, converted, unmade, .. } if other.len() == 1 && converted.is_empty() && unmade.is_empty() => other,
            _ => &[],
        }
    }
}

/// What `node`'s card says instead of `reason`, why its work failed, when that is a video it was
/// given that has to be converted first.
pub(super) fn message(session: &Session, videos: &Videos, runs: Option<&Runs>, canvas: CanvasId, node: NodeId, reason: &str) -> Option<Message> {
    if !action_exec::needs_conversion(reason) {
        return None;
    }
    let cards = session.document().canvases().get(&canvas)?;
    let given = Given::to(cards, session.kinds(), videos, node);
    let to_convert = given.to_convert();
    let says = |title: &str, about: String, main| Some(Message { title: title.into(), about, main, more: None });
    if to_convert.iter().any(|video| !convert_cmds::keeps_original(cards, session.kinds(), *video)) {
        return says(NEEDS, sentence(reason), Some(CONVERT));
    }
    // Its conversion is there, and what it made is left out for now.
    let off = |card: NodeId| cards.nodes().get(&card).is_some_and(|card| bypass::is_on(cards, session.kinds(), card));
    if to_convert.iter().filter_map(|video| convert_cmds::conversion(cards, *video)).any(off) {
        return says(NEEDS, "Its Convert for editing card is bypassed. Switch bypass off there.".into(), None);
    }
    let running = |card: &NodeId| runs.is_some_and(|runs| runs.is_running(canvas, *card));
    if !to_convert.is_empty() {
        // They stay where they are, and are converted all the same.
        let beside = unmade_beside(cards, to_convert);
        return if beside.iter().any(running) {
            says(
                "Converting the video first",
                format!("{} Connect the converted video to this card yourself when that is done.", sentence(ORIGINAL_STAYS)),
                None,
            )
        } else if !beside.is_empty() {
            says(NEEDS, format!("{} Its Convert for editing card has no result yet.", sentence(reason)), Some(CONVERT))
        } else {
            says(
                NEEDS,
                format!("{} It has a Convert for editing card, but {ORIGINAL_STAYS} Connect the converted video to this card yourself.", sentence(reason)),
                None,
            )
        };
    }
    if !given.unmade.is_empty() {
        if !given.unmade.iter().any(running) {
            return says(NEEDS, "The Convert for editing card before this one has no result yet.".into(), Some(CONVERT));
        }
        let follows = runs.is_some_and(|runs| runs.converting.iter().any(|(on, _, waiting)| (*on, *waiting) == (canvas, node)));
        return says("Converting the video first", if follows { "This card runs when that is done." } else { "Run this card when that is done." }.into(), None);
    }
    if given.converted.is_empty() {
        return None;
    }
    let about = if given.other.is_empty() {
        "Run this card again to use the converted one.".to_owned()
    } else {
        format!("One is converted. If this card says the same after another run, press {} on the card of the video that needs it too.", CONVERT.0)
    };
    says("A video needed converting", about, Some(("Run again", "Runs this card on the videos it is given now", Act::Convert, None)))
}

const NEEDS: &str = "A video needs converting";
/// Why a converted video didn't take the original's place: `video.convert` leaves such a Batch as it is.
const ORIGINAL_STAYS: &str = "what comes through this Batch, router or bypassed card also goes to a card that takes the original.";

/// The Convert for editing cards of `videos` that have no result yet.
fn unmade_beside(canvas: &Canvas, videos: &[NodeId]) -> Vec<NodeId> {
    let unmade = |card: &NodeId| canvas.nodes().get(card).is_some_and(|card| video_of(card).is_none());
    videos.iter().filter_map(|video| convert_cmds::conversion(canvas, *video)).filter(unmade).collect()
}

/// The cards that take what `from` makes, also through batches, routers and bypassed cards.
fn takers(canvas: &Canvas, kinds: &Registry, from: NodeId) -> BTreeSet<NodeId> {
    let wires = canvas.edges().values().filter(|edge| edge.from.node == from).map(|edge| (edge.to.node, edge.to.port.as_str()));
    onward(canvas, kinds, wires.collect(), true).inputs.iter().map(|(id, _)| *id).collect()
}

impl NodeCraftApp {
    /// Converts the video `node` holds, or those it was given, and runs what was waiting for them.
    pub(super) fn convert_video(&mut self, node: NodeId) {
        if let Err(error) = self.convert_and_run(node) {
            self.notice = self.notices.error(sentence(&error.message));
        }
    }

    fn convert_and_run(&mut self, node: NodeId) -> Result<(), Error> {
        let missing = || Error::new(ErrorKind::NotFound, "that video isn't on this canvas any more");
        let given = |app: &Self| Some(Given::to(app.session.document().canvases().get(&app.canvas)?, app.session.kinds(), &app.videos, node));
        let holds = |app: &Self| {
            let video = video_of(app.session.document().canvases().get(&app.canvas)?.nodes().get(&node)?)?;
            app.videos.foreign(&video.hash).map(|_| ())
        };
        if holds(self).is_some() {
            let convert = self.add_conversion(node)?;
            return self.run_or_ask(&[convert]);
        }
        let before = given(self).ok_or_else(missing)?;
        for video in before.to_convert() {
            self.add_conversion(*video)?;
        }
        let now = given(self).ok_or_else(missing)?;
        // One that keeps its place in a Batch, which feeds more than cards that edit, is converted all the same.
        let canvas = self.session.document().canvases().get(&self.canvas).ok_or_else(missing)?;
        let kept: Vec<NodeId> =
            before.to_convert().iter().filter(|video| convert_cmds::keeps_original(canvas, self.session.kinds(), **video)).copied().collect();
        let kept_out = kept.iter().any(|video| now.foreign.contains(video) || now.other.contains(video));
        let mut first = now.unmade.clone();
        first.extend(unmade_beside(canvas, &kept).into_iter().filter(|card| !now.unmade.contains(card)));
        // Each says anew what goes wrong now, if anything does.
        let right: Vec<_> = first.iter().chain((!kept_out).then_some(&node)).map(|card| (self.canvas, *card)).collect();
        self.notices.settled(&right, &mut self.notice);
        if !kept_out && (first.is_empty() || !now.batch) {
            // What is converted in the same run is there in time.
            return self.run_or_ask(&[node]);
        }
        let idle: Vec<NodeId> = {
            let going = |card: &NodeId| self.runs.as_ref().is_some_and(|runs| runs.is_running(self.canvas, *card));
            first.iter().filter(|card| !going(card)).copied().collect()
        };
        if !idle.is_empty() {
            self.run_or_ask(&idle)?;
        }
        if let Some(runs) = self.runs.as_mut().filter(|_| !kept_out) {
            runs.converting.retain(|(canvas, _, waiting)| (*canvas, *waiting) != (self.canvas, node));
            runs.converting.push((self.canvas, first, node));
        }
        Ok(())
    }

    /// Runs the cards that waited for a video to be converted, once it is on the card that converts it. One
    /// whose conversion failed or was stopped waits no longer, and says so.
    pub(super) fn run_converted(&mut self) {
        let Some(runs) = &mut self.runs else { return };
        let mut over = Vec::new();
        for (canvas, converts, node) in std::mem::take(&mut runs.converting) {
            let cards = self.session.document().canvases().get(&canvas).map(Canvas::nodes);
            let Some(cards) = cards.filter(|cards| cards.contains_key(&node) && converts.iter().all(|card| cards.contains_key(card))) else { continue };
            let ended = |card: &NodeId| runs.failure(canvas, *card).is_some() || runs.stopped(canvas, *card).is_some();
            if converts.iter().any(|card| runs.is_running(canvas, *card)) {
                runs.converting.push((canvas, converts, node));
            } else if converts.iter().all(|card| cards.get(card).and_then(video_of).is_some()) {
                over.push((canvas, node));
            } else if runs.is_busy() && !converts.iter().any(ended) {
                // Made, and still on its way to its card.
                runs.converting.push((canvas, converts, node));
            }
        }
        for (canvas, node) in over {
            if self.runs.as_ref().is_some_and(|runs| runs.is_running(canvas, node)) {
                continue;
            }
            // A question belongs to the canvas that is open; on another one the card says to run it again.
            let done = match self.run_free(canvas, &[node]) {
                Ok(false) if canvas == self.canvas && self.run_confirm.is_none() => self.request_run(node, generate::RunKind::Refresh),
                done => done.map(|_| ()),
            };
            if let Err(error) = done {
                self.notice = self.notices.error(sentence(&error.message));
            }
        }
    }

    /// Puts a Convert for editing card after `video`, or finds the one there is.
    fn add_conversion(&mut self, video: NodeId) -> Result<NodeId, Error> {
        let t = self.theme.tokens();
        let missing = || Error::new(ErrorKind::NotFound, "that video isn't on this canvas any more");
        let document = self.session.document();
        let canvas = document.canvases().get(&self.canvas).ok_or_else(missing)?;
        let at = canvas.nodes().get(&video).ok_or_else(missing)?.pos;
        let seed = ("convert-video", video, self.session.revision());
        let (Some(convert), Some(edge)) = (ids::node_id(document, seed), ids::edge_id(document, seed)) else {
            return Err(Error::new(ErrorKind::Internal, "couldn't make ids for the new card; try again"));
        };
        // Right of the video, or the nearest free spot to that, with room above it: the card it
        // goes under is about to get its result, and grows by a picture.
        let (card, room) = (t.card_width, Vec2::new(t.card_width, t.card_width + t.card_preview_height));
        let wanted = egui::Pos2::new(at.x + card * 1.5 + t.layout_gap, at.y + card - room.y * 0.5);
        let spot = self.free_spot(wanted, room);
        let pos = egui::Pos2::new(spot.x - card * 0.5, spot.y + room.y * 0.5 - card);
        let params = json!({"canvas": self.canvas, "id": video, "convert": convert, "edge": edge, "pos": {"x": pos.x, "y": pos.y}});
        let done = self.session.dispatch("video.convert", &params)?;
        let convert = done.get("id").and_then(|id| serde_json::from_value(id.clone()).ok()).unwrap_or(convert);
        // What was said of the cards that are given the converted one now goes, unless there is more to convert
        // or a card failed for a reason that this doesn't put right.
        let canvas = self.session.document().canvases().get(&self.canvas).ok_or_else(missing)?;
        let run = |card: NodeId| self.runs.as_ref().and_then(|runs| runs.failure(self.canvas, card));
        let another = |card: NodeId| [run(card), self.live.failure(self.canvas, card)].into_iter().flatten().any(|why| !action_exec::needs_conversion(why));
        let put_right = |card: &NodeId| Given::to(canvas, self.session.kinds(), &self.videos, *card).to_convert().is_empty() && !another(*card);
        let right: Vec<_> = takers(canvas, self.session.kinds(), convert).into_iter().filter(put_right).map(|card| (self.canvas, card)).collect();
        self.notices.settled(&right, &mut self.notice);
        // Both, and where there isn't room for both, the one that was added.
        self.bring_into_view(&[video, convert]);
        self.bring_into_view_before_its_result(convert);
        Ok(convert)
    }

    /// Runs `node`, for a test.
    #[cfg(test)]
    pub(super) fn media_fix_run(&mut self, node: NodeId) {
        self.run_or_ask(&[node]).unwrap();
    }

    /// Runs `nodes` with what they need at once when all of it is free and allowed, and otherwise
    /// asks as any other run does.
    fn run_or_ask(&mut self, nodes: &[NodeId]) -> Result<(), Error> {
        if self.runs.is_none() || !self.run_free(self.canvas, nodes)? {
            return self.request_runs(nodes.to_vec(), generate::RunKind::Refresh);
        }
        self.notice = None;
        Ok(())
    }

    /// Runs `nodes` with what they need when all of it is free and allowed. Whether it did.
    fn run_free(&mut self, canvas: CanvasId, nodes: &[NodeId]) -> Result<bool, Error> {
        let mode = generate::RunKind::Refresh.mode();
        let quote = self.session.dispatch("run.quote", &json!({"canvas": canvas, "mode": mode, "nodes": nodes}))?;
        let is = |name: &str| quote.get(name).and_then(serde_json::Value::as_bool) == Some(true);
        let costs = quote.get("totals").and_then(serde_json::Value::as_object).is_none_or(|totals| !totals.is_empty());
        if costs || !is("complete") || !is("allowed") {
            return Ok(false);
        }
        let accept = json!({"token": quote.get("token"), "amounts": {}});
        self.session.dispatch("run.start", &json!({"canvas": canvas, "mode": mode, "nodes": nodes, "accept": accept}))?;
        Ok(true)
    }
}

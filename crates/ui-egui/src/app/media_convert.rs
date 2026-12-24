//! Offering to convert a video that can't be played or edited as it is, and doing it. Natively only:
//! a browser can't convert one, and doesn't say what it is.
use super::card_states::sentence;
use super::{NodeCraftApp, generate, ids};
use crate::card::states::{Act, Message};
use crate::video::{Videos, video_of};
use egui::Vec2;
use nodecraft_engine::{Session, action_exec, convert_cmds};
use nodecraft_graph::{Canvas, Edge};
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId};
use serde_json::json;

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

/// The card with the video that `node` was given and can't edit: the one known to need converting,
/// or the only one there is.
fn given(canvas: &Canvas, videos: &Videos, node: NodeId) -> Option<NodeId> {
    let mut wires: Vec<&Edge> = canvas.edges().values().filter(|edge| edge.to.node == node).collect();
    wires.sort_by(|a, b| (&a.to.port, a.order, a.id).cmp(&(&b.to.port, b.order, b.id)));
    let given: Vec<_> = wires.iter().filter_map(|wire| Some((wire.from.node, video_of(canvas.nodes().get(&wire.from.node)?)?))).collect();
    let known = given.iter().find(|(_, video)| videos.foreign(&video.hash).is_some());
    known.or_else(|| given.first().filter(|_| given.len() == 1)).map(|(node, _)| *node)
}

/// What `node`'s card says instead of `reason`, why its work failed, when that is a video it was
/// given that has to be converted first.
pub(super) fn message(session: &Session, videos: &Videos, canvas: CanvasId, node: NodeId, reason: &str) -> Option<Message> {
    if !action_exec::needs_conversion(reason) {
        return None;
    }
    given(session.document().canvases().get(&canvas)?, videos, node)?;
    Some(Message { title: "A video needs converting".into(), about: sentence(reason), main: Some(CONVERT), more: None })
}

impl NodeCraftApp {
    /// Converts the video `node` holds, or was given, and runs what was waiting for it.
    pub(super) fn convert_video(&mut self, node: NodeId) {
        let done = self.add_conversion(node).and_then(|run| self.run_or_ask(run));
        if let Err(error) = done {
            self.notice = self.notices.error(sentence(&error.message));
        }
    }

    /// The card to run after a Convert for editing card was added (or the one there is was used):
    /// that one, or `node` when it is one that was given the video.
    fn add_conversion(&mut self, node: NodeId) -> Result<NodeId, Error> {
        let t = self.theme.tokens();
        let missing = || Error::new(ErrorKind::NotFound, "that video isn't on this canvas any more");
        let document = self.session.document();
        let canvas = document.canvases().get(&self.canvas).ok_or_else(missing)?;
        let holds = |id: NodeId| canvas.nodes().get(&id).and_then(video_of).is_some_and(|video| self.videos.foreign(&video.hash).is_some());
        let video = if holds(node) { node } else { given(canvas, &self.videos, node).ok_or_else(missing)? };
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
        // Every card that was given the video has the converted one now.
        let wired = self.session.document().canvases().get(&self.canvas).into_iter().flat_map(|canvas| canvas.edges().values());
        let given: Vec<_> = wired.filter(|edge| edge.from.node == convert).map(|edge| (self.canvas, edge.to.node)).collect();
        self.notices.settled(&given, &mut self.notice);
        // Both, and where there isn't room for both, the one that was added.
        self.bring_into_view(&[video, convert]);
        self.bring_into_view_before_its_result(convert);
        Ok(if video == node { convert } else { node })
    }

    /// Runs `node`, for a test.
    #[cfg(test)]
    pub(super) fn media_fix_run(&mut self, node: NodeId) {
        self.run_or_ask(node).unwrap();
    }

    /// Runs `node` with what it needs at once when all of it is free and allowed, and otherwise
    /// asks as any other run does.
    fn run_or_ask(&mut self, node: NodeId) -> Result<(), Error> {
        let kind = generate::RunKind::Refresh;
        let request = json!({"canvas": self.canvas, "mode": kind.mode(), "nodes": [node]});
        let quote = self.session.dispatch("run.quote", &request)?;
        let is = |name: &str| quote.get(name).and_then(serde_json::Value::as_bool) == Some(true);
        let costs = quote.get("totals").and_then(serde_json::Value::as_object).is_none_or(|totals| !totals.is_empty());
        if self.runs.is_none() || costs || !is("complete") || !is("allowed") {
            return self.request_run(node, kind);
        }
        let accept = json!({"token": quote.get("token"), "amounts": {}});
        self.session.dispatch("run.start", &json!({"canvas": self.canvas, "mode": kind.mode(), "nodes": [node], "accept": accept}))?;
        self.notice = None;
        Ok(())
    }
}

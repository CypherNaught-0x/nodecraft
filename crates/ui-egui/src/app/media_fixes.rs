//! What a card offers when the media it holds can't be worked on as it is: the menu rows, and the
//! command each one runs.
use super::card_states::sentence;
use super::{NodeCraftApp, generate, ids};
use crate::card::states::{Act, Message};
use crate::icons::Icon;
use crate::stock::StockUi as _;
use crate::video::{Videos, video_of};
use egui::Vec2;
use nodecraft_engine::{Session, action_exec, convert_cmds, media_cmds};
use nodecraft_graph::{Canvas, Edge, Node};
use nodecraft_types::{CanvasId, ColorProfile, Error, ErrorKind, NodeId, Value};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fix {
    /// Read an image's colours with the profile it embeds, or as sRGB again.
    Profile(NodeId, bool),
    /// Put a Resize card between a photo and the card it is too large for.
    Reduce(NodeId),
    /// Put a Convert for editing card after the video a card holds, or was given, and run it.
    Convert(NodeId),
}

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
    (!convert_cmds::converted(canvas, node)).then(|| Message {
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

/// What `node`'s card says instead of `reason`, why its work failed, when a press puts that right.
pub(super) fn message(session: &Session, videos: &Videos, canvas: CanvasId, node: NodeId, reason: &str) -> Option<Message> {
    if action_exec::needs_conversion(reason) {
        given(session.document().canvases().get(&canvas)?, videos, node)?;
        return Some(Message { title: "A video needs converting".into(), about: sentence(reason), main: Some(CONVERT), more: None });
    }
    if !action_exec::is_too_large(reason) {
        return None;
    }
    media_cmds::large_photo(session.document().canvases().get(&canvas)?, session.kinds(), node)?;
    Some(Message {
        title: "This photo is too large".into(),
        about: sentence(reason),
        main: Some(("Reduce to 16 MP", "Adds a Resize card between the photo and this card", Act::Reduce, None)),
        more: None,
    })
}

/// The rows of `node`'s menu for its media.
pub(super) fn menu(ui: &mut egui::Ui, node: &Node) -> Option<Fix> {
    let profile = match node.params.get("asset") {
        Some(Value::Media(asset)) if node.kind == "source.image" => asset.meta.color_profile.filter(|profile| *profile != ColorProfile::Srgb),
        _ => None,
    };
    if media_cmds::profile_unused(node) {
        let row = ui.menu_row(Icon::Style, "Use embedded color profile", None);
        let row = row.on_hover_text("Show and edit this image in the colors its file was saved with; what was made from it goes out of date");
        return row.clicked().then_some(Fix::Profile(node.id, true));
    }
    let profile = profile?;
    let row = ui.menu_row(Icon::Style, "Ignore embedded color profile", None);
    let row = row.on_hover_text(format!("This image's colors are converted from {}; read them as sRGB instead", profile.label()));
    row.clicked().then_some(Fix::Profile(node.id, false))
}

impl NodeCraftApp {
    pub(super) fn media_fix(&mut self, fix: Fix) {
        let done = match fix {
            Fix::Profile(node, apply) => self.session.dispatch("image.use_profile", &json!({"canvas": self.canvas, "id": node, "apply": apply})),
            Fix::Reduce(node) => self.reduce_photo(node),
            Fix::Convert(node) => return self.convert_video(node),
        };
        self.notice = match done {
            Ok(_) => None,
            Err(error) => self.notices.error(sentence(&error.message)),
        };
    }

    /// Converts the video `node` holds, or was given, and runs what was waiting for it.
    fn convert_video(&mut self, node: NodeId) {
        let done = self.add_conversion(node).and_then(|run| self.run_or_ask(run));
        if let Err(error) = done {
            self.notice = self.notices.error(sentence(&error.message));
        }
    }

    /// The card to run after a Convert for editing card was added: that one, or `node` when it is
    /// one that was given the video.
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
        self.session.dispatch("video.convert", &params)?;
        self.bring_into_view(&[video, convert]);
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

    fn reduce_photo(&mut self, node: NodeId) -> Result<serde_json::Value, Error> {
        let t = self.theme.tokens();
        let missing = || Error::new(ErrorKind::NotFound, "that card isn't on this canvas any more");
        let document = self.session.document();
        let at = document.canvases().get(&self.canvas).and_then(|canvas| canvas.nodes().get(&node)).ok_or_else(missing)?.pos;
        let seed = ("reduce-photo", node, self.session.revision());
        let (Some(resize), Some(edge)) = (ids::node_id(document, seed), ids::edge_id(document, seed)) else {
            return Err(Error::new(ErrorKind::Internal, "couldn't make ids for the new card; try again"));
        };
        // Below the photo, left of the card that needs it, or the nearest free spot to that.
        let size = Vec2::new(t.card_width, t.card_width);
        let wanted = egui::Pos2::new(at.x - size.x * 0.5 - t.layout_gap, at.y + size.y * 1.5);
        let pos = self.free_spot(wanted, size) - size * 0.5;
        let params = json!({"canvas": self.canvas, "id": node, "resize": resize, "edge": edge, "pos": {"x": pos.x, "y": pos.y}});
        let done = self.session.dispatch("image.reduce", &params)?;
        self.bring_into_view(&[resize]);
        Ok(done)
    }
}

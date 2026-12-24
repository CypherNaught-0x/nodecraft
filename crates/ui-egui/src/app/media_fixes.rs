//! What a card offers when the media it holds can't be worked on as it is: the menu rows, and the
//! command each one runs.
use super::card_states::sentence;
use super::{NodeCraftApp, ids};
use crate::card::states::{Act, Message};
use crate::icons::Icon;
use crate::stock::StockUi as _;
use egui::Vec2;
use nodecraft_engine::{Session, action_exec, media_cmds};
use nodecraft_graph::Node;
use nodecraft_types::{CanvasId, Error, ErrorKind, NodeId, Value};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fix {
    /// Read an image's colours with the profile it embeds, or as sRGB again.
    Profile(NodeId, bool),
    /// Put a Resize card between a photo and the card it is too large for.
    Reduce(NodeId),
}

/// What `node`'s card says instead of `reason`, why its work failed, when that is the size of a
/// photo. A press puts it right, unless no card takes the photo.
pub(super) fn message(session: &Session, canvas: CanvasId, node: NodeId, reason: &str) -> Option<Message> {
    let title = "This photo is too large".to_owned();
    if action_exec::is_too_large_to_reduce(reason) {
        return Some(Message { title, about: sentence(reason), main: None, more: None });
    }
    if !action_exec::is_too_large(reason) {
        return None;
    }
    media_cmds::large_photo(session.document().canvases().get(&canvas)?, session.kinds(), node)?;
    Some(Message {
        title,
        about: sentence(reason),
        main: Some(("Reduce to 16 MP", "Adds a Resize card between the photo and this card", Act::Reduce, None)),
        more: None,
    })
}

/// The rows of `node`'s menu for its media.
pub(super) fn menu(ui: &mut egui::Ui, node: &Node) -> Option<Fix> {
    let profile = match node.params.get("asset") {
        Some(Value::Media(asset)) if node.kind == "source.image" => asset.meta.color_profile.filter(|_| asset.meta.converts_colors()),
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
        };
        self.notice = match done {
            Ok(_) => None,
            Err(error) => self.notices.error(sentence(&error.message)),
        };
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
        self.notices.settled(&[(self.canvas, node)], &mut self.notice);
        self.bring_into_view_before_its_result(resize);
        Ok(done)
    }
}

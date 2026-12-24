//! What a card offers when the media it holds can't be worked on as it is: the menu rows, and the
//! command each one runs.
use super::NodeCraftApp;
use crate::icons::Icon;
use crate::stock::StockUi as _;
use nodecraft_engine::media_cmds;
use nodecraft_graph::Node;
use nodecraft_types::{ColorProfile, NodeId, Value};
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Fix {
    /// Read an image's colours with the profile it embeds, or as sRGB again.
    Profile(NodeId, bool),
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
        };
        self.notice = match done {
            Ok(_) => None,
            Err(error) => self.notices.error(crate::app::media_fixes::sentence(&error.message)),
        };
    }
}

/// `text` as a sentence.
pub(super) fn sentence(text: &str) -> String {
    let mut chars = text.trim_end_matches('.').chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).chain(['.']).collect()).unwrap_or_default()
}

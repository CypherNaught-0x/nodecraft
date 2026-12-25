//! The Timeline editor's choice of file for the finished video.
use super::editor_frame::choice;
use crate::controls::MenuRow;
use crate::theme::Tokens;
use nodecraft_graph::Node;
use nodecraft_nodes::video_edit::{FORMAT, MP4, WEBM};
use nodecraft_types::Value;

/// A row with the file type, as the editor's other settings; the newly picked one, if any.
pub(super) fn file_type(ui: &mut egui::Ui, node: &Node, t: &Tokens) -> Option<Value> {
    let current = match node.params.get(FORMAT) {
        Some(Value::Text(text)) if text == MP4 => MP4,
        _ => WEBM,
    };
    let named = |format: &str| if format == MP4 { "MP4 (H.264 and AAC)" } else { "WebM (VP9 and Opus)" };
    let mut picked = None;
    let row = choice(ui, t, "File type", named(current), |ui| {
        for option in [WEBM, MP4] {
            let now = current == option;
            if (MenuRow { name: named(option), chosen: Some(now), ..Default::default() }).show(ui, t).clicked() && !now {
                picked = Some(Value::Text(option.into()));
            }
        }
    });
    let row = row.on_hover_text(
        "WebM comes out the same on every computer. MP4 plays in more editors, phones and websites, and renders on the graphics hardware when your FFmpeg can use it.",
    );
    row.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Render file type"));
    picked
}

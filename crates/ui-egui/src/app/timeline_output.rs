//! The Timeline editor's choice of file for the finished video.
use crate::controls::MenuRow;
use crate::stock::StockChoice as _;
use crate::theme::Tokens;
use nodecraft_graph::Node;
use nodecraft_nodes::video_edit::{FORMAT, MP4, WEBM};
use nodecraft_types::Value;

/// A row with the file type, in the editor's two-column grid; the newly picked one, if any.
pub(super) fn file_type(ui: &mut egui::Ui, node: &Node, t: &Tokens) -> Option<Value> {
    let current = match node.params.get(FORMAT) {
        Some(Value::Text(text)) if text == MP4 => MP4,
        _ => WEBM,
    };
    let named = |format: &str| if format == MP4 { "MP4 (H.264 and AAC)" } else { "WebM (VP9 and Opus)" };
    let mut picked = None;
    ui.label("File type");
    let chosen = egui::ComboBox::from_id_salt("timeline_format").selected_text(named(current)).show_choice(ui, |ui| {
        for option in [WEBM, MP4] {
            let row = MenuRow { name: named(option), chosen: Some(current == option), ..Default::default() };
            if row.show(ui, t).clicked() {
                picked = (current != option).then(|| Value::Text(option.into()));
                ui.close();
            }
        }
    });
    let response = chosen.response.on_hover_text(
        "WebM comes out the same on every computer. MP4 plays in more editors, phones and websites, and renders on the graphics hardware when your FFmpeg can use it.",
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, "Render file type"));
    ui.end_row();
    picked
}

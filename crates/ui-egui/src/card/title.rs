//! The card's title: what it says, and the row that shows and edits it.
use super::*;

/// Automatic titles are derived view data, never written back during rendering.
pub fn title(node: &Node, descriptor: Option<&NodeDescriptor>) -> String {
    // A plugin card whose plugin is missing still knows what it was.
    let lock = descriptor.is_none().then(|| nodecraft_engine::plugin_runtime::PluginLock::of(node)).flatten();
    let fallback = || descriptor.map_or_else(|| lock.as_ref().map_or("Unknown node", |l| l.label.as_str()), |d| d.label.as_str());
    let text = if node.title.trim().is_empty() {
        ["prompt", "text"]
            .into_iter()
            .find_map(|name| match node.params.get(name) {
                Some(Value::Text(text)) => Some(text.as_str()),
                _ => None,
            })
            .unwrap_or_else(fallback)
    } else {
        &node.title
    };
    let prefix = nodecraft_nodes::mention::display_start(text, 256);
    let line = prefix.lines().find(|line| !line.trim().is_empty()).unwrap_or_else(fallback).trim();
    let mut chars = line.chars();
    let mut clipped: String = chars.by_ref().take(64).collect();
    if chars.next().is_some() {
        clipped.push('…');
    }
    clipped
}

/// Shows the title in `row`, or the field that edits it. `response` is the whole card's.
#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut egui::Ui,
    label_rect: Rect,
    node: &Node,
    descriptor: Option<&NodeDescriptor>,
    composes: bool,
    response: &egui::Response,
    zoom: f32,
    editor: &mut EditorState,
    intents: &mut Vec<Intent>,
    t: &Tokens,
) {
    let px = (t.caps_size * zoom).round().max(t.title_min_screen_px);
    if editor.title.as_ref().is_some_and(|draft| draft.original != node.title && draft.text == draft.original) {
        editor.title = None;
    }
    if let Some(draft) = &mut editor.title {
        let edit = egui::TextEdit::singleline(&mut draft.text)
            .id(ui.id().with("title_edit"))
            .font(FontId::monospace(px / zoom))
            .char_limit(4096)
            .hint_text("Automatic title");
        let r = ui.field(|ui| ui.put(label_rect, edit));
        if draft.focus {
            r.request_focus();
            draft.focus = false;
        }
        let owned_focus = r.has_focus() || r.lost_focus() || draft.was_focused;
        let cancel = owned_focus && ui.input(|i| i.key_pressed(egui::Key::Escape));
        let submit = owned_focus && ui.input(|i| i.key_pressed(egui::Key::Enter));
        draft.was_focused = r.has_focus();
        if cancel {
            editor.title = None;
            r.surrender_focus();
        } else if (r.lost_focus() || submit) && draft.text != draft.original {
            intents.push(Intent::Title(draft.text.clone()));
            r.surrender_focus();
        } else if r.lost_focus() {
            editor.title = None;
        }
    } else {
        let label = title(node, descriptor).to_uppercase();
        let label = if editor.hidden_dirty { format!("{label} • UNSAVED") } else { label };
        let r = ui.interact(label_rect, ui.id().with("title"), Sense::click());
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), format!("Rename {label}")));
        crate::focus::ring_if_focused(ui, ui.painter(), &r, label_rect, 0.0, 1.0 / zoom, t);
        let mut job = egui::text::LayoutJob::simple_singleline(label, FontId::monospace(px / zoom), t.text_muted);
        job.wrap = egui::text::TextWrapping { max_width: label_rect.width(), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
        ui.painter().with_clip_rect(label_rect.intersect(ui.clip_rect())).galley(label_rect.left_top(), galley, t.text_muted);
        // Enter on a focused generation card generates; elsewhere it renames, as F2 does.
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let focused = r.has_focus() || response.has_focus();
        if composes && focused && enter {
            intents.push(Intent::Generate);
        } else if r.double_clicked() || focused && (enter || ui.input(|i| i.key_pressed(egui::Key::F2))) {
            editor.title = Some(Draft { original: node.title.clone(), text: node.title.clone(), focus: true, was_focused: false });
        }
        r.on_hover_text("Double-click or press F2 to rename. Clear the title to use the prompt.");
    }
}

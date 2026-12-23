//! The card's title: what it says, and the row that shows and edits it.
use super::*;
use crate::type_roles::Role;

/// Said beside the title while what was typed on the card is neither saved nor on screen.
const UNSAVED: &str = "Not saved";

/// How large a title is in world points: never too small to read on screen, and in whole points, so
/// that zooming doesn't draw every letter anew at each step.
fn title_size(zoom: f32, t: &Tokens) -> f32 {
    (t.body_size * zoom).round().max(t.title_min_screen_px) / zoom
}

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

/// The sign of a card: its own, or that of what it makes.
pub(super) fn sign(node: &Node, descriptor: Option<&NodeDescriptor>) -> crate::icons::Icon {
    use crate::icons::Icon;
    let made = descriptor.map_or(node.outputs.as_slice(), |d| d.outputs.as_slice()).first().map(|port| port.port_type.modality);
    let own = match node.kind.as_str() {
        nodecraft_nodes::element::ID => Some(Icon::Elements),
        nodecraft_nodes::technique::ID => Some(Icon::Technique),
        nodecraft_nodes::export::ID => Some(Icon::Download),
        nodecraft_nodes::folder::ID => Some(Icon::Open),
        nodecraft_nodes::deck::ID => Some(Icon::Document),
        _ => None,
    };
    own.unwrap_or_else(|| match (descriptor, made) {
        (_, Some(made)) => Icon::of(made),
        // A note, whose whole point is its words.
        (Some(_), None) => Icon::Text,
        (None, None) => Icon::File,
    })
}

/// What stands before a card's title: what kind of thing it makes, in the colour of its type.
fn tile(node: &Node, descriptor: Option<&NodeDescriptor>, t: &Tokens) -> crate::controls::Tile<'static> {
    use crate::icons::Icon;
    let made = descriptor.map_or(node.outputs.as_slice(), |d| d.outputs.as_slice()).first().map(|port| port.port_type.modality);
    // Its title row has room to say that it works on something rather than making it from nothing.
    let icon = match sign(node, descriptor) {
        icon if made.is_some_and(|made| icon == Icon::of(made)) && descriptor.is_some_and(|d| d.category == nodecraft_nodes::Category::Action) => Icon::Sliders,
        icon => icon,
    };
    crate::controls::Tile::Kind(icon, made.map_or(t.text_muted, |made| t.wire(made)))
}

/// Says something about the card at the right end of its title row: an icon in its own colour and a
/// word, beside a title that is `size` large. Returns where it begins, which is as far as the title may go.
pub(super) fn state(ui: &egui::Ui, row: Rect, icon: crate::icons::Icon, ink: egui::Color32, word: &str, size: f32, t: &Tokens) -> f32 {
    let mut format = Role::Label.format(t.text);
    format.font_id.size = size * t.label_size / t.body_size;
    format.line_height = None;
    let galley = ui.painter().layout_job(egui::text::LayoutJob::single_section(word.to_owned(), format));
    let left = row.right() - galley.size().x;
    ui.painter().galley(Pos2::new(left, row.center().y - galley.size().y / 2.0), galley, t.text);
    let mark = Rect::from_center_size(Pos2::new(left - t.space_xs - t.icon_small_size / 2.0, row.center().y), Vec2::splat(t.icon_small_size));
    icon.paint(ui.ctx(), ui.painter(), mark, ink, t);
    mark.left() - t.space_s
}

/// What a title row is about.
pub(super) struct Head<'a> {
    pub node: &'a Node,
    pub descriptor: Option<&'a NodeDescriptor>,
    /// Enter on the card generates.
    pub composes: bool,
    pub bypassed: bool,
    pub status: &'a states::Status,
    /// A run that goes on is stopped here.
    pub stop: bool,
    /// Too far out for a title row, the title lies on the card's picture.
    pub on_picture: bool,
    pub zoom: f32,
    /// The colours of a card that isn't see-through, for the word that says why this one is.
    pub solid: &'a Tokens,
}

/// Shows the title in `row`, or the field that edits it, with the card's tile before it and its state
/// after it where there is a title row (`framed`). `response` is the whole card's. Returns the title's
/// own, unless it is being edited.
#[allow(clippy::too_many_arguments)]
pub(super) fn show(
    ui: &mut egui::Ui,
    row: Rect,
    framed: bool,
    head: Head<'_>,
    response: &egui::Response,
    editor: &mut EditorState,
    intents: &mut Vec<Intent>,
    t: &Tokens,
) -> Option<egui::Response> {
    let Head { node, descriptor, composes, bypassed, status, stop, on_picture, zoom, solid } = head;
    let size = if framed { title_size(zoom, t) } else { poster::NAME / zoom };
    let mut row = row;
    if framed {
        let place = Rect::from_center_size(Pos2::new(row.left() + t.space_s + t.card_tile / 2.0, row.center().y), Vec2::splat(t.card_tile));
        let tile = tile(node, descriptor, t);
        if bypassed {
            tile.outline(ui, place, t)
        } else {
            tile.paint(ui, place, false, t)
        }
        row.min.x = place.right() + t.space_s;
        row.max.x -= t.space_m;
    }
    if editor.title.as_ref().is_some_and(|draft| draft.original != node.title && draft.text == draft.original) {
        editor.title = None;
    }
    if let Some(draft) = &mut editor.title {
        let edit = egui::TextEdit::singleline(&mut draft.text)
            .id(ui.id().with("title_edit"))
            .font(FontId::proportional(size))
            .char_limit(4096)
            .hint_text("Automatic title");
        let r = ui.field(|ui| ui.put(row.shrink2(Vec2::new(0.0, t.space_xs)), edit));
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
        None
    } else {
        let label = title(node, descriptor);
        // The whole row is the title to a pointer, whatever stands at its right.
        let r = ui.interact(row, ui.id().with("title"), Sense::click());
        let mut name = format!("Rename {label}");
        for word in [(bypassed, bypass::BYPASSED), (editor.hidden_dirty, UNSAVED)].into_iter().filter_map(|(so, word)| so.then_some(word)) {
            name.push_str(", ");
            name.push_str(&word.to_lowercase());
        }
        r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &name));
        let mut room = row;
        if framed {
            room.max.x = states::marks(ui, room, status, stop, size, zoom, intents, t);
        }
        if framed && bypassed {
            room.max.x = state(ui, room, crate::icons::Icon::Bypass, solid.text, bypass::BYPASSED, size, solid);
        }
        if editor.hidden_dirty && zoom >= poster::NAME_MIN_ZOOM {
            room.max.x = state(ui, room, crate::icons::Icon::Warning, t.stale, UNSAVED, size, t);
        }
        let ink = if on_picture {
            t.chip_text
        } else if bypassed {
            t.text_muted
        } else {
            t.text
        };
        let mut format = Role::Name.weight(600.0).format(ink);
        format.font_id.size = size;
        // Its own line: the row it is centred in is what gives it room.
        format.line_height = None;
        let mut job = egui::text::LayoutJob::single_section(label, format);
        job.wrap = egui::text::TextWrapping { max_width: room.width().max(0.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
        // No letters where they would only be specks.
        let shown = if zoom < poster::NAME_MIN_ZOOM {
            room
        } else {
            let galley = ui.painter().layout_job(job);
            let shown = Rect::from_min_size(Pos2::new(room.left(), room.center().y - galley.size().y / 2.0), galley.size());
            ui.painter().galley(shown.min, galley, ink);
            shown
        };
        crate::focus::ring_if_focused(ui, ui.painter(), &r, shown, f32::from(t.key_radius), 1.0 / zoom, t);
        // Enter on a focused generation card generates; elsewhere it renames, as F2 does.
        let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
        let focused = r.has_focus() || response.has_focus();
        if composes && focused && enter {
            intents.push(Intent::Generate);
        } else if r.double_clicked() || focused && (enter || ui.input(|i| i.key_pressed(egui::Key::F2))) {
            editor.title = Some(Draft { original: node.title.clone(), text: node.title.clone(), focus: true, was_focused: false });
        }
        // What stands at the right end explains itself.
        let elsewhere = r.hover_pos().is_some_and(|at| at.x > room.right());
        Some(if elsewhere { r } else { r.on_hover_text("Double-click or press F2 to rename. Clear the title to use the prompt.") })
    }
}

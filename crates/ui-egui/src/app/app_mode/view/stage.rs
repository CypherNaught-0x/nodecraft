//! The results: what the run does now, the one looked at, large, with what can be done with it, and all the
//! others as tiles.
use super::super::Ask;
use super::super::results::{Kind, Loaded, Piece, Shown, piece_name, pieces};
use super::{View, beside, margins, section, tiles_in_row};
use crate::app::viewer::Spot;
use crate::card::Intent;
use crate::card::states::{self, Act};
use crate::controls::{self, Look, Size};
use crate::feedback;
use crate::history::{self, HistoryIntent};
use crate::icons::Icon;
use crate::preview::Preview;
use crate::theme::Tokens;
use crate::type_roles::Role;
use crate::video::{VideoView, clock};
use egui::{Rect, Sense, Vec2};
use nodecraft_graph::{Generation, Missing};
use nodecraft_types::Value;

/// The most of a text that is laid out here; Copy takes all of it.
const WORDS: usize = 64 * 1024;
/// How far the arrow keys turn a 3D model, as parts of a drag across it.
const TURN: f32 = 0.13;
/// How much nearer + and − bring it.
const NEARER: f32 = 1.2;
/// How far the arrow keys scroll a text, in lines.
const LINES: f32 = 3.0;

/// How large a result is shown at most in a window `size` large.
pub(in crate::app::app_mode) fn stage_room(size: Vec2, t: &Tokens) -> Vec2 {
    let (margin, pad) = margins(size, t);
    // The form's head and its foot.
    let tall = size.y - (t.control_height + pad * 2.0) * 2.0;
    match beside(size, t) {
        // All that is said of it stays in sight with it.
        Some(left) => Vec2::new(size.x - left - margin * 2.0, (tall - t.app_thumbnail * 1.75).max(t.app_thumbnail)),
        None => Vec2::new((size.x - margin * 2.0).min(t.app_form_width), (tall * 0.6).max(t.app_thumbnail)),
    }
    .max(Vec2::splat(1.0))
}

/// Where a picture of this `shape` goes in a place `room` large, how tall it makes that, and how large it is
/// in it. A tiny one isn't blown up to all of it.
fn fitted(shape: [u32; 2], room: Vec2, ppp: f32, t: &Tokens) -> Vec2 {
    let shape = Vec2::new(shape[0].max(1) as f32, shape[1].max(1) as f32);
    let most = (shape.max_elem() * 2.0 / ppp.max(0.1)).max(t.app_thumbnail * 2.0) / shape.max_elem();
    shape * (room.x / shape.x).min(room.y / shape.y).min(most)
}

/// Whether `text` begins with letters that are read from the right.
fn from_the_right(text: &str) -> bool {
    let strong = |c: char| c.is_alphabetic();
    text.chars()
        .take(1000)
        .find(|c| strong(*c))
        .is_some_and(|c| matches!(u32::from(c), 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x1_0800..=0x1_0FFF | 0x1_E800..=0x1_EFFF))
}

fn end_with_stop(text: &str) -> String {
    let text = text.trim();
    if text.ends_with(['.', '!', '?', '…']) { text.to_owned() } else { format!("{text}.") }
}

impl View<'_> {
    /// Everything about the results. `first`: it is the first part of what it stands in.
    pub(super) fn result(&mut self, ui: &mut egui::Ui, first: bool, asks: &mut Vec<Ask>) {
        let t = self.t;
        let node = self.results.node;
        let top = ui.cursor().top();
        section(ui, t, "Result", first);
        ui.spacing_mut().item_spacing.x = t.space_s;
        if std::mem::take(&mut self.app.stage.reveal) {
            let head = Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
            ui.scroll_to_rect_animation(head, Some(egui::Align::TOP), egui::style::ScrollAnimation::none());
        }
        let room = stage_room(ui.ctx().content_rect().size(), t).min(Vec2::new(ui.available_width(), f32::INFINITY));
        let result = self.app.stage.result(node);
        // Whether the run it tells about made it: one can end short of all it was asked for, and still leave a result.
        let made = result.map(|result| self.results.made.contains(&result.id));
        let said = self.run(ui, room, made, asks);
        let Some(result) = result else {
            if !said {
                controls::note(ui, t, "Run it to see results here.");
            }
            return;
        };
        self.looked_at(ui, result, room, asks);
        if node.history.len() > 1 {
            ui.add_space(t.space_s);
            section(ui, t, &format!("Results ({})", node.history.len()), false);
            self.all(ui, result);
        }
    }

    /// What the node's run does, how it ended, or what is wrong with its result, and the way on. Returns
    /// whether there was anything to say. `made`: whether the result below, if there is one, is of that run.
    fn run(&mut self, ui: &mut egui::Ui, room: Vec2, made: Option<bool>, asks: &mut Vec<Ask>) -> bool {
        use states::Kind as Mark;
        let t = self.t;
        let said = self.results.said;
        let word = said.marks.first();
        if let Some(going) = &said.going {
            let words = word.map_or("Running", |mark| mark.said.as_ref());
            let stop = controls::button("Stop").icon(Icon::Stop).name(states::STOP).enabled((!going.stoppable).then_some("It was asked to stop"));
            let high = Vec2::new(ui.available_width(), t.control_height);
            ui.allocate_ui_with_layout(high, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = t.space_s;
                if stop.show(ui, t).on_hover_text(states::STOP_ABOUT).clicked() {
                    asks.push(Ask::State(Act::Stop));
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    controls::turning(ui, t);
                    ui.add(egui::Label::new(Role::Body.text(words, t.text)).truncate());
                });
            });
            if let Some(share) = going.share {
                ui.add_space(t.space_xs);
                controls::progress(ui, t, share);
            }
            let cost = going.cost.price().words();
            let about: Vec<&str> = said.note.as_deref().filter(|note| !words.contains(note)).into_iter().chain(cost.as_deref()).collect();
            if !about.is_empty() {
                ui.add_space(t.space_xs);
                controls::note(ui, t, &about.join(" · "));
            }
            if let Some(picture) = self.results.picture {
                ui.add_space(t.space_s);
                let (area, response) = ui.allocate_exact_size(Vec2::new(room.x, room.y * 0.6), Sense::hover());
                response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Image, true, "The picture so far"));
                let (stage, previews) = (&mut self.app.stage, &mut *self.media.previews);
                crate::app::card_states::sketch(ui, &mut stage.sketches, previews, self.results.node.id, picture, area, 1.0, t);
            }
            if let Some(made) = made {
                ui.add_space(t.space_s);
                controls::note(ui, t, if made { "The result below is what this run has made so far." } else { "The result below is from before this run." });
            }
            ui.add_space(t.space_m);
            return true;
        }
        if let Some(message) = &said.message {
            let (icon, color) = match word.map(|mark| mark.kind) {
                Some(Mark::Stopped) => (Icon::Stop, t.text_muted),
                Some(Mark::Held) => (Icon::Wallet, t.stale),
                _ => (Icon::Error, t.danger),
            };
            let title = feedback::sign(ui, t, icon, color, end_with_stop(&message.title));
            if icon == Icon::Error {
                // No notice tells it, so this is what a screen reader announces.
                ui.ctx().accesskit_node_builder(title.id, |node| node.set_live(egui::accesskit::Live::Assertive));
            }
            controls::note(ui, t, &message.about);
            ui.add_space(t.space_s);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(t.space_s);
                if let Some((words, about, act, why_not)) = message.main
                    && controls::button(words).enabled(why_not.or(self.results.locked)).show(ui, t).on_hover_text(about).clicked()
                {
                    asks.push(Ask::State(act));
                }
                if let Some(more) = message.more {
                    let words = if more == Act::Details { states::SHOW_DETAILS } else { "Show in the queue" };
                    if controls::button(words).look(Look::Quiet).show(ui, t).on_hover_text("Goes back to the canvas").clicked() {
                        asks.push(Ask::State(more));
                    }
                }
            });
            if let Some(made) = made {
                ui.add_space(t.space_s);
                // What waits to be kept says nothing about how the last run ended, nor is it what is below.
                let keeps = matches!(message.main, Some((_, _, Act::Keep(_), _)));
                let below = match (word.map(|mark| mark.kind), made) {
                    (Some(Mark::Held), _) if keeps => "The result below is another one.",
                    // What the next run uses is in no result yet.
                    (Some(Mark::Held), _) => "The result below was made without it.",
                    (_, true) => "What it did finish is below.",
                    (_, false) => "The result below is from an earlier run.",
                };
                controls::note(ui, t, below);
            }
            ui.add_space(t.space_m);
            return true;
        }
        let wrong = said.marks.iter().find(|mark| matches!(mark.kind, Mark::Stale | Mark::Unchecked | Mark::Drifted(_)));
        if let Some(mark) = wrong.filter(|_| made.is_some()) {
            let (icon, color, words) = match mark.kind {
                Mark::Stale => {
                    let changed = said.note.as_deref().map(|note| format!(" {}", end_with_stop(note))).unwrap_or_default();
                    (Icon::Retry, t.stale, format!("Out of date.{changed} Run it again for a result that fits the form."))
                }
                Mark::Drifted(true) => (Icon::Error, t.danger, end_with_stop(&mark.said)),
                _ => (Icon::Warning, t.stale, format!("{} {}", end_with_stop(&mark.said), end_with_stop(&mark.about))),
            };
            feedback::sign(ui, t, icon, color, words);
            ui.add_space(t.space_m);
            return true;
        }
        false
    }

    /// The result looked at: which of its pieces, that piece, and what can be done with it.
    fn looked_at(&mut self, ui: &mut egui::Ui, result: &Generation, room: Vec2, asks: &mut Vec<Ask>) {
        let t = self.t;
        let node = self.results.node;
        let count = node.history.len();
        let used = node.active == Some(result.id);
        if count > 1 {
            let at = node.history.iter().position(|other| other.id == result.id).map_or(0, |n| n.saturating_add(1));
            let words = format!("Result {at} of {count}{}", if used { ", in use" } else { "" });
            ui.label(Role::Name.weight(500.0).text(words, t.text));
            ui.add_space(t.space_xs);
        }
        if let Some(incomplete) = &result.incomplete {
            feedback::remark(ui, t, feedback::Tone::Warning, missing(incomplete.missing.iter().map(|missing| missing.why)));
            ui.add_space(t.space_s);
        }
        let all = pieces(node, result);
        let shown = self.results.shown.take().filter(|shown| shown.at < all.len());
        let Some((shown, piece)) = shown.and_then(|shown| all.get(shown.at).copied().map(|piece| (shown, piece))) else {
            controls::note(ui, t, "This result is empty.");
            ui.add_space(t.space_s);
            self.actions(ui, result, &all, None, false, asks);
            return;
        };
        if all.len() > 1 {
            self.steps(ui, result, &all, shown.at, room);
            ui.add_space(t.space_s);
        }
        let kind = Kind::of(piece.value);
        let (at, gone, trouble) = (shown.at, shown.gone, shown.loaded.trouble());
        ui.push_id(("piece", result.id, at), |ui| self.stage(ui, result, piece, kind, shown, room, asks));
        ui.add_space(t.space_xs);
        controls::note(ui, t, &about(kind, piece));
        if gone {
            ui.add_space(t.space_xs);
            feedback::remark(ui, t, feedback::Tone::Warning, "Its file is missing from the project. Run again to make a new one, or look at another result.");
        } else if let Some(trouble) = trouble {
            ui.add_space(t.space_xs);
            let settings = trouble.contains("Media tools") && !cfg!(target_arch = "wasm32");
            if settings {
                feedback::remark(ui, t, feedback::Tone::Warning, "It takes FFmpeg to play this here. The file itself is kept and can be exported.");
                ui.add_space(t.space_xs);
                if controls::button("Set up media tools…").show(ui, t).on_hover_text("Opens Settings over the form").clicked() {
                    asks.push(Ask::Tools);
                }
            } else {
                controls::note(ui, t, "The file itself is kept. Export it to open it in another app.");
            }
        } else if kind == Kind::File {
            ui.add_space(t.space_xs);
            controls::note(ui, t, "Files of this kind can't be shown here. Export it to open it in another app.");
        }
        ui.add_space(t.space_s);
        self.actions(ui, result, &all, Some((at, piece, kind)), gone, asks);
    }

    /// The way through the pieces of a result: which one this is, the one before and after it, and all of them.
    fn steps(&mut self, ui: &mut egui::Ui, result: &Generation, all: &[Piece<'_>], at: usize, room: Vec2) {
        let t = self.t;
        let mut go = None;
        let name = all.get(at).map(|piece| piece_name(&self.app.stage, self.results.node, result.id, piece)).unwrap_or_default();
        let high = Vec2::new(ui.available_width(), t.control_height);
        ui.allocate_ui_with_layout(high, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = t.space_xs;
            let first = (at == 0).then_some("This is the first one");
            if controls::tool_button(ui, t, Icon::Left, "Previous in this result", None, "What else this run made", first).clicked() {
                go = at.checked_sub(1);
            }
            let last = (at.saturating_add(1) >= all.len()).then_some("This is the last one");
            if controls::tool_button(ui, t, Icon::Right, "Next in this result", None, "What else this run made", last).clicked() {
                go = Some(at.saturating_add(1));
            }
            let place = format!("{} of {}", at.saturating_add(1), all.len());
            let words = if name.is_empty() { place } else { format!("{place} · {name}") };
            ui.add(egui::Label::new(Role::Name.text(&words, t.text)).truncate()).on_hover_text(words);
        });
        if let Some(go) = go {
            self.app.stage.go_to(go);
            ui.ctx().request_repaint();
        }
        // A low window keeps its room for the piece itself.
        if room.y <= t.app_thumbnail {
            return;
        }
        let mut go = None;
        ui.add_space(t.space_xs);
        // Those beside it, as many as there is room for: a way to scroll them would keep the form from it.
        let side = t.app_thumbnail / 2.0;
        let fit = ((ui.available_width() + t.space_xs) / (side + t.space_xs)).floor().max(1.0) as usize;
        let near = history::window(all.len(), Some(at), fit);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_xs;
            for (n, piece) in all.iter().enumerate().take(near.end).skip(near.start) {
                let kind = Kind::of(piece.value);
                let name = piece_name(&self.app.stage, self.results.node, result.id, piece);
                let mut said = format!("{} of {}, {}", n.saturating_add(1), all.len(), kind.said());
                if !name.is_empty() {
                    said = format!("{said}, {name}");
                }
                if ui.push_id(("piece", n), |ui| self.tile(ui, side, Some(piece.value), &said, Some(n == at))).inner.on_hover_text(&said).clicked() {
                    go = Some(n);
                }
            }
        });
        if let Some(go) = go {
            self.app.stage.go_to(go);
            ui.ctx().request_repaint();
        }
    }

    /// The piece itself, shown, played or read.
    #[allow(clippy::too_many_arguments)]
    fn stage(&mut self, ui: &mut egui::Ui, result: &Generation, piece: Piece<'_>, kind: Kind, shown: Shown, room: Vec2, asks: &mut Vec<Ask>) {
        let t = self.t;
        let ppp = ui.ctx().pixels_per_point();
        let radius = f32::from(t.control_radius);
        let known = piece.asset().and_then(|asset| Some([asset.meta.width?, asset.meta.height?]));
        let mut intents = Vec::new();
        match shown.loaded {
            Loaded::Picture(picture) => {
                let shape = match picture {
                    Preview::Ready { source_size, .. } => Some(source_size),
                    _ => known,
                };
                let size = shape.map_or(Vec2::splat(t.app_thumbnail), |shape| fitted(shape, room, ppp, t));
                let (area, _) = ui.allocate_exact_size(Vec2::new(room.x, size.y.max(t.control_height)), Sense::hover());
                ui.painter().rect_filled(area, radius, t.prompt_fill);
                match picture {
                    Preview::Ready { .. } => {
                        crate::card::show_tile_image(ui, Rect::from_center_size(area.center(), size), radius, &picture, t);
                        // "View larger" is what the keyboard has for it.
                        let open = ui.interact(area, ui.id().with("open"), Sense::CLICK).on_hover_cursor(egui::CursorIcon::ZoomIn);
                        if open.clicked() {
                            asks.push(self.open(result, shown.at, piece, kind));
                        }
                    }
                    Preview::Pending => blank(ui, area, kind, "Loading…", t),
                    Preview::Unavailable(why) => blank(ui, area, kind, why, t),
                }
            }
            Loaded::Video(view) => {
                let controls = crate::card::video_controls(t);
                let shape = if let VideoView::Frame { size, .. } = &view { Some(*size) } else { known };
                let low = room - Vec2::new(0.0, controls);
                let tall = shape.map_or(t.app_thumbnail, |shape| fitted(shape, low, ppp, t).y).max(t.app_thumbnail / 2.0);
                let (area, _) = ui.allocate_exact_size(Vec2::new(room.x, tall + controls), Sense::hover());
                crate::card::show_video(ui, area, &view, &mut intents, t);
            }
            Loaded::Sound(view) => {
                let (area, _) = ui.allocate_exact_size(Vec2::new(room.x, t.app_thumbnail.min(room.y)), Sense::hover());
                crate::card::show_audio(ui, area, &view, 0.0, &mut intents, t);
            }
            Loaded::Model(preview) => {
                let (area, _) = ui.allocate_exact_size(Vec2::new(room.x, room.y.min(room.x * 0.75)), Sense::hover());
                let own = Tokens { card_radius: t.control_radius, canvas_bg: t.prompt_fill, ..*t };
                let ready = matches!(preview, crate::mesh_view::MeshPreview::Ready { .. });
                let view = &mut self.app.stage.mesh;
                let card = crate::mesh_view::CardMesh { preview, view, gpu: self.media.gpu, captures: false };
                let response = crate::mesh_view::show(ui, area, 1.0, card, &own);
                controls::ring_inside(ui, &response, area, radius, t);
                if ready && response.has_focus() {
                    let arrows = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
                    ui.memory_mut(|m| m.set_focus_lock_filter(response.id, arrows));
                    let before = view.orbit;
                    for (key, x, y) in [
                        (egui::Key::ArrowLeft, 1.0, 0.0),
                        (egui::Key::ArrowRight, -1.0, 0.0),
                        (egui::Key::ArrowUp, 0.0, -1.0),
                        (egui::Key::ArrowDown, 0.0, 1.0),
                    ] {
                        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                            view.orbit = view.orbit.turned(x * TURN * std::f32::consts::PI, y * TURN * std::f32::consts::PI);
                        }
                    }
                    for (key, by) in [(egui::Key::Plus, NEARER), (egui::Key::Equals, NEARER), (egui::Key::Minus, 1.0 / NEARER)] {
                        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                            view.orbit = view.orbit.zoomed(by);
                        }
                    }
                    if view.orbit != before {
                        ui.ctx().request_repaint();
                    }
                }
                if ready {
                    response.on_hover_text("Drag it or use the arrow keys to turn it, + and − to come nearer");
                }
            }
            Loaded::Plain => match piece.value {
                Value::Text(text) => words(ui, text, room, t),
                Value::Media(_) => {
                    let (area, _) = ui.allocate_exact_size(Vec2::new(room.x, t.app_thumbnail.min(room.y)), Sense::hover());
                    ui.painter().rect_filled(area, radius, t.prompt_fill);
                    blank(ui, area, kind, kind.word(), t);
                }
                other => words(ui, &crate::app::batch_review::short_label(other), room, t),
            },
        }
        asks.extend(intents.into_iter().filter_map(|intent| match intent {
            Intent::Video(intent) => Some(Ask::Video(intent)),
            Intent::Audio(intent) => Some(Ask::Audio(intent)),
            _ => None,
        }));
    }

    /// Opens a picture or a PDF over the form.
    fn open(&self, result: &Generation, at: usize, piece: Piece<'_>, kind: Kind) -> Ask {
        match piece.asset().filter(|_| kind == Kind::Pdf) {
            Some(asset) => Ask::Read(asset.clone()),
            None => Ask::View(Spot { node: self.results.node.id, result: Some(result.id), at }),
        }
    }

    /// What can be done with a result, and with the piece of it that is shown.
    fn actions(&mut self, ui: &mut egui::Ui, result: &Generation, all: &[Piece<'_>], piece: Option<(usize, Piece<'_>, Kind)>, gone: bool, asks: &mut Vec<Ask>) {
        const OTHER: &str = "This result was made for different outputs than the card has now";
        let t = self.t;
        let node = self.results.node;
        let locked = self.results.locked;
        let generation = result.id;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = Vec2::splat(t.space_s);
            let button = |ui: &mut egui::Ui, icon: Icon, words: &str, look: Look, why_not: Option<&str>, about: &str| {
                controls::button(words).icon(icon).look(look).size(Size::Card).enabled(why_not).show(ui, t).on_hover_text(about).clicked()
            };
            let lost = gone.then_some("Its file is missing");
            if node.active != Some(generation)
                && button(ui, Icon::Check, "Use this result", Look::Secondary, locked, "Makes it the one its card shows and what comes after it reads")
            {
                asks.push(Ask::Result(HistoryIntent::Select(generation)));
            }
            if let Some((at, piece, kind)) = piece {
                let port = piece.port_name();
                let other = port.is_none().then_some(OTHER);
                let larger = match kind {
                    Kind::Picture => Some(("View larger", "Zoom into it, and compare it with others")),
                    Kind::Pdf => Some(("Read", "Opens all its pages over the form")),
                    _ => None,
                };
                if let Some((words, about)) = larger
                    && button(ui, Icon::Expand, words, Look::Secondary, lost, about)
                {
                    asks.push(self.open(result, at, piece, kind));
                }
                if let Some(asset) = piece.asset() {
                    let name = history::suggested_name(asset.mime.essence());
                    if button(ui, Icon::Download, "Export…", Look::Secondary, lost.or(other), "Save this result to a file") {
                        asks.push(Ask::Result(HistoryIntent::Export { generation, port: port.clone(), item: piece.item, name }));
                    }
                }
                // Copying and sending count what is in a batch's items, not what is in those.
                let item = match (piece.item, piece.port.and_then(|port| node.outputs.iter().position(|other| other.name == port.name))) {
                    (None, _) => Some(None),
                    (Some(_), Some(output)) => match result.outputs.get(output) {
                        Some(Value::List(items)) => nodecraft_engine::history_cmds::list_items(items, !result.items.is_empty())
                            .position(|value| std::ptr::eq(value, piece.value))
                            .map(Some),
                        _ => None,
                    },
                    _ => None,
                };
                let other = other.or(item.is_none().then_some("It is in a list within a list"));
                let item = item.flatten();
                let copies =
                    kind == Kind::Text || kind == Kind::Picture && piece.port.is_some_and(|port| port.port_type.modality == nodecraft_types::Modality::Image);
                if copies && button(ui, Icon::Copy, "Copy", Look::Secondary, lost.or(other), "Puts it on the clipboard") {
                    asks.push(Ask::Result(HistoryIntent::Copy { generation, port: port.clone(), item }));
                }
                let why_not = locked.or(lost).or(other);
                if button(ui, Icon::Plus, "Send to canvas", Look::Secondary, why_not, "Add this result to the canvas as its own card") {
                    asks.push(Ask::Result(HistoryIntent::Extract { generation, port: port.clone(), item }));
                }
                if button(ui, Icon::Info, "Details", Look::Quiet, None, history::DETAILS_ABOUT) {
                    asks.push(Ask::Result(HistoryIntent::Details { generation, port, item }));
                }
            } else if button(ui, Icon::Info, "Details", Look::Quiet, None, history::DETAILS_ABOUT) {
                asks.push(Ask::Result(HistoryIntent::Details { generation, port: None, item: None }));
            }
            let files = || all.iter().filter_map(|piece| Some((piece.port_name()?, piece.item, piece.asset()?)));
            if files().nth(1).is_some() && button(ui, Icon::Download, "Export all…", Look::Quiet, None, "Save every file of this result") {
                let files = files().map(|(port, item, asset)| (Some(port), item, history::suggested_name(asset.mime.essence())));
                asks.push(Ask::ExportAll(generation, files.collect()));
            }
        });
    }

    /// Every result, the newest first. A press looks at one; which one its card uses stays.
    fn all(&mut self, ui: &mut egui::Ui, looked: &Generation) {
        /// From here on only those near what is in sight are drawn.
        const MANY: usize = 60;
        let t = self.t;
        let node = self.results.node;
        let count = node.history.len();
        let gap = t.space_m;
        let columns = tiles_in_row(ui, t, gap);
        let rows = count.div_ceil(columns);
        let step = t.app_thumbnail + gap;
        let (all, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), step * rows as f32 - gap), Sense::hover());
        let near = ui.clip_rect().expand2(Vec2::new(0.0, step * 2.0));
        let mut look = None;
        for (n, (at, result)) in node.history.iter().enumerate().rev().enumerate() {
            let corner = all.min + Vec2::new(step * (n % columns) as f32, step * (n / columns) as f32);
            let place = Rect::from_min_size(corner, Vec2::splat(t.app_thumbnail));
            if count > MANY && !near.intersects(place) {
                continue;
            }
            let used = node.active == Some(result.id);
            let inside = pieces(node, result);
            // What there is a picture of says most.
            let pictured = inside.iter().find(|piece| matches!(Kind::of(piece.value), Kind::Picture | Kind::Video | Kind::Pdf));
            let value = pictured.or(inside.first()).map(|piece| piece.value);
            let kind = value.map_or("empty", |value| Kind::of(value).said());
            let more = if inside.len() > 1 { format!(", {} in all", inside.len()) } else { String::new() };
            let said = format!("Result {} of {count}, {kind}{more}{}", at.saturating_add(1), if used { ", in use" } else { "" });
            let mut child = ui.new_child(egui::UiBuilder::new().id_salt(("result", result.id)).max_rect(place));
            let response = self.tile(&mut child, t.app_thumbnail, value, &said, Some(result.id == looked.id));
            if used {
                let side = Vec2::splat(t.icon_size + t.space_xs);
                let corner = Rect::from_min_size(place.min + Vec2::splat(t.space_xs), side);
                ui.painter().rect_filled(corner, t.control_radius, t.panel_fill);
                Icon::Check.paint(ui.ctx(), ui.painter(), Rect::from_center_size(corner.center(), Vec2::splat(t.icon_size)), t.text, t);
            }
            if response.on_hover_text(&said).clicked() {
                look = Some(result.id);
            }
        }
        if let Some(look) = look {
            self.app.stage.look_at(look);
            ui.ctx().request_repaint();
        }
    }

    /// A square `side` across showing `value`: its picture, the start of its text, or what it is in a word.
    /// `lit`: whether it is the one of several that is looked at, where one is chosen by a press.
    pub(super) fn tile(&mut self, ui: &mut egui::Ui, side: f32, value: Option<&Value>, name: &str, lit: Option<bool>) -> egui::Response {
        let t = self.t;
        let sense = if lit.is_some() { Sense::click() } else { Sense::hover() };
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), sense);
        response.widget_info(|| match lit {
            Some(lit) => egui::WidgetInfo::selected(egui::WidgetType::Button, ui.is_enabled(), lit, name),
            None => egui::WidgetInfo::labeled(egui::WidgetType::Image, true, name),
        });
        if !ui.is_rect_visible(rect) {
            return response;
        }
        let radius = f32::from(t.control_radius);
        ui.painter().rect_filled(rect, radius, t.prompt_fill);
        let small = value.and_then(|value| self.media.small(ui.ctx(), value, side));
        match (small, value) {
            (Some(Preview::Ready { texture, size, .. }), _) => {
                let room = rect.shrink(t.stroke_hairline);
                let size = Vec2::new(size[0].max(1) as f32, size[1].max(1) as f32);
                let picture = Rect::from_center_size(rect.center(), size * (room.width() / size.x).min(room.height() / size.y));
                egui::Image::new((texture, picture.size())).corner_radius(t.control_radius).paint_at(ui, picture);
            }
            (_, Some(Value::Text(text))) if !text.trim().is_empty() => {
                let inner = rect.shrink(if side < t.app_thumbnail { t.space_xs } else { t.space_s });
                let mut job = egui::text::LayoutJob::single_section(text.trim_start().chars().take(t.preview_chars).collect(), Role::Hint.format(t.text));
                let lines = (inner.height() / Role::Hint.line_height()).floor() as usize;
                job.wrap = egui::text::TextWrapping { max_width: inner.width(), max_rows: lines.max(1), ..Default::default() };
                let words = ui.painter().layout_job(job);
                ui.painter().galley(inner.min, words, t.text);
            }
            // Its name is said beside it; here it would be cut in pieces.
            (_, Some(value)) if side < t.app_thumbnail => {
                let place = Rect::from_center_size(rect.center(), Vec2::splat(t.icon_large_size));
                Kind::of(value).icon().paint(ui.ctx(), ui.painter(), place, t.text_muted, t);
            }
            (_, Some(value)) => blank(ui, rect, Kind::of(value), Kind::of(value).word(), t),
            (_, None) => blank(ui, rect, Kind::Other, "Empty", t),
        }
        let stroke = if lit == Some(true) {
            egui::Stroke::new(t.stroke_strong, t.accent)
        } else if lit.is_some() && response.contains_pointer() {
            egui::Stroke::new(t.stroke_hairline, t.card_stroke_hover)
        } else {
            egui::Stroke::new(t.stroke_hairline, t.hairline)
        };
        ui.painter().rect_stroke(rect, radius, stroke, egui::StrokeKind::Inside);
        if lit.is_some() {
            controls::ring_inside(ui, &response, rect, radius, t);
        }
        response
    }
}

/// An icon and a few words in the place of what can't be seen.
fn blank(ui: &egui::Ui, area: Rect, kind: Kind, words: &str, t: &Tokens) {
    crate::card::nothing(ui.ctx(), &ui.painter().with_clip_rect(area.intersect(ui.clip_rect())), area, kind.icon(), words, 0.0, t);
}

/// "Two items aren't here", and why.
fn missing(whys: impl Iterator<Item = Missing>) -> String {
    let (mut failed, mut stopped) = (0usize, 0usize);
    for why in whys {
        match why {
            Missing::Failed => failed = failed.saturating_add(1),
            Missing::Cancelled => stopped = stopped.saturating_add(1),
        }
    }
    let mut parts = Vec::new();
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    if stopped > 0 {
        parts.push(format!("{stopped} stopped"));
    }
    format!("Not all items have a result: {}. Run again to make what is missing; the price is shown first.", parts.join(", "))
}

/// What the piece is, and how large or long.
fn about(kind: Kind, piece: Piece<'_>) -> String {
    let mut words = vec![kind.word().to_owned()];
    if let Some(asset) = piece.asset() {
        let meta = &asset.meta;
        words.extend(meta.width.zip(meta.height).map(|(w, h)| format!("{w} × {h}")));
        words.extend(meta.duration_ms.map(|ms| clock(ms.saturating_mul(1000))));
        words.extend(meta.page_count.map(|pages| if pages == 1 { "1 page".to_owned() } else { format!("{pages} pages") }));
        words.extend(meta.triangles.map(|triangles| format!("{triangles} triangles")));
    } else if let Value::Text(text) = piece.value
        && text.len() > WORDS
    {
        words.push("only its beginning is shown; Copy takes all of it".to_owned());
    }
    words.join(" · ")
}

/// A text to read and to select from, with a bar of its own when it is long.
fn words(ui: &mut egui::Ui, text: &str, room: Vec2, t: &Tokens) {
    if text.trim().is_empty() {
        controls::note(ui, t, "The text is empty.");
        return;
    }
    let shown = text.get(..text.floor_char_boundary(WORDS)).unwrap_or(text);
    let side = if from_the_right(shown) { egui::Align::Max } else { egui::Align::Min };
    let frame = egui::Frame::NONE.fill(t.prompt_fill).corner_radius(t.control_radius).inner_margin(t.space_m).show(ui, |ui| {
        let tall = (room.y - t.space_m * 2.0).max(t.control_height);
        ui.set_width(ui.available_width());
        egui::ScrollArea::vertical().id_salt("words").max_height(tall).min_scrolled_height(tall).auto_shrink([false, true]).show(ui, |ui| {
            ui.with_layout(egui::Layout::top_down(side), |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(Role::Body.text(shown, t.text)).wrap().selectable(true));
            });
        })
    });
    let (area, mut scroll) = (frame.response.rect, frame.inner);
    let more = scroll.content_size.y - scroll.inner_rect.height();
    if more <= 0.5 {
        return;
    }
    // The keyboard scrolls it. It takes no press, so that words can be selected.
    let reader = ui.interact(area, ui.id().with("reader"), Sense::FOCUSABLE);
    reader.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Long text, scrolls with the arrow keys"));
    controls::ring_inside(ui, &reader, area, f32::from(t.control_radius), t);
    if !reader.has_focus() {
        return;
    }
    ui.memory_mut(|m| m.set_focus_lock_filter(reader.id, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
    let (line, page) = (Role::Body.line_height() * LINES, scroll.inner_rect.height() * 0.9);
    let mut by = 0.0;
    for (key, step) in [
        (egui::Key::ArrowDown, line),
        (egui::Key::ArrowUp, -line),
        (egui::Key::PageDown, page),
        (egui::Key::PageUp, -page),
        (egui::Key::Home, f32::NEG_INFINITY),
        (egui::Key::End, f32::INFINITY),
    ] {
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
            by = step;
        }
    }
    if by != 0.0 {
        scroll.state.offset.y = (scroll.state.offset.y + by).clamp(0.0, more);
        scroll.state.store(ui.ctx(), scroll.id);
        ui.ctx().request_repaint();
    }
}

/// Whether words are read from the right, for tests.
#[cfg(test)]
mod tests {
    #[test]
    fn words_are_read_from_the_side_of_their_first_letter() {
        for (text, right) in [("Hello", false), ("שלום", true), ("123 مرحبا", true), ("“Hi” שלום", false), ("12 34", false), ("", false)] {
            assert_eq!(super::from_the_right(text), right, "{text}");
        }
    }
}

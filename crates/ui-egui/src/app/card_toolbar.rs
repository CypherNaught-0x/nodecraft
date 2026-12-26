//! The toolbar over the one selected card: what acts on the card rather than on its run. What changes a
//! run is on the card itself.
use super::*;
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use crate::result_save::{Target, Targets};

/// The results a menu was opened for, so that what finishes meanwhile doesn't change what is saved.
#[derive(Clone)]
struct MenuTargets {
    session: Arc<()>,
    node: NodeId,
    frame: u64,
    targets: Targets,
}

/// What was clicked.
enum Tool {
    Expand,
    Save(crate::history::HistoryIntent),
    /// These, which are the ones its menu named.
    SaveAll(Vec<Target>),
    Duplicate,
    Improve,
    Bypass(bool),
    App,
    Review(Option<String>),
    /// The card's menu, from here.
    Menu(Pos2),
}

/// How many results the menu under Save is there for.
const SEVERAL: usize = 2;

/// The area that card `id`'s toolbar is drawn in.
pub(super) fn area_id(id: NodeId) -> egui::Id {
    egui::Id::new(("card_toolbar", id))
}

impl NodeCraftApp {
    pub(super) fn card_toolbar(&mut self, ui: &mut egui::Ui, viewport: Rect, interactive: bool) -> Vec<(NodeId, Intent)> {
        let before = self.toolbar.take();
        let intents = self.show_toolbar(ui, viewport, interactive);
        if self.toolbar != before {
            // The pins, which are placed earlier in a frame, make way for it.
            ui.ctx().request_repaint();
        }
        intents
    }

    fn show_toolbar(&mut self, ui: &mut egui::Ui, viewport: Rect, interactive: bool) -> Vec<(NodeId, Intent)> {
        let ids = self.selection.nodes();
        let (Some(&id), 1, true) = (ids.first(), ids.len(), self.selection.edges().is_empty()) else { return Vec::new() };
        if self.drag.is_some() || self.marquee.is_some() || self.wiring.is_some() {
            return Vec::new();
        }
        let canvas = self.session.document().canvases().get(&self.canvas);
        let (Some(rect), Some((canvas, node))) = (self.painted.get(&id).copied(), canvas.and_then(|canvas| Some((canvas, canvas.nodes().get(&id)?)))) else {
            return Vec::new();
        };
        let t = self.theme.tokens();
        let screen = self.view.rect_to_screen(viewport.min, rect);
        // Painted includes the cull margin; a card out of view, or behind what stands beside the canvas or
        // fills it, gets no floating toolbar.
        let frame = self.shell_frame();
        if !screen.intersects(frame.content) || (frame.dock.is_some() && !frame.beside) {
            return Vec::new();
        }
        let rows = node.inputs.len().max(node.outputs.len());
        let composes = self.schemas.get(&id).is_some_and(|cached| card::generate::has_composer(node, &cached.descriptor));
        // A Generate audio card says its prompt as written, so it has nothing to improve (#672).
        let improve = (composes && node.kind != nodecraft_nodes::generation::AUDIO_KIND).then(|| generate::assistable(canvas, node));
        let retiring = match node.params.get(nodecraft_nodes::generation::MODEL) {
            Some(Value::Text(model)) if composes => self.session.retiring(model),
            _ => None,
        };
        let retiring = retiring.as_ref().map(|retiring| {
            let (words, look) = if retiring.over { ("Model switched off", Look::Danger) } else { ("Model ending soon", Look::Secondary) };
            let editable = self.schemas.get(&id).and_then(|cached| cached.enabled.as_ref());
            let off = editable.is_some_and(|names| !names.contains(nodecraft_nodes::generation::MODEL));
            (retiring, off, controls::button(words).look(look).icon(Icon::Warning).size(Size::Card))
        });
        let results = crate::result_save::active(node);
        let saves = results.as_ref().map_or(1, Vec::len) > 0;
        let expands = nodecraft_engine::split::preview_image_of(node).is_some();
        let bypassed = nodecraft_engine::bypass_cmds::offered(canvas, self.session.kinds(), node).then(|| node.bypass_switch());
        let app = node.kind == nodecraft_nodes::technique::ID;

        // How large it is follows from what is on it, so it is at its place from the first frame.
        let side = Size::Panel.side(t);
        let shown = [expands, saves, true, improve.is_some(), bypassed.is_some(), app, true].into_iter().filter(|shown| *shown).count();
        let gap = t.inset;
        let margin = (t.toolbar_height - side) / 2.0;
        let line = t.space_xs * 2.0 + t.stroke_hairline;
        let warned = retiring.as_ref().map_or(0.0, |(.., button)| button.width(ui, t) + gap);
        let size = Vec2::new(shown as f32 * (side + gap) - gap + line + gap + warned + margin * 2.0, t.toolbar_height);
        let place = self.toolbar_place(&frame, screen, rows, size, t);
        self.toolbar = Some(place);

        let session = self.session.view_identity();
        let zipped = self.exports.memory.is_some();
        let mut tool = None;
        egui::Area::new(area_id(id)).fixed_pos(place.min).movable(false).order(egui::Order::Middle).show(ui.ctx(), |ui| {
            crate::stock::live_ui(ui, interactive, |ui| {
                let (bar, _) = ui.allocate_exact_size(size, Sense::click_and_drag());
                crate::theme::paint_bar(ui.painter(), bar, t);
                let mut row = ui.new_child(egui::UiBuilder::new().max_rect(bar.shrink(margin)).layout(egui::Layout::left_to_right(egui::Align::Center)));
                let ui = &mut row;
                ui.spacing_mut().item_spacing.x = gap;
                if let Some((retiring, off, button)) = retiring {
                    let notice = retiring.notice.as_str();
                    if button.enabled(off.then_some(notice)).show(ui, t).on_hover_text(format!("{notice} Click to review the change.")).clicked() {
                        tool = Some(Tool::Review(retiring.replacement.clone()));
                    }
                }
                if expands && controls::tool_button(ui, t, Icon::Expand, "Expand", None, "Show this image larger", None).clicked() {
                    tool = Some(Tool::Expand);
                }
                if saves {
                    let why_not = results.as_ref().err().map(|error| error.message.as_str());
                    let several = results.as_ref().is_ok_and(|results| results.len() >= SEVERAL);
                    let about = if several { "Save these results to files" } else { "Save this result to a file" };
                    let button = controls::tool_button(ui, t, Icon::Download, "Save result", None, about, why_not);
                    if several {
                        tool = save_menu(&button, node, &session, self.recipes.include, zipped, t).or(tool.take());
                    } else if button.clicked()
                        && let Some(only) = results.as_ref().ok().and_then(|results| results.first())
                    {
                        tool = Some(Tool::Save(only.clone().file()));
                    }
                }
                if controls::tool_button(ui, t, Icon::Copy, "Duplicate", Some("Command+D"), "Put a copy of this card beside it", None).clicked() {
                    tool = Some(Tool::Duplicate);
                }
                if let Some(ready) = improve {
                    let about =
                        "Add a text card that rewrites this prompt and feeds the rewrite in. Run it to see the rewrite; edit the prompt there from then on";
                    if controls::tool_button(ui, t, Icon::Wand, "Improve prompt", None, about, ready.err()).clicked() {
                        tool = Some(Tool::Improve);
                    }
                }
                if let Some(on) = bypassed {
                    let (name, about) = if on { (bypass::UNBYPASS, bypass::ABOUT_UNBYPASS) } else { (bypass::BYPASS, bypass::ABOUT_BYPASS) };
                    if controls::tool_button(ui, t, Icon::Bypass, name, Some("Command+B"), about, None).clicked() {
                        tool = Some(Tool::Bypass(!on));
                    }
                }
                if app
                    && controls::tool_button(ui, t, Icon::Apps, "Open as app", None, "Fill its inputs, set it up and run it from a simple form", None).clicked()
                {
                    tool = Some(Tool::App);
                }
                let (mark, _) = ui.allocate_exact_size(Vec2::new(line, side), Sense::hover());
                ui.painter().vline(mark.center().x, mark.y_range().shrink(t.space_xs), egui::Stroke::new(t.stroke_hairline, t.hairline));
                let more = controls::tool_button(ui, t, Icon::More, card::MENU, None, "Everything this card can do", None);
                if more.clicked() {
                    tool = Some(Tool::Menu(more.rect.left_bottom() + Vec2::new(0.0, t.space_xs)));
                }
            });
        });
        let Some(tool) = tool.filter(|_| interactive) else { return Vec::new() };
        match tool {
            Tool::Expand => self.viewer = Some(id),
            Tool::Save(intent) => return vec![(id, Intent::History(intent))],
            Tool::SaveAll(results) => {
                if let Some(generation) = results.first().map(|target| target.generation) {
                    let targets = results.into_iter().map(|target| (target.port, target.item, target.name)).collect();
                    self.start_export_all(self.canvas, id, generation, targets);
                }
            }
            Tool::Duplicate => self.duplicate_selection(t),
            Tool::Improve => self.improve_prompt(id),
            Tool::Bypass(on) => {
                self.set_bypass(vec![id], on);
            }
            Tool::App => self.technique_action(technique_menu::TechniqueAction::App(id)),
            // Without a named replacement the person chooses one.
            Tool::Review(replacement) => return vec![(id, replacement.map_or(Intent::Model, Intent::ReplaceModel))],
            Tool::Menu(at) => self.open_card_menu(ui.ctx(), id, at),
        }
        Vec::new()
    }

    /// Where a toolbar of `size` goes for the card at `screen` with this many `rows` of ports: over it, or
    /// where there is no room, under or beside it, so that it lies on neither the card nor the bars. On a
    /// card that leaves no room at all it covers neither the title nor the ports.
    fn toolbar_place(&self, frame: &super::shell::Frame, screen: Rect, rows: usize, size: Vec2, t: &Tokens) -> Rect {
        // Below the bars (#1115), and between the rail and the dock or the window's edge.
        let room = frame.content;
        // What else floats there: the zoom pill with the map, open Search, and the button that adds a node.
        let taken = [self.corner_piece(), frame.search];
        let x = screen.left().clamp(room.left(), (room.right() - size.x).max(room.left()));
        let y = screen.top().clamp(room.top(), (room.bottom() - size.y).max(room.top()));
        // The ports reach out of a card at its sides.
        let aside = t.toolbar_gap + t.min_target / 2.0;
        let over = Pos2::new(x, screen.top() - t.toolbar_gap - size.y);
        let below = Pos2::new(x, screen.bottom() + t.toolbar_gap);
        let sides = [Pos2::new(screen.right() + aside, y), Pos2::new(screen.left() - aside - size.x, y)];
        // On the card, which leaves no room round it: under the title and the ports.
        let under = screen.top() + crate::noodle::rows_bottom(rows) * self.view.zoom + t.space_xs;
        let on = Pos2::new(x, under.clamp(room.top(), (room.bottom() - size.y).max(room.top())));
        let place = |corner: Pos2| Rect::from_min_size(corner, size);
        let free = |place: &Rect| room.expand(0.5).contains_rect(*place) && !taken.iter().flatten().any(|taken| place.intersects(*taken));
        // At the same height, but next to what floats there and is in the way. Where nothing is, that would only
        // be far from the card.
        let past = |corner: Pos2, places: &mut Vec<Rect>| {
            if taken.iter().flatten().any(|taken| place(corner).intersects(*taken)) {
                for taken in taken.iter().flatten() {
                    for x in [taken.left() - t.toolbar_gap - size.x, taken.right() + t.toolbar_gap] {
                        places.push(place(Pos2::new(x, corner.y)));
                    }
                }
            }
        };
        if free(&place(over)) {
            return place(over);
        }
        // Where it can't be over the card, it goes where it lies on no other one, if there is such a place.
        let clear = |place: &&Rect| {
            let mut cards = self.painted.values().map(|card| self.view.rect_to_screen(self.viewport.min, *card));
            !cards.any(|card| card != screen && card.intersects(**place))
        };
        let mut round = vec![place(below), place(sides[0]), place(sides[1])];
        past(over, &mut round);
        past(below, &mut round);
        round.retain(free);
        if let Some(place) = round.iter().find(clear).or(round.first()) {
            return *place;
        }
        let mut onto = vec![place(on)];
        past(on, &mut onto);
        onto.into_iter().find(free).unwrap_or(place(on))
    }

    /// ⌘D and the toolbar's copy.
    pub(super) fn duplicate_selection(&mut self, t: &Tokens) {
        match self.selection_payload() {
            Err(error) => self.notice = self.notices.error(error.message),
            Ok(None) => {}
            Ok(Some(payload)) => self.duplicate_payload(payload, t),
        }
    }

    /// Opens the menu of the card `id` with its corner at `at`, in the next frame.
    pub(super) fn open_card_menu(&mut self, ctx: &egui::Context, id: NodeId, at: Pos2) {
        self.menu_at = Some(MenuAt { node: id, at, asked: true });
        ctx.request_repaint();
    }
}

/// A card's menu that a button opens rather than a secondary click, which has a place of its own.
#[derive(Clone, Copy)]
pub(super) struct MenuAt {
    pub node: NodeId,
    pub at: Pos2,
    /// It isn't open yet.
    pub asked: bool,
}

/// The menu under Save of a card with several results. In the browser all of them are `zipped`.
fn save_menu(button: &egui::Response, node: &Node, session: &Arc<()>, recipe: bool, zipped: bool, t: &Tokens) -> Option<Tool> {
    use crate::stock::StockUi as _;
    let key = egui::Id::new("card_toolbar_targets");
    let mut tool = None;
    let menu = crate::stock::menu_popup(egui::Popup::menu(button)).show(|ui| {
        let frame = ui.ctx().cumulative_frame_nr();
        let held = ui.ctx().data_mut(|data| data.get_temp::<MenuTargets>(key)).filter(|held| held.node == node.id && frame <= held.frame.saturating_add(1));
        if held.as_ref().is_some_and(|held| !Arc::ptr_eq(&held.session, session)) {
            // A replacement document never inherits authority from an already-open popup.
            ui.close();
            return;
        }
        let mut held = held.unwrap_or_else(|| MenuTargets { session: session.clone(), node: node.id, frame, targets: crate::result_save::active(node) });
        held.frame = frame;
        let targets = held.targets.clone();
        ui.ctx().data_mut(|data| data.insert_temp(key, held));
        tool = crate::result_save::menu(ui, &targets, recipe, t).map(Tool::Save);
        ui.separator();
        let all = targets.unwrap_or_default();
        let place = if zipped { "as one ZIP…" } else { "to a folder…" };
        if ui.menu_row(Icon::Open, &format!("All {} {place}", all.len()), None).clicked() {
            tool = Some(Tool::SaveAll(all));
            ui.close();
        }
    });
    if menu.is_none() {
        button.ctx.data_mut(|data| data.remove::<MenuTargets>(key));
    }
    tool
}

/// Presses the toolbar's button `label`, which the card or a bar may have as well.
#[cfg(test)]
pub(super) fn press(h: &mut egui_kittest::Harness<'static, NodeCraftApp>, label: &str) {
    use egui_kittest::kittest::Queryable as _;
    super::tests::pictures(h);
    super::tests::cards_done(h);
    let bar = h.ctx.memory(|memory| {
        let id = h.state().selection.nodes().first().copied();
        id.and_then(|id| memory.area_rect(egui::Id::new(("card_toolbar", id))))
    });
    let bar = bar.expect("there is a toolbar");
    let button = h.get_all_by_role_and_label(egui::accesskit::Role::Button, label).find(|button| bar.contains_rect(button.rect()));
    button.expect("it is on the toolbar").click();
    // Not `run`: prices are worked out one card a frame, which can take more frames than it allows.
    h.run_steps(4);
}

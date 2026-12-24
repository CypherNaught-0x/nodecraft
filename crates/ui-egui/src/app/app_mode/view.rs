//! How the form looks: a line at the top with its name, the fields in one column, and below them, always
//! in sight, what a run costs and the one main action. The results come after the fields, or beside them in
//! a wide window ([`stage`]).
use super::results::{Kind, Media, Results};
use super::{Ask, Form, Input, fill_key, placed};
use crate::card::EditTarget;
use crate::controls::{self, Look, Size};
use crate::feedback::{self, Tone};
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::type_roles::Role;
use egui::{Rect, Sense, Vec2};
use nodecraft_types::{Modality, Value};
use serde_json::json;

mod stage;
pub(super) use stage::stage_room;

pub(super) struct View<'a> {
    pub app: &'a mut super::AppMode,
    pub form: &'a Form,
    pub media: Media<'a>,
    pub results: Results<'a>,
    /// The input a file is being chosen or read for.
    pub loading: Option<&'a str>,
    /// What its run does now, or how the last one ended.
    pub status: Option<&'a crate::app::queue_panel::CardStatus>,
    pub t: &'a Tokens,
}

impl View<'_> {
    /// The whole window, `size` large. Returns whether to go back to the canvas.
    pub(super) fn window(&mut self, ui: &mut egui::Ui, size: Vec2, title: &str, asks: &mut Vec<Ask>) -> bool {
        let t = self.t;
        let size = size.max(Vec2::splat(1.0));
        ui.set_min_size(size);
        ui.set_max_size(size);
        ui.spacing_mut().item_spacing.y = 0.0;
        let (margin, pad) = margins(size, t);
        let mut close = false;
        band(ui, Vec2::new(margin, pad), |ui| close = self.head(ui, title, asks));
        line(ui, t);
        // What is wrong stands beside the button, or over it where that leaves too little of the words.
        let over = narrow(size, t) && self.standing().is_some();
        let foot = foot_height(size, over, t);
        let tall = (ui.available_height() - foot).max(t.control_height);
        let part = |ui: &mut egui::Ui, salt: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
            egui::ScrollArea::vertical().id_salt(salt).max_height(tall).min_scrolled_height(tall).auto_shrink([false, false]).show(ui, |ui| {
                add(ui);
                keep_focus_in_sight(ui);
            });
        };
        let Some(left) = beside(size, t) else {
            part(ui, "app_form", &mut |ui| {
                column(ui, t, size.x, Vec2::new(margin, pad), |ui| {
                    let first = self.fields(ui, asks);
                    self.result(ui, first, asks);
                });
            });
            line(ui, t);
            column(ui, t, size.x, Vec2::new(margin, pad), |ui| self.foot(ui, over, asks));
            return close;
        };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            let half = |ui: &mut egui::Ui, salt: &str, width: f32, add: &mut dyn FnMut(&mut egui::Ui)| {
                ui.allocate_ui_with_layout(Vec2::new(width, tall), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_min_size(Vec2::new(width, tall));
                    part(ui, salt, &mut |ui| indented(ui, Vec2::new(margin, pad), width - margin * 2.0, &mut *add));
                });
            };
            half(ui, "app_form", left, &mut |ui| {
                if self.fields(ui, asks) {
                    controls::note(ui, t, "There is nothing to fill in. Run it as it is.");
                }
            });
            let (rule, _) = ui.allocate_exact_size(Vec2::new(t.stroke_hairline, tall), Sense::hover());
            ui.painter().rect_filled(rule, 0.0, t.hairline);
            half(ui, "app_result", size.x - left - t.stroke_hairline, &mut |ui| self.result(ui, true, asks));
        });
        line(ui, t);
        // The run stays with the form it is a run of.
        indented(ui, Vec2::new(margin, pad), left - margin * 2.0, |ui| self.foot(ui, over, asks));
        close
    }

    /// The form's name and version at the left, and what leaves it or takes a change back at the right.
    fn head(&self, ui: &mut egui::Ui, title: &str, asks: &mut Vec<Ask>) -> bool {
        let t = self.t;
        let (undo, redo) = (controls::button("Undo").look(Look::Quiet), controls::button("Redo").look(Look::Quiet));
        let done = controls::button("Done");
        let mut close = false;
        let high = Vec2::new(ui.available_width(), t.control_height);
        ui.allocate_ui_with_layout(high, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = t.space_s;
            let buttons = undo.width(ui, t) + redo.width(ui, t) + done.width(ui, t) + t.space_s * 3.0;
            let room = (ui.available_width() - buttons).max(0.0);
            let name = controls::cut(ui, &self.form.name, Role::Title.weight(600.0), room);
            let left = room - name.size().x - t.space_s;
            label(ui, name, &self.form.name, t.text);
            let more = format!("v{} · {title}", self.form.version);
            if left >= t.app_thumbnail / 2.0 {
                let words = controls::cut(ui, &more, Role::Hint.weight(400.0), left);
                label(ui, words, &more, t.text_muted);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = done.show(ui, t).on_hover_text("Back to the canvas").clicked();
                for (button, command, about) in [(redo, "edit.redo", "Make the last undone change again"), (undo, "edit.undo", "Take the last change back")] {
                    if button.show(ui, t).on_hover_text(about).clicked() {
                        asks.push(Ask::Command(command, json!({}), None));
                    }
                }
            });
        });
        close
    }

    /// Why it can't run yet, or else what its run does or how it ended: the sign, its colour, the words, and
    /// more about them.
    fn standing(&self) -> Option<(Icon, egui::Color32, &str, Option<&str>)> {
        let t = self.t;
        if let Some(blocked) = &self.form.blocked {
            return Some((Icon::Error, t.danger, blocked, None));
        }
        let status = self.status?;
        let icon = match status {
            status if status.failed => Icon::Error,
            status if status.live => Icon::Clock,
            _ => Icon::Info,
        };
        Some((icon, status.color, &status.text, status.why.as_deref()))
    }

    /// What a run costs and the button that starts one; `over`: with how it stands above them.
    fn foot(&self, ui: &mut egui::Ui, over: bool, asks: &mut Vec<Ask>) {
        let t = self.t;
        let standing = |ui: &mut egui::Ui| {
            let Some((icon, color, words, why)) = self.standing() else { return };
            ui.spacing_mut().item_spacing.x = t.space_xs;
            ui.add(icon.image(ui.ctx(), t.icon_size, t).tint(color));
            let said = ui.add(egui::Label::new(Role::Hint.text(words, t.text)).truncate());
            if let Some(why) = why {
                said.on_hover_text(why);
            }
        };
        if over {
            let high = Vec2::new(ui.available_width(), Role::Hint.line_height().max(t.icon_size));
            ui.allocate_ui_with_layout(high, egui::Layout::left_to_right(egui::Align::Center), standing);
            ui.add_space(t.space_xs);
        }
        let wide = Vec2::new(ui.available_width(), t.control_height);
        ui.allocate_ui_with_layout(wide, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = t.space_m;
            let missing = self.form.blocked.as_deref().unwrap_or("Fill in the inputs this form needs first");
            let run = controls::button("Run").look(Look::Primary).icon(Icon::Play).at_least(t.app_thumbnail);
            let run = run.enabled((!self.form.ready).then_some(missing)).show(ui, t);
            if run.on_hover_text("Shows the price, then runs").clicked() {
                asks.push(Ask::Run);
            }
            if let Some(price) = &self.form.price {
                ui.label(Role::Name.text(price, t.text_muted)).on_hover_text("What a run costs now; shown again before it starts");
            }
            if !over {
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), standing);
            }
        });
    }

    /// What the form asks for. Returns whether it has no section, so that the next one is the first.
    fn fields(&mut self, ui: &mut egui::Ui, asks: &mut Vec<Ask>) -> bool {
        let t = self.t;
        let form = self.form;
        if !form.description.is_empty() {
            ui.add(egui::Label::new(Role::Body.text(&form.description, t.text_muted)).wrap());
            ui.add_space(t.space_m);
        }
        for issue in &form.issues {
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.x = t.space_s;
                feedback::remark(ui, t, Tone::Error, issue);
            });
            ui.add_space(t.space_s);
        }
        let mut first = true;
        let mut head = |ui: &mut egui::Ui, title: &str| {
            section(ui, t, title, std::mem::take(&mut first));
        };
        if !form.inputs.is_empty() {
            head(ui, "Inputs");
            for (n, input) in form.inputs.iter().enumerate() {
                if n > 0 {
                    ui.add_space(t.space_l);
                }
                ui.push_id(("input", &input.port), |ui| self.input(ui, input, asks));
            }
            ui.add_space(t.space_s);
        }
        if !form.params.is_empty() {
            head(ui, "Settings");
            for param in &form.params {
                ui.push_id(("param", &param.spec.name), |ui| self.setting(ui, param, asks));
                ui.add_space(t.space_xs);
            }
            ui.add_space(t.space_xs);
        }
        first
    }

    /// One exposed setting, and at its end the way back to the technique's own value.
    fn setting(&mut self, ui: &mut egui::Ui, param: &super::Param, asks: &mut Vec<Ask>) {
        let t = self.t;
        let name = &param.spec.name;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = t.space_xs;
            let reset = Size::Card.side(t).max(t.min_target);
            let mut value = None;
            ui.vertical(|ui| {
                ui.set_width((ui.available_width() - reset - t.space_xs).max(t.control_height));
                value = crate::card::setting(ui, &param.spec, param.value.as_ref(), &mut self.app.editor, t);
            });
            ui.vertical(|ui| {
                ui.add_space((t.card_row_height - reset) / 2.0);
                if controls::small_tool(ui, t, Icon::Retry, "Reset", None).on_hover_text("Reset\nBack to the technique's own value").clicked() {
                    value = Some(None);
                }
            });
            if let Some(value) = value {
                let params = json!({"canvas": self.app.canvas, "id": self.app.node, "name": name, "value": value});
                asks.push(Ask::Command("node.param_set", params, Some(EditTarget::Parameter(name.clone()))));
            }
        });
        self.wrong(ui, name);
    }

    /// Says under a field why what was typed in it can't be taken.
    fn wrong(&self, ui: &mut egui::Ui, name: &str) {
        if let Some(error) = self.app.editor.error_of(name) {
            ui.add_space(self.t.space_xs);
            feedback::inline_error(ui, self.t, error);
        }
    }

    fn input(&mut self, ui: &mut egui::Ui, input: &Input, asks: &mut Vec<Ask>) {
        let t = self.t;
        ui.spacing_mut().item_spacing.y = t.space_xs;
        let words = input.port_type.modality == Modality::Text;
        if input.feed == "wired" || !input.fillable {
            let name = ui.label(Role::Name.text(&input.name, t.text));
            if !input.description.is_empty() {
                controls::note(ui, t, &input.description);
            }
            if input.feed == "wired" {
                name.on_hover_text("Remove its wires on the canvas to fill it here");
                controls::note(ui, t, "Wired on the canvas");
            } else {
                controls::note(ui, t, "Can't be filled here yet; wire it on the canvas");
            }
            return;
        }
        let example = input.feed != "form";
        self.input_head(ui, input, words, example, asks);
        // What the form filled it with; an example is replaced, not added to.
        let filled = if example { Vec::new() } else { input.values.clone() };
        let without = |n: usize| filled.iter().enumerate().filter(|(i, _)| *i != n).map(|(_, v)| v.clone()).collect::<Vec<_>>();
        let shown = input.shown();
        let many = input.port_type.many;
        if words {
            let empty = Value::Text(String::new());
            for (n, value) in shown.iter().enumerate().chain(shown.is_empty().then_some((0, &empty))) {
                let key = fill_key(&input.port, n);
                let removable = many && !example;
                ui.push_id(n, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = t.space_xs;
                        let tool = if removable { Size::Panel.side(t) + t.space_xs } else { 0.0 };
                        ui.vertical(|ui| {
                            ui.set_width((ui.available_width() - tool).max(t.control_height));
                            if let Some(edited) = crate::card::words(ui, &input.name, value, &key, &mut self.app.editor, t) {
                                asks.push(Ask::Fill(input.port.clone(), placed(filled.clone(), many, Some(n), edited), Some(key.clone())));
                            }
                        });
                        if removable && controls::icon_button(ui, t, Icon::Trash, "Remove", None, Size::Panel, false).clicked() {
                            asks.push(Ask::Fill(input.port.clone(), without(n), None));
                        }
                    });
                });
                self.wrong(ui, &key);
            }
        } else if !shown.is_empty() {
            tiles(ui, t, t.space_s, shown.iter().enumerate(), |ui, (n, value)| {
                ui.push_id(n, |ui| {
                    let picture = self.tile(ui, t.app_thumbnail, Some(value), Kind::of(value).word(), None);
                    if !example && corner_button(ui, picture.rect, Icon::Trash, "Remove", Some("Remove"), None, t).clicked() {
                        asks.push(Ask::Fill(input.port.clone(), without(n), None));
                    }
                });
            });
        }
        if words && !many {
            return;
        }
        ui.add_space(t.space_xs);
        if words {
            if controls::button("Add another").icon(Icon::Plus).show(ui, t).clicked() {
                asks.push(Ask::Fill(input.port.clone(), placed(filled, many, None, Value::Text(String::new())), None));
            }
        } else if self.loading == Some(input.port.as_str()) {
            controls::busy(ui, t, "Reading the file…");
        } else {
            let reading = self.loading.is_some().then_some("Another file is still being read");
            if controls::button(if many { "Add a file…" } else { "Choose a file…" }).icon(Icon::Open).enabled(reading).show(ui, t).clicked() {
                asks.push(Ask::Choose(input.port.clone(), None));
            }
        }
    }

    /// An input's name, and at the right that it still holds the technique's example, or the way back to it. What
    /// it is for is below.
    fn input_head(&self, ui: &mut egui::Ui, input: &Input, words: bool, example: bool, asks: &mut Vec<Ask>) {
        const EXAMPLE: &str = "The technique's example, until you change it";
        let t = self.t;
        let again = controls::button("Use the example").look(Look::Quiet).size(Size::Card);
        let aside = if example { controls::width_of(ui, EXAMPLE, Role::Hint.weight(400.0)).ceil() } else { again.width(ui, t) };
        let room = ui.available_width() - aside - t.space_s;
        // Under the name where a narrow window has no room beside it.
        let beside = !example || controls::width_of(ui, &input.name, Role::Name.weight(500.0)).ceil() <= room;
        let high = Vec2::new(ui.available_width(), t.card_row_height);
        ui.allocate_ui_with_layout(high, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let galley = controls::cut(ui, &input.name, Role::Name.weight(500.0), if beside { room.max(0.0) } else { ui.available_width() });
            if words {
                // The field says its name itself.
                let (rect, _) = ui.allocate_exact_size(galley.size(), Sense::hover());
                ui.painter().galley(rect.min, galley, t.text);
            } else {
                label(ui, galley, &input.name, t.text);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !example {
                    if crate::floating::flush(ui, t, again).on_hover_text("Run with the technique's own value again").clicked() {
                        asks.push(Ask::Fill(input.port.clone(), Vec::new(), None));
                    }
                } else if beside {
                    ui.label(Role::Hint.text(EXAMPLE, t.text_muted));
                }
            });
        });
        if !beside {
            controls::note(ui, t, EXAMPLE);
        }
        if !input.description.is_empty() {
            controls::note(ui, t, &input.description);
        }
    }
}

/// How far what is at the top and at the bottom keeps from the window's sides, and from its own.
pub(in crate::app) fn margins(size: Vec2, t: &Tokens) -> (f32, f32) {
    // Small windows have no room to give away.
    if size.x < t.app_form_width || size.y < t.app_form_width / 2.0 { (t.space_m, t.space_s) } else { (t.space_l, t.space_m) }
}

/// How wide the form is in a window with room for the results beside it.
fn beside(size: Vec2, t: &Tokens) -> Option<f32> {
    (size.x >= t.app_form_width * 2.0).then_some(t.app_form_width * 0.75)
}

/// The head of a part of the form.
fn section(ui: &mut egui::Ui, t: &Tokens, title: &str, first: bool) {
    if first {
        controls::first_head(ui, t, title);
    } else {
        ui.add_space(t.space_s);
        controls::section_head(ui, t, title, "");
    }
    ui.add_space(t.space_xs);
}

/// Scrolls to what the Tab key went to, where that is out of sight.
fn keep_focus_in_sight(ui: &egui::Ui) {
    if !ui.input(|i| i.key_pressed(egui::Key::Tab)) {
        return;
    }
    let focused = ui.ctx().memory(|m| m.focused()).and_then(|id| ui.ctx().read_response(id));
    // What is cut off is cut off by what it scrolls in: the head and the foot are always whole.
    if let Some(focused) = focused.filter(|focused| focused.layer_id == ui.layer_id() && focused.interact_rect != focused.rect)
        && ui.clip_rect().x_range().contains(focused.rect.center().x)
    {
        ui.scroll_to_rect_animation(focused.rect.expand(ui.spacing().item_spacing.y), None, egui::style::ScrollAnimation::none());
    }
}

fn narrow(size: Vec2, t: &Tokens) -> bool {
    size.x < t.app_form_width
}

/// How high the foot of a window `size` large is, with its line; `over`: how the run stands has a line of its own.
fn foot_height(size: Vec2, over: bool, t: &Tokens) -> f32 {
    let standing = if over { Role::Hint.line_height().max(t.icon_size) + t.space_xs } else { 0.0 };
    t.control_height + margins(size, t).1 * 2.0 + standing + t.stroke_hairline
}

/// Where notices go while the form is open, and how far from the edges: between the line with the form's name
/// and the one with the price and the run.
pub(in crate::app) fn notices(window: Rect, t: &Tokens) -> (Rect, f32) {
    let (margin, pad) = margins(window.size(), t);
    let head = window.top() + t.control_height + pad * 2.0 + t.stroke_hairline;
    let foot = window.bottom() - foot_height(window.size(), narrow(window.size(), t), t);
    (Rect::from_x_y_ranges(window.x_range(), head..=foot.max(head)), margin)
}

/// How many tiles as wide as a thumbnail and `gap` apart there is room for in a row.
fn tiles_in_row(ui: &egui::Ui, t: &Tokens, gap: f32) -> usize {
    (((ui.available_width() + gap) / (t.app_thumbnail + gap)).floor() as usize).max(1)
}

/// The rows that tiles as wide as a thumbnail make, `gap` apart, as many in each as there is room for.
fn tiles<'a, T>(ui: &mut egui::Ui, t: &Tokens, gap: f32, all: impl Iterator<Item = T> + 'a, mut add: impl FnMut(&mut egui::Ui, T)) {
    let columns = tiles_in_row(ui, t, gap);
    let mut all = all.peekable();
    while all.peek().is_some() {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for tile in all.by_ref().take(columns) {
                add(ui, tile);
            }
        });
        if all.peek().is_some() {
            ui.add_space(gap);
        }
    }
}

/// A small button in the top right corner of a picture, on a ground that keeps it readable over any.
fn corner_button(ui: &mut egui::Ui, picture: Rect, icon: Icon, name: &str, about: Option<&str>, why_not: Option<&str>, t: &Tokens) -> egui::Response {
    let side = Vec2::splat(Size::Card.side(t).max(t.min_target));
    let place = Rect::from_min_size(picture.right_top() + Vec2::new(-t.space_xs - side.x, t.space_xs), side);
    ui.painter().rect_filled(place, t.control_radius, t.panel_fill);
    let mut over = ui.new_child(egui::UiBuilder::new().id_salt("corner").max_rect(place));
    let button = controls::small_tool(&mut over, t, icon, name, why_not);
    if let Some(about) = about { button.on_hover_text(about) } else { button }
}

/// Words already laid out, as a label of `text`, which it says on hover when they are cut.
fn label(ui: &mut egui::Ui, words: std::sync::Arc<egui::Galley>, text: &str, color: egui::Color32) {
    let cut = words.elided;
    let (rect, response) = ui.allocate_exact_size(words.size(), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, text));
    ui.painter().galley(rect.min, words, color);
    if cut {
        response.on_hover_text(text);
    }
}

/// Part of the window from edge to edge, with `margin` around it.
pub(in crate::app) fn band(ui: &mut egui::Ui, margin: Vec2, add: impl FnOnce(&mut egui::Ui)) {
    let width = ui.available_width();
    indented(ui, margin, width - margin.x * 2.0, add);
}

/// The form's column, in the middle of a `window` that is wider than it. A scroll bar beside it doesn't move it.
fn column(ui: &mut egui::Ui, t: &Tokens, window: f32, margin: Vec2, add: impl FnOnce(&mut egui::Ui)) {
    let side = ((window - t.app_form_width) / 2.0).max(margin.x);
    indented(ui, Vec2::new(side, margin.y), window - side * 2.0, add);
}

fn indented(ui: &mut egui::Ui, margin: Vec2, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    let mut add = Some(add);
    inset(ui, margin, width, &mut |ui| {
        if let Some(add) = add.take() {
            add(ui);
        }
    });
}

fn inset(ui: &mut egui::Ui, margin: Vec2, width: f32, add: &mut dyn FnMut(&mut egui::Ui)) {
    ui.add_space(margin.y);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(margin.x);
        ui.vertical(|ui| {
            ui.set_width(width.max(1.0));
            add(ui);
        });
    });
    ui.add_space(margin.y);
}

/// What sets the head and the foot off from the form.
pub(in crate::app) fn line(ui: &mut egui::Ui, t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), t.stroke_hairline), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, t.hairline);
}

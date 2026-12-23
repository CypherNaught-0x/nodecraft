//! The generation card's composer (#83): the prompt with a submit arrow and the variation
//! counter. The arrow, Command+Enter in the prompt and Enter on the focused card ask the app to
//! generate; the app quotes the run and asks before anything is spent.
use super::generate::{Variations, WIRED, count_of, step_count};
use super::settings::control;
use super::*;
use nodecraft_exec::variations::MAX_VARIATIONS;
use nodecraft_nodes::generation::PROMPT;

pub(super) struct Composer<'a> {
    pub node: &'a Node,
    /// A wire feeds the prompt port: connected text replaces the prompt, so it is locked and its
    /// draft kept for when the wire goes.
    pub wired: bool,
    pub descriptor: &'a NodeDescriptor,
    pub roles: Option<&'a Roles>,
    pub visible: Option<&'a BTreeSet<String>>,
    pub enabled: Option<&'a BTreeSet<String>>,
    /// How many Elements go by each lowercased name.
    pub elements: &'a std::collections::BTreeMap<String, usize>,
    /// The cards on the canvas, for `@` mentions (#505).
    pub mentions: &'a [super::mention::Candidate],
    /// Why the prompt's mentions block the run, when they do.
    pub blocked: Option<&'a str>,
    pub variations: Variations,
}

/// Draws the composer at the top of `area` and returns the space left under it. The prompt and
/// the count drawn here are left out of the card's parameter list.
pub(super) fn show(ui: &mut egui::Ui, area: Rect, composer: Composer<'_>, editor: &mut EditorState, intents: &mut Vec<Intent>, t: &Tokens) -> Rect {
    let Composer { node, wired, descriptor, roles, visible, enabled, elements, mentions, blocked, variations: shown_variations } = composer;
    let shown = |name: &str| visible.is_some_and(|names| names.contains(name));
    let editable = |name: &str| enabled.is_none_or(|names| names.contains(name));
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("composer").max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)));
    child.set_clip_rect(area.intersect(ui.clip_rect()));
    egui::Frame::new().fill(t.prompt_fill).corner_radius(t.card_radius / 2).inner_margin(t.control_gap).show(&mut child, |ui| {
        ui.set_width(ui.available_width());
        if let Some(spec) = descriptor.params.params.iter().find(|spec| spec.name == PROMPT).filter(|spec| shown(&spec.name)) {
            ui.push_id(PROMPT, |ui| {
                // The note shares the label's row, so a wired card is no taller than any other.
                let label = if wired {
                    ui.label(egui::RichText::new(format!("{} · {WIRED}", spec.label)).color(t.text_muted)).on_hover_text(
                        "A wire feeds this prompt: its text, when not empty, is used instead of what you typed. Your prompt is kept for when you disconnect.",
                    )
                } else {
                    ui.label(egui::RichText::new(&spec.label).color(t.text_muted))
                };
                let value = node.params.get(PROMPT).or(spec.default.as_ref());
                // Last frame's focus: a submit in this frame is the field's own key press.
                let focused = editor.text.get(PROMPT).is_some_and(|draft| draft.was_focused);
                let run = focused && ui.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.command);
                let open = editable(PROMPT) && !wired;
                // The text field's id, as `control` makes it: `TextEdit::id_salt` wraps its salt.
                let field = ui.make_persistent_id(egui::IdSalt::new("value"));
                if open {
                    super::mention::keys(ui, field, editor.text.get_mut(PROMPT), mentions, node.id);
                }
                let changed = if open {
                    let changed = control(ui, &spec.control, value, PROMPT, editor, label.id, t);
                    let below = ui.min_rect().bottom();
                    let picked = super::mention::list(ui, field, focused, editor.text.get_mut(PROMPT), mentions, node.id, below, t);
                    // The click on a row ended the field's focus, which commits the search; the
                    // field has its focus back and commits the mention when it is done.
                    changed.filter(|_| !picked)
                } else {
                    ui.add_enabled_ui(false, |ui| control(ui, &spec.control, value, PROMPT, editor, label.id, t)).inner
                };
                if open && let Some(value) = changed {
                    intents.push(Intent::Parameter { name: PROMPT.into(), value });
                }
                // A wired prompt replaces the text, so its mentions feed nothing.
                if let (false, Some(Value::Text(prompt))) = (wired, value) {
                    mention_hint(ui, prompt, elements, t);
                    super::mention::hint(ui, prompt, mentions, node.id, blocked, t);
                }
                if run {
                    intents.push(Intent::Generate);
                }
            });
        }
        ui.horizontal(|ui| {
            if let Some(spec) = roles
                .and_then(|roles| roles.count.as_deref())
                .and_then(|name| descriptor.params.params.iter().find(|spec| spec.name == name))
                .filter(|spec| shown(&spec.name))
            {
                counter(ui, node, spec, editable(&spec.name), intents, t);
            }
            variations(ui, node, shown_variations, intents, t);
            reuse(ui, shown_variations.cache, intents, t);
            // Only as tall as the button, so the row never stretches to the card's height.
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), t.submit_size), egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // With nothing set up to generate, the tooltip names the missing setup (#1119).
                let ready = ui.ctx().data(|data| data.get_temp::<bool>(crate::app::empty_canvas::providers_ready_id())).unwrap_or(true);
                let hover = if ready {
                    format!(
                        "Generate (Enter on the card, or {} in the prompt). Shows the price first.",
                        crate::shortcut::format_shortcut(ui.ctx(), "Command+Enter")
                    )
                } else {
                    format!("{}. Open API keys or ComfyUI in the top bar.", crate::app::empty_canvas::NO_PROVIDER)
                };
                if submit(ui, t).on_hover_text(hover).clicked() {
                    intents.push(Intent::Generate);
                }
            });
        });
    });
    let used = child.min_rect().bottom() + t.control_gap;
    Rect::from_min_max(Pos2::new(area.left(), used.min(area.bottom())), area.max)
}

/// The Elements `prompt` mentions, under it: plain for one Element, in the danger colour for a
/// name more than one Element has (the run is blocked until one is renamed). Tags no Element
/// goes by (`#ff0000`) stay plain text and aren't listed.
fn mention_hint(ui: &mut egui::Ui, prompt: &str, elements: &std::collections::BTreeMap<String, usize>, t: &Tokens) {
    if elements.is_empty() || !prompt.contains('#') {
        return;
    }
    let mut used = Vec::new();
    let mut shared = Vec::new();
    for name in nodecraft_nodes::element::mentions(prompt) {
        match elements.get(&name.to_ascii_lowercase()) {
            Some(1) => used.push(format!("#{name}")),
            Some(_) => shared.push(format!("#{name}")),
            None => {}
        }
    }
    if !used.is_empty() {
        ui.label(egui::RichText::new(format!("Uses {}", used.join(", "))).small().color(t.text_muted))
            .on_hover_text("These Elements' reference images go to the model with the prompt");
    }
    if !shared.is_empty() {
        ui.label(egui::RichText::new(format!("{}: more than one Element has this name", shared.join(", "))).small().color(t.danger));
    }
}

fn counter(ui: &mut egui::Ui, node: &Node, spec: &nodecraft_types::ParamSpec, editable: bool, intents: &mut Vec<Intent>, t: &Tokens) {
    let current = count_of(node.params.get(&spec.name).or(spec.default.as_ref()));
    ui.push_id(&spec.name, |ui| {
        for (text, up, name) in [("-", false, "Fewer"), ("+", true, "More")] {
            let next = current.and_then(|n| step_count(&spec.control, n, up));
            let r = ui.add_enabled(editable && next.is_some(), egui::Button::new(text).small());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, editable && next.is_some(), format!("{name} {}", spec.label.to_lowercase())));
            if r.clicked()
                && let Some(next) = next
            {
                intents.push(Intent::Parameter { name: spec.name.clone(), value: Some(next) });
            }
            if !up {
                let shown = current.map_or_else(|| "?".to_owned(), |n| n.to_string());
                ui.label(egui::RichText::new(shown).color(t.text)).on_hover_text(&spec.label);
            }
        }
        ui.label(egui::RichText::new(&spec.label).color(t.text_muted));
    });
}

/// How many variations a run makes (#81), each its own request and its own result.
fn variations(ui: &mut egui::Ui, node: &Node, shown: Variations, intents: &mut Vec<Intent>, t: &Tokens) {
    let current = nodecraft_exec::variations::requested(node);
    ui.push_id("variations", |ui| {
        for (text, next, name) in
            [("-", current.checked_sub(1).filter(|n| *n >= 1), "Fewer"), ("+", current.checked_add(1).filter(|n| *n <= MAX_VARIATIONS), "More")]
        {
            let r = ui.add_enabled(next.is_some(), egui::Button::new(text).small());
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, next.is_some(), format!("{name} variations")));
            if r.clicked()
                && let Some(next) = next
            {
                intents.push(Intent::Variations(u64::try_from(next).unwrap_or(1)));
            }
            if text == "-" {
                ui.label(egui::RichText::new(format!("{current}×")).color(t.text))
                    .on_hover_text("Variations: each is a request of its own, priced as such, and a result of its own");
            }
        }
        if current > 1 {
            // Where this canvas puts them: one switch for the whole canvas.
            let (text, hint) = if shown.cards {
                ("as cards", "Extra variations go on new cards beside this one. Click to keep them in this card's history instead.")
            } else {
                ("in history", "Variations go in this card's history. Click to put the extra ones on new cards beside it instead.")
            };
            let r = ui.add(egui::Button::new(egui::RichText::new(text).color(t.text_muted)).small()).on_hover_text(hint);
            r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Variations as cards"));
            if r.clicked() {
                intents.push(Intent::VariationCards(!shown.cards));
            }
        }
        if shown.alike {
            ui.label(egui::RichText::new("same seed").color(t.stale)).on_hover_text(
                "This card's seed is fixed, so a model that follows its seed returns the same result for each variation, and each is charged. Set the seed to random for different results.",
            );
        }
    });
}

/// Whether the card reuses an identical earlier result (#1059): a run whose inputs and settings
/// match a result already made, on this card or another, takes that result for free instead of
/// paying again. Off by default for model cards, since a model asked again may answer differently.
fn reuse(ui: &mut egui::Ui, on: bool, intents: &mut Vec<Intent>, t: &Tokens) {
    let (text, hint) = if on {
        (
            "reuses results",
            "A run with the same inputs and settings as a result already made reuses it, free, instead of asking the model again. Click to ask the model every time.",
        )
    } else {
        (
            "runs fresh",
            "Every run asks the model again, and a paid model charges for it. Click to reuse a result already made with the same inputs and settings, free.",
        )
    };
    let color = if on { t.text } else { t.text_muted };
    let r = ui.add(egui::Button::new(egui::RichText::new(text).color(color)).small().selected(on)).on_hover_text(hint);
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, on, "Reuse identical results"));
    if r.clicked() {
        intents.push(Intent::Cache(!on));
    }
}

/// The round submit button with a painted up arrow; no font glyph or icon asset.
fn submit(ui: &mut egui::Ui, t: &Tokens) -> egui::Response {
    let size = Vec2::splat(t.submit_size);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), "Generate"));
    // Test-only: expose the actual egui hit/click response, not the un-clipped AccessKit bounds.
    #[cfg(test)]
    {
        let clicked = response.clicked();
        ui.ctx().data_mut(|data| {
            data.insert_temp(egui::Id::new("nodecraft-test-generate-response"), response.clone());
            if clicked {
                data.insert_temp(egui::Id::new("nodecraft-test-generate-clicked"), true);
            }
        });
    }
    let painter = ui.painter();
    // Rest, hover and press each look different (#1112).
    let fill = match crate::theme::State::of(&response) {
        crate::theme::State::Rest => t.accent,
        crate::theme::State::Hovered => t.accent_hover,
        crate::theme::State::Pressed => t.accent_pressed,
    };
    painter.circle_filled(rect.center(), rect.width() / 2.0, fill);
    let c = rect.center();
    let arm = rect.width() * 0.22;
    let stroke = Stroke::new(t.handle_stroke * 1.5, t.accent_ink);
    painter.line_segment([c + Vec2::new(0.0, arm), c - Vec2::new(0.0, arm)], stroke);
    painter.line_segment([c - Vec2::new(0.0, arm), c + Vec2::new(-arm * 0.8, -arm * 0.2)], stroke);
    painter.line_segment([c - Vec2::new(0.0, arm), c + Vec2::new(arm * 0.8, -arm * 0.2)], stroke);
    if response.has_focus() {
        let radius = rect.width() / 2.0 + t.focus_ring_gap + t.focus_ring_width / 2.0;
        painter.circle_stroke(rect.center(), radius, Stroke::new(t.focus_ring_width, t.accent));
    }
    response
}

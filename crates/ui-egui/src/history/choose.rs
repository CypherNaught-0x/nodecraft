//! Choosing several results of a card to go on with (#1248): the strip's numbers get boxes to tick, all
//! of them within reach however many there are, and below them stands what goes on with the ticked ones.
//! What is ticked is view state shared with the image viewer; the app keeps it (`app/chosen.rs`).
use super::HistoryIntent;
use crate::controls::{self, Look, Size};
use crate::theme::Tokens;
use crate::type_roles::Role;
use nodecraft_engine::continue_cmds::Chosen;
use nodecraft_engine::library_attach_cmds::MAX_ITEMS;
use nodecraft_graph::Node;
use nodecraft_types::{GenerationId, NodeId};

pub const CHOOSE: &str = "Choose several";
pub(super) const CHOOSE_ABOUT: &str = "Tick the results you like and go on with all of them";
/// What going on with the ticked results does, for the button that does it.
pub const ABOUT: &str = "Puts them on the canvas, in the place of this card's result in what comes next. Nothing runs yet.";
pub const FULL: &str = "At most 32 results go on at once";
pub const VIEW_ONLY: &str = "You can look at this project but not change it";
const NONE: &str = "Tick the results to go on with first";
/// Rows of boxes before they scroll.
const ROWS: usize = 5;

/// What is ticked on the open canvas, in the order it was, and whether it can go on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Choosing {
    pub picks: Vec<Chosen>,
    /// The card whose strip has boxes to tick.
    pub open: Option<NodeId>,
    /// Why they can't go on as they are.
    pub why_not: Option<String>,
    /// The person may change the project.
    pub edits: bool,
}

impl Choosing {
    /// How many values of a result are ticked.
    pub fn ticked(&self, node: NodeId, generation: GenerationId) -> usize {
        self.picks.iter().filter(|pick| pick.node == node && pick.generation == generation).count()
    }

    /// Why nothing more can be ticked.
    pub fn full(&self) -> Option<&'static str> {
        (!self.edits).then_some(VIEW_ONLY).or((self.picks.len() >= MAX_ITEMS).then_some(FULL))
    }

    /// Why the ticked ones can't go on.
    pub fn why_not(&self) -> Option<&str> {
        if !self.edits { Some(VIEW_ONLY) } else { self.picks.is_empty().then_some(NONE).or(self.why_not.as_deref()) }
    }

    /// The button that goes on with what is ticked.
    pub fn onward(&self) -> controls::Button<'_> {
        let words = if self.picks.is_empty() { "Continue".into() } else { format!("Continue with {}", self.picks.len()) };
        controls::button(words).look(Look::Primary).enabled(self.why_not())
    }
}

/// The boxes, and what to do with the ticked results.
pub(super) fn boxes(ui: &mut egui::Ui, node: &Node, choosing: &Choosing, t: &Tokens) -> Option<HistoryIntent> {
    let count = node.history.len();
    let mut intent = None;
    let gap = t.space_s;
    let widest = "0".repeat(count.to_string().len());
    let cell = t.check_size + t.space_s + controls::width_of(ui, &widest, Role::Name.weight(500.0));
    let across = ((ui.available_width() + gap) / (cell + gap)).floor();
    // Within what a row can hold before the cast, so it can't overflow.
    let across = if across.is_finite() { across.clamp(1.0, 64.0) as usize } else { 1 };
    let rows = count.div_ceil(across);
    let height = t.min_target.max(Role::Name.line_height());
    ui.spacing_mut().item_spacing.y = t.space_xs;
    let row = |ui: &mut egui::Ui, row: usize, intent: &mut Option<HistoryIntent>| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for (index, result) in node.history.iter().enumerate().skip(row.saturating_mul(across)).take(across) {
                let number = index.saturating_add(1);
                let ticked = choosing.ticked(node.id, result.id);
                let mut on = ticked > 0;
                let why_not = if on { None } else { choosing.full() };
                let used = if node.active == Some(result.id) { ", in use" } else { "" };
                let name = format!("Result {number} of {count}{used}");
                ui.allocate_ui(egui::vec2(cell, height), |ui| {
                    ui.set_min_width(cell);
                    let tick = ui.push_id(result.id, |ui| controls::pick(ui, t, &number.to_string(), &mut on, why_not)).inner;
                    tick.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled() && why_not.is_none(), ticked > 0, &name));
                    let clicked = tick.clicked();
                    // Read only while it is said: a preview walks the result's text.
                    if tick.hovered() && why_not.is_none() {
                        let says = super::preview(result, t);
                        tick.on_hover_text(if used.is_empty() { says } else { format!("In use. {says}") });
                    }
                    if clicked {
                        *intent = Some(HistoryIntent::Tick(result.id));
                    }
                });
                ui.add_space(gap);
            }
        });
    };
    if rows <= ROWS {
        (0..rows).for_each(|n| row(ui, n, &mut intent));
    } else {
        let most = (height + t.space_xs) * ROWS as f32;
        egui::ScrollArea::vertical().id_salt("choose results").max_height(most).auto_shrink([false, true]).show_rows(ui, height, rows, |ui, shown| {
            shown.for_each(|n| row(ui, n, &mut intent));
        });
    }
    let here = choosing.picks.iter().filter(|pick| pick.node == node.id).count();
    let elsewhere = choosing.picks.len().saturating_sub(here);
    if elsewhere > 0 {
        controls::note(ui, t, &format!("{elsewhere} more ticked on other cards"));
    }
    if let Some(why) = choosing.why_not.as_deref().filter(|_| !choosing.picks.is_empty()) {
        crate::feedback::remark(ui, t, crate::feedback::Tone::Warning, why);
    }
    controls::entry_buttons(ui, t, |ui| {
        if choosing.onward().size(Size::Card).show(ui, t).on_hover_text(ABOUT).clicked() {
            intent = Some(HistoryIntent::Continue(None));
        }
        if controls::button("Cancel").look(Look::Quiet).size(Size::Card).name("Cancel choosing").show(ui, t).clicked() {
            intent = Some(HistoryIntent::Choose(None));
        }
    });
    intent
}

//! The bar at the right: who else is here, what runs, sharing, and **Run changed** with its price.
//!
//! With less room it says the same in fewer words, step by step ([`Fold`]): first the people go, then
//! words become icons, and at last what has nothing to tell moves into the project menu. What runs,
//! what waits for a decision and the price of a run stay to the end.
use super::super::*;
use super::changed_price::Changed;
use super::entries::{Control, Entry, Place};
use super::project_bar::bar_control;
use super::{Drawn, Frame, Room, bar};
use crate::controls::{self, Look};
use crate::icons::Icon;
use crate::type_roles::Role;
use egui::Color32;
use nodecraft_engine::run_host::HeldAction;

/// How much the bar says, from everything to the least.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::app) enum Fold {
    Full,
    /// Without the people, who are in the Share panel too.
    Alone,
    /// Queue and Share are icons, with a number where one matters.
    Icons,
    /// So is Run changed, beside its price.
    Price,
    /// What has nothing to tell is in the project menu.
    Few,
    /// What runs and what waits are signs without their numbers.
    Signs,
    /// Everything stands as close together as it can.
    Cost,
    /// Not even the price: only where the bar would leave the window otherwise.
    Least,
}

impl Fold {
    const ALL: [Self; 8] = [Self::Full, Self::Alone, Self::Icons, Self::Price, Self::Few, Self::Signs, Self::Cost, Self::Least];

    /// Where a window of this size starts.
    fn first(room: Room) -> Self {
        match room {
            Room::Wide => Self::Full,
            Room::Small => Self::Icons,
            Room::Tiny => Self::Few,
        }
    }
}

/// How wide the bar is at each [`Fold`].
pub(in crate::app) type Steps = [f32; 8];

/// The first step the room allows that fits into `most`, and how wide it is.
pub(in crate::app) fn fit(steps: &Steps, room: Room, most: f32) -> (Fold, f32) {
    let mut steps = Fold::ALL.into_iter().zip(steps.iter().copied()).filter(|(fold, _)| *fold >= Fold::first(room));
    steps.find(|(fold, width)| *width <= most || *fold == Fold::Least).unwrap_or((Fold::Least, 0.0))
}

/// What is under way and what waits for the person, for the Queue button.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) struct Under {
    /// Jobs that run or wait their turn.
    pub live: usize,
    /// How far they are, of those that say so.
    pub done: Option<f32>,
    /// Paid results without a card, and charges nobody has settled.
    pub yours: usize,
}

impl Under {
    fn running(self) -> Option<String> {
        (self.live > 0).then(|| format!("{} running", self.live))
    }

    fn needs_you(self) -> Option<String> {
        match self.yours {
            0 => None,
            1 => Some("1 needs you".to_owned()),
            n => Some(format!("{n} need you")),
        }
    }

    /// All of it in words; `None` when there is nothing to say.
    pub(super) fn words(self) -> Option<String> {
        let said: Vec<String> = self.running().into_iter().chain(self.needs_you()).collect();
        (!said.is_empty()).then(|| said.join(", "))
    }
}

/// What stands before some words.
#[derive(Clone, Copy)]
enum Mark {
    Icon(Icon),
    /// A ring that fills as far as the jobs are.
    Ring(Option<f32>),
}

struct Part {
    mark: Mark,
    words: String,
    /// It asks for something to be done: its sign has that colour, the words don't.
    alert: bool,
}

/// Everything the bar says now.
pub(in crate::app) struct Says {
    people: usize,
    under: Under,
    /// How sharing goes, once it does; and whether that is well.
    share: Option<(String, bool)>,
    changed: Changed,
    settled: bool,
}

/// The most faces in the bar; the rest are counted.
pub(in crate::app) const FACES: usize = 3;

impl Says {
    fn parts(&self, fold: Fold) -> Vec<Part> {
        let short = fold >= Fold::Icons;
        let count = |n: usize| if fold >= Fold::Signs { String::new() } else { n.to_string() };
        let under = self.under;
        let mut parts = Vec::new();
        if let Some(running) = under.running() {
            let words = if short { count(under.live) } else { running };
            parts.push(Part { mark: Mark::Ring(under.done), words, alert: false });
        }
        if let Some(needs_you) = under.needs_you() {
            let words = if short { count(under.yours) } else { needs_you };
            parts.push(Part { mark: Mark::Icon(Icon::Warning), words, alert: true });
        }
        if parts.is_empty() {
            parts.push(Part { mark: Mark::Icon(Icon::Queue), words: if short { String::new() } else { Entry::Queue.label().to_owned() }, alert: false });
        }
        parts
    }

    fn price(&self, fold: Fold) -> Option<&str> {
        self.changed.price().filter(|_| fold < Fold::Least)
    }

    fn run_words(fold: Fold) -> &'static str {
        if fold < Fold::Price { Entry::Run.label() } else { "" }
    }
}

/// The controls of the bar in their order.
fn placed(controls: &[Control], fold: Fold) -> impl Iterator<Item = &Control> {
    controls.iter().filter(move |control| control.place(Room::Wide, fold) == Place::Actions)
}

/// Between the bar's edge and its buttons.
fn around(room: Room, t: &Tokens) -> f32 {
    ((room.bar_height(t) - bar_control(room, t)) / 2.0).max(0.0)
}

fn people_width(ui: &egui::Ui, people: usize, t: &Tokens) -> f32 {
    if people == 0 {
        return 0.0;
    }
    let shown = people.min(FACES) as f32;
    let more = if people > FACES { t.space_xs + controls::width_of(ui, &format!("+{}", people - FACES), Role::Hint.weight(400.0)) } else { 0.0 };
    t.space_s + shown * (t.min_target + t.space_xs) + more
}

/// Between the edge of a button in the bar and what is in it.
fn padding(words: bool, fold: Fold, room: Room, t: &Tokens) -> f32 {
    if fold >= Fold::Cost {
        return if words { GAP } else { t.space_xs };
    }
    let [card, panel, _] = t.button_padding_x;
    let full = if room == Room::Wide { panel } else { card };
    if words { full } else { (bar_control(room, t) - t.icon_size) / 2.0 }
}

/// Between a mark and its words.
const GAP: f32 = 6.0;

/// Between the play sign and the price, where that is all there is.
fn after_sign(fold: Fold, t: &Tokens) -> f32 {
    if fold >= Fold::Cost { t.space_xs } else { GAP }
}

/// Between what runs and what waits.
fn between(fold: Fold, t: &Tokens) -> f32 {
    if fold >= Fold::Cost { t.space_xs } else { t.space_m }
}

fn part_width(ui: &egui::Ui, part: &Part, t: &Tokens) -> f32 {
    let words = if part.words.is_empty() { 0.0 } else { GAP + controls::width_of(ui, &part.words, Role::Name.weight(500.0)).ceil() };
    t.icon_size + words
}

fn parts_width(ui: &egui::Ui, parts: &[Part], fold: Fold, room: Room, t: &Tokens) -> f32 {
    let words = parts.iter().any(|part| !part.words.is_empty());
    let inside: f32 = parts.iter().map(|part| part_width(ui, part, t)).sum::<f32>() + between(fold, t) * parts.len().saturating_sub(1) as f32;
    inside + padding(words, fold, room, t) * 2.0
}

fn run_width(ui: &egui::Ui, says: &Says, fold: Fold, room: Room, t: &Tokens) -> f32 {
    let words = Says::run_words(fold);
    let price = says.price(fold);
    let mut wide = t.icon_size;
    if !words.is_empty() {
        wide += GAP + controls::width_of(ui, words, Role::Name.weight(500.0)).ceil();
    }
    if let Some(price) = price {
        wide += if words.is_empty() { after_sign(fold, t) } else { t.space_s } + controls::width_of(ui, price, Role::Name.weight(400.0)).ceil();
    }
    wide + padding(!words.is_empty() || price.is_some(), fold, room, t) * 2.0
}

/// Half of the dot that says how sharing goes.
const DOT: f32 = 3.0;

/// A button of words, or of its icon alone.
fn plain_width(ui: &egui::Ui, control: &Control, detail: Option<&str>, fold: Fold, room: Room, t: &Tokens) -> f32 {
    if fold >= Fold::Icons {
        return bar_control(room, t);
    }
    let detail = detail.map_or(0.0, |detail| t.space_s + DOT * 2.0 + GAP + controls::width_of(ui, detail, Role::Name.weight(400.0)).ceil());
    controls::width_of(ui, control.entry.label(), Role::Name.weight(500.0)).ceil() + detail + padding(true, fold, room, t) * 2.0
}

fn width(ui: &egui::Ui, room: Room, controls: &[Control], says: &Says, fold: Fold, t: &Tokens) -> f32 {
    let mut wide = around(room, t) * 2.0;
    if fold == Fold::Full {
        wide += people_width(ui, says.people, t);
    }
    let mut count = 0_usize;
    for control in placed(controls, fold) {
        count += 1;
        wide += match control.entry {
            Entry::Queue => parts_width(ui, &says.parts(fold), fold, room, t),
            Entry::Run => run_width(ui, says, fold, room, t),
            _ => plain_width(ui, control, says.detail(control.entry), fold, room, t),
        };
    }
    if count == 0 { 0.0 } else { (wide + t.space_xs * (count - 1) as f32).ceil() }
}

/// How wide the bar is, step by step.
pub(super) fn steps(ui: &egui::Ui, room: Room, controls: &[Control], says: &Says, t: &Tokens) -> Steps {
    Fold::ALL.map(|fold| width(ui, room, controls, says, fold, t))
}

impl Says {
    fn detail(&self, entry: Entry) -> Option<&str> {
        self.share.as_ref().filter(|_| entry == Entry::Share).map(|(said, _)| said.as_str())
    }
}

/// How many frames a run waits for the text being written to be part of the document.
const HANDED_IN: u8 = 4;

impl NodeCraftApp {
    /// **Run changed** was pressed. The bar leaves an editor its focus, but what was written there
    /// belongs to the run. Call before the cards are drawn: the editor lets go, and hands in its text.
    pub(in crate::app) fn hand_in_text(&self, ctx: &egui::Context) {
        if self.shell.run_asked.is_some()
            && canvas::text_input_focused(ctx)
            && let Some(editor) = ctx.memory(|m| m.focused())
        {
            ctx.memory_mut(|m| m.surrender_focus(editor));
        }
    }

    /// Quotes the run that was asked for and shows its confirmation, as the shortcut does.
    pub(super) fn run_what_changed(&mut self, ctx: &egui::Context) {
        let Some(waited) = self.shell.run_asked else { return };
        // What stays unsaved after that is named in the question.
        if waited < HANDED_IN && self.editors.values().any(EditorState::has_uncommitted) {
            self.shell.run_asked = Some(waited + 1);
            ctx.request_repaint();
            return;
        }
        self.shell.run_asked = None;
        if !self.on_sheet() {
            self.run_whole_command("run.changed");
        }
    }

    /// What runs, and what waits for a decision that costs or keeps money.
    pub(super) fn under_way(&self) -> Under {
        let Some(runs) = &self.runs else { return Under::default() };
        let live: Vec<_> = runs.jobs().iter().filter(|job| !job.state.is_final()).collect();
        let said: Vec<f32> = live
            .iter()
            .filter_map(|job| match job.state {
                nodecraft_engine::run_jobs::JobState::Running { fraction: Some(fraction), .. } if fraction.is_finite() => Some(fraction.clamp(0.0, 1.0)),
                _ => None,
            })
            .collect();
        let done = (!said.is_empty()).then(|| said.iter().sum::<f32>() / said.len() as f32);
        // A result that is held says it for its job, too.
        let held = |job: &&nodecraft_engine::run_jobs::JobView| runs.held().iter().any(|held| (held.canvas, held.node) == (job.canvas, job.node));
        let open = self.shell.charges.waiting(runs.jobs().iter().filter(|job| !held(job)));
        Under { live: live.len(), done, yours: runs.held().iter().filter(|held| held.pending != Some(HeldAction::Use)).count() + open }
    }

    pub(super) fn run_bar_says(&self) -> Says {
        let share = self.sharing.as_ref().map(|sharing| sharing.chip()).filter(|said| said != Entry::Share.label());
        let share = share.map(|said| {
            let short = said.split_once(" · ").map_or(said.as_str(), |(first, _)| first).to_owned();
            let well = short == "Live";
            (short, well)
        });
        Says { people: self.people_here(), under: self.under_way(), share, changed: self.prices.changed().clone(), settled: self.prices.settled() }
    }

    /// The bar at the right.
    #[cfg(test)]
    pub(in crate::app) fn topbar_rect(&self) -> Rect {
        self.shell_frame().actions
    }

    pub(super) fn run_bar(&mut self, ui: &mut egui::Ui, says: &Says, controls: &[Control], frame: &Frame, drawn: &mut Drawn, action: &mut Option<Entry>) {
        if frame.actions.width() <= 0.0 {
            return;
        }
        let t = self.theme.tokens();
        let (room, fold) = (frame.room, frame.fold);
        let around = around(room, t);
        let mut off = Vec::new();
        let layer = bar(ui, egui::Id::new("nodecraft.shell.run"), frame.actions, t, |ui| {
            let inside = egui::UiBuilder::new().max_rect(frame.actions.shrink(around)).layout(egui::Layout::left_to_right(egui::Align::Center));
            ui.scope_builder(inside, |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                if fold == Fold::Full && says.people > 0 {
                    ui.add_space(t.space_s);
                    ui.spacing_mut().item_spacing.x = t.space_xs;
                    // Each leaves its gap behind it, the last one too.
                    self.people_avatars(ui, FACES, t.min_target, t);
                    ui.spacing_mut().item_spacing.x = 0.0;
                }
                for (n, control) in placed(controls, fold).enumerate() {
                    if n > 0 {
                        ui.add_space(t.space_xs);
                    }
                    let name = control.name(ui.ctx());
                    let response = control.gate(ui, |ui, off| match control.entry {
                        Entry::Queue => queue(ui, says, control, &name, fold, room, off, t),
                        Entry::Run => run(ui, says, &name, fold, room, off, t),
                        _ => plain(ui, says, control, &name, fold, room, off, t),
                    });
                    if !control.enabled {
                        off.push(response.rect);
                    }
                    if control.hinted(response).clicked() {
                        *action = Some(control.entry);
                    }
                }
            });
        });
        drawn.layers.push((layer, frame.actions));
        drawn.off.append(&mut off);
    }
}

/// Allocates a button of the bar and paints its ground. Returns what its words are written in.
fn ground(ui: &mut egui::Ui, wide: f32, look: Look, off: bool, room: Room, t: &Tokens) -> (Rect, egui::Response, Color32) {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(wide, bar_control(room, t)), Sense::click());
    let ink = controls::ground(ui, &response, rect, look, off, t);
    controls::ring_inside(ui, &response, rect, f32::from(t.control_radius), t);
    (rect, response, ink)
}

fn look(active: bool) -> Look {
    if active { Look::Secondary } else { Look::Quiet }
}

fn words(ui: &egui::Ui, at: Pos2, text: &str, weight: f32, color: Color32) -> f32 {
    let galley = controls::cut(ui, text, Role::Name.weight(weight), f32::INFINITY);
    let wide = galley.size().x.ceil();
    ui.painter().galley(Pos2::new(at.x, at.y - galley.size().y / 2.0), galley, color);
    wide
}

#[allow(clippy::too_many_arguments)]
fn queue(ui: &mut egui::Ui, says: &Says, control: &Control, name: &str, fold: Fold, room: Room, off: bool, t: &Tokens) -> egui::Response {
    let parts = says.parts(fold);
    let worded = parts.iter().any(|part| !part.words.is_empty());
    let wide = parts_width(ui, &parts, fold, room, t);
    let (rect, response, ink) = ground(ui, wide, look(control.active), off, room, t);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::selected(egui::WidgetType::Button, control.enabled, control.active, name);
        info.current_text_value = control.under_way.clone();
        info
    });
    let mut at = Pos2::new(rect.left() + padding(worded, fold, room, t), rect.center().y);
    for part in &parts {
        let place = Rect::from_center_size(at + Vec2::new(t.icon_size / 2.0, 0.0), Vec2::splat(t.icon_size));
        match part.mark {
            Mark::Icon(icon) => icon.paint(ui.ctx(), ui.painter(), place, if part.alert && !off { t.stale } else { ink }, t),
            Mark::Ring(done) => progress_ring(ui.painter(), place, done, t),
        }
        if !part.words.is_empty() {
            words(ui, at + Vec2::new(t.icon_size + GAP, 0.0), &part.words, 500.0, ink);
        }
        at.x += part_width(ui, part, t) + between(fold, t);
    }
    response
}

/// How far the jobs are. It stands still between their reports, so a window that waits draws nothing.
fn progress_ring(painter: &egui::Painter, rect: Rect, done: Option<f32>, t: &Tokens) {
    let radius = rect.width() / 2.0 - t.stroke_medium;
    painter.circle_stroke(rect.center(), radius, egui::Stroke::new(t.stroke_medium, t.control_stroke));
    // A quarter where nobody says how far it is; and never so little that it looks like none.
    let part = done.unwrap_or(0.25).clamp(0.15, 1.0);
    const POINTS: usize = 32;
    let line = (0..=POINTS)
        .map(|n| {
            let angle = std::f32::consts::TAU * part * n as f32 / POINTS as f32 - std::f32::consts::FRAC_PI_2;
            rect.center() + Vec2::angled(angle) * radius
        })
        .collect();
    painter.add(egui::Shape::line(line, egui::Stroke::new(t.stroke_medium, t.text)));
}

#[allow(clippy::too_many_arguments)]
fn plain(ui: &mut egui::Ui, says: &Says, control: &Control, name: &str, fold: Fold, room: Room, off: bool, t: &Tokens) -> egui::Response {
    let detail = says.detail(control.entry);
    let wide = plain_width(ui, control, detail, fold, room, t);
    let (rect, response, ink) = ground(ui, wide, look(control.active), off, room, t);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::selected(egui::WidgetType::Button, control.enabled, control.active, name);
        info.current_text_value = detail.map(str::to_owned);
        info
    });
    // Live, or not at the moment.
    let well = says.share.as_ref().is_some_and(|(_, well)| *well);
    let state = if off {
        t.text_off
    } else if well {
        t.done
    } else {
        t.stale
    };
    if fold >= Fold::Icons {
        control.entry.icon().paint(ui.ctx(), ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(t.icon_size)), ink, t);
        if detail.is_some() {
            ui.painter().circle_filled(rect.center() + Vec2::new(t.icon_size, -t.icon_size) / 2.0, DOT, state);
        }
        return response;
    }
    let mut at = Pos2::new(rect.left() + padding(true, fold, room, t), rect.center().y);
    at.x += words(ui, at, control.entry.label(), 500.0, ink) + t.space_s;
    if let Some(detail) = detail {
        ui.painter().circle_filled(at + Vec2::new(DOT, 0.0), DOT, state);
        words(ui, at + Vec2::new(DOT * 2.0 + GAP, 0.0), detail, 400.0, if off { t.text_off } else { t.text_muted });
    }
    response
}

fn run(ui: &mut egui::Ui, says: &Says, name: &str, fold: Fold, room: Room, off: bool, t: &Tokens) -> egui::Response {
    let wide = run_width(ui, says, fold, room, t);
    let (rect, response, ink) = ground(ui, wide, Look::Secondary, off, room, t);
    let price = says.price(fold);
    let (enabled, value) = (ui.is_enabled(), says.changed.price());
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name);
        info.current_text_value = value.map(str::to_owned);
        info
    });
    let title = Says::run_words(fold);
    let mut at = Pos2::new(rect.left() + padding(!title.is_empty() || price.is_some(), fold, room, t), rect.center().y);
    Icon::Play.paint(ui.ctx(), ui.painter(), Rect::from_center_size(at + Vec2::new(t.icon_size / 2.0, 0.0), Vec2::splat(t.icon_size)), ink, t);
    at.x += t.icon_size + if title.is_empty() { after_sign(fold, t) } else { GAP };
    if !title.is_empty() {
        at.x += words(ui, at, title, 500.0, ink) + t.space_s;
    }
    if let Some(price) = price {
        let ink = if off || !says.settled {
            t.text_off
        } else if title.is_empty() {
            ink
        } else {
            t.text_muted
        };
        words(ui, at, price, 400.0, ink);
    }
    response
}

//! What a card says about its run and its result: an icon and a word in its title row, and the detail
//! where the result is shown. The app works out what holds (`app/card_states.rs`); this draws it.
use super::rows::ground;
use super::*;
use crate::controls;
use crate::icons::Icon;
use crate::type_roles::Role;
use nodecraft_nodes::Category;

/// What a card that makes a result says while it has none, and once it has one. It may have run
/// all the same, and failed or been stopped: its title row says so.
pub const NO_RESULT: &str = "No result yet";
pub const HAS_RESULT: &str = "Has a result";
/// What opens the queue at a failed job. The word in the title row does, whatever the zoom.
pub(crate) const SHOW_DETAILS: &str = "Show details";
/// What stops a card's run, wherever its button stands.
pub(crate) const STOP: &str = "Stop this card";
pub(crate) const STOP_ABOUT: &str = "Stop this card for this run, and what waits for it. A job already sent may still be billed.";
const STOPPING: &str = "It was asked to stop";

/// Whether a card that makes something has made it; `None` for a source, a note and the like.
pub(super) fn state(node: &Node, descriptor: Option<&NodeDescriptor>) -> Option<&'static str> {
    let makes = node.kind == nodecraft_nodes::technique::ID || descriptor.is_some_and(|d| matches!(d.category, Category::Generation | Category::Action));
    makes.then_some(if node.active.is_some() { HAS_RESULT } else { NO_RESULT })
}

/// The states a card can be in besides idle. Each has an icon of its own, so that its colour is never
/// the only thing that tells it apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    Waiting,
    /// How far it is, from 0 to 1, where that is known.
    Running(Option<f32>),
    Done,
    Stale,
    Unchecked,
    /// The image under a mask isn't the one it was painted on. `true`: its shape changed too, and
    /// nothing runs until that is settled.
    Drifted(bool),
    Failed,
    Stopped,
    /// A paid result waits for a decision.
    Held,
}

impl Kind {
    /// Paints its icon in `place`.
    fn paint(self, ui: &egui::Ui, place: Rect, over_picture: bool, t: &Tokens) {
        let plain = if over_picture { t.chip_text } else { t.text_muted };
        // On a dark chip the colours are the ones made for the dark, whatever the theme.
        let (done, stale, danger) = if over_picture { (DARK.done, DARK.stale, DARK.danger) } else { (t.done, t.stale, t.danger) };
        let (icon, ink) = match self {
            Self::Running(share) => {
                let (line, track) = if over_picture { (t.chip_text, DARK.control_stroke) } else { (t.text, t.control_stroke) };
                return ring(ui.painter(), place, share, line, track);
            }
            Self::Waiting => (Icon::Clock, plain),
            Self::Done => (Icon::Check, done),
            Self::Stale => (Icon::Retry, stale),
            Self::Unchecked | Self::Drifted(false) => (Icon::Warning, stale),
            Self::Failed | Self::Drifted(true) => (Icon::Error, danger),
            Self::Stopped => (Icon::Stop, plain),
            Self::Held => (Icon::Wallet, stale),
        };
        icon.paint(ui.ctx(), ui.painter(), place, ink, t);
    }

    /// The colour of the outline that says it where nothing else fits.
    pub(super) fn outline(self, t: &Tokens) -> Option<egui::Color32> {
        match self {
            Self::Failed | Self::Drifted(true) => Some(t.danger),
            Self::Stale | Self::Unchecked | Self::Drifted(false) | Self::Held => Some(t.stale),
            _ => None,
        }
    }
}

const DARK: &Tokens = &crate::theme::DARK;

/// A circle that fills as work goes on; a quarter of it while nobody can say how far that is.
fn ring(painter: &egui::Painter, place: Rect, share: Option<f32>, line: egui::Color32, track: egui::Color32) {
    let width = place.width() / 7.0;
    let (center, radius) = (place.center(), place.width() / 2.0 - width);
    painter.circle_stroke(center, radius, Stroke::new(width, track));
    let share = share.filter(|share| share.is_finite()).map_or(0.25, |share| share.clamp(0.02, 1.0));
    // At most a line for every 15 degrees.
    let steps = (share * 24.0).ceil().max(1.0) as usize;
    let points = (0..=steps).map(|step| {
        let turn = std::f32::consts::TAU * share * step as f32 / steps as f32;
        center + radius * Vec2::new(turn.sin(), -turn.cos())
    });
    painter.add(egui::Shape::line(points.collect(), Stroke::new(width, line)));
}

/// What can be done about a state. The app does it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Stop,
    /// Quote a run of the card and what it needs that is out of date.
    Refresh,
    /// Open the mask editor.
    Mask,
    /// Quote the run again.
    Again,
    /// Quote what a run left out that stopped at its limit.
    Further,
    /// Open the queue at the failed job.
    Details,
    /// Open the queue.
    Queue,
    /// Record the held result with this number.
    Keep(u64),
    /// Put a Resize card before the card, for a photo too large for it.
    Reduce,
    /// Switch the bypass of the card off.
    Unbypass,
    /// Convert the video the card holds, or can't work on.
    #[cfg(not(target_arch = "wasm32"))]
    Convert,
}

impl Act {
    /// Whether it runs the card.
    pub fn runs(self) -> bool {
        match self {
            Self::Again | Self::Further | Self::Refresh => true,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Convert => true,
            _ => false,
        }
    }
    /// Whether what it does is seen on the canvas, or in a panel of it: App mode closes for it.
    pub fn on_canvas(self) -> bool {
        match self {
            Self::Details | Self::Queue | Self::Mask | Self::Reduce | Self::Unbypass => true,
            #[cfg(not(target_arch = "wasm32"))]
            Self::Convert => true,
            // Their price is asked over the form, and what they do is told on it.
            Self::Again | Self::Further | Self::Refresh | Self::Stop | Self::Keep(_) => false,
        }
    }
}

/// A state as the title row says it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Mark {
    pub kind: Kind,
    /// Beside the icon.
    pub word: Cow<'static, str>,
    /// All of it, for a screen reader.
    pub said: Cow<'static, str>,
    /// More about it, on hover.
    pub about: Cow<'static, str>,
    /// What a press on it does.
    pub act: Option<Act>,
}

/// What a card says in the place of its result when a run gave none.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Message {
    pub title: String,
    pub about: String,
    /// The way on: its words, what they mean, what it does, and why it can't be done now.
    pub main: Option<(&'static str, &'static str, Act, Option<&'static str>)>,
    pub more: Option<Act>,
}

/// What the running jobs of a card were admitted at.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Cost {
    Free,
    Unknown,
    Said(String),
}

impl Cost {
    pub fn price(&self) -> controls::Price<'_> {
        match self {
            Self::Free => controls::Price::Free,
            Self::Unknown => controls::Price::Unknown,
            Self::Said(words) => controls::Price::Said(words),
        }
    }
}

/// A card's run while it goes on.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Going {
    /// How far it is, for the bar: said by the job, or judged by how long it usually takes.
    pub share: Option<f32>,
    /// Stopping it would still do something.
    pub stoppable: bool,
    pub cost: Cost,
}

/// Everything a card says about its run and its result. Empty for one that is idle.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Status {
    /// What the title row says, what matters most first: that one with its word, the others as icons.
    pub marks: Vec<Mark>,
    /// Said on the picture: how long it still takes, or what changed.
    pub note: Option<Cow<'static, str>>,
    pub going: Option<Going>,
    pub message: Option<Message>,
    /// Which failure `message` tells, if it was made from one: it may be about something else.
    pub tells: Option<Work>,
}

/// What failed on a card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Work {
    /// A run somebody asked for.
    Run,
    /// Such a run, which stopped at the most it may cost.
    Limit,
    /// Its recompute after an edit.
    Live,
}

impl Work {
    /// Of a run that failed for `reason`.
    pub(crate) fn of_run(reason: &str) -> Self {
        if nodecraft_engine::run_jobs::is_limit_stop(reason) { Self::Limit } else { Self::Run }
    }
}

/// What an idle card says: nothing.
#[cfg(test)]
pub(crate) static IDLE: Status = Status { marks: Vec::new(), note: None, going: None, message: None, tells: None };

/// Between the marks of a title row.
const APART: f32 = 6.0;

/// Writes what `status` says at the right end of a title `row` whose title is `size` large, with a stop
/// button there when `stop`. Returns where it begins, which is as far as the title may go.
#[allow(clippy::too_many_arguments)]
pub(super) fn marks(ui: &mut egui::Ui, row: Rect, status: &Status, stop: bool, size: f32, zoom: f32, intents: &mut Vec<Intent>, t: &Tokens) -> f32 {
    let mut right = row.right();
    if let Some(going) = status.going.as_ref().filter(|_| stop) {
        let place = Rect::from_center_size(Pos2::new(right - t.min_target / 2.0, row.center().y), Vec2::splat(t.min_target));
        if stop_button(ui, place, going, zoom, t) {
            intents.push(Intent::State(Act::Stop));
        }
        right = place.left() - t.space_xs;
    }
    // The titles' least size on screen is the icons' too.
    let side = t.icon_small_size * size / t.body_size;
    for (n, mark) in status.marks.iter().enumerate() {
        let galley = (n == 0).then(|| {
            let mut format = Role::Label.format(t.text);
            format.font_id.size = size * t.label_size / t.body_size;
            format.line_height = None;
            // Whatever is said, the title keeps some room.
            let mut job = egui::text::LayoutJob::single_section(mark.word.clone().into_owned(), format);
            job.wrap = egui::text::TextWrapping::truncate_at_width((row.width() * 0.6).max(1.0));
            ui.painter().layout_job(job)
        });
        let words = galley.as_ref().map_or(0.0, |galley| galley.size().x + t.space_xs);
        let place = Rect::from_min_max(Pos2::new(right - words - side, row.center().y - side / 2.0), Pos2::new(right, row.center().y + side / 2.0));
        let hit = crate::theme::at_least(place, t.min_target / zoom);
        let response = respond(ui, hit, mark, intents);
        if mark.act.is_some() {
            pill(ui, &response, place, t);
        }
        mark.kind.paint(ui, Rect::from_min_size(place.min, Vec2::splat(side)), false, t);
        if let Some(galley) = galley {
            ui.painter().galley(Pos2::new(right - galley.size().x, place.center().y - galley.size().y / 2.0), galley, t.text);
        }
        crate::focus::ring_if_focused(ui, ui.painter(), &response, place.expand2(Vec2::splat(t.space_xs)), f32::from(t.key_radius), 1.0 / zoom, t);
        // An icon's place to press reaches past it, up to the next one's.
        right = place.left() - APART.max((t.min_target / zoom - side) / 2.0);
    }
    if right < row.right() { right - (t.space_s - APART).max(0.0) } else { right }
}

/// The ground of a word that can be pressed, under the pointer.
fn pill(ui: &egui::Ui, response: &egui::Response, place: Rect, t: &Tokens) {
    let fill = match crate::theme::State::of(response) {
        crate::theme::State::Rest => return,
        crate::theme::State::Hovered => t.control_fill_hover,
        crate::theme::State::Pressed => t.control_fill_pressed,
    };
    ui.painter().rect_filled(place.expand2(Vec2::new(t.space_xs, t.inset)), t.key_radius, fill);
}

/// Listens for a press on `mark`, whose name and explanation it gives.
fn respond(ui: &egui::Ui, hit: Rect, mark: &Mark, intents: &mut Vec<Intent>) -> egui::Response {
    let id = ui.id().with(("state", mark.act.is_some(), std::mem::discriminant(&mark.kind)));
    let said = mark.said.as_ref();
    let mut response = ui.interact(hit, id, if mark.act.is_some() { Sense::click() } else { Sense::hover() });
    match mark.act {
        // What failed is read; that it leads somewhere is a thing of its own.
        Some(act @ (Act::Details | Act::Queue)) => {
            let label = ui.interact(hit, id.with("said"), Sense::hover());
            label.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said));
            let name = if act == Act::Details { SHOW_DETAILS } else { "Show in the queue" };
            response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, ui.is_enabled(), name));
        }
        Some(_) => response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), said)),
        None => response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said)),
    }
    if let Some(act) = mark.act {
        response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
        if response.clicked() {
            intents.push(Intent::State(act));
        }
    }
    if mark.about.is_empty() { response } else { response.on_hover_text(mark.about.as_ref()) }
}

/// The square that stops a run, for a card without a run button to do it.
fn stop_button(ui: &mut egui::Ui, place: Rect, going: &Going, zoom: f32, t: &Tokens) -> bool {
    let hit = crate::theme::at_least(place, t.min_target / zoom);
    let response = ui.interact(hit, ui.id().with("stop"), if going.stoppable { Sense::click() } else { Sense::hover() });
    let name = if going.stoppable { STOP } else { "Stopping" };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled() && going.stoppable, name));
    let ink = if going.stoppable {
        let fill = match crate::theme::State::of(&response) {
            crate::theme::State::Rest => t.control_fill,
            crate::theme::State::Hovered => t.control_fill_hover,
            crate::theme::State::Pressed => t.control_fill_pressed,
        };
        ui.painter().rect_filled(place, t.tile_radius, fill);
        t.text
    } else {
        t.text_off
    };
    Icon::Stop.paint(ui.ctx(), ui.painter(), Rect::from_center_size(place.center(), Vec2::splat(t.icon_small_size)), ink, t);
    crate::focus::ring_if_focused(ui, ui.painter(), &response, place, f32::from(t.tile_radius), 1.0 / zoom, t);
    response.on_hover_text(if going.stoppable { STOP_ABOUT } else { STOPPING }).clicked()
}

/// The run button while its run goes on: what that run costs, and a square that stops it. One that isn't
/// `live` says only the price: a square there would be a second one that does nothing.
pub(super) fn stop_key(ui: &mut egui::Ui, going: &Going, live: bool, intents: &mut Vec<Intent>, t: &Tokens) {
    let price = going.cost.price();
    if !live {
        if let Some(words) = price.words() {
            // As high as the button, which comes back when the card is near enough.
            ui.set_min_height(controls::price_key_height(t));
            ui.add_space(t.space_s);
            ui.label(Role::Name.weight(500.0).text(words, t.text));
        }
        return;
    }
    let response = crate::stock::waiting(ui, true, |ui| {
        ui.add_enabled_ui(going.stoppable, |ui| {
            let response = controls::price_key(ui, t, price, controls::KeyState::Stop);
            let name = if going.stoppable { STOP } else { "Stopping" };
            let mut info = egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), name);
            info.current_text_value = price.words();
            response.widget_info(|| info.clone());
            response
        })
        .inner
    });
    if response.on_hover_text(STOP_ABOUT).on_disabled_hover_text(STOPPING).clicked() {
        intents.push(Intent::State(Act::Stop));
    }
}

/// How tall a chip on a picture is.
pub(crate) const CHIP: f32 = 24.0;
/// What a chip stands on: dark on a `picture`, and like the card's controls elsewhere.
pub(super) fn chip_ground(painter: &egui::Painter, chip: Rect, picture: bool, t: &Tokens) {
    if picture {
        painter.rect_filled(chip, CHIP / 2.0, t.chip_fill);
    } else {
        painter.rect(chip, CHIP / 2.0, t.control_fill, Stroke::new(t.stroke_hairline, t.button_stroke), StrokeKind::Inside);
    }
}

/// The bar along the bottom of a picture that is being made.
const BAR: f32 = 4.0;

/// How far along a run is, where that is drawn as a bar.
fn bar(status: &Status) -> Option<f32> {
    status.going.as_ref().and_then(|going| going.share).filter(|share| share.is_finite())
}

/// How much of a picture's foot that bar takes: the chips stand on it, all at one height.
pub(super) fn bar_room(status: &Status, t: &Tokens) -> f32 {
    if bar(status).is_some() { BAR + t.space_s } else { 0.0 }
}

/// What is said on the picture in `area` while it is made, or once it is out of date. `taken` of its
/// width, at the right, is another chip's. `picture`: there is one; an empty place keeps the card's own
/// colours.
pub(super) fn over(ui: &egui::Ui, area: Rect, picture: bool, status: &Status, taken: f32, t: &Tokens) {
    let (behind, ink) = if picture { (t.chip_fill, t.chip_text) } else { (t.control_fill_pressed, t.text) };
    let painter = ui.painter().with_clip_rect(area.intersect(ui.clip_rect()));
    let bottom = area.bottom() - t.space_s;
    if let Some(share) = bar(status) {
        let track = Rect::from_min_max(Pos2::new(area.left() + t.space_s, bottom - BAR), Pos2::new(area.right() - t.space_s, bottom));
        painter.rect_filled(track, BAR / 2.0, behind);
        let mut done = track;
        done.set_width((track.width() * share.clamp(0.0, 1.0)).max(BAR));
        painter.rect_filled(done, BAR / 2.0, ink);
    }
    let bottom = bottom - bar_room(status, t);
    let Some(note) = &status.note else { return };
    let room = area.width() - t.space_s * 2.0 - NOTE_PADDING * 2.0 - if taken > 0.0 { taken + t.space_s } else { 0.0 };
    let mut job = egui::text::LayoutJob::single_section(note.clone().into_owned(), Role::Label.weight(500.0).format(ink));
    job.wrap = egui::text::TextWrapping::truncate_at_width(room.max(1.0));
    let galley = painter.layout_job(job);
    let chip = Rect::from_min_size(Pos2::new(area.left() + t.space_s, bottom - CHIP), Vec2::new(galley.size().x + NOTE_PADDING * 2.0, CHIP));
    chip_ground(&painter, chip, picture, t);
    painter.galley(chip.min + Vec2::new(NOTE_PADDING, (CHIP - galley.size().y) / 2.0), galley, ink);
    note_response(ui, chip, status, note);
}

/// From a chip's edge to its words.
const NOTE_PADDING: f32 = 10.0;

fn note_response(ui: &egui::Ui, place: Rect, status: &Status, note: &str) {
    // What the title row says already isn't said twice.
    if status.marks.iter().any(|mark| mark.said.contains(note)) {
        return;
    }
    let response = ui.interact(place, ui.id().with("note"), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, note));
}

/// The same in a line of its own, for a card whose result isn't a picture.
pub(super) fn line(ui: &egui::Ui, place: Rect, status: &Status, t: &Tokens) {
    let Some(note) = &status.note else { return };
    let mut job = egui::text::LayoutJob::single_section(note.clone().into_owned(), Role::Hint.format(t.text_muted));
    job.wrap = egui::text::TextWrapping::truncate_at_width(place.width().max(1.0));
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(Pos2::new(place.left(), place.center().y - galley.size().y / 2.0), galley, t.text_muted);
    note_response(ui, place, status, note);
}

/// The least room for what a card holds beside a message.
const BESIDE: f32 = 56.0;
/// The most lines a message explains itself in; the rest is on hover.
const LINES: usize = 3;

/// How a message is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Form {
    /// What happened, why, and what can be done.
    Full,
    /// What happened and what can be done, in one row.
    Row,
}

fn about(ui: &egui::Ui, message: &Message, width: f32, lines: usize, t: &Tokens) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(message.about.clone(), Role::Hint.format(t.text_muted));
    job.wrap = egui::text::TextWrapping { max_width: width.max(1.0), max_rows: lines.max(1), break_anywhere: false, overflow_character: Some('…') };
    ui.painter().layout_job(job)
}

/// How tall `message` is in all its lines in a place this wide.
pub(super) fn height(ui: &egui::Ui, message: &Message, width: f32, t: &Tokens) -> f32 {
    let words = about(ui, message, width - t.space_s * 2.0, LINES, t);
    t.space_s * 2.0 + Role::Name.line_height() + t.space_xs + words.size().y + buttons_height(message, t)
}

fn buttons_height(message: &Message, t: &Tokens) -> f32 {
    if message.main.is_some() || message.more.is_some() { t.space_s + t.card_row_height } else { 0.0 }
}

/// Where in `area` the message goes and in which form, beside what the card `holds`, and what is left
/// for that. Without room for both, what it holds stays: the title row says the rest.
pub(super) fn split(area: Rect, full: f32, holds: bool, t: &Tokens) -> (Option<Rect>, Option<(Rect, Form)>) {
    let row = t.card_row_height + t.space_s * 2.0;
    if !holds {
        // With nothing else to show, a row may fill a low place to its edges.
        let row = t.card_row_height + t.space_xs;
        return match area.height() {
            height if height >= full => (None, Some((area, Form::Full))),
            height if height >= row => {
                (None, Some((area, if height >= full - Role::Hint.line_height() * (LINES as f32 - 1.0) { Form::Full } else { Form::Row })))
            }
            _ => (Some(area), None),
        };
    }
    for (tall, form) in [(full, Form::Full), (row, Form::Row)] {
        if area.height() >= tall + layout::MARGIN + BESIDE {
            let (above, _) = area.split_top_bottom_at_y(area.bottom() - tall - layout::MARGIN);
            return (Some(above), Some((Rect::from_min_max(Pos2::new(area.left(), area.bottom() - tall), area.max), form)));
        }
    }
    (Some(area), None)
}

/// Says in `area` why there is no new result and what can be done about it.
pub(super) fn say(ui: &mut egui::Ui, area: Rect, form: Form, message: &Message, intents: &mut Vec<Intent>, t: &Tokens) {
    ground(ui.painter(), area, t);
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt("message").max_rect(area));
    child.set_clip_rect(area.intersect(ui.clip_rect()));
    let ui = &mut child;
    let title = |ui: &egui::Ui, width: f32| {
        let mut job = egui::text::LayoutJob::single_section(message.title.clone(), Role::Name.weight(600.0).format(t.text));
        job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
        ui.painter().layout_job(job)
    };
    let label = |ui: &egui::Ui, place: Rect, what: &'static str, words: &str| {
        let response = ui.interact(place, ui.id().with(what), Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, words));
        response
    };
    if form == Form::Row {
        let inner = area.shrink2(Vec2::new(t.space_s, 0.0));
        let widths = buttons_width(ui, message, t);
        let name = title(ui, inner.width() - widths - t.space_s);
        let place = Rect::from_min_size(Pos2::new(inner.left(), inner.center().y - name.size().y / 2.0), name.size());
        ui.painter().galley(place.min, name, t.text);
        label(ui, place, "title", &message.title).on_hover_text(&message.about);
        let row = Rect::from_min_max(
            Pos2::new(inner.right() - widths, inner.center().y - t.card_row_height / 2.0),
            Pos2::new(inner.right() + t.space_xs, inner.bottom()),
        );
        buttons(ui, row, message, intents, t);
        return;
    }
    // Where the words of the prompt and of a setting start, too.
    let inner = area.shrink(t.space_s);
    let name = title(ui, inner.width());
    let fixed = Role::Name.line_height() + t.space_xs + buttons_height(message, t);
    let lines = ((inner.height() - fixed) / Role::Hint.line_height()).floor().clamp(1.0, LINES as f32) as usize;
    let words = about(ui, message, inner.width(), lines, t);
    let mut top = inner.top();
    let place = Rect::from_min_size(Pos2::new(inner.left(), top), Vec2::new(inner.width(), Role::Name.line_height()));
    ui.painter().galley(place.min, name, t.text);
    label(ui, place, "title", &message.title);
    top = place.bottom() + t.space_xs;
    let place = Rect::from_min_size(Pos2::new(inner.left(), top), Vec2::new(inner.width(), words.size().y));
    let cut = words.elided;
    ui.painter().galley(place.min, words, t.text_muted);
    let said = label(ui, place, "about", &message.about);
    if cut {
        said.on_hover_text(&message.about);
    }
    let row = Rect::from_min_size(Pos2::new(inner.left(), place.bottom() + t.space_s), Vec2::new(inner.width(), t.card_row_height));
    buttons(ui, row, message, intents, t);
}

const DETAILS: &str = "Details";

fn main_button(message: &Message) -> Option<controls::Button<'static>> {
    message.main.map(|(words, _, _, why_not)| controls::button(words).size(controls::Size::Card).enabled(why_not))
}

fn more_button() -> controls::Button<'static> {
    controls::button(DETAILS).size(controls::Size::Card).look(controls::Look::Quiet)
}

fn buttons_width(ui: &egui::Ui, message: &Message, t: &Tokens) -> f32 {
    let main = main_button(message).map_or(0.0, |button| button.width(ui, t));
    let more = message.more.map_or(0.0, |_| more_button().width(ui, t));
    main + more + if main > 0.0 && more > 0.0 { t.space_xs } else { 0.0 }
}

fn buttons(ui: &mut egui::Ui, row: Rect, message: &Message, intents: &mut Vec<Intent>, t: &Tokens) {
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt("buttons").max_rect(row).layout(egui::Layout::left_to_right(egui::Align::Min)));
    row.spacing_mut().item_spacing.x = t.space_xs;
    if let Some(((_, about, act, _), button)) = message.main.zip(main_button(message))
        && button.show(&mut row, t).on_hover_text(about).clicked()
    {
        intents.push(Intent::State(act));
    }
    if let Some(act) = message.more
        && more_button().show(&mut row, t).on_hover_text("Open the queue at this job").clicked()
    {
        intents.push(Intent::State(act));
    }
}

/// The side of the disc a state's icon stands on in the corner of a card, on screen.
const DISC: f32 = 20.0;

/// How much of a card's top right corner this many `marks` take, on screen.
pub(super) fn corner_size(marks: usize, t: &Tokens) -> Vec2 {
    Vec2::new((DISC + t.space_xs) * marks as f32 + t.space_xs, DISC + t.space_xs)
}

/// The state's icon on a disc in the corner of a card too small for words, a dark one on a `picture`.
/// Returns where another would go, if there is room.
pub(super) fn corner(ui: &egui::Ui, card: Rect, picture: bool, status: &Status, zoom: f32, intents: &mut Vec<Intent>, t: &Tokens) -> Option<Rect> {
    let (disc, icon, gap) = (DISC / zoom, 12.0 / zoom, t.space_xs / zoom);
    let mut center = Pos2::new(card.right() - gap - disc / 2.0, card.top() + gap + disc / 2.0);
    for mark in &status.marks {
        if center.x - disc / 2.0 < card.left() + gap {
            return None;
        }
        let place = Rect::from_center_size(center, Vec2::splat(disc));
        let response = respond(ui, crate::theme::at_least(place, t.min_target / zoom), mark, intents);
        let ready = mark.act.is_some() && crate::theme::State::of(&response) != crate::theme::State::Rest;
        let ground = match (picture, ready) {
            (true, false) => t.chip_fill,
            (true, true) => egui::Color32::BLACK,
            (false, false) => t.control_fill,
            (false, true) => t.control_fill_pressed,
        };
        ui.painter().circle_filled(center, disc / 2.0, ground);
        mark.kind.paint(ui, Rect::from_center_size(center, Vec2::splat(icon)), picture, t);
        crate::focus::ring_if_focused(ui, ui.painter(), &response, place, disc / 2.0, 1.0 / zoom, t);
        center.x -= disc + gap;
    }
    (center.x - disc / 2.0 >= card.left() + gap).then(|| Rect::from_center_size(center, Vec2::splat(disc)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &Tokens = &crate::theme::DARK;

    fn area(height: f32) -> Rect {
        Rect::from_min_size(Pos2::ZERO, Vec2::new(304.0, height))
    }

    #[test]
    fn a_message_never_takes_the_place_of_a_result_that_has_no_room_beside_it() {
        for height in [20.0, 60.0, 119.0, 160.0, 240.0, 400.0] {
            let (content, message) = split(area(height), 110.0, true, T);
            let content = content.unwrap();
            assert!(content.height() >= BESIDE.min(height), "{height}: {content:?}");
            if let Some((place, form)) = message {
                assert!(place.top() >= content.bottom() + layout::MARGIN && place.bottom() == height, "{height}: {content:?} {place:?}");
                assert_eq!(form == Form::Full, height >= 110.0 + layout::MARGIN + BESIDE);
            }
        }
        assert_eq!(split(area(100.0), 110.0, true, T).1, None);
        assert_eq!(split(area(300.0), 110.0, false, T), (None, Some((area(300.0), Form::Full))), "with nothing to show it has it all");
    }

    #[test]
    fn every_state_has_a_sign_of_its_own_beside_its_colour() {
        // The icon for a mask that drifted is the warning or the error it amounts to.
        let kinds = [Kind::Waiting, Kind::Running(None), Kind::Done, Kind::Stale, Kind::Unchecked, Kind::Failed, Kind::Stopped, Kind::Held];
        let ctx = egui::Context::default();
        let mut drawn = Vec::new();
        for kind in kinds {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                kind.paint(ui, Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::splat(14.0)), false, T);
            });
            let texture = output.shapes.iter().find_map(|clipped| match &clipped.shape {
                egui::Shape::Mesh(mesh) => Some(mesh.texture_id),
                egui::Shape::Rect(rect) => rect.brush.as_ref().map(|brush| brush.fill_texture_id),
                _ => None,
            });
            assert!(!output.shapes.is_empty(), "{kind:?} draws nothing");
            output.textures_delta.clear();
            drawn.push(texture);
        }
        for (n, one) in drawn.iter().enumerate() {
            assert!(!drawn[..n].contains(one), "{:?} looks like another state", kinds[n]);
        }
    }
}

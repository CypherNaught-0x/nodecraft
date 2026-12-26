//! The generation card's prompt block (#83): the prompt, what a run of it does (its shape, how many
//! variations, the run settings) and the run button with its price. The button, Command+Enter in the
//! prompt and Enter on the focused card ask the app to generate; the app quotes the run and asks before
//! anything is spent.
use super::generate::{Variations, WIRED, WIRED_EMPTY, count_of, step_count};
use super::rows::{ground, pick};
use super::settings::{Place, entry};
use super::*;
use crate::controls::{self, KeyState, Price, Setting};
use crate::icons::Icon;
use crate::text_preview::Wired;
use crate::type_roles::Role;
use nodecraft_exec::variations::MAX_VARIATIONS;
use nodecraft_nodes::generation::PROMPT;
use nodecraft_types::ParamSpec;

/// What opens the settings of a run that have no room of their own on the card.
pub(crate) const RUN_SETTINGS: &str = "Run settings";
/// Said on a card that reuses an identical earlier result.
pub(crate) const REUSES: &str = "Reuses identical results";
/// Said on a card whose variations all start from one seed.
pub(crate) const SAME_SEED: &str = "Same seed for every variation";
const SAME_SEED_ABOUT: &str = "This card's seed is fixed, so a model that follows its seed returns the same result for each variation, and each is charged. Set the seed to random for different results.";
const VARIATIONS_ABOUT: &str = "Each is a request of its own, priced as such, and a result of its own";
/// In the place of a bypassed card's price, and more about it.
pub(crate) const NOT_RUN: &str = "Not run";
const NOT_RUN_ABOUT: &str = "Bypassed: runs leave this card out, and it costs nothing. Switch bypass off to run it.";
const LISTED_ABOUT: &str = "What your LiteLLM server lists this model at. It isn't a quote: what a run costs is known once it is done.";
const LAST_ABOUT: &str = "What this card's last run with this model cost. The next one may cost more or less.";
/// Between the parts of the footer, which stand close already.
const FOOTER_GAP: f32 = 2.0;
/// The footer keeps room for a price this long, so that one arriving moves nothing.
const USUAL_PRICE: Price<'static> = Price::UpTo("0.00 USD");

pub(super) struct Composer<'a> {
    pub node: &'a Node,
    /// What a wire brings the prompt port: that text replaces the prompt, which is locked and its
    /// draft kept for when the wire goes.
    pub wired: Option<&'a Wired>,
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
    /// How its model runs, for one with several modes.
    pub mode: Option<&'a super::generate::Mode>,
    pub variations: Variations,
    /// What a run costs, as far as it is known.
    pub price: Price<'a>,
    /// What its server lists its model at, and what its last run cost. Neither is this run's price, and
    /// they are said only where that isn't known.
    pub listed_price: Option<&'a nodecraft_engine::model_catalogs::ListPrice>,
    pub last_cost: Option<nodecraft_engine::run_cmds::LastCost>,
    pub selected: bool,
    /// Its run, while that goes on: the button stops it.
    pub going: Option<&'a states::Going>,
    /// A run leaves the card out: there is nothing to press.
    pub bypassed: bool,
    /// The button takes clicks. Too far out it doesn't, and the title row has what stops a run.
    pub live: bool,
}

/// Something about a run that is said above the footer.
pub(super) struct Note {
    pub words: String,
    pub tone: Tone,
    pub about: Option<&'static str>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Tone {
    /// The run is blocked, or a part of the prompt goes nowhere.
    Problem,
    Warning,
    Plain,
}

impl Note {
    pub fn new(tone: Tone, words: impl Into<String>, about: Option<&'static str>) -> Self {
        Self { words: words.into(), tone, about }
    }
}

/// The most characters an option of a ratio in the footer has.
const RATIO: usize = 9;

/// The aspect ratio's parameter, where its options are short enough to be the footer's. It is that whatever
/// is chosen and whatever the run costs, so that neither gives the card another row.
pub(super) fn aspect<'a>(descriptor: &'a NodeDescriptor, roles: Option<&Roles>, visible: Option<&BTreeSet<String>>) -> Option<&'a ParamSpec> {
    let name = roles.and_then(|roles| roles.aspect.as_deref())?;
    let spec = descriptor.params.params.iter().find(|spec| spec.name == name && visible.is_some_and(|names| names.contains(name)))?;
    let short = matches!(&spec.control, ParamControl::Choice { options } if options.iter().all(|option| option.label.chars().nth(RATIO).is_none()));
    short.then_some(spec)
}

/// The option of an aspect ratio in use, if it is one short enough for the footer.
fn shape<'a>(spec: &'a ParamSpec, node: &Node) -> Option<&'a str> {
    let ParamControl::Choice { options } = &spec.control else { return None };
    let Some(Value::Text(current)) = node.params.get(&spec.name).or(spec.default.as_ref()) else { return None };
    options.iter().find(|option| option.value == *current).map(|option| option.label.as_str())
}

/// How much the footer has: from the block's padding, or so far left that the words of its first control
/// start where the prompt's do.
fn footer_room(t: &Tokens) -> f32 {
    t.card_width - (super::layout::MARGIN + t.space_s) * 2.0 + t.space_xs
}

/// The block with all that it says worked out, which how tall it is depends on.
pub(super) struct Block<'a> {
    composer: Composer<'a>,
    prompt: Option<&'a ParamSpec>,
    /// What the prompt is called, for a screen reader and over a wired one.
    name: String,
    value: Option<&'a Value>,
    footer: Footer<'a>,
    notes: Vec<Note>,
}

impl<'a> Block<'a> {
    pub fn new(ui: &egui::Ui, composer: Composer<'a>, t: &Tokens) -> Self {
        let Composer { node, wired, descriptor, roles, visible, elements, mentions, blocked, mode, variations, price, selected, going, bypassed, live, .. } =
            composer;
        let param =
            |name: &str| descriptor.params.params.iter().find(|spec| spec.name == name).filter(|spec| visible.is_some_and(|names| names.contains(&spec.name)));
        let prompt = param(PROMPT);
        // A screen reader hears that a wire feeds it, too.
        let name = prompt.map_or_else(String::new, |spec| match wired {
            None => spec.label.clone(),
            // Its own prompt is what is used then, though it can't be changed here.
            Some(Wired::Empty) => format!("{} · {WIRED_EMPTY}", spec.label),
            Some(_) => format!("{} · {WIRED}", spec.label),
        });
        // While it is worked out too, so that the card doesn't grow once it is.
        let unpriced = !bypassed && matches!(price, Price::Unknown | Price::Pending);
        let value = prompt.and_then(|spec| node.params.get(PROMPT).or(spec.default.as_ref()));
        let counted = roles.and_then(|roles| roles.count.as_deref()).and_then(param);
        // While it runs the button says what that run costs, not what the next one would.
        let price = going.map_or(if bypassed { Price::Said(NOT_RUN) } else { price }, |going| going.cost.price());
        let aspect = aspect(descriptor, roles, visible);
        let mut footer = Footer { node, aspect, shape: false, steps: false, counted, mode, variations, price, selected, going, bypassed, live };
        footer.fit(ui, footer_room(t), t);
        let mut notes = Vec::new();
        if let Some(super::generate::Mode::NoFit(why)) = mode {
            notes.push(Note::new(Tone::Problem, format!("No mode fits: {why}"), None));
        }
        // What a run costs more for comes first: it is what must not be cut.
        run_notes(node, counted, variations, footer.steps, &mut notes);
        if unpriced {
            cost_notes(composer.listed_price, composer.last_cost, &mut notes);
        }
        // Connected text replaces the prompt, whose mentions then feed nothing.
        if let (None | Some(Wired::Empty), Some(Value::Text(prompt))) = (wired, value) {
            mention_notes(prompt, elements, &mut notes);
            super::mention::notes(prompt, mentions, node.id, blocked, &mut notes);
        }
        Self { composer, prompt, name, value, footer, notes }
    }

    /// How tall it is with all it says, for the text it holds or the one being written.
    pub fn height(&self, editor: &EditorState, t: &Tokens) -> f32 {
        let text = match (self.composer.wired, self.value) {
            (Some(Wired::Text(text)), _) => text.as_str(),
            (_, Some(Value::Text(text))) => editor.text.get(PROMPT).map_or(text.as_str(), |draft| draft.text.as_str()),
            _ => editor.text.get(PROMPT).map_or("", |draft| draft.text.as_str()),
        };
        let over = if self.composer.wired.is_some() && self.prompt.is_some() { Role::Hint.line_height() + t.space_xs } else { 0.0 };
        let said = if self.notes.is_empty() { 0.0 } else { Role::Hint.line_height() * self.notes.len() as f32 + t.space_xs };
        super::layout::prompt_height(text) + over + said
    }

    /// Draws it in `area` of the `card`. What it holds is left out of the card's rows.
    pub fn show(self, ui: &mut egui::Ui, (area, card): (Rect, Rect), editor: &mut EditorState, intents: &mut Vec<Intent>, t: &Tokens) {
        let Self { composer, prompt, name, value, footer: run, notes } = self;
        let Composer { node, wired, enabled, mentions, .. } = composer;
        let editable = |name: &str| enabled.is_none_or(|names| names.contains(name));
        ground(ui.painter(), area, t);
        let mut block = ui.new_child(egui::UiBuilder::new().id_salt("composer").max_rect(area));
        block.set_clip_rect(area.intersect(ui.clip_rect()));
        let ui = &mut block;
        let inner = area.shrink(t.space_s);
        let footer = Rect::from_min_max(Pos2::new(inner.left() - t.space_xs, (inner.bottom() - controls::price_key_height(t)).max(inner.top())), inner.max);

        let mut top = inner.top();
        if wired.is_some() && prompt.is_some() {
            let row = Rect::from_min_size(inner.min, Vec2::new(inner.width(), Role::Hint.line_height()));
            line_in(ui, row, Role::Hint.text(&name, t.text_muted)).on_hover_ui(|ui| {
                ui.set_max_width(t.card_width);
                ui.label("A wire feeds this prompt: its text, when not empty, is used instead of what you typed. Your prompt is kept for when you disconnect.");
                if let Some(Value::Text(own)) = value.filter(|value| matches!(value, Value::Text(own) if !own.is_empty()) && wired != Some(&Wired::Empty)) {
                    ui.label(format!("Yours: {}", nodecraft_nodes::mention::display_start(own, t.preview_chars)));
                }
            });
            top = row.bottom() + t.space_xs;
        }
        let bottom = say(ui, Rect::from_min_max(Pos2::new(inner.left(), top + Role::Body.line_height()), Pos2::new(inner.right(), footer.top())), notes, t);
        let text = Rect::from_min_max(Pos2::new(inner.left(), top), Pos2::new(inner.right(), bottom.max(top)));
        if let Some(spec) = prompt {
            let mut place = ui.new_child(egui::UiBuilder::new().id_salt("prompt").max_rect(text));
            match wired {
                Some(wired) => connected(&mut place, &name, wired, value, editor, t),
                None => words(&mut place, node, (spec, &name), value, editable(PROMPT), mentions, editor, intents, t),
            }
            if editor.text.get(PROMPT).is_some_and(|draft| draft.was_focused) {
                ui.painter().rect_stroke(area, t.control_radius, Stroke::new(t.stroke_hairline, t.control_stroke), StrokeKind::Inside);
            }
        }
        run.show(ui, (footer, card), &editable, intents, t);
    }
}

/// The text a run is asked with where a wire brings it, in the room `ui` has. It is read here, not typed;
/// what was typed on the card stays as it was.
fn connected(ui: &mut egui::Ui, name: &str, wired: &Wired, own: Option<&Value>, editor: &mut EditorState, t: &Tokens) {
    if let Some(draft) = editor.text.get_mut(PROMPT) {
        draft.was_focused = false;
        editor.hidden_dirty |= draft.text != draft.original;
    }
    let (text, hint) = match wired {
        Wired::Text(text) => (text.clone(), String::new()),
        Wired::Missing(source) => (String::new(), format!("No text from “{source}” yet")),
        Wired::Unread => (String::new(), "The connected text can't be shown here".to_owned()),
        Wired::Empty => match own {
            Some(Value::Text(own)) => (nodecraft_nodes::mention::display_start(own, t.preview_chars), String::new()),
            _ => (String::new(), String::new()),
        },
    };
    let place = Place::Block { label: name, height: ui.available_height(), hint: &hint, off: false };
    // It is what counts, so it isn't dimmed.
    crate::stock::waiting(ui, true, |ui| ui.push_id(PROMPT, |ui| ui.add_enabled_ui(false, |ui| place.show(ui, text, t))));
}

/// The prompt itself in the room `ui` has.
#[allow(clippy::too_many_arguments)]
fn words(
    ui: &mut egui::Ui,
    node: &Node,
    (spec, name): (&ParamSpec, &str),
    value: Option<&Value>,
    open: bool,
    mentions: &[super::mention::Candidate],
    editor: &mut EditorState,
    intents: &mut Vec<Intent>,
    t: &Tokens,
) {
    ui.push_id(PROMPT, |ui| {
        // Last frame's focus: a submit in this frame is the field's own key press.
        let focused = editor.text.get(PROMPT).is_some_and(|draft| draft.was_focused);
        // With Shift it is Run from here, as on the canvas.
        let run = ui.input(|i| (focused && i.key_pressed(egui::Key::Enter) && i.modifiers.command).then_some(i.modifiers.shift));
        let hint = match node.kind.as_str() {
            nodecraft_nodes::generation::KIND => "Describe the picture",
            nodecraft_nodes::generation::VIDEO_KIND => "Describe the clip",
            nodecraft_nodes::generation::TEXT_KIND => "Say what to write",
            _ => "Write a prompt",
        };
        let place = Place::Block { label: name, height: ui.available_height(), hint, off: !open };
        if open {
            // The text field's id, as `entry` makes it: `TextEdit::id_salt` wraps its salt.
            let field = ui.make_persistent_id(egui::IdSalt::new("value"));
            super::mention::keys(ui, field, editor.text.get_mut(PROMPT), mentions, node.id);
            let top = ui.max_rect().top();
            let changed = entry(ui, &spec.control, value, PROMPT, editor, place, t);
            // Under what is written, not under all the room there is for it.
            let written = editor
                .text
                .get(PROMPT)
                .filter(|_| focused)
                .map_or(0.0, |draft| super::chips::layout(ui, &draft.text, ui.available_width(), Some(Role::Body.format(t.text)), t).size().y + t.space_xs);
            let below = ui.min_rect().bottom().min(top + written);
            let picked = super::mention::list(ui, field, focused, editor.text.get_mut(PROMPT), mentions, node.id, below, t);
            // The click on a row ended the field's focus, which commits the search; the
            // field has its focus back and commits the mention when it is done.
            if let Some(value) = changed.filter(|_| !picked) {
                intents.push(Intent::Parameter { name: PROMPT.into(), value });
            }
        } else {
            // Its words are muted already: it isn't dimmed on top.
            crate::stock::waiting(ui, true, |ui| ui.add_enabled_ui(false, |ui| entry(ui, &spec.control, value, PROMPT, editor, place, t)));
        }
        if let Some(on) = run {
            intents.push(if on { Intent::FromHere } else { Intent::Generate });
        }
    });
}

/// One line of words from the left edge of `place`, cut where it ends.
fn line_in(ui: &mut egui::Ui, place: Rect, words: egui::RichText) -> egui::Response {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.scope_builder(egui::UiBuilder::new().max_rect(place).layout(layout), |ui| ui.add(egui::Label::new(words).truncate())).inner
}

/// Writes `notes` at the bottom of `room`, the worst first, and returns where they start. Those that
/// don't fit are said on hover of the last one.
fn say(ui: &mut egui::Ui, room: Rect, mut notes: Vec<Note>, t: &Tokens) -> f32 {
    let line = Role::Hint.line_height();
    let end = room.bottom() - t.space_xs;
    // The casts are of a small, non-negative number of lines.
    let fits = ((end - room.top()) / line).floor().max(1.0) as usize;
    if notes.is_empty() {
        return end;
    }
    notes.sort_by_key(|note| note.tone);
    let rest = if notes.len() > fits { notes.split_off(fits) } else { Vec::new() };
    let top = end - line * notes.len() as f32;
    let last = notes.len().saturating_sub(1);
    for (n, note) in notes.into_iter().enumerate() {
        let row = Rect::from_min_size(Pos2::new(room.left(), top + line * n as f32), Vec2::new(room.width(), line));
        let (icon, ink) = match note.tone {
            Tone::Problem => (Some((Icon::Error, t.danger)), t.text),
            Tone::Warning => (Some((Icon::Warning, t.stale)), t.text),
            Tone::Plain => (None, t.text_muted),
        };
        let mut left = row.left();
        if let Some((icon, color)) = icon {
            let mark = Rect::from_center_size(Pos2::new(left + t.icon_small_size / 2.0, row.center().y), Vec2::splat(t.icon_small_size));
            icon.paint(ui.ctx(), ui.painter(), mark, color, t);
            left = mark.right() + t.space_xs;
        }
        let more = if n == last && !rest.is_empty() { format!("{} +{}", note.words, rest.len()) } else { note.words.clone() };
        let place = Rect::from_min_max(Pos2::new(left, row.top()), row.max);
        let label = line_in(ui, place, Role::Hint.text(more, ink));
        label.on_hover_ui(|ui| {
            ui.set_max_width(t.card_width);
            ui.label(&note.words);
            if let Some(about) = note.about {
                ui.label(about);
            }
            if n == last {
                for note in &rest {
                    ui.label(&note.words);
                }
            }
        });
    }
    top - t.space_xs
}

/// What a run does beyond making one result for one press, so that nothing it costs or skips hides
/// behind an icon. `steps`: the footer counts the variations.
fn run_notes(node: &Node, counted: Option<&ParamSpec>, variations: Variations, steps: bool, notes: &mut Vec<Note>) {
    let mut said = Vec::new();
    let requested = nodecraft_exec::variations::requested(node);
    let several = (!steps && requested > 1).then(|| format!("{requested} variations"));
    match (variations.alike, several) {
        (true, Some(several)) => notes.push(Note::new(Tone::Warning, format!("{several} · {SAME_SEED}"), Some(SAME_SEED_ABOUT))),
        (true, None) => notes.push(Note::new(Tone::Warning, SAME_SEED, Some(SAME_SEED_ABOUT))),
        (false, several) => said.extend(several),
    }
    if let Some(spec) = counted
        && let Some(count) = count_of(node.params.get(&spec.name).or(spec.default.as_ref())).filter(|count| *count > 1)
    {
        said.push(format!("{count} {} a run", spec.label.to_lowercase()));
    }
    if variations.cache {
        said.push(REUSES.to_owned());
    }
    if !said.is_empty() {
        notes.push(Note::new(Tone::Plain, said.join(" · "), Some("Change this in the run settings")));
    }
}

/// What there is to go by where a run's price can't be known.
fn cost_notes(listed: Option<&nodecraft_engine::model_catalogs::ListPrice>, last: Option<nodecraft_engine::run_cmds::LastCost>, notes: &mut Vec<Note>) {
    if let Some(last) = last {
        let amount = nodecraft_exec::cost::format_money(last.cost);
        let words = if last.whole { format!("Last run cost {amount}") } else { format!("Last run cost at least {amount}") };
        notes.push(Note::new(Tone::Plain, words, Some(LAST_ABOUT)));
    }
    if let Some([amount, per]) = listed.and_then(|listed| listed.headline()) {
        notes.push(Note::new(Tone::Plain, format!("List price {amount} {per}"), Some(LISTED_ABOUT)));
    }
}

/// The Elements `prompt` mentions: plain for one Element, a problem for a name more than one Element
/// has (the run is blocked until one is renamed). Tags no Element goes by (`#ff0000`) stay plain text
/// and aren't listed.
fn mention_notes(prompt: &str, elements: &std::collections::BTreeMap<String, usize>, notes: &mut Vec<Note>) {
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
        let about = "These Elements' reference images go to the model with the prompt";
        notes.push(Note::new(Tone::Plain, format!("Uses {}", used.join(", ")), Some(about)));
    }
    if !shared.is_empty() {
        notes.push(Note::new(Tone::Problem, format!("{}: more than one Element has this name", shared.join(", ")), None));
    }
}

/// The row under the prompt: what changes a run, and the button that starts it.
struct Footer<'a> {
    node: &'a Node,
    aspect: Option<&'a ParamSpec>,
    /// The ratio is chosen here. It is in the run settings where there is no room for it.
    shape: bool,
    /// The variations are counted here, not in the run settings.
    steps: bool,
    counted: Option<&'a ParamSpec>,
    mode: Option<&'a super::generate::Mode>,
    variations: Variations,
    price: Price<'a>,
    selected: bool,
    going: Option<&'a states::Going>,
    bypassed: bool,
    live: bool,
}

impl Footer<'_> {
    /// Finds room in a row `width` wide. The price is never cut, nor what opens the run settings. Where they
    /// don't all fit the variations give way first: how many there are is said above the row, and the ratio
    /// nowhere else.
    fn fit(&mut self, ui: &egui::Ui, width: f32, t: &Tokens) {
        let price = controls::price_key_width(ui, t, self.price).max(controls::price_key_width(ui, t, USUAL_PRICE));
        let room = width - price - t.min_target - FOOTER_GAP;
        let shape = self.aspect.and_then(|spec| shape(spec, self.node)).map(|shown| controls::small_choice_width(ui, t, shown) + FOOTER_GAP);
        self.shape = shape.is_some_and(|shape| shape <= room);
        let steps = controls::stepper_width(t) + FOOTER_GAP;
        self.steps = steps <= room - shape.filter(|_| self.shape).unwrap_or(0.0);
    }

    /// Draws it in `area` of the `card`.
    fn show(&self, ui: &mut egui::Ui, (area, card): (Rect, Rect), editable: &dyn Fn(&str) -> bool, intents: &mut Vec<Intent>, t: &Tokens) {
        let mut row = ui.new_child(egui::UiBuilder::new().id_salt("footer").max_rect(area).layout(egui::Layout::left_to_right(egui::Align::Center)));
        row.spacing_mut().item_spacing.x = FOOTER_GAP;
        let ui = &mut row;
        if let Some((spec, shown)) = self.aspect.filter(|_| self.shape).and_then(|spec| Some((spec, shape(spec, self.node)?))) {
            ui.push_id(&spec.name, |ui| {
                let can = editable(&spec.name);
                let button = controls::small_choice(ui, t, &spec.label, shown, (!can).then_some("Another setting switches this one off"));
                if let ParamControl::Choice { options } = &spec.control
                    && let Some(value) = pick(&button, options, self.ratio(spec), t).filter(|_| can)
                {
                    intents.push(Intent::Parameter { name: spec.name.clone(), value });
                }
                button.on_hover_text(spec.description.as_deref().unwrap_or(&spec.label));
            });
        }
        let current = nodecraft_exec::variations::requested(self.node);
        if self.steps {
            let shown = u32::try_from(current).unwrap_or(u32::MAX);
            let most = u32::try_from(MAX_VARIATIONS).unwrap_or(u32::MAX);
            let step = controls::stepper(ui, t, shown, 1..=most, ["Fewer variations", "More variations"]);
            step_variations(current, step, intents);
        }
        let id = ui.id().with("run settings");
        let open = egui::Popup::is_id_open(ui.ctx(), id);
        let sliders = controls::icon_button(ui, t, Icon::Sliders, RUN_SETTINGS, None, controls::Size::Card, open);
        let frame = egui::Frame::popup(ui.style()).inner_margin(t.space_s);
        let around = {
            let on_screen = |rect: Rect| ui.ctx().layer_transform_to_global(ui.layer_id()).map_or(rect, |to_global| to_global * rect);
            let crate::floating::Bounds { area: free, corner: taken, .. } = crate::floating::bounds(ui.ctx(), t);
            super::popover::Around { free, taken, card: on_screen(card), row: on_screen(area), left: on_screen(sliders.rect).left(), hangs: false }
        };
        let width = t.card_width.min(around.free.width() - t.space_s * 2.0).max(t.min_target);
        let popup = crate::stock::lasting_menu_popup(egui::Popup::menu(&sliders)).id(id);
        // How tall it was the last time says nothing: it may hold something else by now.
        let size = ui.ctx().read_response(id).and_then(|_| popup.get_expected_size());
        let place = around.place(width, size, t);
        let popup = popup.anchor(place.anchor).align(place.align).align_alternatives(&[]).gap(0.0).width(width);
        // Sentences, not a menu's rows: those are set flush on both sides.
        popup.layout(egui::Layout::top_down(egui::Align::Min)).frame(frame).show(|ui| {
            let room = (place.height - frame.total_margin().sum().y).max(0.0);
            egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, |ui| self.settings(ui, editable, intents, t));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| self.key(ui, intents, t));
    }

    /// The ratio in use, as it is saved.
    fn ratio<'s>(&'s self, spec: &'s ParamSpec) -> &'s str {
        match self.node.params.get(&spec.name).or(spec.default.as_ref()) {
            Some(Value::Text(text)) => text.as_str(),
            _ => "",
        }
    }

    /// The run button.
    fn key(&self, ui: &mut egui::Ui, intents: &mut Vec<Intent>, t: &Tokens) {
        if let Some(going) = self.going {
            return states::stop_key(ui, going, self.live, intents, t);
        }
        if self.bypassed {
            controls::price_key(ui, t, self.price, KeyState::Off).on_disabled_hover_text(NOT_RUN_ABOUT);
            return;
        }
        // With nothing set up to generate, the tooltip names the missing setup (#1119).
        let ready = ui.ctx().data(|data| data.get_temp::<bool>(crate::app::empty_canvas::providers_ready_id())).unwrap_or(true);
        let hover = if ready {
            format!("Generate (Enter on the card, or {} in the prompt). Shows the price first.", crate::shortcut::format_shortcut(ui.ctx(), "Command+Enter"))
        } else {
            format!("{}. Open API keys or ComfyUI in the project menu.", crate::app::empty_canvas::NO_PROVIDER)
        };
        // One lit button per selected card, not one per card.
        let response = controls::price_key(ui, t, self.price, if self.selected { KeyState::Lit } else { KeyState::Quiet });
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
        if response.on_hover_text(hover).clicked() {
            intents.push(Intent::Generate);
        }
    }

    /// What the run settings hold: what the footer has no room for, how much a run makes, where it goes and
    /// whether it is made at all.
    fn settings(&self, ui: &mut egui::Ui, editable: &dyn Fn(&str) -> bool, intents: &mut Vec<Intent>, t: &Tokens) {
        ui.spacing_mut().item_spacing = Vec2::splat(super::rows::GAP);
        ui.set_width(ui.available_width());
        // In line with the names in the rows.
        let said = |ui: &mut egui::Ui, text: egui::RichText| {
            egui::Frame::NONE.inner_margin(Vec2::new(t.space_s + t.inset, 0.0)).show(ui, |ui| ui.add(egui::Label::new(text).wrap()));
            ui.add_space(t.space_xs);
        };
        said(ui, Role::Name.text(RUN_SETTINGS, t.text));
        let hint = |ui: &mut egui::Ui, text: &str| said(ui, Role::Hint.text(text, t.text_muted));
        match self.mode {
            Some(super::generate::Mode::Chosen { label, references }) => {
                super::rows::fact(ui, "Mode", Ok(label), 0.0, t);
                hint(ui, if *references { "Chosen by what is wired in: connect reference images to edit from them" } else { "Chosen by what is wired in" });
            }
            Some(super::generate::Mode::NoFit(why)) => {
                crate::feedback::remark(ui, t, crate::feedback::Tone::Error, why);
                ui.add_space(t.space_xs);
            }
            None => {}
        }
        if let Some((spec, ParamControl::Choice { options })) = self.aspect.filter(|_| !self.shape).map(|spec| (spec, &spec.control)) {
            hint(ui, &spec.label);
            let can = editable(&spec.name);
            // All of them side by side: a menu would close the popup it opens from.
            egui::Frame::NONE.inner_margin(Vec2::new(t.space_s, 0.0)).show(ui, |ui| {
                ui.spacing_mut().interact_size.y = t.min_target;
                ui.horizontal_wrapped(|ui| {
                    for option in options {
                        let on = option.value == self.ratio(spec);
                        let name = format!("{} {}", spec.label, option.label);
                        if controls::chip(ui, t, controls::Chip::Words(&option.label), &name, on, !can).clicked() && !on {
                            intents.push(Intent::Parameter { name: spec.name.clone(), value: Some(Value::Text(option.value.clone())) });
                        }
                    }
                });
            });
            ui.add_space(t.space_xs);
        }
        if let Some(spec) = self.counted {
            ui.push_id(&spec.name, |ui| {
                let can = editable(&spec.name);
                let current = count_of(self.node.params.get(&spec.name).or(spec.default.as_ref()));
                let next = |up| current.filter(|_| can).and_then(|count| step_count(&spec.control, count, up));
                let (fewer, more) = (next(false), next(true));
                let shown = current.map_or_else(|| "?".to_owned(), |count| count.to_string());
                let name = spec.label.to_lowercase();
                let (less, plus) = (format!("Fewer {name}"), format!("More {name}"));
                let step = controls::count_row(ui, t, &spec.label, &shown, [fewer.is_some(), more.is_some()], [&less, &plus]);
                let value = match step {
                    -1 => fewer,
                    1 => more,
                    _ => None,
                };
                if let Some(value) = value {
                    intents.push(Intent::Parameter { name: spec.name.clone(), value: Some(value) });
                }
            });
            hint(ui, "How many one request makes");
        }
        egui::Frame::NONE.inner_margin(Vec2::new(t.space_s, 0.0)).show(ui, |ui| {
            let why_not = self.going.map(|_| "It is running");
            if controls::button(crate::app::bypass::FROM_HERE).icon(Icon::Run).size(controls::Size::Card).enabled(why_not).show(ui, t).clicked() {
                intents.push(Intent::FromHere);
                ui.close();
            }
        });
        hint(ui, crate::app::bypass::ABOUT_FROM_HERE);
        let current = nodecraft_exec::variations::requested(self.node);
        if !self.steps {
            let can = [current > 1, current < MAX_VARIATIONS];
            let step = controls::count_row(ui, t, "Variations", &current.to_string(), can, ["Fewer variations", "More variations"]);
            step_variations(current, step, intents);
            hint(ui, VARIATIONS_ABOUT);
        }
        if self.variations.alike {
            crate::feedback::remark(ui, t, crate::feedback::Tone::Warning, SAME_SEED_ABOUT);
            ui.add_space(t.space_xs);
        }
        if current > 1 {
            // Where this canvas puts them: one switch for the whole canvas.
            let mut cards = self.variations.cards;
            if controls::setting_row(ui, t, "Variations as cards", Setting::Switch(&mut cards), None).changed() {
                intents.push(Intent::VariationCards(cards));
            }
            let about = if cards { "Extra variations go on new cards beside this one" } else { "Variations go in this card's history" };
            hint(ui, about);
        }
        // Whether the card reuses an identical earlier result (#1059): a run whose inputs and settings
        // match a result already made, on this card or another, takes that result for free instead of
        // paying again. Off by default for model cards, since a model asked again may answer differently.
        let mut reuse = self.variations.cache;
        if controls::setting_row(ui, t, "Reuse identical results", Setting::Switch(&mut reuse), None).changed() {
            intents.push(Intent::Cache(reuse));
        }
        let about = if reuse {
            "A run with the same inputs and settings as a result already made reuses it, free, instead of asking the model again"
        } else {
            "Every run asks the model again, and a paid model charges for it"
        };
        hint(ui, about);
    }
}

/// Asks for one variation more or fewer, within what a run may make.
fn step_variations(current: usize, step: i32, intents: &mut Vec<Intent>) {
    let next = match step {
        -1 => current.checked_sub(1).filter(|n| *n >= 1),
        1 => current.checked_add(1).filter(|n| *n <= MAX_VARIATIONS),
        _ => None,
    };
    if let Some(next) = next {
        intents.push(Intent::Variations(u64::try_from(next).unwrap_or(1)));
    }
}

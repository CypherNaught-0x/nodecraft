//! How tall a card is and where its parts go. It follows from what is saved and from the canvas alone,
//! never from a loaded picture, the camera or a draft, so that everything that asks gets one answer.
//! A saved canvas keeps its cards within the height they had when it was arranged ([`Legacy`]).
use super::settings::Settings;
use super::*;
use crate::type_roles::Role;
use nodecraft_graph::{Canvas, CardLayout};
use nodecraft_nodes::{Category, generation};
use nodecraft_types::{AssetRef, ParamSpec};

/// What the height of a card follows from besides the card itself.
#[derive(Clone, Copy, Default)]
pub struct Basis<'a> {
    pub descriptor: Option<&'a NodeDescriptor>,
    pub roles: Option<&'a Roles>,
    /// The parameters it shows now; `None` works that out from the descriptor.
    pub visible: Option<&'a BTreeSet<String>>,
    pub layout: CardLayout,
    /// The shape of the picture a wire brings it.
    pub(super) fed: Option<[u32; 2]>,
    /// How many wires come into it.
    pub(super) wires: usize,
}

/// The most cards a picture's shape is followed through.
const HOPS: usize = 16;

impl<'a> Basis<'a> {
    /// The same on a canvas of this `layout`, for a card that isn't on one yet.
    pub fn laid_out(self, layout: CardLayout) -> Self {
        Self { layout, ..self }
    }

    /// What the height of `node` on `canvas` follows from. `wires` are the canvas's, where they were
    /// looked up already.
    pub fn on(
        canvas: Option<&Canvas>,
        wires: Option<&Wires<'_>>,
        node: &Node,
        descriptor: Option<&'a NodeDescriptor>,
        roles: Option<&'a Roles>,
        visible: Option<&'a BTreeSet<String>>,
    ) -> Self {
        let layout = canvas.map(Canvas::card_layout).unwrap_or_default();
        // Only a card that makes a picture out of another and has not done so yet needs that one's shape.
        let makes = descriptor.is_some_and(|d| d.category == Category::Action && makes(d) == Some(Modality::Image));
        let fed = canvas.filter(|_| makes && nodecraft_engine::split::preview_image_of(node).is_none()).and_then(|canvas| fed(canvas, wires, node));
        let wires = match (wires, canvas) {
            (Some(wires), _) => node.inputs.iter().map(|port| wires.at(node.id, Side::Input, &port.name).len()).sum(),
            (None, Some(canvas)) => canvas.edges().values().filter(|edge| edge.to.node == node.id).count(),
            (None, None) => 0,
        };
        Self { descriptor, roles, visible, layout, fed, wires }
    }
}

/// The shape of the first picture wired into `node`, through cards that haven't made theirs yet.
fn fed(canvas: &Canvas, wires: Option<&Wires<'_>>, node: &Node) -> Option<[u32; 2]> {
    let mut at = node;
    let mut wired = None;
    for _ in 0..HOPS {
        let next = at.inputs.iter().filter(|port| port.port_type.modality == Modality::Image).find_map(|port| {
            let edge = match wires {
                Some(wires) => wires.at(at.id, Side::Input, &port.name).first().copied(),
                None => canvas.edges().values().filter(|edge| edge.to.node == at.id && edge.to.port == port.name).min_by_key(|edge| edge.order),
            }?;
            canvas.nodes().get(&edge.from.node)
        });
        let Some(next) = next else { break };
        if let Some(asset) = nodecraft_engine::split::preview_image_of(next) {
            return size_of(asset).or(wired).or(Some(LANDSCAPE));
        }
        wired = Some(chosen(next, None).unwrap_or(LANDSCAPE));
        at = next;
    }
    wired
}

/// What the first output of `d` is.
fn makes(d: &NodeDescriptor) -> Option<Modality> {
    d.outputs.first().map(|port| port.port_type.modality)
}

fn size_of(asset: &AssetRef) -> Option<[u32; 2]> {
    Some([asset.meta.width?, asset.meta.height?]).filter(|size| !size.contains(&0))
}

/// The shapes of what has none of its own yet.
const LANDSCAPE: [u32; 2] = [3, 2];
const WIDE: [u32; 2] = [16, 9];
const PAGE: [u32; 2] = [210, 297];

/// The shape `node` is set to make: its ratio, or its size.
fn chosen(node: &Node, basis: Option<&Basis<'_>>) -> Option<[u32; 2]> {
    let spec = |name: &str| basis?.descriptor?.params.params.iter().find(|spec| spec.name == name);
    let value = |name: &str| node.params.get(name).or_else(|| spec(name)?.default.as_ref());
    let words = |name: &str| match value(name)? {
        Value::Text(text) => generate::ratio(text).or_else(|| generate::ratio(&text.replacen(['x', 'X', '×', '*'], ":", 1))),
        _ => None,
    };
    let number = |name: &str| match value(name)? {
        Value::Unsigned(n) => u32::try_from(n.0).ok(),
        Value::Integer(n) => u32::try_from(n.0).ok(),
        _ => None,
    };
    let ratio = basis.and_then(|basis| basis.roles?.aspect.as_deref()).and_then(words).or_else(|| words("size")).or_else(|| words("image_size"));
    let [w, h] = ratio.map(|(w, h)| [w, h]).or_else(|| Some([number("width")?, number("height")?]))?;
    (w > 0 && h > 0).then_some([w, h])
}

/// What a card was made of before its height followed from what it shows. It is the most a card on a
/// compact canvas has, less [`Tokens::card_lift`].
pub(super) struct Legacy {
    pub parameters: f32,
    pub preview: f32,
    pub answer: f32,
    pub history: f32,
    port_minimum: f32,
}

// Graph payload and descriptor validation both admit at most 256 ports per side.
const MAX_LAYOUT_PORTS: usize = 256;

/// The least height a card had for its ports while those were spread over its side, `pitch` apart.
fn port_minimum(count: usize, pitch: f32) -> f32 {
    if count <= 1 { 0.0 } else { count.min(MAX_LAYOUT_PORTS).saturating_add(1) as f32 * pitch }
}
/// That distance between inputs, and between outputs.
const PITCH: [f32; 2] = [36.0, 44.0];

fn port_minimums(inputs: usize, outputs: usize) -> f32 {
    let [left, right] = PITCH;
    port_minimum(inputs, left).max(port_minimum(outputs, right))
}

impl Legacy {
    pub fn of(node: &Node, descriptor: Option<&NodeDescriptor>, roles: Option<&Roles>, t: &Tokens) -> Self {
        let composer = descriptor.is_some_and(|d| generate::has_composer(node, d));
        // The controls of settings that are hidden count too.
        let controls = descriptor.map_or(t.control_row_height, |d| {
            d.params
                .params
                .iter()
                .filter(|spec| {
                    !(generate::owns_parameter(composer, roles, &spec.name)
                        || node.kind == nodecraft_nodes::comfy_workflow::ID && spec.name == nodecraft_nodes::comfy_workflow::MODEL)
                })
                .map(|spec| {
                    if matches!(spec.control, ParamControl::Asset { .. }) {
                        let remove = node.params.get(&spec.name).or(spec.default.as_ref()).is_some();
                        return t.body_size * 2.0 + t.control_gap * 4.0 + if remove { t.body_size + t.control_gap * 2.0 } else { 0.0 };
                    }
                    let control = match spec.control {
                        ParamControl::Toggle | ParamControl::Choice { .. } => t.body_size + t.control_gap,
                        ParamControl::Text { multiline: true, .. } => t.body_size * t.text_rows as f32,
                        ParamControl::Slider { min: Some(_), max: Some(_), .. } => t.control_row_height / 2.0 + t.body_size + t.control_gap * 2.0,
                        ParamControl::Model => t.body_size * 2.0 + t.control_gap * 3.0,
                        _ => t.control_row_height / 2.0,
                    };
                    t.body_size + t.control_gap + control + t.control_gap * 2.0
                })
                .sum::<f32>()
        });
        // An Export to folder card's own rows: its folder, its buttons and the recipe choice.
        let controls = controls + if node.kind == nodecraft_nodes::export::ID { 3.0 * (t.body_size + t.control_gap * 2.0) } else { 0.0 };
        let composer = if composer { t.composer_body_height - t.card_padding * 2.0 } else { 0.0 };
        let parameters = (controls + composer).max(t.control_row_height / 2.0).min(t.card_max_height - t.card_padding * 2.0);
        let shows = nodecraft_engine::split::preview_image_of(node).is_some()
            // A folder of images shows the images it gives.
            || node.kind == nodecraft_nodes::folder::ID && nodecraft_engine::split::image_rows(node).1 > 0
            // The app previews a PDF source's first page through the image renderer too.
            || node.kind == nodecraft_nodes::document::SOURCE && matches!(node.params.get("asset"), Some(Value::Media(_)))
            || crate::video::video_of(node).is_some()
            || crate::audio::audio_of(node).is_some()
            || crate::mesh_view::mesh_of(node).is_some()
            || node.kind == nodecraft_nodes::generation::AUDIO_KIND
            || node.kind == nodecraft_nodes::deck::ID
            // Live image-action previews can arrive before the first recorded result. Reserve
            // their one region from the declared output, never from transient renderer state.
            || descriptor.is_some_and(|d| d.category == nodecraft_nodes::Category::Action
                && d.outputs.iter().any(|port| port.port_type.modality == nodecraft_types::Modality::Image));
        // A legacy or malformed stored result must not add a third media region to a card
        // whose descriptor promises only text. Its text preview explains the mismatched value.
        let shows = shows && !crate::text_preview::eligible(descriptor);
        // The larger of what is saved and what the kind declares, not what is drawn right now.
        let inputs = node.inputs.len().max(descriptor.map_or(0, |d| d.inputs.len()));
        let outputs = node.outputs.len().max(descriptor.map_or(0, |d| d.outputs.len()));
        let preview = if shows { t.card_preview_height } else { 0.0 };
        let answer = if crate::text_preview::eligible(descriptor) {
            t.card_preview_height * 2.0
        } else if node.kind == nodecraft_nodes::generation::TEXT_KIND {
            t.card_preview_height
        } else {
            0.0
        };
        Self {
            parameters,
            port_minimum: port_minimums(inputs, outputs),
            preview,
            answer,
            // Two rows of buttons that stood at its foot, and the space over them.
            history: if node.history.is_empty() { 0.0 } else { history::height(t) + t.control_gap },
        }
    }

    pub fn height(&self, t: &Tokens) -> f32 {
        (t.card_padding * 2.0 + self.parameters + self.preview + self.answer + self.history).max(self.port_minimum)
    }
}

/// From the card's edge to what it holds, and between its parts.
pub(super) const MARGIN: f32 = 8.0;
/// The least room a prompt block has: two lines and its footer.
pub(super) const PROMPT_LEAST: f32 = 92.0;
/// The most lines of a prompt a card makes room for.
pub(super) const PROMPT_LINES: usize = 6;
/// The least room a picture has while something else needs it.
const SLOT_LEAST: f32 = 120.0;
/// How low and how tall a picture's place may be.
const SLOT: [f32; 2] = [72.0, 380.0];
/// How tall a sound is.
pub(super) const SOUND: f32 = 56.0;
/// The most values a card that works on words has room for.
const WORDS: usize = 3;
/// The least room worth giving to what a run says while it makes something.
const SPARE_LEAST: f32 = 36.0;
/// How much taller than its place a card on a roomy canvas may be drawn, for what passes: a message, a
/// note on its prompt. Cards arranged by a command are further apart than that.
const GROW: f32 = 56.0;
/// How many settings a card on a roomy canvas shows at least before they scroll.
const ROWS: f32 = 12.0;
/// The most characters of a line of body text that fit across what a card holds.
const COLUMNS: usize = 45;

/// How many lines `text` takes in a card, at most `most`. It stops reading there, and errs a little on
/// the side of one too many.
pub(super) fn lines(text: &str, most: usize) -> usize {
    let (mut lines, mut used, mut word) = (1_usize, 0_usize, 0_usize);
    for c in text.chars() {
        if lines >= most {
            break;
        }
        if c == '\n' {
            (lines, used, word) = (lines.saturating_add(1), 0, 0);
            continue;
        }
        // A character of an East Asian script is as wide as two Latin ones.
        let wide = if u32::from(c) >= 0x1100 { 2 } else { 1 };
        used = used.saturating_add(wide);
        word = if c.is_whitespace() { 0 } else { word.saturating_add(wide) };
        if used > COLUMNS && word > 0 {
            // The word that doesn't fit begins the next line; one longer than that is broken.
            lines = lines.saturating_add(1);
            used = if word > COLUMNS { wide } else { word };
            word = used;
        }
    }
    lines.min(most)
}

fn text_height(text: &str, between: [usize; 2], t: &Tokens) -> f32 {
    lines(text, between[1]).max(between[0]) as f32 * Role::Body.line_height() + t.space_s * 2.0
}

/// Where the chip for a card's results goes when its place is this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Chips {
    /// On it, for it is a picture or words.
    Over,
    /// In it, beside a sound.
    Beside,
    /// On a row of the card's ports, as without any place.
    Elsewhere,
}

/// The place a card gives to what it made or holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Slot {
    pub height: f32,
    /// It gives way to the settings down to this.
    pub least: f32,
    /// There is nothing in it yet.
    pub empty: bool,
    pub chips: Chips,
    /// It is left out where it wouldn't have [`SPARE_LEAST`].
    pub optional: bool,
}

impl Slot {
    fn new(height: f32) -> Self {
        Self { height, least: height.min(SLOT_LEAST), empty: false, chips: Chips::Over, optional: false }
    }
    /// For a sound.
    fn sound() -> Self {
        Self { least: SOUND, chips: Chips::Beside, ..Self::new(SOUND) }
    }
    /// For a picture of this shape across the card.
    fn shaped(size: [u32; 2], t: &Tokens) -> Self {
        Self::new(shaped(size, width(t)).clamp(SLOT[0], SLOT[1]))
    }
    fn empty(self) -> Self {
        Self { empty: true, ..self }
    }
    /// For what is said in place of a result.
    pub fn said(height: f32) -> Self {
        Self { least: height, chips: Chips::Elsewhere, ..Self::new(height) }
    }
    /// For what is being made, where the card had no place for it.
    pub fn making() -> Self {
        Self { least: SPARE_LEAST, optional: true, ..Self::new(SLOT_LEAST) }
    }
}

/// How tall something of the shape `size` is at this `width`.
fn shaped([w, h]: [u32; 2], width: f32) -> f32 {
    width * h.max(1) as f32 / w.max(1) as f32
}

/// The most slides a deck's card shows.
pub(crate) const SLIDES: usize = 3;

/// How wide each of `count` slides side by side is.
pub(crate) fn slide_width(room: f32, count: usize, t: &Tokens) -> f32 {
    (room - t.control_gap * count.saturating_sub(1) as f32) / count.max(1) as f32
}

/// How much is under them, for how many there are.
pub(crate) fn slides_foot(t: &Tokens) -> f32 {
    t.label_size + t.control_gap
}

/// How wide what a card holds is.
pub(super) fn width(t: &Tokens) -> f32 {
    t.card_width - MARGIN * 2.0
}

/// The place `node` has for what it made or holds.
fn slot(node: &Node, basis: &Basis<'_>, settings: &Settings<'_>, t: &Tokens) -> Option<Slot> {
    let (d, roomy) = (basis.descriptor, basis.layout == CardLayout::Roomy);
    if crate::text_preview::eligible(d) {
        let foot = if node.history.is_empty() { 0.0 } else { states::CHIP + t.space_s };
        // What it made and what of, as far as three of them show that.
        let rows = basis.wires.max(1).saturating_add(1).min(WORDS) as f32;
        return Some(Slot::new(crate::text_preview::row_height(t) * rows + t.space_s * 2.0 + foot));
    }
    if node.kind == generation::TEXT_KIND {
        let foot = if node.history.is_empty() { 0.0 } else { states::CHIP + t.space_s };
        let answer = generate::answer_of(node).map_or(0.0, |answer| text_height(answer, [3, 14], t) + foot);
        return Some(Slot::new(answer.max(SLOT_LEAST)));
    }
    if node.kind == nodecraft_nodes::deck::ID {
        let slot = match nodecraft_nodes::deck::first_slides(node, SLIDES) {
            0 => Slot::new(SLOT_LEAST),
            // Side by side, with how many there are under them.
            slides => {
                let slide = shaped(chosen(node, Some(basis)).unwrap_or(WIDE), slide_width(width(t) - t.space_s * 2.0, slides, t));
                Slot::new((slide + slides_foot(t) + t.space_s * 2.0).clamp(SLOT[0], SLOT[1]))
            }
        };
        return Some(Slot { chips: Chips::Elsewhere, ..slot });
    }
    let (rows, _) = nodecraft_engine::split::image_rows(node);
    if let Some(first) = rows.first().and_then(|row| row.first()) {
        let shape = size_of(first).unwrap_or(LANDSCAPE);
        // At most four of four, so the casts are exact.
        let (down, across) = (rows.len(), rows.iter().map(Vec::len).max().unwrap_or(1).max(1));
        if down == 1 && across == 1 {
            return Some(Slot::shaped(shape, t));
        }
        let (gaps, gap) = (|n: usize| n.saturating_sub(1) as f32, t.control_gap);
        let tile = (width(t) - gaps(across) * gap) / across as f32;
        return Some(Slot::new((shaped(shape, tile) * down as f32 + gaps(down) * gap).clamp(SLOT[0], SLOT[1])));
    }
    if node.kind == nodecraft_nodes::document::SOURCE
        && let Some(Value::Media(page)) = node.params.get("asset")
    {
        return Some(Slot::shaped(size_of(page).unwrap_or(PAGE), t));
    }
    if let Some(clip) = crate::video::video_of(node) {
        let picture = Slot::shaped(size_of(clip).unwrap_or(WIDE), t);
        return Some(Slot { height: (picture.height + slot::video_controls(t)).min(SLOT[1]), ..picture });
    }
    if node.kind == generation::AUDIO_KIND || crate::audio::audio_of(node).is_some() {
        return Some(Slot::sound());
    }
    if crate::mesh_view::mesh_of(node).is_some() {
        return Some(Slot::shaped(LANDSCAPE, t));
    }
    if node.kind == nodecraft_nodes::folder::ID {
        return Some(Slot::new(if settings::empty_folder(node) { SLOT_LEAST } else { SLOT[0] }).empty());
    }
    // From here on there is nothing to show yet, which a compact canvas has no room for.
    let none = |modality: Modality, shape: Option<[u32; 2]>| {
        let shape = shape.unwrap_or(match modality {
            Modality::Video => WIDE,
            Modality::Document => PAGE,
            _ => LANDSCAPE,
        });
        match modality {
            Modality::Audio => Slot::sound(),
            _ => Slot::shaped(shape, t),
        }
        .empty()
    };
    if let Some(ParamSpec { control: ParamControl::Asset { modality }, .. }) = settings.missing {
        return Some(none(*modality, None));
    }
    let d = d.filter(|d| node.kind == nodecraft_nodes::technique::ID || matches!(d.category, Category::Generation | Category::Action))?;
    let makes = makes(d).filter(|makes| !matches!(makes, Modality::Text | Modality::Style))?;
    // What an action would make can be there before it has run.
    let live = basis.fed.is_some();
    (roomy || live).then(|| none(makes, chosen(node, Some(basis)).or(basis.fed)))
}

/// The parts of a card and how tall each would be with all the room there is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Plan {
    /// Rows of ports.
    pub rows: usize,
    pub slot: Option<Slot>,
    /// All the rows of its settings; 0 without any.
    pub settings: f32,
    pub prompt: Option<f32>,
    /// A line of its own for what is said about its result, or for the chip of its results without any row
    /// of ports to have it.
    pub strip: bool,
    /// The most a card on a compact canvas may have.
    cap: Option<f32>,
}

impl Plan {
    /// Of `node`, whose `settings` are its own on that basis.
    pub fn of(node: &Node, basis: &Basis<'_>, settings: &Settings<'_>, t: &Tokens) -> Self {
        let Basis { descriptor, roles, layout, .. } = *basis;
        // The larger of what is saved and what the kind declares, not what is drawn right now.
        let inputs = node.inputs.len().max(descriptor.map_or(0, |d| d.inputs.len()));
        let outputs = node.outputs.len().max(descriptor.map_or(0, |d| d.outputs.len()));
        let slot = slot(node, basis, settings, t);
        let prompt = settings.composer.then(|| {
            let text = node.params.get(generation::PROMPT).or_else(|| {
                let spec = descriptor?.params.params.iter().find(|spec| spec.name == generation::PROMPT)?;
                spec.default.as_ref()
            });
            prompt_height(if let Some(Value::Text(text)) = text { text } else { "" })
        });
        let rows = inputs.max(outputs).min(MAX_LAYOUT_PORTS);
        Self {
            rows,
            slot,
            settings: settings.rows_height(t),
            prompt,
            strip: !node.history.is_empty() && rows == 0 && slot.is_none_or(|slot| slot.chips == Chips::Elsewhere),
            cap: (layout == CardLayout::Compact).then(|| Legacy::of(node, descriptor, roles, t).height(t) + t.card_lift),
        }
    }

    pub fn strip_height(&self, t: &Tokens) -> f32 {
        if self.strip { states::CHIP + t.control_gap } else { 0.0 }
    }

    /// How tall the card is with everything on it as tall as it would be.
    fn natural(&self, t: &Tokens) -> f32 {
        let mut settings = self.settings;
        let slot = self.slot.map_or(0.0, |slot| slot.height + MARGIN);
        let others = noodle::rows_bottom(self.rows) + MARGIN + slot + self.prompt.map_or(0.0, |prompt| prompt + MARGIN) + self.strip_height(t);
        if self.cap.is_none() {
            let most = (t.card_max_height - others - MARGIN).max(ROWS * (t.card_row_height + rows::GAP) - rows::GAP);
            settings = settings.min(most);
        }
        let settings = if settings > 0.0 { settings + MARGIN } else { 0.0 };
        if self.slot.is_none() && self.prompt.is_none() && settings <= 0.0 && !self.strip { 0.0 } else { others + settings }
    }

    pub fn height(&self, t: &Tokens) -> f32 {
        self.within(self.cap.unwrap_or(f32::MAX), t)
    }

    /// The same, at most `limit` tall but for its ports.
    fn within(&self, limit: f32, t: &Tokens) -> f32 {
        self.natural(t).min(limit).max(noodle::rows_height(self.rows))
    }

    /// The most it is ever drawn at with this many rows of ports.
    pub fn most(&self, rows: usize, t: &Tokens) -> f32 {
        let more = noodle::rows_height(rows).max(least_height(rows, t));
        self.cap.unwrap_or_else(|| self.height(t) + GROW).max(self.height(t)).max(more)
    }

    /// How tall it is drawn while it holds what is in `now` too, of which some passes.
    pub fn drawn(&self, now: &Self, t: &Tokens) -> f32 {
        now.within(self.cap.unwrap_or_else(|| self.height(t) + GROW), t)
    }
}

/// How tall the block with the prompt `text` is, where there is room for all of it.
pub(super) fn prompt_height(text: &str) -> f32 {
    PROMPT_LEAST + lines(text, PROMPT_LINES).saturating_sub(2) as f32 * Role::Body.line_height()
}

/// How tall a card with `rows` rows of ports is that has just room for one setting.
pub(super) fn least_height(rows: usize, t: &Tokens) -> f32 {
    noodle::rows_bottom(rows) + t.card_row_height + MARGIN
}

/// The parts of a card under its ports from top to bottom. One it doesn't have is `None`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Parts {
    pub slot: Option<Rect>,
    pub settings: Option<Rect>,
    pub prompt: Option<Rect>,
    /// Where a line about the result is, without a picture for it to lie on.
    pub strip: Option<Rect>,
}

/// Where the parts of a `card` go. What is short of room gives way in the order picture (down to its
/// least), prompt (down to two lines), rows (which then scroll).
pub(super) fn share(card: Rect, plan: &Plan, t: &Tokens) -> Parts {
    // A low card gives half of its margins so that a setting stays whole.
    let ports = noodle::rows_bottom(plan.rows);
    let margin = ((card.height() - ports - t.card_row_height) / 2.0).clamp(MARGIN / 2.0, MARGIN);
    let (top, mut bottom) = (card.top() + ports + margin, card.bottom() - margin);
    let (left, right) = (card.left() + MARGIN, card.right() - MARGIN);
    let part = |top: f32, height: f32| Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, (top + height).max(top)));
    let strip = plan.strip.then(|| part(bottom - states::CHIP, states::CHIP));
    bottom -= plan.strip_height(t);
    let sets = plan.settings > 0.0;
    let room = |slot: bool| {
        let parts = usize::from(slot) + usize::from(sets) + usize::from(plan.prompt.is_some());
        (bottom - top - MARGIN * parts.saturating_sub(1) as f32).max(0.0)
    };
    let mut slot = plan.slot;
    let prompt_least = plan.prompt.map_or(0.0, |prompt| prompt.min(PROMPT_LEAST));
    if slot.is_some_and(|slot| slot.optional && room(true) - plan.settings - prompt_least < SPARE_LEAST) {
        slot = None;
    }
    let room = room(slot.is_some());
    let least = slot.map_or(0.0, |slot| slot.least);
    let settings = if sets { plan.settings.min((room - least - prompt_least).max(t.card_row_height * 2.0)).min(room) } else { 0.0 };
    let mut rest = room - settings;
    // The picture first, then the lines of the prompt; what neither needs is the picture's again.
    let mut tall = slot.map_or(0.0, |slot| slot.height.min((rest - prompt_least).max(slot.least.min(rest))));
    rest -= tall;
    let prompt = plan.prompt.map(|prompt| if slot.is_some() { prompt.min(rest) } else { rest });
    if slot.is_some() {
        tall += (rest - prompt.unwrap_or(0.0)).max(0.0);
    }
    // Rows alone have all of it: what one of them can use, it does.
    let settings = if sets && slot.is_none() && prompt.is_none() { room } else { settings };
    let mut at = top;
    let mut next = |shown: bool, height: f32| {
        shown.then(|| {
            let rect = part(at, height);
            at = rect.bottom() + MARGIN;
            rect
        })
    };
    let slot = next(slot.is_some(), tall);
    let settings = next(sets, settings);
    Parts { slot, settings, prompt: next(prompt.is_some(), prompt.unwrap_or(0.0)), strip }
}

/// Room enough for any card with the ports and results of `node`, whatever its kind and its canvas, without
/// looking those up.
pub(super) fn broadphase_size(node: &Node, t: &Tokens) -> Vec2 {
    let rows = node.inputs.len().max(node.outputs.len()).min(MAX_LAYOUT_PORTS);
    let ports = port_minimums(node.inputs.len(), node.outputs.len()).max(noodle::rows_height(rows));
    let compact = t.card_max_height + t.card_preview_height * 2.0 + if node.history.is_empty() { 0.0 } else { history::height(t) + t.control_gap };
    let block = PROMPT_LEAST + PROMPT_LINES as f32 * Role::Body.line_height();
    let settings = t.card_max_height.max(ROWS * (t.card_row_height + rows::GAP));
    let roomy = noodle::rows_bottom(rows) + SLOT[1] + settings + block + states::CHIP + MARGIN * 6.0 + GROW;
    Vec2::new(t.card_width, (compact.max(ports) + t.card_lift).max(roomy))
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &Tokens = &crate::theme::DARK;
    /// The title, a row of ports and the margin under it.
    const UNDER: f32 = 72.0;

    fn plan(slot: Option<Slot>, settings: f32, prompt: Option<f32>) -> Plan {
        Plan { rows: 1, slot, settings, prompt, strip: false, cap: None }
    }

    /// Of a card this tall.
    fn parts(height: f32, plan: &Plan) -> Parts {
        share(Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(T.card_width, height)), plan, T)
    }

    fn all(parts: &Parts) -> Vec<Rect> {
        [parts.slot, parts.settings, parts.prompt, parts.strip].into_iter().flatten().collect()
    }

    fn picture(size: [u32; 2]) -> Slot {
        Slot::shaped(size, T)
    }

    #[test]
    fn the_parts_fill_the_card_without_touching() {
        for slot in [None, Some(picture([3, 2])), Some(Slot::sound()), Some(Slot::said(100.0)), Some(Slot::making())] {
            for settings in [0.0, 28.0, 124.0, 700.0] {
                for prompt in [None, Some(PROMPT_LEAST), Some(164.0)] {
                    for strip in [false, true] {
                        let plan = Plan { strip, ..plan(slot, settings, prompt) };
                        let natural = plan.height(T);
                        // The least a card with these has room for.
                        let least = if prompt.is_some() {
                            220.0
                        } else if strip {
                            150.0
                        } else {
                            100.0
                        };
                        for height in [least, 170.0_f32.max(least), 290.0, 430.0, 560.0, 900.0, natural] {
                            let parts = parts(height, &plan);
                            let shown = all(&parts);
                            assert!(shown.iter().all(|r| r.left() == 108.0 && r.right() == 412.0 && r.height() >= 0.0), "{parts:?}");
                            assert!(shown.windows(2).all(|pair| pair[1].top() >= pair[0].bottom()), "{height} {plan:?}: {parts:?}");
                            if height >= 430.0
                                && let Some(last) = shown.last()
                            {
                                assert_eq!(last.bottom(), 50.0 + height - 8.0, "{height} {plan:?}: {parts:?}");
                            }
                        }
                        // So many rows scroll before anything else has all it would like.
                        if settings > 380.0 {
                            continue;
                        }
                        // With all the room there is nothing is cut, and no picture has bars above and below it.
                        let parts = parts(natural, &plan);
                        if let Some((area, slot)) = parts.slot.zip(slot) {
                            assert!((area.height() - slot.height).abs() < 0.01, "{plan:?}");
                        }
                        assert_eq!(parts.prompt.map(|r| r.height()), prompt, "{plan:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_picture_gives_way_first_then_the_prompt_and_then_the_rows_scroll() {
        let plan = plan(Some(picture([1, 1])), 124.0, Some(164.0));
        let heights = |height: f32| {
            let parts = parts(height, &plan);
            [parts.slot, parts.settings, parts.prompt].map(|r| r.unwrap().height())
        };
        let least = UNDER + 124.0 + 8.0 + 8.0 + 8.0;
        assert_eq!(heights(least + 304.0 + 164.0), [304.0, 124.0, 164.0]);
        assert_eq!(heights(least + 230.0 + 92.0), [230.0, 124.0, 92.0]);
        assert_eq!(heights(least + SLOT_LEAST + 92.0), [SLOT_LEAST, 124.0, 92.0]);
        assert_eq!(heights(least + SLOT_LEAST + 92.0 - 40.0), [SLOT_LEAST, 84.0, 92.0]);
    }

    fn asset(size: Option<[u32; 2]>, mime: &str) -> Value {
        let meta = nodecraft_types::MediaMeta { width: size.map(|s| s[0]), height: size.map(|s| s[1]), ..Default::default() };
        Value::Media(AssetRef { hash: nodecraft_types::Blake3::from_bytes([7; 32]), mime: mime.parse().unwrap(), meta })
    }

    fn made(node: &mut Node, value: Value) {
        let id = nodecraft_types::GenerationId::from_bytes([node.history.len() as u8 + 1; 16]);
        node.history.push(nodecraft_graph::Generation::new(id, vec![value]));
        node.active = Some(id);
    }

    /// Every kind the app has, a card of each, empty and with a result of each sort.
    fn cards() -> Vec<(Node, NodeDescriptor)> {
        let kinds = nodecraft_nodes::Registry::builtins().unwrap();
        let mut cards = Vec::new();
        for kind in kinds.descriptors() {
            let empty = Node { inputs: kind.inputs.clone(), outputs: kind.outputs.clone(), ..Node::new(NodeId::from_bytes([1; 16]), kind.id.clone()) };
            let mut held = vec![empty.clone()];
            let words = Value::Text("A line of it\n".repeat(40));
            for value in [
                asset(Some([1536, 1024]), "image/png"),
                asset(Some([1024, 1536]), "image/png"),
                asset(Some([u32::MAX, 1]), "image/png"),
                asset(Some([0, u32::MAX]), "image/png"),
                Value::List(vec![asset(None, "image/png"); 40]),
                asset(Some([1920, 1080]), "video/mp4"),
                asset(None, "audio/wav"),
                asset(None, "model/gltf-binary"),
                words.clone(),
            ] {
                let mut node = empty.clone();
                made(&mut node, value.clone());
                held.push(node);
                let mut node = empty.clone();
                node.params.insert("asset".into(), value);
                held.push(node);
            }
            let mut node = empty;
            node.params.extend(["prompt", "text"].map(|name| (name.to_owned(), words.clone())));
            held.push(node);
            cards.extend(held.into_iter().map(|node| (node, kind.clone())));
        }
        cards
    }

    fn size_on(node: &Node, kind: &NodeDescriptor, layout: CardLayout) -> f32 {
        super::size(node, &Basis { descriptor: Some(kind), layout, ..Basis::default() }, T).y
    }

    #[test]
    fn no_card_of_a_saved_canvas_reaches_lower_than_it_did() {
        for (node, kind) in cards() {
            for ports in [None, Some(0), Some(1), Some(2), Some(3), Some(40), Some(256)] {
                let mut kind = kind.clone();
                if let Some(ports) = ports {
                    let port = |i| nodecraft_graph::Port {
                        name: format!("port{i}"),
                        port_type: nodecraft_types::PortType { modality: nodecraft_types::Modality::Text, many: false },
                    };
                    kind.inputs = (0..ports).map(port).collect();
                }
                let node = Node { inputs: kind.inputs.clone(), ..node.clone() };
                let height = size_on(&node, &kind, CardLayout::Compact);
                let before = Legacy::of(&node, Some(&kind), None, T).height(T);
                assert!(height <= before + T.card_lift, "{} with {ports:?} inputs: {height}, before {before}", kind.id);
                assert!(height <= broadphase_size(&node, T).y);
            }
        }
    }

    #[test]
    fn a_card_is_never_taller_than_the_view_is_searched_for_it() {
        for (node, kind) in cards() {
            let height = size_on(&node, &kind, CardLayout::Roomy);
            assert!(height.is_finite() && height + GROW <= broadphase_size(&node, T).y, "{}: {height}", kind.id);
        }
    }

    #[test]
    fn a_picture_has_the_height_of_its_shape_from_what_is_saved() {
        let kinds = nodecraft_nodes::Registry::builtins().unwrap();
        let kind = kinds.get("source.image").unwrap().descriptor().clone();
        let of = |size: Option<[u32; 2]>, layout| {
            let mut node = Node { outputs: kind.outputs.clone(), ..Node::new(NodeId::from_bytes([1; 16]), "source.image") };
            node.params.insert("asset".into(), asset(size, "image/png"));
            size_on(&node, &kind, layout)
        };
        // What the paper says of a picture source: its slot, and no row under it.
        assert_eq!(of(Some([1536, 1024]), CardLayout::Compact).round(), 283.0);
        assert_eq!(of(None, CardLayout::Compact).round(), 283.0, "of unknown size: the usual shape");
        assert_eq!(of(Some([1000, 1000]), CardLayout::Roomy), UNDER + 304.0 + 8.0);
        assert_eq!(of(Some([800, 1000]), CardLayout::Roomy), UNDER + 380.0 + 8.0);
        // However long or flat it says it is.
        for size in [[1, u32::MAX], [u32::MAX, 1], [0, 0], [u32::MAX, u32::MAX]] {
            let height = of(Some(size), CardLayout::Roomy);
            assert!((UNDER + SLOT[0] + 8.0..=UNDER + SLOT[1] + 8.0).contains(&height), "{size:?}: {height}");
        }
        let low = of(Some([1000, 1000]), CardLayout::Compact);
        assert!(low < UNDER + 304.0, "an old canvas keeps its bottom edge, and the picture gives way: {low}");
    }

    #[test]
    fn one_setting_is_whole_on_the_lowest_card() {
        let one = |height: f32| parts(height, &plan(None, 28.0, None)).settings.unwrap().translate(Vec2::new(0.0, -50.0));
        // What a card with one choice, and one from a plugin of another version, have.
        assert_eq!((one(100.0).top(), one(100.0).bottom()), (68.0, 96.0));
        assert_eq!(one(least_height(1, T)).height(), 28.0);
        assert_eq!((one(120.0).top(), one(120.0).bottom()), (72.0, 112.0));
    }

    #[test]
    fn a_text_is_counted_in_lines_and_never_read_further_than_it_shows() {
        assert_eq!([lines("", 6), lines("one", 6), lines("one\ntwo\n", 6)], [1, 1, 3]);
        assert_eq!(lines(&"word ".repeat(9), 6), 1, "45 characters");
        assert_eq!(lines(&"word ".repeat(10), 6), 2);
        assert_eq!(lines(&"w".repeat(91), 6), 3, "one word longer than a line is broken");
        assert_eq!(lines(&"字".repeat(23), 6), 2, "twice as wide");
        assert_eq!(lines(&"x\n".repeat(1_000_000), 6), 6);
        assert_eq!(prompt_height("short"), PROMPT_LEAST);
        assert_eq!(prompt_height(&"x\n".repeat(50)), 164.0);
    }

    #[test]
    fn a_shape_is_read_from_a_ratio_or_a_size_and_nonsense_is_none() {
        let mut node = Node::new(NodeId::from_bytes([1; 16]), "test");
        for (text, shape) in [("16:9", Some([16, 9])), ("1024x1536", Some([1024, 1536])), ("auto", None), ("0x5", None), ("9999999x1", None)] {
            node.params.insert("size".into(), Value::Text(text.into()));
            assert_eq!(chosen(&node, None), shape, "{text}");
        }
        node.params.clear();
        node.params.insert("width".into(), Value::Unsigned(Unsigned(u64::MAX)));
        node.params.insert("height".into(), Value::Unsigned(Unsigned(3)));
        assert_eq!(chosen(&node, None), None);
        node.params.insert("width".into(), Value::Unsigned(Unsigned(4)));
        assert_eq!(chosen(&node, None), Some([4, 3]));
    }
}

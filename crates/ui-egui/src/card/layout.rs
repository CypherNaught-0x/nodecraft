//! Logical card geometry. Never depends on widget output, camera scale or transient drafts.
use super::*;

/// Reserved body sections in world points. The same metrics drive all geometry consumers.
pub(super) struct Metrics {
    pub parameters: f32,
    pub preview: f32,
    pub answer: f32,
    pub history: f32,
    port_minimum: f32,
    /// Rows of ports.
    rows: usize,
    /// Whether anything stands under those: a card without settings that shows nothing ends there.
    holds: bool,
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

impl Metrics {
    pub fn of(node: &Node, descriptor: Option<&NodeDescriptor>, t: &Tokens) -> Self {
        Self::with_roles(node, descriptor, None, t)
    }

    pub fn with_roles(node: &Node, descriptor: Option<&NodeDescriptor>, roles: Option<&Roles>, t: &Tokens) -> Self {
        let composer = descriptor.is_some_and(|d| generate::has_composer(node, d));
        // Reserve declared conditional controls too: changing a value must not move ports/wires.
        // Unlike the old per-field multiplier, each control pays only for the rows it uses.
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
        let sets = controls + composer > 0.0;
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
            rows: inputs.max(outputs).min(MAX_LAYOUT_PORTS),
            holds: sets || preview + answer > 0.0 || !node.history.is_empty(),
            preview,
            answer,
            // Two compact history button rows, plus separation from the parameters.
            history: if node.history.is_empty() { 0.0 } else { history::height(t) + t.control_gap },
        }
    }

    /// How tall the card was while its title stood above it and its ports beside what it holds.
    fn legacy_height(&self, t: &Tokens) -> f32 {
        (t.card_padding * 2.0 + self.content()).max(self.port_minimum)
    }

    fn content(&self) -> f32 {
        self.parameters + self.preview + self.answer + self.history
    }

    /// The title, the rows of ports, and what the card holds. It begins [`Tokens::card_lift`] higher
    /// than the card did and never ends lower: what is under it on a saved canvas stays clear.
    pub fn size(&self, t: &Tokens) -> Vec2 {
        let rows = noodle::rows_height(self.rows);
        let height = if self.holds { noodle::rows_bottom(self.rows) + self.content() + MARGIN * 2.0 } else { rows };
        Vec2::new(t.card_width, height.min(self.legacy_height(t) + t.card_lift).max(rows))
    }
}

/// From the card's edge to what it holds, and between its parts.
pub(super) const MARGIN: f32 = 8.0;
/// The least room a prompt block has: two lines and its footer.
const PROMPT_LEAST: f32 = 92.0;
/// The room a prompt block has where there is any to spare: six lines.
const PROMPT_ROOM: f32 = 164.0;
/// The least room worth giving to a result that is still to come: a line that says so.
const SPARE_LEAST: f32 = 36.0;
/// The least room a picture has.
const SLOT_LEAST: f32 = 120.0;

/// What a card has to show above its settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Want {
    Nothing,
    /// A place for the result to come, where there is room to spare.
    Spare,
    /// A picture, a clip, a model or an answer: the more room the better.
    Shown,
    /// A row with a sound, this tall, where something else can use the rest.
    Row(f32),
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
    pub history: Option<Rect>,
}

/// Where the parts of a `card` with `rows` rows of ports go, whose size is given: `history` is the height
/// kept for its strip, `settings` how tall its rows are, all of them. What is short of room gives way in the
/// order prompt, picture, rows, which then scroll.
pub(super) fn share(card: Rect, rows: usize, history: f32, want: Want, settings: f32, prompt: bool, t: &Tokens) -> Parts {
    // A low card gives half of its margins so that a setting stays whole.
    let ports = noodle::rows_bottom(rows);
    let margin = ((card.height() - ports - t.card_row_height) / 2.0).clamp(MARGIN / 2.0, MARGIN);
    let (top, mut bottom) = (card.top() + ports + margin, card.bottom() - margin);
    let (left, right) = (card.left() + MARGIN, card.right() - MARGIN);
    let part = |top: f32, height: f32| Rect::from_min_max(Pos2::new(left, top), Pos2::new(right, (top + height).max(top)));
    let strip = (history > 0.0).then(|| part(bottom - (history - t.control_gap), history - t.control_gap));
    if history > 0.0 {
        bottom -= history;
    }
    let rows = settings > 0.0;
    let room = |slot: bool| {
        let parts = usize::from(slot) + usize::from(rows) + usize::from(prompt);
        (bottom - top - MARGIN * parts.saturating_sub(1) as f32).max(0.0)
    };
    let slot_wanted = match want {
        Want::Nothing => false,
        Want::Spare => room(true) - settings - if prompt { PROMPT_ROOM } else { 0.0 } >= SPARE_LEAST,
        Want::Shown | Want::Row(_) => true,
    };
    let room = room(slot_wanted);
    let slot_least = match want {
        _ if !slot_wanted => 0.0,
        Want::Row(height) => height,
        Want::Spare => SPARE_LEAST,
        _ => SLOT_LEAST,
    };
    let prompt_least = if prompt { PROMPT_LEAST } else { 0.0 };
    let settings = if rows { settings.min((room - slot_least - prompt_least).max(t.card_row_height * 2.0)).min(room) } else { 0.0 };
    let rest = room - settings;
    let (slot, prompt_height) = match want {
        _ if !slot_wanted => (0.0, if prompt { rest } else { 0.0 }),
        Want::Row(height) if prompt => (height.min(rest), (rest - height).max(0.0)),
        _ if prompt => {
            let height = (rest - slot_least).clamp(PROMPT_LEAST, PROMPT_ROOM).min(rest);
            (rest - height, height)
        }
        _ => (rest, 0.0),
    };
    // Rows alone have all of it: what one of them can use, it does.
    let settings = if rows && !slot_wanted && !prompt { room } else { settings };
    let mut at = top;
    let mut next = |shown: bool, height: f32| {
        shown.then(|| {
            let rect = part(at, height);
            at = rect.bottom() + MARGIN;
            rect
        })
    };
    let slot = next(slot_wanted, slot);
    let settings = next(rows, settings);
    Parts { slot, settings, prompt: next(prompt, prompt_height), history: strip }
}

/// Cheap broadphase for admitted instances and placeholders. Parameter budgets are capped;
/// both output regions can coexist, and history is independent. Admission requires the
/// resolved ports to equal the saved ports, so these counts also bound instance schemas.
pub(super) fn broadphase_size(node: &Node, t: &Tokens) -> Vec2 {
    let rows = node.inputs.len().max(node.outputs.len()).min(MAX_LAYOUT_PORTS);
    let ports = port_minimums(node.inputs.len(), node.outputs.len()).max(noodle::rows_height(rows));
    let body = t.card_max_height + t.card_preview_height * 2.0 + if node.history.is_empty() { 0.0 } else { history::height(t) + t.control_gap };
    Vec2::new(t.card_width, body.max(ports) + t.card_lift)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: &Tokens = &crate::theme::DARK;
    /// The title and a row of ports, less the margin over what follows and the one these tests count.
    const UNDER: f32 = 56.0;

    /// Of a card that has `height` left under its title, with one row of ports.
    fn parts(height: f32, history: f32, want: Want, settings: f32, prompt: bool) -> Parts {
        share(Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::new(T.card_width, height + UNDER)), 1, history, want, settings, prompt, T)
    }

    fn all(parts: &Parts) -> Vec<Rect> {
        [parts.slot, parts.settings, parts.prompt, parts.history].into_iter().flatten().collect()
    }

    #[test]
    fn the_parts_fill_the_card_without_touching() {
        for height in [120.0, 141.0, 220.0, 380.0, 470.0, 650.0, 900.0] {
            for history in [0.0, 50.0] {
                for want in [Want::Nothing, Want::Spare, Want::Shown, Want::Row(56.0)] {
                    for settings in [0.0, 32.0, 128.0, 700.0] {
                        for prompt in [false, true] {
                            let parts = parts(height, history, want, settings, prompt);
                            let shown = all(&parts);
                            assert!(shown.iter().all(|r| r.left() == 108.0 && r.right() == 412.0 && r.height() >= 0.0), "{parts:?}");
                            assert!(shown.windows(2).all(|pair| pair[1].top() >= pair[0].bottom()), "{height} {want:?} {settings} {prompt}: {parts:?}");
                            if height >= 380.0
                                && let Some(last) = shown.last()
                            {
                                assert_eq!(last.bottom(), 50.0 + UNDER + height - 8.0, "{height} {history} {want:?} {settings} {prompt}: {parts:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_picture_takes_what_the_rows_and_the_prompt_leave() {
        let shown = parts(650.0, 0.0, Want::Shown, 128.0, true);
        assert_eq!(shown.slot.map(|r| r.height()), Some(650.0 - 24.0 - 16.0 - 128.0 - PROMPT_ROOM));
        assert_eq!(shown.settings.map(|r| r.height()), Some(128.0));
        let low = parts(400.0, 0.0, Want::Shown, 128.0, true);
        assert_eq!((low.slot.map(|r| r.height()), low.prompt.map(|r| r.height())), (Some(SLOT_LEAST), Some(400.0 - 40.0 - 128.0 - SLOT_LEAST)));
        let sound = parts(400.0, 0.0, Want::Row(56.0), 60.0, true);
        assert_eq!(sound.slot.map(|r| r.height()), Some(56.0));
    }

    #[test]
    fn a_place_for_a_result_to_come_never_costs_the_prompt_a_line() {
        assert_eq!(parts(360.0, 0.0, Want::Spare, 128.0, true).slot, None);
        let roomy = parts(500.0, 0.0, Want::Spare, 128.0, true);
        assert!(roomy.slot.is_some_and(|r| r.height() >= SPARE_LEAST));
        assert_eq!(roomy.prompt.map(|r| r.height()), Some(PROMPT_ROOM));
    }

    #[test]
    fn no_card_of_a_saved_canvas_reaches_lower_than_it_did() {
        let kinds = nodecraft_nodes::Registry::builtins().unwrap();
        for kind in kinds.descriptors() {
            for ports in [None, Some(0), Some(1), Some(2), Some(3), Some(40), Some(256)] {
                let mut kind = kind.clone();
                if let Some(ports) = ports {
                    let port = |i| nodecraft_graph::Port {
                        name: format!("port{i}"),
                        port_type: nodecraft_types::PortType { modality: nodecraft_types::Modality::Text, many: false },
                    };
                    kind.inputs = (0..ports).map(port).collect();
                }
                let node = Node::new(NodeId::from_bytes([1; 16]), kind.id.clone());
                let metrics = Metrics::of(&node, Some(&kind), T);
                assert!(metrics.size(T).y <= metrics.legacy_height(T) + T.card_lift, "{} with {ports:?} inputs", kind.id);
            }
        }
    }

    #[test]
    fn one_setting_is_whole_on_the_lowest_card() {
        let one =
            |height: f32| share(Rect::from_min_size(Pos2::ZERO, Vec2::new(T.card_width, height)), 1, 0.0, Want::Nothing, 28.0, false, T).settings.unwrap();
        // What a card with one choice, and one from a plugin of another version, have.
        assert_eq!((one(100.0).top(), one(100.0).bottom()), (68.0, 96.0));
        assert_eq!(one(least_height(1, T)).height(), 28.0);
        assert_eq!((one(120.0).top(), one(120.0).bottom()), (72.0, 112.0));
    }

    #[test]
    fn too_many_rows_scroll_and_the_rest_keeps_its_least() {
        let parts = parts(750.0, 0.0, Want::Shown, 900.0, true);
        assert_eq!((parts.slot.map(|r| r.height()), parts.prompt.map(|r| r.height())), (Some(SLOT_LEAST), Some(PROMPT_LEAST)));
        assert_eq!(parts.settings.map(|r| r.height()), Some(750.0 - 24.0 - 16.0 - SLOT_LEAST - PROMPT_LEAST));
    }
}

//! New source cards in a grid, which `library.attach`, `library.place_saved` and `history.continue` share:
//! where each goes, the card itself, and the parameters that say so.
use crate::command_schemas::position;
use crate::commands::{Context, invalid};
use crate::history_cmds::{object, source_kind, uuid};
use crate::library_attach_cmds::{DEFAULT_STEP, MAX_ITEMS, MAX_STEP, columns, within};
use nodecraft_graph::{Canvas, Node, Position};
use nodecraft_nodes::Registry;
use nodecraft_types::{CanvasId, Error, ErrorKind, Modality, NodeId, ParamValues, Value};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

pub(crate) struct Grid<'a> {
    pub canvas: &'a Canvas,
    pub columns: usize,
    kinds: &'a Registry,
    at: Position,
    step: f32,
    down: f32,
}

/// What a source card is made of.
pub(crate) struct Card<'a> {
    pub id: NodeId,
    pub modality: Modality,
    pub value: &'a Value,
    pub config: BTreeMap<String, Value>,
    pub title: String,
}

impl<'a> Grid<'a> {
    /// A grid for `count` cards on `canvas`, its top left corner `at`.
    pub fn new(c: &Context<'a>, canvas: CanvasId, count: usize, at: Position, step: Option<f32>) -> Result<Self, Error> {
        let step = step.unwrap_or(DEFAULT_STEP);
        if !(step.is_finite() && step > 0.0 && step <= MAX_STEP) {
            return Err(invalid("step must be more than 0 and at most 10000"));
        }
        if !(within(at.x) && within(at.y)) {
            return Err(invalid("position is outside the canvas"));
        }
        let canvas = c.document.canvases().get(&canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "canvas does not exist"))?;
        Ok(Self { canvas, columns: columns(count), kinds: c.kinds, at, step, down: crate::card_layout_cmds::source_step(canvas, step) })
    }

    pub fn position(&self, column: usize, row: usize) -> Result<Position, Error> {
        let pos = Position { x: self.at.x + self.step * column as f32, y: self.at.y + self.down * row as f32 };
        if within(pos.x) && within(pos.y) { Ok(pos) } else { Err(invalid("the cards would go outside the canvas")) }
    }

    /// The `index`th card.
    pub fn card(&self, index: usize, card: Card<'_>) -> Result<Node, Error> {
        let columns = self.columns.max(1);
        source_card(self.kinds, card, self.position(index % columns, index / columns)?)
    }

    /// Refuses `ids` for new cards where there isn't one for each of `count`, or one is taken.
    pub fn fresh(&self, ids: &[NodeId], count: usize) -> Result<(), Error> {
        if ids.len() != count {
            return Err(invalid("give one new card id per entry"));
        }
        let mut fresh = std::collections::HashSet::new();
        if ids.iter().any(|id| self.canvas.nodes().contains_key(id) || !fresh.insert(*id)) {
            return Err(Error::new(ErrorKind::Conflict, "a new card id is already taken; choose fresh ids"));
        }
        Ok(())
    }
}

/// A source card that holds a value as its parameter.
pub(crate) fn source_card(kinds: &Registry, card: Card<'_>, pos: Position) -> Result<Node, Error> {
    let (kind, parameter) = source_kind(card.modality)?;
    let supplied: ParamValues = [(parameter.to_owned(), card.value.clone())].into_iter().collect();
    let mut node = kinds.get(kind)?.instantiate_instance(card.id, card.config, &supplied)?;
    node.pos = pos;
    node.title = card.title;
    Ok(node)
}

pub(crate) fn up_to_32(items: Json) -> Json {
    json!({"type": "array", "minItems": 1, "maxItems": MAX_ITEMS, "items": items})
}

/// One value of a past result, named by the ids in `by`.
pub(crate) fn result_value_schema(by: &[&str]) -> Json {
    let mut properties = json!({"port": {"type": "string", "maxLength": 256}, "item": {"type": "integer", "minimum": 0}});
    for id in by {
        properties[*id] = uuid();
    }
    json!({"type": "object", "additionalProperties": false, "required": by, "properties": properties})
}

/// The parameters of a command that lays `list` out as cards, with the new `ids` it needs.
pub(crate) fn schema(list: &str, items: Json, ids: &str, id: Json) -> Json {
    let mut properties = json!({"canvas": uuid(), "at": position(), "step": {"type": "number", "exclusiveMinimum": 0, "maximum": MAX_STEP}});
    properties[list] = up_to_32(items);
    properties[ids] = id;
    object(properties, &["canvas", list, ids, "at"])
}

//! `canvas.set_card_layout {canvas, layout}`: how tall the cards of a canvas may be. A canvas made before
//! cards took the height of what they show keeps them low, so that nothing arranged on it comes to lie
//! on something else; a new one has room. **Tidy up** (`canvas.auto_format` with `card_layout`) changes
//! it and arranges the cards for it in one step.
use crate::commands::{CommandSpec, Context, Effect, params};
use nodecraft_graph::{Canvas, CardLayout, Change, Changeset};
use nodecraft_types::{CanvasId, Error, ErrorKind};
use serde::Deserialize;
use serde_json::{Value, json};

/// How far below one another cards go that a command stacks without knowing their size, from one saved place
/// to the next: a card that makes something, with its settings and prompt, on any canvas. An old canvas has
/// cards as tall, since no card is lower there than its settings need.
///
/// The document knows no heights, so these are as much as such a card takes with an upright picture and the
/// settings of the models there are; a test of the shell holds them against the cards it draws.
pub const CARD_STEP: f32 = 880.0;
/// The same for a card that holds a file or text, on a roomy canvas and on a compact one.
pub const SOURCE_STEP: f32 = 480.0;
pub const LOW_SOURCE_STEP: f32 = 320.0;

/// How far below one another cards that hold a file or text go on `canvas`: `low` where none is taller than it
/// used to be.
pub fn source_step(canvas: &Canvas, low: f32) -> f32 {
    match canvas.card_layout() {
        CardLayout::Compact => low,
        CardLayout::Roomy => low.max(SOURCE_STEP),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    canvas: CanvasId,
    layout: CardLayout,
}

fn set(c: &Context<'_>, value: &Value) -> Result<Effect, Error> {
    let p: Params = params(value)?;
    let canvas = c.document.canvases().get(&p.canvas).ok_or_else(|| Error::new(ErrorKind::NotFound, "no canvas has that id"))?;
    let result = json!({"canvas": p.canvas, "layout": p.layout});
    if canvas.card_layout() == p.layout {
        return Ok(Effect::None { result });
    }
    Ok(Effect::Edit { changes: Changeset::new(vec![Change::SetCanvasCardLayout { canvas: p.canvas, layout: p.layout }]), result, gesture: None })
}

fn enabled(c: &Context<'_>, value: &Value) -> Result<(), Error> {
    if let Effect::Edit { changes, .. } = set(c, value)? {
        c.preview_changes(&changes)?;
    }
    Ok(())
}

fn schema() -> Value {
    json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "type": "object", "additionalProperties": false, "required": ["canvas", "layout"], "properties": {
        "canvas": {"type": "string", "format": "uuid"}, "layout": {"type": "string", "enum": ["compact", "roomy"]}
    }})
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: "canvas.set_card_layout",
        label: "Set card heights",
        shortcut: None,
        alternate_shortcuts: &[],
        input_schema: schema,
        params_doc: "{canvas, layout: compact|roomy} -> {canvas, layout}. How tall this canvas's cards may be. roomy (what a new canvas has): each is as tall as what it shows, a picture in its own shape; a card with a picture is 280 to 850 points tall. compact (a canvas from before that): no card reaches lower than it used to, and pictures get smaller instead. Moves no card: cards below one that grows may be covered, so on a canvas that has cards prefer canvas.auto_format with card_layout, which arranges them in the same undo step.",
        enabled,
        run: set,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;
    use nodecraft_graph::{Canvas, Project};
    use nodecraft_types::ProjectId;

    const C: CanvasId = CanvasId::from_bytes([1; 16]);

    #[test]
    fn sources_are_stacked_as_far_apart_as_they_are_tall_on_their_canvas() {
        let (compact, roomy) = (Canvas::new(C, "Old"), Canvas::roomy(C, "New"));
        assert_eq!((source_step(&compact, 320.0), source_step(&roomy, 320.0)), (320.0, SOURCE_STEP));
        assert_eq!(source_step(&roomy, 9_000.0), 9_000.0, "more is as good");
    }

    #[test]
    fn it_is_one_edit_that_undo_takes_back_and_a_bad_layout_changes_nothing() {
        let mut project = Project::new(ProjectId::from_bytes([2; 16]), "Heights").unwrap();
        Change::AddCanvas { canvas: Canvas::new(C, "Canvas") }.apply(&mut project).unwrap();
        let mut s = Session::new(project).unwrap();
        let layout = |s: &Session| s.document().canvases().get(&C).unwrap().card_layout();
        assert_eq!(layout(&s), CardLayout::Compact);
        s.dispatch("canvas.set_card_layout", &json!({"canvas": C, "layout": "roomy"})).unwrap();
        assert_eq!((layout(&s), s.revision()), (CardLayout::Roomy, 1));
        s.dispatch("canvas.set_card_layout", &json!({"canvas": C, "layout": "roomy"})).unwrap();
        assert_eq!(s.revision(), 1, "nothing to change is no edit");
        for bad in [json!({"canvas": C, "layout": "huge"}), json!({"canvas": C}), json!({"canvas": C, "layout": true})] {
            assert!(s.dispatch("canvas.set_card_layout", &bad).is_err(), "{bad}");
        }
        s.dispatch("edit.undo", &json!({})).unwrap();
        assert_eq!(layout(&s), CardLayout::Compact);
        s.dispatch("edit.redo", &json!({})).unwrap();
        assert_eq!(layout(&s), CardLayout::Roomy);
    }
}

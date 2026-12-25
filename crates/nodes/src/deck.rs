//! The Deck kind (#122): a structure card holding a presentation. Its slides live in the node's
//! `config["nodecraft.deck"]` as JSON (the format is `nodecraft-actions::deck`); the `deck.*`
//! commands check and change them. Like a Note it has no ports and never runs: a slide's source
//! layers name canvas nodes and show what they show when the deck is presented.
use crate::{Category, JobSpec, ModeId, NodeDescriptor, NodeKind, PlanCtx, descriptor::invalid};
use nodecraft_graph::Node;
use nodecraft_types::{Error, ParamControl, ParamSchema, ParamSpec, PortType, Unsigned, Value};

/// The kind's id.
pub const ID: &str = "structure.deck";
/// The config key holding the slides.
pub const CONFIG: &str = "nodecraft.deck";
/// No slides, as stored.
pub const EMPTY: &str = r#"{"version":1,"slides":[]}"#;
/// The frame's edge range, in pixels, and its default size.
pub const MIN_FRAME: u64 = 100;
pub const MAX_FRAME: u64 = 4096;
pub const DEFAULT_SIZE: (u64, u64) = (1920, 1080);

/// The deck `node` carries, as stored (no slides when it has none).
pub fn stored(node: &Node) -> Result<&str, Error> {
    match node.config.get(CONFIG) {
        None => Ok(EMPTY),
        Some(Value::Text(json)) => Ok(json),
        Some(_) => Err(invalid("the deck's slides can't be read")),
    }
}

/// How much of a deck [`first_slides`] reads.
const LOOK: usize = 64 * 1024;

/// How many slides `node` has, at most `most`: what a card needs to know of them to make room, without
/// reading the whole deck. A deck that can't be read has none, and one whose first slides are this long
/// counts as having `most`.
pub fn first_slides(node: &Node, most: usize) -> usize {
    let Ok(json) = stored(node) else { return 0 };
    let bytes = json.as_bytes();
    let start = bytes.get(..LOOK).unwrap_or(bytes);
    let mut seen = 0;
    let read = serde::Deserializer::deserialize_map(&mut serde_json::Deserializer::from_slice(start), Slides { most, seen: &mut seen });
    // Cut off, or broken: only what is there whole counts then.
    match read {
        Err(error) if error.is_eof() && start.len() < bytes.len() => most,
        Err(_) if seen < most => 0,
        _ => seen,
    }
}

/// Counts the elements of `slides`, and ends with an error at `most` of them.
struct Slides<'a> {
    most: usize,
    seen: &'a mut usize,
}

impl<'de> serde::de::Visitor<'de> for Slides<'_> {
    type Value = ();
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a deck")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        while let Some(key) = map.next_key::<std::borrow::Cow<'de, str>>()? {
            if key == "slides" {
                map.next_value_seed(Slides { most: self.most, seen: &mut *self.seen })?;
            } else {
                map.next_value::<serde::de::IgnoredAny>()?;
            }
        }
        Ok(())
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut list: A) -> Result<(), A::Error> {
        while list.next_element::<serde::de::IgnoredAny>()?.is_some() {
            *self.seen = self.seen.saturating_add(1);
            if *self.seen >= self.most {
                return Err(serde::de::Error::custom("enough"));
            }
        }
        Ok(())
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for Slides<'_> {
    type Value = ();
    fn deserialize<D: serde::Deserializer<'de>>(self, from: D) -> Result<(), D::Error> {
        from.deserialize_seq(self)
    }
}

fn edge(name: &str, label: &str, default: u64) -> ParamSpec {
    ParamSpec {
        name: name.into(),
        label: label.into(),
        description: Some("Slide size in pixels, 100 to 4096.".into()),
        control: ParamControl::Unsigned { min: Some(Unsigned(MIN_FRAME)), max: Some(Unsigned(MAX_FRAME)), step: Unsigned(1) },
        required: true,
        default: Some(Value::Unsigned(Unsigned(default))),
        visible_if: None,
    }
}

pub struct DeckKind {
    descriptor: NodeDescriptor,
}

pub fn kind() -> DeckKind {
    DeckKind {
        descriptor: NodeDescriptor {
            id: ID.into(),
            label: "Deck".into(),
            category: Category::Structure,
            inputs: Vec::new(),
            outputs: Vec::new(),
            quick_add: None,
            params: ParamSchema {
                params: vec![
                    edge("width", "Width", DEFAULT_SIZE.0),
                    edge("height", "Height", DEFAULT_SIZE.1),
                    ParamSpec {
                        name: "background".into(),
                        label: "Background".into(),
                        description: Some("Painted under every slide.".into()),
                        control: ParamControl::Color,
                        required: true,
                        default: Some(Value::Text("#ffffff".into())),
                        visible_if: None,
                    },
                ],
            },
        },
    }
}

impl NodeKind for DeckKind {
    fn descriptor(&self) -> &NodeDescriptor {
        &self.descriptor
    }
    fn mode(&self, inputs: &[PortType]) -> Option<ModeId> {
        inputs.is_empty().then(ModeId::annotation)
    }
    fn plan(&self, ctx: &PlanCtx<'_>) -> Result<Vec<JobSpec>, Error> {
        if !ctx.inputs.is_empty() {
            return Err(invalid("a deck does not accept connected inputs"));
        }
        self.validate_instance(ctx.node, true)?;
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests;

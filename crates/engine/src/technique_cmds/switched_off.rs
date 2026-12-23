//! Choices a provider switched off (#1221) on the cards of a Technique. The card keeps the choice and
//! can't run until its person makes another, so a version with it isn't published either.
use crate::commands::Context;
use crate::generation_catalog::GenerationCatalog;
use nodecraft_graph::Node;
use nodecraft_nodes::technique;
use nodecraft_types::Value;
use std::borrow::Cow;

/// What to say of setting `param` of `node` while it is on a choice its provider switched off. On a
/// card that runs a Technique, that is the choice its version was published with, or the card's own.
pub(super) fn notice(c: &Context<'_>, node: &Node, param: &str) -> Option<String> {
    let (mut inner, mut name) = (Cow::Borrowed(node), param.to_owned());
    let mut label = None;
    for _ in 0..=nodecraft_exec::technique::MAX_DEPTH {
        if inner.kind != technique::ID {
            let Some(Value::Text(model)) = inner.params.get(nodecraft_nodes::generation::MODEL) else { return None };
            let catalog = GenerationCatalog::current(c.resources).ok()?;
            let held = |retired: &&nodecraft_nodes::generation::RetiredValue| {
                retired.param == name && matches!(inner.params.get(&name), Some(Value::Text(value)) if *value == retired.value)
            };
            let retired = catalog.model(&inner.kind, model)?.retired_values.iter().find(held)?;
            return Some(match label {
                None => retired.notice.clone(),
                Some(label) => format!("“{label}” is on a choice its provider switched off. Choose another on the card."),
            });
        }
        let pinned = technique::interface(&inner).ok()?;
        let version = c.document.canvases().get(&pinned.canvas)?;
        let at = pinned.params.iter().position(|spec| spec.name == name)?;
        let exposed = version.technique_info()?.params.get(at)?;
        let mut next = version.nodes().get(&exposed.node)?.clone();
        if let Some(own) = inner.params.get(&name) {
            next.params.insert(exposed.param.clone(), own.clone());
        }
        label = label.or_else(|| pinned.params.get(at).map(|spec| spec.label.clone()));
        name = exposed.param.clone();
        inner = Cow::Owned(next);
    }
    None
}

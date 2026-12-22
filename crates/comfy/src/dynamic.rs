//! The inputs a node has given its current values. ComfyUI's dynamic inputs (V3 node schema) add
//! inputs named `<input>.<sub>`: which ones depends on the option chosen, on what is wired and on
//! how many rows there are, so they can't be read from the node class alone.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::object_info::{DynamicOption, InputKind, InputSpec, NodeInfo};
use crate::workflow::InputValue;

type Inputs = BTreeMap<String, InputValue>;

/// Most items or rows one dynamic input is asked for, whatever count the server declares.
pub(crate) const MAX_GROWN: usize = 1024;
/// Most inputs one node is expanded to. Rows nest, so [`MAX_GROWN`] alone would let a server's
/// description multiply without end; the server checks what lies past this.
const MAX_ACTIVE: usize = 64 * 1024;

/// An input a node takes with its current values.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveInput<'a> {
    /// The name in the workflow, such as `width` or `resize_type.width`.
    pub name: String,
    pub required: bool,
    pub spec: &'a InputSpec,
}

/// What a name means for a node with its current values.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lookup<'a> {
    Found(&'a InputSpec),
    /// An input of a choice the node hasn't made (`resize_type.width` while it scales by a
    /// multiplier): the server ignores it.
    Inactive,
    Unknown,
}

impl NodeInfo {
    /// The inputs the node takes with the values `inputs`, in the order the editor shows them.
    /// The chosen option's inputs follow their choice; a growing input is listed as its items.
    pub fn active<'a>(&'a self, inputs: &Inputs) -> Vec<ActiveInput<'a>> {
        let mut out = Vec::new();
        let mut left = MAX_ACTIVE;
        active(&self.inputs, "", true, inputs, &mut out, &mut left);
        out
    }

    /// What `name` is on a node with the values `inputs`.
    pub fn lookup<'a>(&'a self, inputs: &Inputs, name: &str) -> Lookup<'a> {
        lookup(&self.inputs, "", inputs, name)
    }

    /// The input `name` of a node with the values `inputs`, if it takes one.
    pub fn active_input<'a>(&'a self, inputs: &Inputs, name: &str) -> Option<&'a InputSpec> {
        match self.lookup(inputs, name) {
            Lookup::Found(spec) => Some(spec),
            Lookup::Inactive | Lookup::Unknown => None,
        }
    }

    /// Sets `name` to `value`, checked against its input. Choosing another option of a dynamic
    /// combo swaps the inputs that came with it: values the new option also takes are kept, the
    /// rest start at the server's defaults.
    pub fn set(&self, inputs: &mut Inputs, name: &str, value: Value) -> Result<(), String> {
        let spec = self.active_input(inputs, name).ok_or_else(|| format!("{} has no input named {name}", self.class_type))?;
        spec.check(&value)?;
        let options = match &spec.kind {
            InputKind::DynamicCombo { options } if literal(inputs, name) != value.as_str() => options,
            _ => {
                inputs.insert(name.to_owned(), InputValue::Value(value));
                return Ok(());
            }
        };
        let chosen = option(options, value.as_str());
        inputs.insert(name.to_owned(), InputValue::Value(value));
        let prefix = format!("{name}.");
        let mut old = Inputs::new();
        for key in under(inputs, &prefix) {
            old.extend(inputs.remove_entry(&key));
        }
        if let Some(chosen) = chosen {
            fill(&chosen.inputs, &prefix, &old, inputs);
        }
        Ok(())
    }
}

impl InputSpec {
    /// This input and those it brings, at the server's defaults; `None` when it has none.
    pub fn defaults(&self) -> Option<Vec<(String, Value)>> {
        let mut inputs = Inputs::new();
        fill(std::slice::from_ref(self), "", &Inputs::new(), &mut inputs);
        inputs.contains_key(&self.name).then(|| {
            let literals = inputs.into_iter().filter_map(|(name, value)| match value {
                InputValue::Value(value) => Some((name, value)),
                InputValue::Link { .. } => None,
            });
            literals.collect()
        })
    }
}

/// Sets each of `specs` under `prefix` to its value in `old` when it still fits, else (for a
/// required one) to the server's default. Recursion follows the parsed catalog's nesting.
fn fill(specs: &[InputSpec], prefix: &str, old: &Inputs, inputs: &mut Inputs) {
    for spec in specs {
        let name = format!("{prefix}{}", spec.name);
        match &spec.kind {
            InputKind::Autogrow(_) | InputKind::DynamicGroup { .. } => {
                let below = format!("{name}.");
                inputs.extend(under(old, &below).into_iter().filter_map(|key| old.get(&key).map(|value| (key.clone(), value.clone()))));
                continue;
            }
            _ => {}
        }
        let kept = old.get(&name).filter(|value| match value {
            InputValue::Link { .. } => true,
            InputValue::Value(value) => spec.check(value).is_ok(),
        });
        let value = kept.cloned().or_else(|| {
            let default = spec.default_value().or_else(|| match &spec.kind {
                InputKind::Combo { options, .. } => options.first().cloned().map(Value::String),
                _ => None,
            });
            default.filter(|_| spec.required).map(InputValue::Value)
        });
        let Some(value) = value else { continue };
        inputs.insert(name.clone(), value);
        if let InputKind::DynamicCombo { options } = &spec.kind
            && let Some(chosen) = option(options, literal(inputs, &name))
        {
            fill(&chosen.inputs, &format!("{name}."), old, inputs);
        }
    }
}

/// The text a literal input holds.
fn literal<'a>(inputs: &'a Inputs, name: &str) -> Option<&'a str> {
    match inputs.get(name) {
        Some(InputValue::Value(Value::String(text))) => Some(text),
        _ => None,
    }
}

pub(crate) fn option<'a>(options: &'a [DynamicOption], key: Option<&str>) -> Option<&'a DynamicOption> {
    options.iter().find(|o| Some(o.key.as_str()) == key)
}

/// The names in `inputs` that start with `prefix`.
fn under(inputs: &Inputs, prefix: &str) -> Vec<String> {
    inputs.range(prefix.to_owned()..).map(|(name, _)| name).take_while(|name| name.starts_with(prefix)).cloned().collect()
}

/// The names one level under `prefix`: `images.` gives `image0`, `loras.` gives `0`.
fn children(inputs: &Inputs, prefix: &str) -> BTreeSet<String> {
    under(inputs, prefix).iter().filter_map(|name| name.strip_prefix(prefix)?.split('.').next().map(str::to_owned)).collect()
}

/// Recursion follows the parsed catalog's nesting, which the JSON parser's depth limit bounds;
/// `left` bounds how many inputs, items and rows it visits in all.
fn active<'a>(specs: &'a [InputSpec], prefix: &str, required: bool, inputs: &Inputs, out: &mut Vec<ActiveInput<'a>>, left: &mut usize) {
    for spec in specs {
        if !spend(left) {
            return;
        }
        let name = format!("{prefix}{}", spec.name);
        let required = required && spec.required;
        match &spec.kind {
            InputKind::Autogrow(grow) => {
                let present = children(inputs, &format!("{name}."));
                let needed: Vec<String> = (0..grow.min.min(MAX_GROWN)).take_while(|_| spend(left)).map_while(|n| grow.name(n)).collect();
                let known: BTreeSet<&String> = needed.iter().collect();
                let extra = present.iter().filter(|item| !known.contains(item) && grow.has(item)).collect::<Vec<_>>();
                let item = |item: &String, required| ActiveInput { name: format!("{name}.{item}"), required, spec: &grow.item };
                out.extend(needed.iter().map(|n| item(n, required && grow.item.required)));
                out.extend(extra.into_iter().take_while(|_| spend(left)).map(|n| item(n, false)));
            }
            InputKind::DynamicGroup { row, min, .. } => {
                let present = children(inputs, &format!("{name}."));
                let mut rows: BTreeSet<usize> = present.iter().filter_map(|n| row_index(n)).collect();
                if rows.is_empty() {
                    rows.extend(0..(*min).min(MAX_GROWN));
                }
                for n in rows {
                    if !spend(left) {
                        return;
                    }
                    active(row, &format!("{name}.{n}."), required, inputs, out, left);
                }
            }
            kind => {
                out.push(ActiveInput { name: name.clone(), required, spec });
                if let InputKind::DynamicCombo { options } = kind
                    && let Some(chosen) = option(options, literal(inputs, &name))
                {
                    active(&chosen.inputs, &format!("{name}."), true, inputs, out, left);
                }
            }
        }
    }
}

/// Takes one from `left`; false when nothing was left.
fn spend(left: &mut usize) -> bool {
    let some = *left > 0;
    *left = left.saturating_sub(1);
    some
}

/// A row's number, as ComfyUI writes it (no sign, no leading zeros).
fn row_index(text: &str) -> Option<usize> {
    text.parse::<usize>().ok().filter(|n| n.to_string() == text)
}

fn lookup<'a>(specs: &'a [InputSpec], prefix: &str, inputs: &Inputs, name: &str) -> Lookup<'a> {
    for spec in specs {
        let full = format!("{prefix}{}", spec.name);
        if full == name {
            return Lookup::Found(spec);
        }
        let Some(rest) = name.strip_prefix(full.as_str()).and_then(|rest| rest.strip_prefix('.')) else { continue };
        let found = match &spec.kind {
            InputKind::DynamicCombo { options } => {
                let below = format!("{full}.");
                let chosen = literal(inputs, &full);
                match option(options, chosen).map_or(Lookup::Unknown, |o| lookup(&o.inputs, &below, inputs, name)) {
                    Lookup::Unknown
                        if options.iter().filter(|o| Some(o.key.as_str()) != chosen).any(|o| lookup(&o.inputs, &below, inputs, name) != Lookup::Unknown) =>
                    {
                        Lookup::Inactive
                    }
                    found => found,
                }
            }
            InputKind::Autogrow(grow) if grow.has(rest) => Lookup::Found(&grow.item),
            InputKind::DynamicGroup { row, max, .. } => match rest.split_once('.').and_then(|(n, _)| row_index(n)) {
                Some(n) if max.is_none_or(|max| n < max) => lookup(row, &format!("{full}.{n}."), inputs, name),
                _ => Lookup::Unknown,
            },
            _ => Lookup::Unknown,
        };
        if found != Lookup::Unknown {
            return found;
        }
    }
    Lookup::Unknown
}

#[cfg(test)]
#[path = "dynamic_tests.rs"]
mod tests;

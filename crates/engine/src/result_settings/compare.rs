//! Which recorded settings of two results differ, for a side-by-side look at them.
use super::values::{kept, said};
use super::*;
use std::collections::BTreeMap;

/// One thing two results were made with differently, in words; `None` where one has none.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(test, derive(Deserialize))]
pub struct Difference {
    pub name: String,
    pub label: String,
    pub first: Option<String>,
    pub second: Option<String>,
}

/// What differs between the recorded settings of two model calls: the model first, then the prompt,
/// the settings in the order the model has them, and the inputs. Empty when they are the same.
/// Refused when nothing was recorded with one of them, since that says nothing about it.
pub fn differences(c: &Context<'_>, first: Recorded, second: Recorded) -> Result<Vec<Difference>, Error> {
    let first = side(c, first)?;
    let second = side(c, second)?;
    let mut order: Vec<&String> = first.order.iter().collect();
    // What only the second has stands after what comes before it there.
    let mut after = 0usize;
    for name in &second.order {
        match order.iter().position(|known| *known == name) {
            Some(at) => after = at.saturating_add(1),
            None => {
                order.insert(after.min(order.len()), name);
                after = after.saturating_add(1);
            }
        }
    }
    let mut found = Vec::new();
    for name in order {
        let (one, two) = (first.values.get(name), second.values.get(name));
        // Compared as recorded, not as shown: two addresses taken out of a prompt still differ.
        if one.map(|value| &value.raw) == two.map(|value| &value.raw) {
            continue;
        }
        let label = one.or(two).map(|value| value.label.clone()).unwrap_or_default();
        found.push(Difference { name: name.clone(), label, first: one.map(|value| value.said.clone()), second: two.map(|value| value.said.clone()) });
    }
    Ok(found)
}

struct Compared {
    label: String,
    said: String,
    raw: Vec<Value>,
}

struct Side {
    order: Vec<String>,
    values: BTreeMap<String, Compared>,
}

impl Side {
    fn add(&mut self, name: &str, label: String, said: String, raw: Value) {
        match self.values.get_mut(name) {
            // Several files in one role are compared together, in their order.
            Some(value) => {
                value.said = format!("{} files", value.raw.len().saturating_add(1));
                value.raw.push(raw);
            }
            None => {
                self.order.push(name.to_owned());
                self.values.insert(name.to_owned(), Compared { label, said, raw: vec![raw] });
            }
        }
    }
}

fn side(c: &Context<'_>, at: Recorded) -> Result<Side, Error> {
    let found = find(c, at)?;
    let Some(job) = found.job else {
        return Err(Error::new(ErrorKind::Conflict, "no settings were recorded with one of the results, so they can\u{2019}t be compared"));
    };
    let model = super::model(c, found.node, job);
    let mut side = Side { order: Vec::new(), values: BTreeMap::new() };
    let name = read::described(c, found.node, job, model).name;
    side.add("model", "Model".into(), name, Value::Text(format!("{}\n{}", job.provider, job.catalog.as_ref().map_or(&job.model, |entry| &entry.model))));
    if let Some(text) = prompt(job) {
        side.add("prompt", "Prompt".into(), crate::recipe::scrubbed(text).0, Value::Text(text.to_owned()));
    }
    for kept in kept(found.node, job, model.map(|(_, model)| model)) {
        let said = said(kept.spec.as_ref(), &kept.value).0;
        side.add(&format!("setting {}", kept.name), kept.label(), said, kept.value);
    }
    for (input, shown) in job.inputs.iter().filter(|input| read::is_input(input)).zip(read::inputs(c, job, &mut read::Room::new())) {
        let said = shown.text.or(shown.from).unwrap_or_else(|| "A file this project doesn\u{2019}t have".into());
        side.add(&format!("input {}", input.role), shown.label, said, input.value.clone());
    }
    Ok(side)
}

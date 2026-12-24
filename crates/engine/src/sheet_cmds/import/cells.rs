//! What a cell of a table says, read by what it is for. A cell is text the way spreadsheet programs
//! write it: `7,5`, `TRUE`, `20.0`. What could mean two things, or something a setting doesn't take,
//! is refused with the reason; nothing is rounded, clamped or guessed.
use super::super::template::clip;
use crate::commands::Context;
use crate::generation_catalog::GenerationCatalog;
use nodecraft_nodes::generation;
use nodecraft_types::{Integer, Number, ParamControl, ParamSpec, Unsigned, Value};

/// Most accepted choices or models one message lists.
const LISTED: usize = 8;

/// `spec`'s value as `cell` writes it.
pub fn setting(spec: &ParamSpec, cell: &str) -> Result<Value, String> {
    let label = &spec.label;
    let trimmed = cell.trim();
    let value = match &spec.control {
        // Free text is kept to the letter.
        ParamControl::Text { max_bytes, .. } if cell.len() > *max_bytes => return Err(format!("{label} is at most {max_bytes} bytes long")),
        ParamControl::Text { .. } => Value::Text(cell.to_owned()),
        ParamControl::Choice { options } => {
            let found = options.iter().find(|option| option.value == trimmed).or_else(|| options.iter().find(|option| option.label == trimmed));
            let wanted = trimmed.to_lowercase();
            let mut close = options.iter().filter(|option| option.value.to_lowercase() == wanted || option.label.to_lowercase() == wanted);
            match found.or_else(|| close.next().filter(|_| close.next().is_none())) {
                Some(option) => Value::Text(option.value.clone()),
                None => return Err(format!("{label} is one of {}", listed(options.iter().map(choice).collect::<Vec<_>>().iter().map(String::as_str)))),
            }
        }
        ParamControl::Toggle => match switch(trimmed) {
            Some(on) => Value::Bool(on),
            None => return Err(format!("{label} is on or off: write true or false")),
        },
        ParamControl::Slider { min, max, .. } => {
            let says = || format!("{label} is {}", range(min.map(Number::get), max.map(Number::get)));
            let value = number(trimmed).map_err(|why| why.map_or_else(says, str::to_owned))?;
            let value = Number::new(value).ok().map(Value::Number);
            value.filter(|value| spec.control.validate_value(value).is_ok()).ok_or_else(says)?
        }
        ParamControl::Integer { min, max, step } => {
            let says = || whole_range(label, min.map(|min| min.0), max.map(|max| max.0), step.0);
            let number = whole(trimmed).map_err(|why| why.map_or_else(says, str::to_owned))?;
            let value = i64::try_from(number).ok().map(|number| Value::Integer(Integer(number)));
            value.filter(|value| spec.control.validate_value(value).is_ok()).ok_or_else(says)?
        }
        ParamControl::Unsigned { min, max, step } => {
            let says = || whole_range(label, Some(min.map_or(0, |min| min.0)), max.map(|max| max.0), step.0);
            let number = whole(trimmed).map_err(|why| why.map_or_else(says, str::to_owned))?;
            let value = u64::try_from(number).ok().map(|number| Value::Unsigned(Unsigned(number)));
            value.filter(|value| spec.control.validate_value(value).is_ok()).ok_or_else(says)?
        }
        ParamControl::Seed { max } => {
            let says = || whole_range(label, Some(0), Some(max.map_or(u64::MAX, |max| max.0)), 1);
            let number = whole(trimmed).map_err(|why| why.map_or_else(says, str::to_owned))?;
            let value = u64::try_from(number).ok().map(|number| Value::Unsigned(Unsigned(number)));
            value.filter(|value| spec.control.validate_value(value).is_ok()).ok_or_else(says)?
        }
        ParamControl::Color => Value::Text(trimmed.to_owned()),
        ParamControl::Model => return Err(format!("{label} can't come from a table")),
        ParamControl::Asset { .. } => return Err(format!("{label} is a file, and a table brings no files")),
    };
    match spec.control.validate_value(&value) {
        Ok(()) => Ok(value),
        Err(_) if matches!(spec.control, ParamControl::Color) => Err(format!("{label} is a colour like #3366ff")),
        Err(error) => Err(format!("{label}: {}", error.message)),
    }
}

/// `value` as a preview shows it.
pub(super) fn shown(spec: &ParamSpec, value: &Value) -> String {
    match (value, &spec.control) {
        (Value::Text(text), ParamControl::Choice { options }) => {
            options.iter().find(|option| option.value == *text).map_or_else(|| clip(text), |option| clip(&option.label))
        }
        (Value::Text(text), _) => clip(text),
        (Value::Bool(on), _) => if *on { "on" } else { "off" }.into(),
        (Value::Integer(number), _) => number.0.to_string(),
        (Value::Unsigned(number), _) => number.0.to_string(),
        (Value::Number(number), _) => number.get().to_string(),
        (Value::Media(_) | Value::List(_), _) => String::new(),
    }
}

/// Up to [`LISTED`] of `names`, for a message.
/// A choice as it can be written: its value, and the name people know it by.
fn choice(option: &nodecraft_types::Choice) -> String {
    if option.label.is_empty() || option.label == option.value { option.value.clone() } else { format!("{} ({})", option.value, option.label) }
}

fn listed<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let mut names = names.map(clip);
    let mut out = names.by_ref().take(LISTED).collect::<Vec<_>>().join(", ");
    let more = names.count();
    if more > 0 {
        out.push_str(&format!(" and {more} more"));
    }
    out
}

/// Yes and no as spreadsheet programs write them in English, German, French, Spanish and Italian.
fn switch(text: &str) -> Option<bool> {
    match text.to_lowercase().as_str() {
        "true" | "yes" | "on" | "1" | "wahr" | "ja" | "vrai" | "oui" | "verdadero" | "sí" | "si" | "vero" | "sì" => Some(true),
        "false" | "no" | "off" | "0" | "falsch" | "nein" | "faux" | "non" | "falso" => Some(false),
        _ => None,
    }
}

fn range(min: Option<f64>, max: Option<f64>) -> String {
    match (min, max) {
        (Some(min), Some(max)) => format!("a number from {min} to {max}"),
        (Some(min), None) => format!("a number of {min} or more"),
        (None, Some(max)) => format!("a number up to {max}"),
        (None, None) => "a number".into(),
    }
}

fn whole_range<N: std::fmt::Display>(label: &str, min: Option<N>, max: Option<N>, step: u64) -> String {
    let steps = if step > 1 { format!(", in steps of {step}") } else { String::new() };
    match (min, max) {
        (Some(min), Some(max)) => format!("{label} is a whole number from {min} to {max}{steps}"),
        (Some(min), None) => format!("{label} is a whole number of {min} or more{steps}"),
        (None, Some(max)) => format!("{label} is a whole number up to {max}{steps}"),
        (None, None) => format!("{label} is a whole number{steps}"),
    }
}

/// A number's sign, the digits before its decimal mark, those after it, and its exponent.
struct Parts<'a> {
    minus: bool,
    before: &'a str,
    after: Option<&'a str>,
    comma: bool,
    exponent: Option<&'a str>,
}

/// Why a cell isn't a number: a reason to say, or only that it is none.
type No = Option<&'static str>;

fn parts(text: &str) -> Result<Parts<'_>, No> {
    let (minus, rest) = match text.strip_prefix(['-', '−']) {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (mantissa, exponent) = match rest.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (rest, None),
    };
    let (before, after) = match mantissa.split_once(['.', ',']) {
        Some((before, after)) => (before, Some(after)),
        None => (mantissa, None),
    };
    let digits = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
    let between = |c: char| matches!(c, '.' | ',' | '\'' | '’') || c.is_whitespace();
    let grouped = mantissa.chars().filter(|c| between(*c)).count() > 1 || mantissa.chars().any(|c| between(c) && !matches!(c, '.' | ','));
    if grouped && mantissa.chars().all(|c| c.is_ascii_digit() || between(c)) && mantissa.chars().any(|c| c.is_ascii_digit()) {
        return Err(Some("write the number without a mark between the thousands"));
    }
    let some = !(before.is_empty() && after.unwrap_or_default().is_empty());
    let power = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && e.len() <= 4 && digits(e)
    });
    if !some || !digits(before) || !after.is_none_or(digits) || !power {
        return Err(None);
    }
    Ok(Parts { minus, before, after, comma: mantissa.contains(','), exponent })
}

/// Whether three digits after the mark may as well be thousands: 1,500 but not 0,125.
fn thousands(parts: &Parts<'_>) -> bool {
    parts.after.is_some_and(|after| after.len() == 3) && (1..=3).contains(&parts.before.len()) && !parts.before.starts_with('0') && parts.exponent.is_none()
}

/// A number with a decimal point or comma.
fn number(text: &str) -> Result<f64, No> {
    let parts = parts(text)?;
    if parts.comma && thousands(&parts) {
        return Err(Some("it can mean a decimal or thousands; write it with a decimal point, or without a mark"));
    }
    let plain = format!(
        "{}{}.{}e{}",
        if parts.minus { "-" } else { "" },
        if parts.before.is_empty() { "0" } else { parts.before },
        parts.after.filter(|after| !after.is_empty()).unwrap_or("0"),
        parts.exponent.unwrap_or("0")
    );
    plain.parse().map_err(|_| None)
}

/// A whole number; `20.0` is one.
fn whole(text: &str) -> Result<i128, No> {
    let parts = parts(text)?;
    if parts.exponent.is_some() {
        return Err(Some("the spreadsheet shortened this number; format its column as whole numbers or text first"));
    }
    if thousands(&parts) {
        return Err(Some("it can mean a decimal or thousands; write a whole number without a mark"));
    }
    if parts.after.is_some_and(|after| after.bytes().any(|b| b != b'0')) {
        return Err(None);
    }
    let digits = if parts.before.is_empty() { "0" } else { parts.before };
    let number: i128 = digits.parse().map_err(|_| None)?;
    Ok(if parts.minus { number.saturating_neg() } else { number })
}

/// The model of `kind` that `cell` names: by its id, else by its name.
pub(super) fn model<'a>(c: &Context<'a>, catalog: &'a GenerationCatalog, kind: &str, cell: &str) -> Result<&'a str, String> {
    let models = c.resources.get::<crate::run_cmds::RunCatalog>().map(crate::run_cmds::RunCatalog::catalog);
    let wanted = cell.trim().to_lowercase();
    let gone = |id: &str| models.and_then(|models| models.get(id)).is_some_and(|model| model.retired(crate::calendar::today(c.resources)));
    let named = |model: &generation::GenerationModel| {
        model.id.to_lowercase() == wanted
            || model.remote.to_lowercase() == wanted
            || models.and_then(|models| models.get(&model.id)).is_some_and(|model| model.label.to_lowercase() == wanted)
    };
    let found: Vec<&str> = match catalog.model(kind, cell.trim()) {
        Some(model) => vec![model.id.as_str()],
        None => {
            let all: Vec<&str> = catalog.models(kind).filter(|model| named(model)).map(|model| model.id.as_str()).collect();
            let working: Vec<&str> = all.iter().copied().filter(|id| !gone(id)).collect();
            if working.is_empty() { all } else { working }
        }
    };
    match found.as_slice() {
        [] => Err(match catalog.find(kind, named) {
            Some((other, _)) => format!("{} makes {}, and these rows make {}", clip(cell.trim()), makes(other), makes(kind)),
            None => format!("there is no model called {}", clip(cell.trim())),
        }),
        [id] if gone(id) => {
            Err(models.and_then(|models| crate::calendar::notice(c.resources, models, models.get(id)?)).unwrap_or_else(|| "that model was switched off".into()))
        }
        [id] => Ok(id),
        several => Err(format!("{} models have this name; write one of their ids: {}", several.len(), listed(several.iter().copied()))),
    }
}

/// What cards of `kind` make, for a sentence.
fn makes(kind: &str) -> &'static str {
    match kind {
        "generation.text" => "text",
        "generation.mesh" => "3D models",
        "generation.video" => "videos",
        "generation.style" => "styles",
        "generation.audio" => "audio",
        _ => "images",
    }
}

#[cfg(test)]
#[path = "cells_tests.rs"]
mod tests;

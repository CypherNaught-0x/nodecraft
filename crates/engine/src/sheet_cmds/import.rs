//! `sheet.rows_import` (#1251): the rows of a table become rows of a sheet, as one undo step
//! (`docs/decisions/2026-12-24-rows-from-a-table.md`).
//!
//! Each column of the table goes to the prompt, the model, a setting, or a `{{variable}}` of one
//! prompt template. Cells are text as a spreadsheet writes them, read by what they are for
//! ([`cells`]); one that can't be read is a problem with its row and column, never another value. New
//! rows copy the row they follow like `sheet.rows_add`, a blank cell keeps what that row has, and
//! nothing runs.
use super::template::{self, Piece};
use super::*;
use crate::generation_catalog::GenerationCatalog;
use crate::model_swap::{migrate, selected_model};
use nodecraft_exec::staleness::PROVENANCE_CONFIG;
use nodecraft_nodes::{NodeContract, NodeKind};
use nodecraft_types::{Issue, ParamSpec};

pub mod cells;

/// Most columns of a table that go somewhere.
pub const MAX_COLUMNS: usize = 64;
/// Most problems one answer lists; the counts beside them cover all.
pub const MAX_PROBLEMS: usize = 200;
/// Rows a dry run shows.
const PREVIEW: usize = 5;
/// Letters of a prompt a dry run shows.
const PREVIEW_PROMPT: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImportParams {
    canvas: CanvasId,
    seed: NodeId,
    /// The row the new ones follow and copy; the last row when absent.
    #[serde(default)]
    after: Option<NodeId>,
    /// For an empty sheet's first rows: any catalog-backed generation kind.
    #[serde(default)]
    kind: Option<String>,
    columns: Vec<ColumnParams>,
    /// Read where they are ([`texts`]), not copied.
    #[serde(rename = "rows")]
    _rows: serde::de::IgnoredAny,
    /// The prompt of every row, with `{{name}}` for each `variable` column.
    #[serde(default)]
    template: Option<String>,
    /// Add the rows that can be used and leave out the others, instead of refusing them all.
    #[serde(default)]
    skip_unusable: bool,
    #[serde(default)]
    dry_run: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ColumnParams {
    to: To,
    /// The setting's or the variable's name.
    #[serde(default)]
    name: Option<String>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum To {
    Prompt,
    Model,
    Setting,
    Variable,
}

/// The cells of a row as text; `None` if it isn't a row of cells.
fn texts(row: &Json) -> Option<Vec<String>> {
    let mut cells = Vec::new();
    for cell in row.as_array()? {
        cells.push(match cell {
            Json::Null => String::new(),
            Json::Bool(_) | Json::Number(_) => cell.to_string(),
            Json::String(text) => text.clone(),
            Json::Array(_) | Json::Object(_) => return None,
        });
    }
    Some(cells)
}

/// Where a column goes.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Target<'a> {
    Prompt,
    Model,
    Setting(&'a str),
    Variable(&'a str),
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidInput, message)
}

fn targets(columns: &[ColumnParams]) -> Result<Vec<Target<'_>>, Error> {
    if columns.is_empty() || columns.len() > MAX_COLUMNS {
        return Err(invalid(format!("say where 1 to {MAX_COLUMNS} columns go")));
    }
    let mut out = Vec::with_capacity(columns.len());
    for column in columns {
        let target = match (column.to, column.name.as_deref()) {
            (To::Prompt, None) => Target::Prompt,
            (To::Model, None) => Target::Model,
            (To::Setting, Some(generation::PROMPT | generation::MODEL)) => {
                return Err(invalid("the prompt and the model aren't settings: use `to: prompt` or `to: model`"));
            }
            (To::Setting, Some(name)) => Target::Setting(name),
            (To::Variable, Some(name)) if template::valid_name(name) => Target::Variable(name),
            (To::Variable, Some(name)) => return Err(invalid(format!("`{}` can't name a variable", template::clip(name)))),
            (To::Prompt | To::Model, Some(_)) => return Err(invalid("a prompt or model column has no `name`")),
            (To::Setting | To::Variable, None) => return Err(invalid("a setting or variable column needs a `name`")),
        };
        if out.contains(&target) {
            return Err(invalid("two columns go to the same place"));
        }
        out.push(target);
    }
    Ok(out)
}

/// The template's parts, once the columns and it agree about its variables.
fn pieces(template: Option<&str>, targets: &[Target<'_>]) -> Result<Option<Vec<Piece>>, Error> {
    let given: Vec<&str> = targets.iter().filter_map(|target| if let Target::Variable(name) = target { Some(*name) } else { None }).collect();
    let Some(template) = template else {
        return if given.is_empty() { Ok(None) } else { Err(invalid("variable columns need the `template` they fill")) };
    };
    if targets.contains(&Target::Prompt) {
        return Err(invalid("the prompt comes from a column or from the template, not both"));
    }
    let pieces = template::parse(template)?;
    let used = template::names(&pieces);
    if let Some(name) = used.iter().find(|name| !given.contains(name)) {
        return Err(invalid(format!("the template uses `{{{{{name}}}}}`, which no column fills")));
    }
    if let Some(name) = given.iter().find(|name| !used.contains(name)) {
        return Err(invalid(format!("the template doesn't use `{{{{{name}}}}}`")));
    }
    Ok(Some(pieces))
}

/// Why a row can't be used, and which of the columns given it is about, counted from 0.
struct Problem {
    column: Option<usize>,
    says: String,
}

/// What rows of one model copy.
struct Variant<'a> {
    node: Node,
    label: &'a str,
    kind: &'a dyn NodeKind,
    contract: NodeContract,
    /// What is wrong with the copied values already, which no cell is to blame for.
    stored: Vec<Issue>,
    /// The setting that holds a choice its provider switched off.
    retired: Option<&'a str>,
    /// How much an undo step holds for one such row, before its cells.
    bytes: usize,
}

/// One usable row.
struct Made<'a> {
    node: Node,
    label: &'a str,
    /// Its setting cells as they were read: the column, the setting's name, and the value as shown.
    settings: Vec<(String, String)>,
}

struct Importer<'a> {
    c: &'a Context<'a>,
    catalog: &'a GenerationCatalog,
    base: &'a Base<'a>,
    targets: &'a [Target<'a>],
    seed: NodeId,
    template: Option<(&'a str, &'a [Piece])>,
}

impl<'a> Importer<'a> {
    fn label(&self, id: &'a str) -> &'a str {
        self.c.resources.get::<crate::run_cmds::RunCatalog>().and_then(|catalog| catalog.catalog().get(id)).map_or(id, |model| model.label.as_str())
    }

    fn variant(&self, node: Node, model: Option<&'a str>) -> Result<Variant<'a>, Error> {
        let kind = self.c.kinds.get(&node.kind)?;
        self.catalog.validate_instance_binding(kind, &node)?;
        let contract = kind.instance_contract(&node)?;
        let stored = contract.resolve(&node.params, false)?.issues;
        let retired = self.catalog.retired_value(&node).map(|retired| retired.param.as_str());
        let wires: usize = self.base.wires.iter().map(|wire| 256usize.saturating_add(wire.to.port.len()).saturating_add(wire.from.port.len())).sum();
        let bytes = serde_json::to_vec(&node).map_err(|_| invalid("the row to copy could not be read"))?.len().saturating_add(wires).saturating_add(256);
        Ok(Variant { node, label: model.map_or("", |id| self.label(id)), kind, contract, stored, retired, bytes })
    }

    /// The row to copy, as it is.
    fn plain(&self) -> Result<Variant<'a>, Error> {
        let model = selected_model(&self.base.node)?.map(str::to_owned);
        let known = model.as_deref().and_then(|id| self.catalog.model(&self.base.node.kind, id)).map(|model| model.id.as_str());
        self.variant(blank_copy(&self.base.node, self.base.node.id), known)
    }

    /// The row to copy, with the model a cell names.
    fn named(&self, cell: &str) -> Result<Variant<'a>, Error> {
        let kind = self.base.node.kind.as_str();
        let id = cells::model(self.c, self.catalog, kind, cell).map_err(invalid)?;
        let previous = selected_model(&self.base.node)?;
        if previous == Some(id) {
            return self.plain();
        }
        let destination = self.catalog.model(kind, id).ok_or_else(|| invalid("that model is unavailable"))?;
        let mut node = migrate(self.catalog, &blank_copy(&self.base.node, self.base.node.id), previous, destination)?.node;
        crate::model_catalogs::rekey(self.c.resources, &self.base.node, &mut node);
        // The references every row has must have somewhere to go.
        let mut wired: BTreeMap<&str, usize> = BTreeMap::new();
        for wire in &self.base.wires {
            let port = wire.to.port.as_str();
            let taken = |node: &Node| node.inputs.iter().find(|input| input.name == port).map(|input| input.port_type);
            if taken(&node).is_none() || taken(&node) != taken(&self.base.node) {
                return Err(invalid(format!("{} can't take a reference that every row has", self.label(id))));
            }
            let count = wired.entry(port).or_default();
            *count = count.saturating_add(1);
        }
        let variant = self.variant(node, Some(id))?;
        variant
            .contract
            .resolve_mode(&wired, false)
            .map_err(|error| invalid(format!("{} can't take the references every row has: {}", variant.label, error.message)))?;
        Ok(variant)
    }

    /// The row these cells make, or everything that is wrong with them.
    fn row(&self, variant: &Variant<'a>, cells: &[String]) -> Result<Made<'a>, Vec<Problem>> {
        let mut problems = Vec::new();
        let mut prompt = None;
        let mut values: BTreeMap<&str, &str> = BTreeMap::new();
        let mut edited: Vec<(usize, &ParamSpec, Value)> = Vec::new();
        for (at, target) in self.targets.iter().enumerate() {
            let cell = cells.get(at).map_or("", String::as_str);
            let mut problem = |says: String| problems.push(Problem { column: Some(at), says });
            match target {
                Target::Prompt => prompt = Some((Some(at), cell.to_owned())),
                Target::Variable(name) => {
                    if cell.len() > super::expand::MAX_VALUE_BYTES {
                        problem(format!("a variable's value is at most {} bytes long", super::expand::MAX_VALUE_BYTES));
                    }
                    values.insert(name, cell);
                }
                // The caller looked the model up.
                Target::Model => {}
                Target::Setting(_) if cell.trim().is_empty() => {}
                Target::Setting(name) => {
                    let spec =
                        crate::bulk_cmds::parameter_owner(&variant.contract, name).and_then(|owner| owner.schema.params.iter().find(|spec| spec.name == *name));
                    match spec.map(|spec| (spec, cells::setting(spec, cell))) {
                        Some((spec, Ok(value))) => edited.push((at, spec, value)),
                        Some((_, Err(says))) => problem(says),
                        None => problem(format!(
                            "{} has no setting `{}`",
                            if variant.label.is_empty() { "this row's model" } else { variant.label },
                            template::clip(name)
                        )),
                    }
                }
            }
        }
        if let Some((_, pieces)) = self.template
            && problems.is_empty()
        {
            prompt = Some((None, template::fill(pieces, &values)));
        }
        if let Some((column, prompt)) = &prompt {
            if prompt.trim().is_empty() {
                problems.push(Problem { column: *column, says: "the prompt is empty".into() });
            } else if prompt.len() > generation::MAX_PROMPT_BYTES {
                problems.push(Problem { column: *column, says: format!("a prompt is at most {} bytes long", generation::MAX_PROMPT_BYTES) });
            }
        }
        if !problems.is_empty() {
            return Err(problems);
        }
        let mut node = variant.node.clone();
        if let Some((_, prompt)) = prompt {
            node.params.insert(generation::PROMPT.into(), Value::Text(prompt));
        }
        if let Some((template, _)) = self.template {
            let provenance = json!({"expansion": self.seed, "template": template, "values": values});
            node.config.insert(PROVENANCE_CONFIG.into(), Value::Text(provenance.to_string()));
        }
        let settings = edited.iter().map(|(_, spec, value)| (spec.label.clone(), cells::shown(spec, value))).collect();
        self.set(variant, &mut node, edited).map_err(|problem| vec![problem])?;
        Ok(Made { node, label: variant.label, settings })
    }

    /// Sets the settings `edited` on `node` together, as editing them one by one would.
    fn set(&self, variant: &Variant<'a>, node: &mut Node, edited: Vec<(usize, &ParamSpec, Value)>) -> Result<(), Problem> {
        let whole = |error: Error| Problem { column: None, says: error.message };
        if edited.is_empty() {
            return Ok(());
        }
        let columns: Vec<(usize, &ParamSpec)> = edited.iter().map(|(at, spec, _)| (*at, *spec)).collect();
        for (_, spec, value) in edited {
            node.params.insert(spec.name.clone(), value);
        }
        let unused = |(at, spec): &(usize, &ParamSpec)| Problem {
            column: Some(*at),
            says: format!("{} isn't used with this row's model and other settings", spec.label),
        };
        // One setting can switch another off, whose copied value then goes, as in the inspector.
        for _ in 0..=node.params.len() {
            let resolution = variant.contract.resolve_with(&node.params, false, crate::option_cmds::lookup(self.c.resources)).map_err(whole)?;
            let reset: Vec<&str> = resolution.params.iter().filter(|state| state.reset).map(|state| state.name.as_str()).collect();
            if let Some(column) = columns.iter().find(|(_, spec)| reset.contains(&spec.name.as_str())) {
                return Err(unused(column));
            }
            if !reset.is_empty() {
                for name in reset {
                    node.params.remove(name);
                }
                continue;
            }
            if let Some(column) = columns.iter().find(|(_, spec)| !resolution.get(&spec.name).is_some_and(|state| state.enabled)) {
                return Err(unused(column));
            }
            for (at, spec) in &columns {
                if let Some(issue) = crate::option_cmds::refusing(&resolution.issues, &variant.stored, Some(&spec.name), variant.retired) {
                    let own = issue.param.as_deref() == Some(spec.name.as_str());
                    return Err(Problem { column: own.then_some(*at), says: issue.message.clone() });
                }
            }
            return variant.kind.validate_instance(node, false).map(|_| ()).map_err(whole);
        }
        Err(Problem { column: None, says: "these settings can't be used together".into() })
    }
}

/// What says that a row can't be used, for a caller that wanted them all.
fn refusal(first: &Json, unusable: usize) -> Error {
    let mut place = format!("row {}", first["row"]);
    if let Some(column) = first["column"].as_u64() {
        place.push_str(&format!(", column {column}"));
    }
    if let Some(value) = first["value"].as_str() {
        place.push_str(&format!(" (\"{value}\")"));
    }
    let more = match unusable {
        0 | 1 => String::new(),
        n => format!("; {n} rows can't be used"),
    };
    invalid(format!("{place}: {}{more}. Nothing was added; `skip_unusable` adds the other rows", first["problem"].as_str().unwrap_or_default()))
}

fn too_much() -> Error {
    Error::new(ErrorKind::Overflow, "these rows hold more than one undo step can; add them in smaller parts")
}

/// Whether one command can hold these parameters, for a dialog that says it before sending them.
pub fn check_size(params: &Json) -> Result<(), Error> {
    crate::commands::validate_input_json(params).map_err(|_| {
        let says = "the table is too large for one step (1 MiB of text or 15,000 cells); leave columns out, or add it in smaller parts";
        Error::new(ErrorKind::Overflow, says)
    })
}

/// The parameters and the rows, once those are no more than a sheet holds.
fn read(value: &Json) -> Result<(ImportParams, &[Json]), Error> {
    let rows = value.get("rows").and_then(Json::as_array).map(Vec::as_slice);
    if rows.is_some_and(|rows| rows.len() > MAX_ROWS) {
        return Err(Error::new(ErrorKind::Overflow, format!("a sheet holds at most {MAX_ROWS} rows")));
    }
    let params = params(value)?;
    match rows {
        None => Err(invalid("params.rows: wrong type")),
        Some([]) => Err(invalid("the table has no rows")),
        Some(rows) => Ok((params, rows)),
    }
}

fn import(c: &Context<'_>, value: &Json) -> Result<Effect, Error> {
    let (p, table) = read(value)?;
    let canvas = sheet(c, p.canvas)?;
    let targets = targets(&p.columns)?;
    let pieces = pieces(p.template.as_deref(), &targets)?;
    let order = rows(canvas);
    let base = base(c, canvas, &order, p.after, p.kind.as_deref(), p.seed)?;
    let importer = Importer {
        c,
        catalog: GenerationCatalog::current(c.resources)?,
        base: &base,
        targets: &targets,
        seed: p.seed,
        template: p.template.as_deref().zip(pieces.as_deref()),
    };
    let plain = importer.plain()?;
    let model_at = targets.iter().position(|target| *target == Target::Model);
    // Rows name few models, so each is prepared once.
    let mut variants: Vec<(String, Result<Variant<'_>, String>)> = Vec::new();
    let mut problems: Vec<Json> = Vec::new();
    let mut preview: Vec<Json> = Vec::new();
    let (mut blank, mut unusable, mut bytes) = (0usize, 0usize, 0usize);
    let mut new = NewRows::new(p.canvas, p.seed, &base);
    for (at, row) in table.iter().enumerate() {
        let number = at.saturating_add(1);
        let cells = texts(row).ok_or_else(|| invalid(format!("params.rows[{at}]: a row is a list of texts, numbers, true or false, and null")))?;
        if cells.iter().all(|cell| cell.trim().is_empty()) {
            blank = blank.saturating_add(1);
            continue;
        }
        let made = if cells.len() > targets.len() {
            Err(vec![Problem { column: None, says: format!("it has {} cells for {} columns", cells.len(), targets.len()) }])
        } else {
            let named = model_at.and_then(|at| Some((at, cells.get(at)?.trim()))).filter(|(_, name)| !name.is_empty());
            let variant = match named {
                None => Ok(&plain),
                Some((at, name)) => {
                    let known = variants.iter().position(|(known, _)| known == name);
                    if known.is_none() {
                        variants.push((name.to_owned(), importer.named(name).map_err(|error| error.message)));
                    }
                    match known.map_or(variants.last(), |known| variants.get(known)) {
                        Some((_, Ok(variant))) => Ok(variant),
                        Some((_, Err(says))) => Err(vec![Problem { column: Some(at), says: says.clone() }]),
                        None => Err(Vec::new()),
                    }
                }
            };
            variant.and_then(|variant| {
                let cells_bytes: usize = cells.iter().map(String::len).sum();
                let filled = p.template.as_ref().map_or(0, |template| template.len().saturating_mul(2));
                bytes = bytes.saturating_add(variant.bytes).saturating_add(cells_bytes.saturating_mul(2)).saturating_add(filled);
                importer.row(variant, &cells)
            })
        };
        if bytes > crate::session::MAX_HISTORY_BYTES {
            return Err(too_much());
        }
        match made {
            Ok(made) => {
                if p.dry_run && preview.len() < PREVIEW {
                    let mut prompt: String = match made.node.params.get(generation::PROMPT) {
                        Some(Value::Text(text)) => text.chars().take(PREVIEW_PROMPT.saturating_add(1)).collect(),
                        _ => String::new(),
                    };
                    if let Some((cut, _)) = prompt.char_indices().nth(PREVIEW_PROMPT) {
                        prompt.truncate(cut);
                        prompt.push('…');
                    }
                    let settings: Vec<Json> = made.settings.iter().map(|(label, value)| json!({"label": label, "value": value})).collect();
                    preview.push(json!({"row": number, "prompt": prompt, "model": made.label, "settings": settings}));
                }
                new.push(made.node);
            }
            Err(found) => {
                unusable = unusable.saturating_add(1);
                for problem in found.into_iter().take(MAX_PROBLEMS.saturating_sub(problems.len())) {
                    let value = problem.column.and_then(|column| cells.get(column)).filter(|cell| !cell.is_empty()).map(|cell| template::clip(cell));
                    problems
                        .push(json!({"row": number, "column": problem.column.map(|column| column.saturating_add(1)), "value": value, "problem": problem.says}));
                }
            }
        }
    }
    let count = new.made.len();
    if let Some(first) = problems.first().filter(|_| !p.skip_unusable && !p.dry_run) {
        return Err(refusal(first, unusable));
    }
    let room = MAX_ROWS.saturating_sub(order.len());
    let problem = if count == 0 {
        Some("no row of the table can be used".to_owned())
    } else if count > room {
        Some(format!("the table has {count} rows, but this sheet has room for {room} more (it holds at most {MAX_ROWS})"))
    } else {
        None
    };
    if let Some(problem) = problem.as_ref().filter(|_| !p.dry_run) {
        return Err(Error::new(if count == 0 { ErrorKind::InvalidInput } else { ErrorKind::Overflow }, problem.clone()));
    }
    let (changes, made) = new.finish(canvas, &order);
    if problem.is_none() {
        seed_used(canvas, &changes)?;
    }
    let changes = Changeset::new(changes);
    if problem.is_none() {
        // What applying checks without the document, so a dry run that fits means that it works.
        changes.validate_payload()?;
        c.preview_changes(&changes)?;
    }
    let mut result = json!({"count": count, "unusable": unusable, "blank": blank, "problems": problems});
    if p.dry_run {
        for (name, value) in [("room", json!(room)), ("fits", json!(problem.is_none())), ("problem", json!(problem)), ("preview", json!(preview))] {
            result[name] = value;
        }
        return Ok(Effect::None { result });
    }
    result["rows"] = json!(made);
    Ok(Effect::Edit { changes, result, gesture: None })
}

/// What can be told without reading every cell, which `run` does.
fn possible(c: &Context<'_>, value: &Json) -> Result<(), Error> {
    let (p, _) = read(value)?;
    let canvas = sheet(c, p.canvas)?;
    pieces(p.template.as_deref(), &targets(&p.columns)?)?;
    base(c, canvas, &rows(canvas), p.after, p.kind.as_deref(), p.seed)?;
    c.editable()
}

fn column_schema() -> Json {
    json!({
        "type": "object", "additionalProperties": false, "required": ["to"],
        "properties": {
            "to": {"enum": ["prompt", "model", "setting", "variable"]},
            "name": {"type": "string", "minLength": 1, "maxLength": 128, "description": "the setting's name (node.describe lists a row's) or the template's variable"}
        }
    })
}

pub(super) fn spec() -> CommandSpec {
    CommandSpec {
        enabled: possible,
        ..spec!(
            "sheet.rows_import",
            "Add rows from a table",
            schema(
                &["canvas", "seed", "columns", "rows"],
                json!({"canvas": uuid(), "seed": uuid(), "after": uuid(), "kind": {"enum": generation::KINDS},
                    "columns": {"type": "array", "items": column_schema(), "minItems": 1, "maxItems": MAX_COLUMNS},
                    "rows": {"type": "array", "minItems": 1, "maxItems": MAX_ROWS,
                        "items": {"type": "array", "maxItems": MAX_COLUMNS, "items": {"type": ["string", "number", "boolean", "null"]}}},
                    "template": {"type": "string", "maxLength": template::MAX_TEMPLATE_BYTES},
                    "skip_unusable": {"type": "boolean"},
                    "dry_run": {"type": "boolean"}})
            ),
            "{canvas, seed: new UUID, columns: [{to: prompt|model|setting|variable, name?}], rows: [[cell]], template?, after?, kind?, skip_unusable?, dry_run?} -> {rows, count, unusable, blank, problems: [{row, column|null, value|null, problem}]}; one sheet row per table row, with its own prompt, model and settings, after `after` (the last row) and copying it like sheet.rows_add, as one undo step. `columns` says what each cell of a row is; a cell is text as a spreadsheet writes it, a number, a bool or null, and `=` or `@` in it is only text. A blank cell keeps what the copied row has (as a variable it is empty text), a blank row is left out and counted. A model is an id or a name; a row with another model keeps the settings both have, as node.set_model does. `template` is a prompt with `{{name}}` for each variable column, instead of a prompt column. A cell a setting doesn't take is a problem named with its row and column, both counted from 1, and never becomes another value: without skip_unusable one such row refuses them all. dry_run: {count, unusable, blank, problems, room, fits, problem, preview: first 5 rows as [{row, prompt, model, settings: [{label, value}]}]} without editing. At most 1000 rows, 64 columns and 200 listed problems. Rows are not run: quote and run them with run.quote/run.start.",
            import
        )
    }
}

#[cfg(test)]
#[path = "import_tests.rs"]
mod tests;

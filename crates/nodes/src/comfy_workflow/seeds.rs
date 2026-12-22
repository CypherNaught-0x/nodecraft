//! What happens to a card's seed on each run: ComfyUI's "control after generate" (#9). The mode
//! is a parameter of its own beside the seed, so the seed parameter keeps the number the user
//! typed. The run draws the seed it sends ([`apply`]) and records it with the result.
use super::*;
use nodecraft_graph::Generation;

/// The modes, as ComfyUI saves them and as the card's parameter holds them.
const FIXED: &str = "fixed";
const RANDOMIZE: &str = "randomize";
const INCREMENT: &str = "increment";
const DECREMENT: &str = "decrement";

/// The parameter that says how a seed changes from run to run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MappedSeed {
    /// The mode parameter's name.
    pub name: String,
    /// The mode the card starts with.
    pub mode: String,
    /// The smallest seed the server takes, when above 0: a seed control has only a largest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<Unsigned>,
}

/// How a seed changes from run to run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeedMode {
    Fixed,
    Randomise,
    Increment,
    Decrement,
}

impl SeedMode {
    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            FIXED => Self::Fixed,
            RANDOMIZE => Self::Randomise,
            INCREMENT => Self::Increment,
            DECREMENT => Self::Decrement,
            _ => return None,
        })
    }
}

/// Whether the card can change this seed from run to run, given the mode ComfyUI saved for it.
pub fn follows(control: &str) -> bool {
    SeedMode::parse(control).is_some()
}

/// Whether `control` holds whole numbers a mode can step or draw.
pub fn seedable(control: &ParamControl) -> bool {
    matches!(control, ParamControl::Seed { .. } | ParamControl::Unsigned { .. } | ParamControl::Integer { .. })
}

/// The mode parameter for `spec`, made from `input`, starting at `mode`; `None` when it isn't a
/// seed nor a number ComfyUI offers modes for (such as Int, whose number may feed a seed).
pub(super) fn mapped(spec: &ParamSpec, input: &ExposedInput, mode: Option<&str>, names: &mut BTreeSet<String>) -> Option<MappedSeed> {
    let mode = mode.filter(|mode| follows(mode));
    let seed = matches!(spec.control, ParamControl::Seed { .. });
    if !(seed || (mode.is_some() || input.control_after_generate) && seedable(&spec.control)) {
        return None;
    }
    let min = match input.kind {
        ExposedKind::Int { min: Some(min), .. } if seed && min > 0 => u64::try_from(min).ok().map(Unsigned),
        _ => None,
    };
    Some(MappedSeed { name: slug(&format!("{} mode", spec.name), names), mode: mode.unwrap_or(FIXED).to_owned(), min })
}

impl MappedSeed {
    pub(super) fn check(&self, spec: &ParamSpec) -> bool {
        follows(&self.mode) && seedable(&spec.control)
    }

    /// The parameter as the card shows it, after its seed.
    pub(super) fn spec(&self, seed: &ParamSpec) -> ParamSpec {
        let choice = |value: &str, label: &str| Choice { value: value.into(), label: label.into() };
        ParamSpec {
            name: self.name.clone(),
            label: format!("{} mode", bounded(&seed.label, 240)),
            description: Some("Which seed each run uses. Add 1 and Subtract 1 start from the seed above, then go on from the last one this card sent. Inside a Technique they start again when NodeCraft restarts.".into()),
            control: ParamControl::Choice {
                options: vec![choice(FIXED, "Fixed"), choice(RANDOMIZE, "Randomise"), choice(INCREMENT, "Add 1"), choice(DECREMENT, "Subtract 1")],
            },
            required: false,
            default: Some(Value::Text(self.mode.clone())),
            visible_if: None,
        }
    }

    /// The recorded number an increasing or decreasing seed started from.
    fn start_key(&self) -> String {
        format!("{}_start", self.name)
    }

    /// The recorded place of an increasing or decreasing seed's number among those the card sent.
    fn order_key(&self) -> String {
        format!("{}_order", self.name)
    }
}

/// A number a job was sent with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SentSeed {
    pub number: i128,
    /// For an increasing or decreasing seed, its place among the numbers the card sent, from 1.
    /// Results can be recorded in another order than they were sent.
    pub order: u64,
}

/// The last number an increasing or decreasing seed sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Counted {
    /// The number the user had set, which it counted from.
    pub start: i128,
    pub sent: SentSeed,
}

/// A seed whose value the run chooses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSeed {
    /// The seed parameter's name.
    pub name: String,
    pub mode: SeedMode,
    /// The number the user set.
    pub start: i128,
    min: i128,
    max: i128,
    step: u64,
    /// The parameter holds signed numbers.
    signed: bool,
    /// `<node>.<input>` in the workflow.
    target: String,
    mode_name: String,
    start_key: String,
    order_key: String,
}

impl RunSeed {
    /// `raw` (any number) as a seed in range: one that isn't negative, when the range has any.
    pub fn random(&self, raw: u64) -> i128 {
        let min = if self.max >= 0 { self.min.max(0) } else { self.min };
        let offset = u128::from(raw).checked_rem(count(min, self.max)).unwrap_or(0);
        // On the input's step grid, as the server's own control would pick it.
        let offset = offset.saturating_sub(offset.checked_rem(u128::from(self.step)).unwrap_or(0));
        min.saturating_add(i128::try_from(offset).unwrap_or(0))
    }

    /// The last number `results` say was sent, whichever order they were recorded in; one sent for
    /// an item they lack, whose job may have run, included.
    pub fn counted(&self, results: &[Generation]) -> Option<Counted> {
        let made = results.iter().flat_map(|result| &result.settings).map(|job| &job.params);
        let lost = results.iter().filter_map(|result| result.incomplete.as_ref()).flat_map(|incomplete| &incomplete.missing);
        let lost = lost.flat_map(|item| &item.keys).map(|sent| &sent.seeds);
        lost.chain(made).filter_map(|params| self.read(params)).max_by_key(|counted| counted.sent.order)
    }

    /// The number a job was sent with before, from the seeds [`apply`] returned for it; `None`
    /// when they hold none this input takes.
    pub fn sent_before(&self, seeds: &ParamValues) -> Option<SentSeed> {
        let number = seeds.get(&self.name).and_then(whole).filter(|number| (self.min..=self.max).contains(number))?;
        Some(SentSeed { number, order: self.read(seeds).map_or(0, |counted| counted.sent.order) })
    }

    /// The counted number recorded in `params`, if it was counted.
    fn read(&self, params: &ParamValues) -> Option<Counted> {
        let number = |key: &str| params.get(key).and_then(whole);
        let start = number(&self.start_key)?;
        let order = number(&self.order_key).and_then(|order| u64::try_from(order).ok()).unwrap_or(0);
        Some(Counted { start, sent: SentSeed { number: number(&self.name)?, order } })
    }

    /// The number to send after `last`: the starting seed, when none was sent or it counted from
    /// another. Past the end of the input's range it starts over at the other end.
    pub fn next(&self, last: Option<Counted>) -> SentSeed {
        let number = last.filter(|last| last.start == self.start).map_or(self.start, |last| self.advance(last.sent.number));
        SentSeed { number, order: last.map_or(0, |last| last.sent.order).saturating_add(1) }
    }

    fn advance(&self, from: i128) -> i128 {
        let span = count(self.min, self.max);
        let from = u128::try_from(from.clamp(self.min, self.max.max(self.min)).saturating_sub(self.min)).unwrap_or(0);
        let by = u128::from(self.step).checked_rem(span).unwrap_or(0);
        let moved = if self.mode == SeedMode::Decrement { from.saturating_add(span).saturating_sub(by) } else { from.saturating_add(by) };
        self.min.saturating_add(i128::try_from(moved.checked_rem(span).unwrap_or(0)).unwrap_or(0))
    }

    /// `number` as the parameter holds it.
    fn value(&self, number: i128) -> Result<Value, Error> {
        let value =
            if self.signed { i64::try_from(number).map(|n| Value::Integer(Integer(n))) } else { u64::try_from(number).map(|n| Value::Unsigned(Unsigned(n))) };
        value.map_err(|_| Error::new(ErrorKind::Overflow, "a ComfyUI workflow card's seed is out of range"))
    }
}

/// How many whole numbers `min` to `max` holds; at least one.
fn count(min: i128, max: i128) -> u128 {
    u128::try_from(max.saturating_sub(min)).unwrap_or(0).saturating_add(1)
}

fn whole(value: &Value) -> Option<i128> {
    match value {
        Value::Unsigned(Unsigned(n)) => Some(i128::from(*n)),
        Value::Integer(Integer(n)) => Some(i128::from(*n)),
        _ => None,
    }
}

/// The seeds of a workflow card that change from run to run, with its current values.
pub fn run_seeds(node: &Node) -> Result<Vec<RunSeed>, Error> {
    if node.kind != ID {
        return Ok(Vec::new());
    }
    let mapping = mapping(node)?;
    let mut seeds = Vec::new();
    for param in &mapping.params {
        let Some(seed) = &param.seed else { continue };
        let mode = match node.params.get(&seed.name) {
            Some(Value::Text(mode)) => mode,
            _ => &seed.mode,
        };
        let mode = SeedMode::parse(mode).ok_or_else(|| invalid("a ComfyUI workflow card's seed mode is unknown"))?;
        if mode == SeedMode::Fixed {
            continue;
        }
        let least = |min: &Option<Unsigned>| min.map_or(0, |Unsigned(min)| i128::from(min));
        let most = |max: &Option<Unsigned>| i128::from(max.map_or(u64::MAX, |Unsigned(max)| max));
        let (min, max, step, signed) = match &param.spec.control {
            ParamControl::Seed { max } => (least(&seed.min), most(max), 1, false),
            ParamControl::Unsigned { min, max, step } => (least(min), most(max), step.0.max(1), false),
            ParamControl::Integer { min, max, step } => {
                (i128::from(min.map_or(i64::MIN, |Integer(min)| min)), i128::from(max.map_or(i64::MAX, |Integer(max)| max)), step.0.max(1), true)
            }
            _ => return Err(invalid("a ComfyUI workflow card's seed isn't a whole number")),
        };
        // Without a number of its own, from 0 or the nearest number the input takes.
        let start = node.params.get(&param.spec.name).or(param.spec.default.as_ref()).and_then(whole).unwrap_or_else(|| min.max(0).min(max));
        seeds.push(RunSeed {
            name: param.spec.name.clone(),
            mode,
            start,
            min,
            max,
            step,
            signed,
            target: format!("{}.{}", param.node, param.input),
            mode_name: seed.name.clone(),
            start_key: seed.start_key(),
            order_key: seed.order_key(),
        });
    }
    Ok(seeds)
}

/// Sends `used` (the seeds with the number each uses in this job) with `job`, and adds them to its
/// parameters, which the result keeps: the seed used with the mode `fixed`, the settings that
/// make the same result again. Returns the numbers among them, by parameter.
pub fn apply(job: &mut JobSpec, used: &[(RunSeed, SentSeed)]) -> Result<ParamValues, Error> {
    let mut numbers = ParamValues::new();
    let JobSpec::Generate { params, inputs, .. } = job else { return Ok(numbers) };
    if used.is_empty() {
        return Ok(numbers);
    }
    let values = inputs.iter_mut().find(|input| input.role == VALUES_ROLE).ok_or_else(|| invalid("a ComfyUI workflow card's job has no values"))?;
    let Value::Text(text) = &mut values.value else { return Err(invalid("a ComfyUI workflow card's values aren't text")) };
    let mut map: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(text).map_err(|_| invalid("a ComfyUI workflow card's values are malformed"))?;
    for (seed, sent) in used {
        let value = seed.value(sent.number)?;
        map.insert(seed.target.clone(), to_json(&value)?);
        numbers.insert(seed.name.clone(), value);
        params.insert(seed.mode_name.clone(), Value::Text(FIXED.into()));
        if seed.mode != SeedMode::Randomise {
            numbers.insert(seed.start_key.clone(), seed.value(seed.start)?);
            numbers.insert(seed.order_key.clone(), Value::Unsigned(Unsigned(sent.order)));
        }
    }
    *text = serde_json::to_string(&map).map_err(|_| Error::new(ErrorKind::Internal, "a ComfyUI workflow card's values could not be sent"))?;
    if text.len() > MAX_VALUES_BYTES {
        return Err(Error::new(ErrorKind::Overflow, "a ComfyUI workflow card's values are too large to send"));
    }
    params.extend(numbers.clone());
    Ok(numbers)
}

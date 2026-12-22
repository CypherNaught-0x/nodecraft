//! What happens to a card's seed on each run: ComfyUI's "control after generate" (#9). The mode
//! is a parameter of its own beside the seed, so the seed parameter keeps the number the user
//! typed. The run draws the seed it sends ([`apply`]) and records it with the result.
use super::*;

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
fn seedable(control: &ParamControl) -> bool {
    matches!(control, ParamControl::Seed { .. } | ParamControl::Unsigned { .. })
}

/// The mode parameter for `spec`, starting at `mode`; `None` when `spec` can't have one.
pub(super) fn mapped(spec: &ParamSpec, mode: Option<&str>, names: &mut BTreeSet<String>) -> Option<MappedSeed> {
    let mode = mode.filter(|mode| follows(mode));
    if !(matches!(spec.control, ParamControl::Seed { .. }) || mode.is_some() && seedable(&spec.control)) {
        return None;
    }
    Some(MappedSeed { name: slug(&format!("{} mode", spec.name), names), mode: mode.unwrap_or(FIXED).to_owned() })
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
            description: Some("Which seed each run uses. Add 1 and Subtract 1 start from the seed above and go on from this card's last result.".into()),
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
}

/// A seed whose value the run chooses.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunSeed {
    /// The seed parameter's name.
    pub name: String,
    pub mode: SeedMode,
    /// The number the user set.
    pub start: u64,
    min: u64,
    max: u64,
    step: u64,
    /// `<node>.<input>` in the workflow.
    target: String,
    mode_name: String,
    start_key: String,
}

impl RunSeed {
    /// `raw` (any number) as a seed in range.
    pub fn random(&self, raw: u64) -> u64 {
        let span = self.max.saturating_sub(self.min);
        let offset = span.checked_add(1).map_or(raw, |count| raw.checked_rem(count).unwrap_or(0));
        // On the input's step grid, as the server's own control would pick it.
        let offset = offset.saturating_sub(offset.checked_rem(self.step).unwrap_or(0));
        self.min.saturating_add(offset)
    }

    /// The seed of job `index` of a run of `node`: the next after its last result's, when that
    /// one was counted from the same starting seed, else the starting seed. Past the end of the
    /// input's range it starts over at the other end.
    pub fn stepped(&self, node: &Node, index: u64) -> u64 {
        let up = self.mode != SeedMode::Decrement;
        let number = |params: &ParamValues, key: &str| match params.get(key) {
            Some(Value::Unsigned(Unsigned(n))) => Some(*n),
            _ => None,
        };
        let used = node.history.iter().rev().find(|g| !g.settings.is_empty()).and_then(|generation| {
            let counted = generation.settings.iter().filter(|job| number(&job.params, &self.start_key) == Some(self.start));
            counted.filter_map(|job| number(&job.params, &self.name)).next_back()
        });
        let first = used.map_or(self.start, |used| self.advance(used, 1, up));
        self.advance(first, index, up)
    }

    fn advance(&self, from: u64, steps: u64, up: bool) -> u64 {
        let span = u128::from(self.max.saturating_sub(self.min)).saturating_add(1);
        let from = u128::from(from.clamp(self.min, self.max).saturating_sub(self.min));
        let by = u128::from(steps).saturating_mul(u128::from(self.step)).checked_rem(span).unwrap_or(0);
        let moved = if up { from.saturating_add(by) } else { from.saturating_add(span).saturating_sub(by) };
        let offset = u64::try_from(moved.checked_rem(span).unwrap_or(0)).unwrap_or(0);
        self.min.saturating_add(offset)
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
        let (min, max, step) = match &param.spec.control {
            ParamControl::Seed { max } => (0, max.map_or(u64::MAX, |Unsigned(max)| max), 1),
            ParamControl::Unsigned { min, max, step } => (min.map_or(0, |Unsigned(min)| min), max.map_or(u64::MAX, |Unsigned(max)| max), step.0.max(1)),
            _ => return Err(invalid("a ComfyUI workflow card's seed isn't a whole number")),
        };
        let start = match node.params.get(&param.spec.name).or(param.spec.default.as_ref()) {
            Some(Value::Unsigned(Unsigned(start))) => *start,
            _ => min,
        };
        seeds.push(RunSeed {
            name: param.spec.name.clone(),
            mode,
            start,
            min,
            max,
            step,
            target: format!("{}.{}", param.node, param.input),
            mode_name: seed.name.clone(),
            start_key: seed.start_key(),
        });
    }
    Ok(seeds)
}

/// Sends `used` (the seeds with the number this job uses) with `job`, and adds them to its
/// parameters, which the result keeps: the seed used with the mode `fixed`, the settings that
/// make the same result again.
pub fn apply(job: &mut JobSpec, used: &[(RunSeed, u64)]) -> Result<(), Error> {
    let JobSpec::Generate { params, inputs, .. } = job else { return Ok(()) };
    if used.is_empty() {
        return Ok(());
    }
    let values = inputs.iter_mut().find(|input| input.role == VALUES_ROLE).ok_or_else(|| invalid("a ComfyUI workflow card's job has no values"))?;
    let Value::Text(text) = &mut values.value else { return Err(invalid("a ComfyUI workflow card's values aren't text")) };
    let mut map: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(text).map_err(|_| invalid("a ComfyUI workflow card's values are malformed"))?;
    for (seed, number) in used {
        map.insert(seed.target.clone(), serde_json::Value::from(*number));
        params.insert(seed.name.clone(), Value::Unsigned(Unsigned(*number)));
        params.insert(seed.mode_name.clone(), Value::Text(FIXED.into()));
        if seed.mode != SeedMode::Randomise {
            params.insert(seed.start_key.clone(), Value::Unsigned(Unsigned(seed.start)));
        }
    }
    *text = serde_json::to_string(&map).map_err(|_| Error::new(ErrorKind::Internal, "a ComfyUI workflow card's values could not be sent"))?;
    if text.len() > MAX_VALUES_BYTES {
        return Err(Error::new(ErrorKind::Overflow, "a ComfyUI workflow card's values are too large to send"));
    }
    Ok(())
}

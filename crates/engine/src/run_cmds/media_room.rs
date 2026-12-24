//! Whether the media a run makes fits in the project (`crate::project_storage`): a paid result
//! that finds no room is only held, so a run that can't fit is refused before it is sent.
use super::*;
use nodecraft_exec::planner::RunPlan;
use nodecraft_nodes::{GenerateOutput, JobSpec};
use nodecraft_types::{Modality, ParamValues, Value as Wire};

/// The settings by which the catalog's models are asked for several images in one call.
const COUNTS: [&str; 4] = ["num_images", "n", "num_outputs", "batch_size"];
/// More than any model makes in one call: a larger setting is refused elsewhere.
const MOST_PER_JOB: u64 = 64;

/// The media files `job` makes at least: none for text.
pub(crate) fn of_job(job: &JobSpec) -> u64 {
    match job {
        JobSpec::Source { .. } => 0,
        JobSpec::Generate { outputs, params, .. } => of_call(outputs, params),
        JobSpec::Action { action, .. } => u64::from(!action.starts_with("text.")),
    }
}
fn of_call(outputs: &[GenerateOutput], params: &ParamValues) -> u64 {
    if outputs.iter().any(|output| output.modality == Modality::Image) {
        let count = COUNTS.iter().find_map(|name| match params.get(*name) {
            Some(Wire::Unsigned(count)) => Some(count.0),
            _ => None,
        });
        return count.unwrap_or(1).clamp(1, MOST_PER_JOB);
    }
    u64::from(outputs.iter().any(|output| output.modality != Modality::Text))
}

/// What the jobs a plan already knows make at least.
pub(super) struct Known {
    /// The steps whose jobs are planned already.
    planned: BTreeSet<NodeId>,
    files: u64,
    /// A model makes some of them.
    bought: bool,
}
impl Known {
    pub fn of(plan: &RunPlan) -> Self {
        let planned = plan.steps.iter().filter(|step| step.jobs.is_some()).map(|step| step.node).collect();
        let mut known = Self { planned, files: 0, bought: false };
        for job in plan.steps.iter().filter_map(|step| step.jobs.as_ref()).flatten() {
            let made = of_job(job);
            known.bought |= made > 0 && matches!(job, JobSpec::Generate { .. });
            known.files = known.files.saturating_add(made);
        }
        known
    }
    /// The media files the whole run, priced as `quote`, makes at least: a step whose jobs wait
    /// on another step counts the jobs its price does. None when no model makes any, since what
    /// local actions make costs nothing to make again.
    pub fn with(mut self, quote: &nodecraft_exec::cost::Quote, catalog: &Catalog) -> u64 {
        for step in quote.steps.iter().filter(|step| !self.planned.contains(&step.node)) {
            if step.models.iter().filter_map(|id| catalog.get(id)).any(|model| model.modes.iter().all(|mode| mode.output != Modality::Text)) {
                self.bought = true;
                self.files = self.files.saturating_add(step.jobs);
            }
        }
        if self.bought { self.files } else { 0 }
    }
}

/// Why the project has no room for `files` more, counting what the runs in progress still bring.
pub(super) fn refusal(c: &Context<'_>, files: u64) -> Result<Option<String>, Error> {
    Ok(crate::project_storage::StorageUse::of(c.assets, c.recovery)?.refuses(files, c.services.run_host_media()))
}

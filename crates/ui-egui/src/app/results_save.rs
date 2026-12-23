//! Human folder choice and preview for the shared workflow-result commands (#966).
use super::{NodeCraftApp, Target};
use crate::controls::{self, Look};
use crate::type_roles::Role;
use nodecraft_engine::{
    export_job::{ExportResult, ExportWatch},
    local_export::{ExportHost, dispatch_with_host},
};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};

pub(super) enum State {
    Preview { session: Arc<()>, revision: u64, host: ExportHost, params: Value, pattern: String, active: bool, preview: Result<Value, String> },
    Working(ExportWatch),
    Done(ExportResult),
}
impl NodeCraftApp {
    /// Reusable result selector seam: None saves selected nodes/all nodes, explicit targets
    /// identify historical generations and output items without changing history selection.
    pub(in crate::app) fn start_results_save(&mut self, targets: Option<Vec<nodecraft_engine::results_export::ResultSelector>>) {
        let mut params = json!({"canvas":self.canvas,"history":"all"});
        if let Some(targets) = targets {
            params["targets"] = json!(targets);
        } else {
            params["nodes"] = json!(self.selection.nodes());
        }
        self.pick_results_folder(params);
    }
    /// Saves `nodes`' results, starting on their active results only when `active` (a Batch
    /// Generate sheet's rows, #163); the dialog still offers their whole history.
    pub(in crate::app) fn start_results_save_nodes(&mut self, nodes: Vec<nodecraft_types::NodeId>, active: bool) {
        let params = json!({"canvas":self.canvas,"history":if active { "active" } else { "all" },"nodes":nodes});
        self.pick_results_folder(params);
    }
    fn pick_results_folder(&mut self, params: Value) {
        if let Some(why) = super::card_unavailable() {
            self.notice = self.notices.warning(why);
            return;
        }
        self.pick_export(Target::Results(params), "");
    }
    pub(super) fn results_folder(&mut self, mut params: Value, path: PathBuf) {
        let result = (|| {
            let host = ExportHost::authorize(&path)?;
            params["destination"] = json!(path);
            params["recipe"] = json!(self.include_recipe());
            let preview = dispatch_with_host(&mut self.session, &host, "export.results_plan", &params)?;
            Ok::<_, nodecraft_types::Error>((host, preview))
        })();
        match result {
            Ok((host, preview)) => {
                let active = params["history"] == "active";
                self.exports.results = Some(State::Preview {
                    session: self.session.view_identity(),
                    revision: self.session.revision(),
                    host,
                    params,
                    pattern: nodecraft_engine::results_export::DEFAULT_TEMPLATE.into(),
                    active,
                    preview: Ok(preview),
                })
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }
    pub(in crate::app) fn results_watch(&self) -> Option<ExportWatch> {
        match self.exports.results.as_ref() {
            Some(State::Working(watch)) if watch.status().result.is_none() => Some(watch.clone()),
            _ => None,
        }
    }
    pub(in crate::app) fn results_overlay(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut state) = self.exports.results.take() else {
            return false;
        };
        let t = *self.theme.tokens();
        let mut dismiss = false;
        let mut start = false;
        let mut cancel = None;
        let mut include = self.include_recipe();
        let mut images = None;
        let title = match &state {
            State::Preview { .. } => "Save workflow results",
            State::Working(_) => "Saving workflow results…",
            State::Done(_) => "Workflow result save finished",
        };
        crate::floating::ask(ctx, egui::Id::new("results_save966"), title, &t, |ui| match &mut state {
            State::Preview { session, revision, host, params, pattern, active, preview } => {
                ui.label("Original media and recorded run settings. Existing files are kept.");
                let explicit = params.get("targets").is_some();
                let mut changed = false;
                if !explicit {
                    changed |= controls::segmented(ui, &t, "Which results", active, &[(false, "All history"), (true, "Active results only")]).changed();
                } else {
                    ui.label("Only the chosen historical result items.");
                }
                let field = controls::Field {
                    label: "Filename pattern (original extension is added)",
                    hint: Some("{title}  {generation}  {index}  {node}  {output}  {item}  {hash}"),
                    limit: Some(128),
                    ..Default::default()
                };
                changed |= field.text(ui, &t, pattern).changed();
                // The same choice as every other export's; the preview window can change it too.
                ui.horizontal_wrapped(|ui| {
                    controls::checkbox(ui, &t, crate::app::INCLUDE_RECIPE, &mut include).on_hover_text(crate::app::INCLUDE_RECIPE_HINT);
                    let show = controls::button(crate::app::PREVIEW_RECIPE).look(Look::Quiet).size(controls::Size::Card).show(ui, &t);
                    if show.on_hover_text("Show what the saved images would hold").clicked() {
                        let mut wanted = params.clone();
                        wanted["recipe"] = json!(true);
                        images = Some(dispatch_with_host(&mut self.session, host, "export.results_plan", &wanted));
                    }
                });
                if params["recipe"] != json!(include) {
                    params["recipe"] = json!(include);
                    changed = true;
                }
                if !Arc::ptr_eq(session, &self.session.view_identity()) {
                    *preview = Err("The project was replaced; choose results and a folder again.".into());
                } else if changed || *revision != self.session.revision() {
                    params["template"] = json!(pattern);
                    params["history"] = json!(if *active { "active" } else { "all" });
                    *preview = dispatch_with_host(&mut self.session, host, "export.results_plan", params).map_err(|e| e.message);
                    *revision = self.session.revision();
                }
                match preview {
                    Ok(preview) => {
                        crate::floating::facts(ui, &t, |ui| {
                            ui.label(Role::Name.text(format!("{} media files; {} ready", preview["total"], preview["ready"]), t.text));
                            if include {
                                let count = preview["recipes"].as_u64().unwrap_or(0);
                                ui.label(if count == 1 { "1 image has a recipe".to_owned() } else { format!("{count} images have a recipe") });
                            }
                            ui.label(Role::Hint.text("First filenames:", t.text_muted));
                            if let Some(examples) = preview["examples"].as_array() {
                                for example in examples {
                                    ui.label(example["file"].as_str().or_else(|| example["error"].as_str()).unwrap_or("Unavailable filename"));
                                }
                            }
                        });
                        ui.label("workflow-results.json records actual names, hashes and historical settings. Name clashes receive a numbered suffix.");
                    }
                    Err(reason) => {
                        ui.colored_label(t.danger, reason.as_str());
                    }
                }
                let why_not = preview.is_err().then_some("These files can't be saved as they are");
                crate::floating::answers(ui, &t, |ui| {
                    start = controls::button("Save files").look(Look::Primary).enabled(why_not).show(ui, &t).clicked();
                    dismiss = controls::button("Cancel").look(Look::Quiet).show(ui, &t).clicked();
                });
            }
            State::Working(watch) => {
                let status = watch.status();
                if let Some(progress) = status.progress {
                    ui.label(format!("{} of {} checked • {} saved • {} failed", progress.completed, progress.total, progress.written, progress.failed));
                    let ratio = if progress.total == 0 { 0.0 } else { progress.completed as f32 / progress.total as f32 };
                    ui.add(egui::ProgressBar::new(ratio).fill(t.text));
                } else {
                    ui.label("Waiting for the background worker…");
                }
                ui.label("Completed files are kept when cancelled.");
                let current = self.session.export_watch().is_some_and(|current| current.same_job(watch));
                let why_not = (!(status.cancellable && current)).then_some("The save is finishing");
                crate::floating::answers(ui, &t, |ui| {
                    if controls::button("Cancel save").enabled(why_not).show(ui, &t).clicked() {
                        cancel = Some(status.id);
                    }
                });
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            State::Done(result) => {
                match result {
                    ExportResult::Results { report } => {
                        ui.label(format!("{} saved • {} failed{}", report.written(), report.failed(), if report.cancelled { " • cancelled" } else { "" }));
                        let mut recipes = crate::app::recipe::Tally::default();
                        report.entries.iter().filter_map(|entry| entry.recipe.as_ref()).for_each(|recipe| recipes.add(recipe));
                        report.entries.iter().filter_map(|entry| entry.old_recipe).for_each(|old| recipes.add_old(old));
                        let sentence = recipes.sentence(false);
                        if !sentence.is_empty() {
                            ui.add(egui::Label::new(sentence.trim()).wrap());
                        }
                        if let Some(name) = &report.manifest {
                            ui.label(format!("Manifest: {name}"));
                        }
                        if let Some(error) = &report.manifest_error {
                            ui.colored_label(t.danger, format!("Manifest: {error}"));
                        }
                        egui::ScrollArea::vertical().max_height(t.card_width).show(ui, |ui| {
                            for entry in &report.entries {
                                ui.label(format!(
                                    "{}: {}{}",
                                    entry.file.as_deref().or(entry.suggested_name.as_deref()).unwrap_or("Result"),
                                    entry.state,
                                    entry.reason.as_ref().map(|e| format!(" — {e}")).unwrap_or_default()
                                ));
                            }
                        });
                    }
                    ExportResult::Failed { error, .. } => {
                        ui.colored_label(t.danger, &error.message);
                    }
                    ExportResult::Cancelled => {
                        ui.label("Save cancelled.");
                    }
                    ExportResult::Exported { .. } | ExportResult::Batch { .. } => {
                        ui.label("Saved.");
                    }
                }
                crate::floating::answers(ui, &t, |ui| {
                    dismiss = controls::button("Done").look(Look::Primary).show(ui, &t).clicked();
                });
            }
        });
        if include != self.include_recipe() {
            self.set_include_recipe(include);
        }
        match images {
            Some(Ok(plan)) => {
                let images = plan["images"].as_array().into_iter().flatten().map(|entry| super::recipe_target(self.canvas, entry)).collect();
                self.preview_recipes(images);
            }
            Some(Err(error)) => self.notice = self.notices.error(error.message),
            None => {}
        }
        if let Some(id) = cancel
            && let Err(error) = self.session.dispatch("export.cancel", &json!({"id":id}))
        {
            self.notice = self.notices.error(error.message);
        }
        if start && let State::Preview { host, params, .. } = &state {
            if let Some(runner) = &self.exports.runner {
                self.session.set_export_runner(Arc::clone(runner));
            }
            match dispatch_with_host(&mut self.session, host, "export.results_start", params) {
                Ok(_) => {
                    if let Some(watch) = self.session.export_watch() {
                        state = State::Working(watch);
                    }
                }
                Err(error) => self.notice = self.notices.error(error.message),
            }
        }
        if let State::Working(watch) = &state
            && let Some(result) = watch.status().result
        {
            state = State::Done(result);
        }
        if !dismiss {
            self.exports.results = Some(state);
        }
        true
    }
}

//! Preview, then a person's choice of a folder or one ZIP, for the shared workflow-result commands
//! (#966, #1224).
use super::{NodeCraftApp, Target, zip};
use crate::app::library_saved::size;
use crate::controls::{self, Look};
use crate::feedback::inline_error;
use crate::theme::Tokens;
use crate::type_roles::Role;
use nodecraft_engine::{
    export_job::{ExportResult, ExportWatch},
    local_export::{ExportHost, dispatch_with_host},
    session::DocumentLineage,
};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::Arc};

pub(super) enum State {
    Preview {
        document: DocumentLineage,
        revision: u64,
        params: Value,
        pattern: String,
        active: bool,
        preview: Result<Value, String>,
    },
    /// Saving, to the ZIP of this name or to a folder.
    Working(ExportWatch, Option<String>),
    Done(ExportResult, Option<String>),
}
#[cfg(not(target_arch = "wasm32"))]
impl State {
    pub(super) fn zipping(&self) -> bool {
        matches!(self, Self::Working(_, Some(_)))
    }
}

/// What to do once the window has been drawn.
enum Go {
    Folder,
    Zip(String),
}

/// Something to know, beside what is chosen.
fn quiet(ui: &mut egui::Ui, words: impl Into<String>, t: &Tokens) {
    ui.add(egui::Label::new(Role::Hint.text(words, t.text_muted)).wrap());
}

/// "3 files, all ready": how many of the results can be saved.
fn how_many(total: u64, ready: u64) -> String {
    let files = zip::files(total);
    match (total, ready) {
        (0, _) => files,
        (1, 0) => format!("{files}, not ready"),
        (1, _) => format!("{files}, ready"),
        (_, 0) => format!("{files}, none ready"),
        _ if ready == total => format!("{files}, all ready"),
        _ => format!("{files}, {ready} ready"),
    }
}

/// What a finished save did, file by file. `outcome` holds the same fields for both places.
fn finished(ui: &mut egui::Ui, outcome: &Value, zip: Option<&str>, t: &Tokens) {
    let entries = &outcome["entries"];
    let count = |state: &str| entries.as_array().into_iter().flatten().filter(|entry| entry["state"] == state).count();
    let cancelled = if outcome["cancelled"] == json!(true) { " • cancelled" } else { "" };
    ui.label(Role::Name.text(format!("{} saved • {} failed{cancelled}", count("written"), count("failed")), t.text));
    if let Some(name) = zip {
        quiet(ui, format!("In {name}"), t);
    }
    let sentence = crate::app::recipe::Tally::of_entries(entries).sentence(false);
    if !sentence.is_empty() {
        quiet(ui, sentence.trim(), t);
    }
    if let Some(name) = outcome["manifest"].as_str() {
        quiet(ui, format!("Manifest: {name}"), t);
    }
    if let Some(error) = outcome["manifest_error"].as_str() {
        inline_error(ui, t, &format!("Manifest: {error}"));
    }
    crate::floating::facts(ui, t, |ui| {
        egui::ScrollArea::vertical().max_height(t.card_width).show(ui, |ui| {
            ui.set_width(ui.available_width());
            for entry in entries.as_array().into_iter().flatten() {
                let name = entry["file"].as_str().or_else(|| entry["suggested_name"].as_str()).unwrap_or("Result");
                let reason = entry["reason"].as_str().map(|reason| format!(" — {reason}")).unwrap_or_default();
                let state = entry["state"].as_str().unwrap_or_default();
                ui.add(egui::Label::new(Role::Body.text(format!("{name}: {state}{reason}"), t.text)).wrap());
            }
        });
    });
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
        self.preview_results(params);
    }
    /// Saves `targets`, results of cards on `canvas`, which need not be the one that is open.
    pub(super) fn start_results_save_from(&mut self, canvas: nodecraft_types::CanvasId, targets: Vec<nodecraft_engine::results_export::ResultSelector>) {
        self.preview_results(json!({"canvas": canvas, "history": "all", "targets": targets}));
    }
    /// Saves `nodes`' results, starting on their active results only when `active` (a Batch
    /// Generate sheet's rows, #163); the dialog still offers their whole history.
    pub(in crate::app) fn start_results_save_nodes(&mut self, nodes: Vec<nodecraft_types::NodeId>, active: bool) {
        let params = json!({"canvas":self.canvas,"history":if active { "active" } else { "all" },"nodes":nodes});
        self.preview_results(params);
    }
    /// Opens the window that shows what would be saved and asks where to.
    fn preview_results(&mut self, mut params: Value) {
        if self.exports.busy() {
            self.notice = self.notices.warning(super::BUSY);
            return;
        }
        params["recipe"] = json!(self.include_recipe());
        self.zip_host();
        match self.session.dispatch("export.results_zip_plan", &params) {
            Ok(preview) => {
                let active = params["history"] == "active";
                self.exports.results = Some(State::Preview {
                    document: self.session.document_lineage(),
                    revision: self.session.revision(),
                    params,
                    pattern: nodecraft_engine::results_export::DEFAULT_TEMPLATE.into(),
                    active,
                    preview: Ok(preview),
                })
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }
    /// Saves what the preview showed into the folder a person chose: that choice is the grant.
    pub(super) fn results_folder(&mut self, mut params: Value, path: PathBuf) {
        if let Some(runner) = &self.exports.runner {
            self.session.set_export_runner(Arc::clone(runner));
        }
        params["destination"] = json!(path);
        let started = ExportHost::authorize(&path).and_then(|host| dispatch_with_host(&mut self.session, &host, "export.results_start", &params));
        match started {
            Ok(_) => {
                if let Some(watch) = self.session.export_watch() {
                    self.exports.results = Some(State::Working(watch, None));
                }
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }
    /// Saves what the preview showed as the ZIP at `path`, or downloads it; whether it started.
    pub(super) fn start_results_zip(&mut self, params: Value, path: Option<PathBuf>, name: &str) -> bool {
        let watch = self.dispatch_zip("export.results_zip", params, path);
        let started = watch.is_some();
        if let Some(watch) = watch {
            self.exports.results = Some(State::Working(watch, Some(name.to_owned())));
        }
        started
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::app) fn results_watch(&self) -> Option<ExportWatch> {
        match self.exports.results.as_ref() {
            Some(State::Working(watch, _)) if watch.status().result.is_none() => Some(watch.clone()),
            _ => None,
        }
    }
    pub(in crate::app) fn results_overlay(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut state) = self.exports.results.take() else {
            return false;
        };
        let t = *self.theme.tokens();
        let mut dismiss = false;
        let mut go = None;
        let mut cancel = None;
        let mut include = self.include_recipe();
        let mut images = None;
        let folders = super::card_unavailable().is_none();
        let asking = self.exports.pending.is_some();
        let title = match &state {
            State::Preview { .. } => "Save workflow results",
            State::Working(..) => "Saving workflow results…",
            State::Done(..) => "Workflow result save finished",
        };
        crate::floating::ask(ctx, egui::Id::new("results_save966"), title, &t, |ui| match &mut state {
            State::Preview { document, revision, params, pattern, active, preview } => {
                quiet(ui, "Original media and recorded run settings.", &t);
                let explicit = params.get("targets").is_some();
                let mut changed = false;
                if !explicit {
                    changed |= controls::segmented(ui, &t, "Which results", active, &[(false, "All history"), (true, "Active results only")]).changed();
                } else {
                    quiet(ui, "Only the chosen historical result items.", &t);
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
                        images = Some(self.session.dispatch("export.results_zip_plan", &wanted));
                    }
                });
                if params["recipe"] != json!(include) {
                    params["recipe"] = json!(include);
                    changed = true;
                }
                if !self.session.is_current_document(document) {
                    *preview = Err("The project was replaced; choose the results again.".into());
                } else if changed || *revision != self.session.revision() {
                    params["template"] = json!(pattern);
                    params["history"] = json!(if *active { "active" } else { "all" });
                    *preview = self.session.dispatch("export.results_zip_plan", params).map_err(|e| e.message);
                    *revision = self.session.revision();
                }
                let mut too_large = None;
                match preview {
                    Ok(preview) => {
                        crate::floating::facts(ui, &t, |ui| {
                            let count = |of: &str| preview[of].as_u64().unwrap_or(0);
                            ui.label(Role::Name.text(how_many(count("total"), count("ready")), t.text));
                            quiet(ui, size(preview["bytes"].as_u64().unwrap_or(0)), &t);
                            if include {
                                let count = preview["recipes"].as_u64().unwrap_or(0);
                                quiet(ui, if count == 1 { "1 image has a recipe".to_owned() } else { format!("{count} images have a recipe") }, &t);
                            }
                            quiet(ui, "First filenames:", &t);
                            if let Some(examples) = preview["examples"].as_array() {
                                for example in examples {
                                    let name = example["file"].as_str().or_else(|| example["error"].as_str()).unwrap_or("Unavailable filename");
                                    ui.add(egui::Label::new(Role::Body.text(name, t.text)).truncate());
                                }
                            }
                        });
                        let kept = if folders { " Files already in a folder are kept." } else { "" };
                        quiet(
                            ui,
                            format!(
                                "workflow-results.json records actual names, hashes and historical settings. Name clashes receive a numbered suffix.{kept}"
                            ),
                            &t,
                        );
                        too_large = zip::too_large(preview);
                        if let Some(why) = &too_large {
                            inline_error(ui, &t, why);
                        } else if let Some(limit) = preview["limit"].as_u64() {
                            quiet(ui, format!("A ZIP made in the browser holds up to {}.", size(limit)), &t);
                        }
                    }
                    Err(reason) => {
                        inline_error(ui, &t, reason);
                    }
                }
                let why_not = if asking { Some("Choose where to save first") } else { preview.is_err().then_some("These files can't be saved as they are") };
                crate::floating::answers(ui, &t, |ui| {
                    if folders && controls::button("Save to folder…").look(Look::Primary).enabled(why_not).show(ui, &t).clicked() {
                        go = Some(Go::Folder);
                    }
                    let look = if folders { Look::Secondary } else { Look::Primary };
                    let why_not = why_not.or(too_large.as_deref());
                    if controls::button(zip::button_label()).look(look).enabled(why_not).show(ui, &t).clicked()
                        && let Ok(preview) = &preview
                    {
                        go = Some(Go::Zip(preview["suggested_name"].as_str().unwrap_or("results.zip").to_owned()));
                    }
                    dismiss = controls::button("Cancel").look(Look::Quiet).show(ui, &t).clicked();
                });
            }
            State::Working(watch, zipped) => {
                let status = watch.status();
                if zipped.is_some() {
                    zip::progress(ui, &status, &t);
                    quiet(ui, "Nothing is saved if you cancel.", &t);
                } else {
                    if let Some(progress) = &status.progress {
                        let words = format!("{} of {} checked • {} saved • {} failed", progress.completed, progress.total, progress.written, progress.failed);
                        ui.label(Role::Name.text(words, t.text));
                        let ratio = if progress.total == 0 { 0.0 } else { progress.completed as f32 / progress.total as f32 };
                        controls::progress(ui, &t, ratio);
                    } else {
                        ui.label(Role::Name.text("Waiting for the background worker…", t.text));
                    }
                    quiet(ui, "Completed files are kept when cancelled.", &t);
                }
                let current = self.session.export_watch().is_some_and(|current| current.same_job(watch));
                let why_not = (!(status.cancellable && current)).then_some("The save is finishing");
                crate::floating::answers(ui, &t, |ui| {
                    if controls::button("Cancel save").enabled(why_not).show(ui, &t).clicked() {
                        cancel = Some(status.id);
                    }
                });
                ctx.request_repaint_after(std::time::Duration::from_millis(50));
            }
            State::Done(result, zipped) => {
                match result {
                    ExportResult::Results { report } => finished(ui, &json!(report), None, &t),
                    ExportResult::Exported { details, .. } => finished(ui, &Value::Object(details.clone()), zipped.as_deref(), &t),
                    ExportResult::Failed { error, .. } => {
                        inline_error(ui, &t, &error.message);
                    }
                    ExportResult::Cancelled => {
                        let words = if zipped.is_some() { "Save cancelled; nothing was saved." } else { "Save cancelled." };
                        ui.label(Role::Body.text(words, t.text));
                    }
                    ExportResult::Batch { .. } => {
                        ui.label(Role::Body.text("Saved.", t.text));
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
        if dismiss {
            // The answer to a dialog still open is for a save that isn't wanted any more.
            if matches!(state, State::Preview { .. }) {
                self.exports.pending = None;
            }
            return true;
        }
        if let State::Working(watch, zipped) = &mut state
            && let Some(result) = watch.status().result
        {
            state = State::Done(result, zipped.take());
        }
        // The preview stays until a place is chosen; a dismissed dialog comes back to it.
        let params = if let State::Preview { params, .. } = &state { Some(params.clone()) } else { None };
        match (go, params) {
            (Some(Go::Folder), Some(params)) => self.pick_export(Target::Results(params), ""),
            (Some(Go::Zip(name)), Some(params)) => self.pick_zip(Target::ResultsZip(params), &name, ctx),
            _ => {}
        }
        // A download has started by now, and its progress takes the preview's place.
        if self.exports.results.is_none() {
            self.exports.results = Some(state);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn files_are_counted_in_words() {
        let said = [(1, 1), (1, 0), (3, 3), (3, 2), (3, 0), (0, 0)].map(|(total, ready)| super::how_many(total, ready));
        assert_eq!(said, ["1 file, ready", "1 file, not ready", "3 files, all ready", "3 files, 2 ready", "3 files, none ready", "0 files"]);
    }
}

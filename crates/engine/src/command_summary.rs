//! One-line summaries of the commands a person runs without parameters (#1121): the quick-add
//! palette shows one under each command's label. `params_doc` is written for agents (shapes and
//! edge cases); a summary says in a few words what the command does for a person. Plain sentence
//! case, no full stop. A command that takes parameters needs none, unless a window asks for them.
use crate::commands::CommandSpec;

impl CommandSpec {
    /// The command's one-line summary for people, if it has one.
    pub fn summary(&self) -> Option<&'static str> {
        summary(self.id)
    }
}

/// Each built-in id and its summary.
const SUMMARIES: &[(&str, &str)] = &[
    ("edit.undo", "Takes back the last change"),
    ("edit.redo", "Puts back the change you undid"),
    ("file.new", "Starts an empty project in this window"),
    ("file.open", "Opens a project file"),
    ("file.save", "Saves the project where it was last saved"),
    ("file.save_as", "Saves the project to a new file"),
    ("file.cancel", "Stops the save or open in progress"),
    ("file.focus_owner", "Brings the window that keeps your recovery forward"),
    ("file.versions", "What this project's file held before each save"),
    ("recovery.list", "Unsaved work kept from earlier sessions"),
    ("backup.create", "Writes this project and your libraries to one file"),
    ("backup.restore", "Adds a backup's project and libraries to those here"),
    ("file.status", "Whether the project has unsaved changes"),
    ("canvas.create", "Adds an empty canvas to this project"),
    ("canvas.duplicate", "Copies this canvas with its results; nothing is bought again"),
    ("canvas.remove", "Takes this canvas out of the project; undo brings it back"),
    ("run.changed", "Prices and runs every card that changed"),
    ("run.workflow", "Prices and runs every card on this canvas"),
    ("run.from_here", "Prices and runs the selected cards and what follows them"),
    ("node.bypass_set", "Leaves the selected cards out of runs, or puts them back"),
    ("run.reuse", "Uses cached results where the inputs match"),
    ("run.held", "Results waiting for a place to go"),
    ("run.held_place_all", "Puts every held result beside its card"),
    ("run.jobs", "Runs queued, running and finished"),
    ("canvas.stale", "Finds results that are out of date"),
    ("canvas.delete", "Deletes the selected cards"),
    ("canvas.fit_all", "Zooms to show every card"),
    ("canvas.fit_selection", "Zooms to the selected cards"),
    ("canvas.minimap_toggle", "Shows or hides the minimap"),
    ("canvas.prompt_overlays_toggle", "Shows or hides prompts over media cards"),
    ("canvas.comments_toggle", "Shows or hides the discussions panel"),
    ("canvas.search_open", "Finds cards by title, prompt or text"),
    ("canvas.search_close", "Closes search and keeps the selection"),
    ("canvas.search_next", "Goes to the next search result"),
    ("canvas.search_previous", "Goes to the previous search result"),
    ("canvas.tag_filter_open", "Highlights the cards with a colour tag"),
    ("canvas.tag_filter_close", "Closes the tag filter and keeps the selection"),
    ("canvas.tag_filter_next", "Goes to the next tagged card"),
    ("canvas.tag_filter_previous", "Goes to the previous tagged card"),
    ("app.check_updates", "Looks for a newer NodeCraft release"),
    ("app.update_checks_on", "Looks for a newer release each time the app starts"),
    ("app.update_checks_off", "Stops looking for a newer release at startup"),
    ("app.install_update", "Downloads and checks the newer release"),
    ("app.restart_to_update", "Restarts into the downloaded release"),
    ("app.diagnostics", "Shows version, system and recent warnings to copy"),
    ("app.open_log_folder", "Shows NodeCraft's log in its folder"),
    ("app.update_status", "This version and the last update check"),
    ("automation.mcp_server_status", "Whether the built-in MCP server is running"),
    ("comfy.models.list", "Models the ComfyUI server can load"),
    ("comfy.nodes.refresh", "Reads the nodes the ComfyUI server offers"),
    ("models.catalog_refresh", "Reads the models your LiteLLM server offers"),
    ("models.catalog_status", "What was last read from your LiteLLM server"),
    ("comfy.nodes.status", "What the last ComfyUI node read found"),
    ("export.results_zip", "Saves this canvas's results to files"),
    ("export.results_zip_plan", "What a ZIP of this canvas's results would hold"),
    ("export.status", "How the latest background export is going"),
    ("library.add", "Adds this Technique to the library"),
    ("library.assets", "Media in this project"),
    ("library.elements", "Elements saved in the library"),
    ("library.history", "Every generation in this project"),
    ("library.list", "Techniques saved in the library"),
    ("library.repair_saved", "Rebuilds My library's index if it can't be read"),
    ("library.saved", "Media saved to My library"),
    ("library.shaders", "Shaders saved in the library"),
    ("library.styles", "Styles trained in this project"),
    ("element.list", "Elements on this canvas"),
    ("mask.status", "Masks whose image has changed"),
    ("node.describe", "What a node kind takes and gives"),
    ("options.refresh", "Fetches checkpoints, LoRAs and other option lists"),
    ("options.status", "What the last option list fetch installed"),
    ("perf.start", "Records frame and command timings"),
    ("perf.stop", "Stops recording timings and keeps them"),
    ("perf.clear", "Drops the recorded timings"),
    ("perf.report", "Copies the timing report to the clipboard"),
    ("view.palette", "Opens the list of nodes and commands"),
    ("view.shortcuts", "Lists every keyboard shortcut"),
    ("view.project_menu", "Opens the project menu"),
    ("view.sheets", "Opens, adds, renames and removes canvases and sheets"),
    ("view.techniques", "Places a Technique or a starter template"),
    ("view.elements", "Places an Element saved in the library"),
    ("view.app", "Runs the selected Technique from a simple form"),
    ("view.queue", "Every job: status, cost, cancel and retry"),
    ("view.share", "Shares this project live with others"),
    ("view.budgets", "The most runs may spend"),
    ("view.spending", "What was spent, by day, provider, model or project"),
    ("view.versions", "Named versions and earlier saves of this project"),
    ("view.details", "What a card\u{2019}s result was made with"),
    ("view.viewer", "The selected card\u{2019}s picture large, or two compared"),
    ("view.api_keys", "Adds, checks and removes provider keys"),
    ("view.comfyui", "Sets up and checks ComfyUI servers"),
    ("view.providers", "Server addresses this site uses"),
    ("view.automation", "Lets agents on this computer connect"),
    ("settings.get", "Every setting and what it is set to"),
    ("view.settings", "Theme, scrolling, updates and media tools"),
    ("view.plugins", "Installs and enables plugin packages"),
    ("view.agent", "Shows or hides the agent"),
    ("project.storage", "How full this project is, and making room"),
    ("view.ui_scale.increase", "Makes panels, menus and dialogs larger"),
    ("view.ui_scale.decrease", "Makes panels, menus and dialogs smaller"),
    ("view.ui_scale.reset", "Sets the interface size back to 100 %"),
    ("plugins.list", "Installed plugin packages"),
    ("plugins.prune", "Removes plugin versions nothing uses"),
    ("providers.settings_get", "This site's provider server addresses"),
    ("providers.settings_set", "Saves this site's provider server addresses"),
    ("share.start", "Shares this project live with others"),
    ("share.resume", "Shares this project again in its last room"),
    ("share.stop", "Leaves the live session; your copy stays"),
    ("share.status", "How live sharing is going"),
    ("share.links", "Links others join this project with"),
    ("canvas.rename", "Gives this canvas another name"),
    ("canvas.set_private", "Keeps this canvas to you when the project is shared"),
    ("sheet.create", "Adds a Batch Generate sheet to this project"),
    ("sheet.list", "This project's Batch Generate sheets"),
    ("sheet.rows", "The rows of this Batch Generate sheet"),
    ("skill.list", "Skills the agent can use"),
    ("style.list", "Styles trained on this canvas"),
    ("technique.draft", "Suggests how to publish this canvas as a Technique"),
    ("technique.list", "Techniques published in this project"),
    ("technique.remove", "Removes this Technique version"),
    ("technique.show", "This Technique's inputs, outputs and version"),
    ("template.list", "Starter templates you can open"),
    ("template.refresh", "Fetches the latest starter template list"),
    ("templates.clear_cache", "Removes downloaded starter templates"),
    ("templates.status", "What the last template update fetched"),
    ("templates.update", "Downloads new starter templates"),
    ("usage.export_csv", "The usage log as a spreadsheet"),
    ("usage.ownership", "Charges set aside for review"),
    ("usage.summary", "What was spent, by day, provider, model or project"),
    ("usage.unresolved", "Charges that may have been billed"),
    ("usage.unsettled", "Open charges reconciled with providers"),
    ("version.list", "The versions kept of this project"),
];

/// The one-line summary of the command `id`.
pub fn summary(id: &str) -> Option<&'static str> {
    SUMMARIES.iter().find(|(key, _)| *key == id).map(|(_, summary)| *summary)
}

#[cfg(test)]
mod tests {
    use crate::commands::Registry;

    /// Every command a person can run without parameters (none required, or only the canvas the
    /// palette supplies) has a short summary.
    #[test]
    fn every_parameter_free_command_has_a_short_summary() {
        let registry = Registry::builtins().unwrap();
        let mut missing = Vec::new();
        for spec in registry.specs() {
            let schema = (spec.input_schema)();
            let required: Vec<&str> =
                schema.get("required").and_then(|r| r.as_array()).map(|r| r.iter().filter_map(|v| v.as_str()).collect()).unwrap_or_default();
            if !required.iter().all(|key| *key == "canvas") {
                continue;
            }
            match spec.summary() {
                Some(summary) => {
                    assert!(!summary.is_empty() && summary.chars().count() <= 60, "{}: {summary:?}", spec.id);
                    assert!(!summary.ends_with('.'), "{}: one line, no full stop", spec.id);
                }
                None => missing.push(spec.id),
            }
        }
        assert!(missing.is_empty(), "commands without a summary: {missing:?}");
    }

    /// No row outlives its command: a renamed or removed command fails here.
    #[test]
    fn every_summary_names_a_registered_command() {
        let registry = Registry::builtins().unwrap();
        for (id, _) in super::SUMMARIES {
            assert!(registry.get(id).is_ok(), "{id} is not a registered command");
            assert_eq!(super::SUMMARIES.iter().filter(|(key, _)| key == id).count(), 1, "{id} has one row");
        }
    }
}

//! All that is known of one choice: what its row has no room for, shown below the list.
use super::price::price_label;
use super::{Row, ServerSection};
use crate::theme::Tokens;
use crate::type_roles::Role;
use nodecraft_catalog::{ModelDescriptor, model::SELECTION_TIER_HELP};
use nodecraft_engine::model_catalogs::ListPrice;
use nodecraft_engine::provider_names::provider_name;
use nodecraft_types::Modality;

/// Before the rates a model's own server lists it at.
const LISTED: &str = "Your LiteLLM server's list price, not a quote:";

/// A model from the catalog, with what its server lists it at.
pub(super) fn of_model(ui: &mut egui::Ui, model: &ModelDescriptor, unavailable: Option<&str>, listed: Option<&ListPrice>, t: &Tokens) {
    heading(ui, &model.label, unavailable, t);
    let quiet = |ui: &mut egui::Ui, text: String| ui.label(Role::Hint.text(text, t.text_muted));
    quiet(ui, format!("{} · {}", provider_name(&model.provider), model.id));
    ui.label(price_label(model));
    if let Some(listed) = listed {
        ui.label(format!("{LISTED} {}", listed.lines().collect::<Vec<_>>().join(", ")));
    }
    if let Some(retires) = &model.retires {
        ui.label(format!("Ends {}", retires.on));
    }
    model_details(ui, model);
    ui.label(format!("Selection tier {}/5 · Time hint {} s", model.quality, model.latency_s));
    quiet(ui, SELECTION_TIER_HELP.into());
    quiet(ui, "The time hint is configured catalog metadata. Actual waiting time depends on the request and provider load.".into());
}

/// A model the ComfyUI server lists, or an imported workflow.
pub(super) fn of_server(ui: &mut egui::Ui, server: &ServerSection, row: Row, t: &Tokens) {
    match row {
        Row::ServerModel(g, e) => {
            let Some((group, entry)) = server.groups.get(g).and_then(|group| Some((group, group.entries.get(e)?))) else { return };
            heading(ui, &entry.name, entry.unavailable.as_deref(), t);
            ui.label(Role::Hint.text(format!("{} · {}", server.heading(), group.label), t.text_muted));
            if !entry.detail.is_empty() {
                ui.label(&entry.detail);
            }
        }
        Row::Workflow(index) => {
            let Some(workflow) = server.workflows.get(index) else { return };
            heading(ui, &workflow.title, workflow.unavailable.as_deref(), t);
            ui.label("Choosing it places a copy of that workflow card, with its saved fields, beside this card.");
        }
        _ => {}
    }
}

fn heading(ui: &mut egui::Ui, name: &str, unavailable: Option<&str>, t: &Tokens) {
    ui.label(Role::Name.weight(600.0).text(name, t.text));
    if let Some(reason) = unavailable {
        ui.label(egui::RichText::new(format!("Unavailable: {reason}")).color(t.stale));
    }
}

fn modality(modality: Modality) -> &'static str {
    match modality {
        Modality::Text => "text",
        Modality::Image => "image",
        Modality::Video => "video",
        Modality::Audio => "audio",
        Modality::Mesh => "3D",
        Modality::Document => "document",
        Modality::Style => "style",
    }
}

/// What it does, and what each of its modes takes.
pub(super) fn model_details(ui: &mut egui::Ui, model: &ModelDescriptor) {
    ui.label(&model.description);
    if let Some(checked) = model.price_checked {
        ui.label(format!("Price checked on {checked}"));
    }
    for mode in &model.modes {
        ui.label(format!("{} to {}", mode.id, modality(mode.output)));
        for role in &mode.inputs {
            ui.label(format!(
                "{}: {} {}–{}{}",
                role.role,
                modality(role.modality),
                role.min,
                role.max,
                if role.inline { "; local prompt supported" } else { "" }
            ));
        }
        if let Some(audio) = &mode.audio {
            ui.label(audio.summary());
        }
        if let Some(edit) = &mode.edit {
            ui.label(edit.summary());
        }
        if let Some(document) = &mode.document {
            ui.label(document.summary());
        }
        if let Some(line) = mode.reads.as_ref().map(nodecraft_types::ReadingUse::summary).filter(|line| !line.is_empty()) {
            ui.label(line);
        }
        if let Some(params) = &mode.params {
            ui.label(if params.is_empty() { "Sends no settings".to_owned() } else { format!("Sends only: {}", params.join(", ")) });
        }
    }
}

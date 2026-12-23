//! The same exact-result save actions on previews, cards and toolbars (#967).
//! This module only reports history intents; the app owns dialogs and background writers.
use crate::stock::StockUi as _;
use crate::{history::HistoryIntent, icons::Icon, theme::Tokens};
use nodecraft_graph::Node;
use nodecraft_types::{AssetRef, Error, GenerationId, Value};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub generation: GenerationId,
    pub port: Option<String>,
    pub item: Option<usize>,
    pub label: String,
    pub name: String,
    /// An image can be exported with its recipe.
    pub image: bool,
}

pub(crate) type Targets = Result<Vec<Target>, Error>;

impl Target {
    pub fn file(&self) -> HistoryIntent {
        HistoryIntent::Export { generation: self.generation, port: self.port.clone(), item: self.item, name: self.name.clone() }
    }

    fn recipe(&self) -> HistoryIntent {
        HistoryIntent::PreviewRecipe { generation: self.generation, port: self.port.clone(), item: self.item, name: self.name.clone() }
    }

    fn folder(&self) -> HistoryIntent {
        HistoryIntent::SaveToFolder { generation: self.generation, port: self.port.clone(), item: self.item }
    }
}

/// A preview's position, without copying or comparing content hashes (two results can match).
#[derive(Clone, Copy)]
pub(crate) enum Hit {
    Image(usize, usize),
    Video,
    Audio,
    Mesh,
}

#[derive(Clone)]
struct PinnedTargets {
    owner: egui::Id,
    session: Arc<()>,
    targets: Targets,
}

#[cfg(test)]
pub(crate) fn pinned_snapshot_count(ctx: &egui::Context) -> usize {
    ctx.data_mut(|data| data.count::<PinnedTargets>())
}

pub(crate) fn active(node: &Node) -> Targets {
    let Some(generation) = node.history.iter().find(|generation| Some(generation.id) == node.active) else { return Ok(Vec::new()) };
    crate::history::export_targets(node, generation).map(|targets| {
        targets
            .into_iter()
            .map(|(label, port, item, name)| {
                let image =
                    node.outputs.iter().any(|output| Some(&output.name) == port.as_ref() && output.port_type.modality == nodecraft_types::Modality::Image);
                Target { generation: generation.id, label, port, item, name, image }
            })
            .collect()
    })
}

/// Pin the menu to the result that was right-clicked, even if a running job finishes while
/// the menu is open. A transient live-action preview has no saved result to export yet.
pub(crate) fn pinned(ctx: &egui::Context, response: &egui::Response, node: &Node, hit: Option<Hit>, transient: bool, session: &Arc<()>) -> Targets {
    // One aggregate slot for the active context menu, regardless of cards/projects visited.
    let key = egui::Id::new("result_save_context_targets");
    if !response.secondary_clicked()
        && !response.long_touched()
        && let Some(pinned) = ctx.data_mut(|data| data.get_temp::<PinnedTargets>(key))
        && pinned.owner == response.id
    {
        return if Arc::ptr_eq(session, &pinned.session) { pinned.targets } else { Ok(Vec::new()) };
    }
    let targets = match hit {
        Some(_) if transient => Ok(Vec::new()),
        Some(hit) => preview(node, hit),
        None => active(node),
    };
    ctx.data_mut(|data| data.insert_temp(key, PinnedTargets { owner: response.id, session: session.clone(), targets: targets.clone() }));
    targets
}

/// Resolve the actual borrowed asset the preview paints back to its output/list position.
/// Flattening matches `history.export`, including a batch's per-prompt nested lists.
pub(crate) fn preview(node: &Node, hit: Hit) -> Targets {
    if node.kind.starts_with("source.") || node.kind == nodecraft_nodes::folder::ID {
        return Ok(Vec::new());
    }
    let Some(generation) = node.history.iter().find(|generation| Some(generation.id) == node.active) else { return Ok(Vec::new()) };
    let rows;
    let asset = match hit {
        Hit::Image(row, column) => {
            rows = nodecraft_engine::split::result_rows(generation).0;
            rows.get(row).and_then(|row| row.get(column)).copied()
        }
        Hit::Video => crate::video::video_of(node),
        Hit::Audio => crate::audio::audio_of(node),
        Hit::Mesh => crate::mesh_view::mesh_of(node),
    };
    let Some(asset) = asset else { return Ok(Vec::new()) };
    let matches = |value: &Value| matches!(value, Value::Media(candidate) if std::ptr::eq::<AssetRef>(candidate, asset));
    let mut budget = nodecraft_engine::export_leaves::Budget::default();
    for (port, value) in node.outputs.iter().zip(&generation.outputs) {
        for leaf in nodecraft_engine::export_leaves::iter(value, !generation.items.is_empty(), &mut budget) {
            let leaf = leaf?;
            if matches(leaf.value) {
                return Ok(vec![Target {
                    generation: generation.id,
                    port: Some(port.name.clone()),
                    item: leaf.item,
                    label: port.name.clone(),
                    name: crate::history::suggested_name(asset.mime.essence()),
                    image: asset.mime.essence().starts_with("image/"),
                }]);
            }
        }
    }
    Ok(Vec::new())
}

/// Draw on demand, never scan large histories/lists in every card frame.
/// `include_recipe` is the person's remembered choice for exported images.
pub(crate) fn menu(ui: &mut egui::Ui, checked: &Targets, include_recipe: bool, t: &Tokens) -> Option<HistoryIntent> {
    let targets = checked.as_ref().map(Vec::as_slice).unwrap_or_default();
    if targets.is_empty() {
        ui.add_enabled(false, Icon::Save.button(ui, "Save as…", t));
        ui.add_enabled(false, Icon::Open.button(ui, "Save to folder…", t));
        let why = checked.as_ref().err().map_or("No saved media result. Generate or select a media result first.", |error| error.message.as_str());
        ui.menu_note(egui::RichText::new(why).color(t.text_muted));
        return None;
    }
    let mut intent = None;
    let no_folder = crate::app::folder_saving_unavailable();
    if let [target] = targets {
        if ui.add(Icon::Save.button(ui, "Save as…", t)).clicked() {
            intent = Some(target.file());
        }
        let response = ui.add_enabled(no_folder.is_none(), Icon::Open.button(ui, "Save to folder…", t));
        if response.clicked() {
            intent = Some(target.folder());
        }
        response.on_disabled_hover_text(no_folder.unwrap_or_default());
    } else {
        // A submenu takes no ellipsis; its items open the dialog (#1118).
        ui.menu("Save as", |ui| {
            for target in targets {
                if ui.add(Icon::Save.button(ui, &target.label, t)).clicked() {
                    intent = Some(target.file());
                }
            }
            if intent.is_some() {
                ui.close();
            }
        });
        ui.add_enabled_ui(no_folder.is_none(), |ui| {
            ui.menu("Save to folder", |ui| {
                for target in targets {
                    if ui.add(Icon::Open.button(ui, &target.label, t)).clicked() {
                        intent = Some(target.folder());
                    }
                }
                if intent.is_some() {
                    ui.close();
                }
            });
        })
        .response
        .on_disabled_hover_text(no_folder.unwrap_or_default());
    }
    if intent.is_none() && !cfg!(target_arch = "wasm32") {
        intent = recipe_items(ui, targets, include_recipe, t);
    }
    if intent.is_some() {
        ui.close();
    }
    intent
}

/// The recipe choice and its preview, when one of `targets` is an image.
fn recipe_items(ui: &mut egui::Ui, targets: &[Target], mut include: bool, t: &Tokens) -> Option<HistoryIntent> {
    let images: Vec<&Target> = targets.iter().filter(|target| target.image).collect();
    if images.is_empty() {
        return None;
    }
    let mut intent = None;
    // Its box stands under the signs of the rows around it.
    let recipe = ui.horizontal(|ui| {
        ui.add_space(ui.spacing().button_padding.x);
        ui.check(&mut include, crate::app::INCLUDE_RECIPE).on_hover_text(crate::app::INCLUDE_RECIPE_HINT)
    });
    if recipe.inner.changed() {
        intent = Some(HistoryIntent::IncludeRecipe(include));
    }
    if let [target] = images.as_slice() {
        if ui.add(Icon::Info.button(ui, crate::app::PREVIEW_RECIPE, t)).clicked() {
            intent = Some(target.recipe());
        }
    } else {
        ui.menu("Preview recipe", |ui| {
            for target in images {
                if ui.add(Icon::Info.button(ui, &target.label, t)).clicked() {
                    intent = Some(target.recipe());
                }
            }
            if intent.is_some() {
                ui.close();
            }
        });
    }
    intent
}

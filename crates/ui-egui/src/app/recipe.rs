//! Recipes on exported images: the person's remembered *Include recipe* choice, the preview of
//! what an image would carry, and the offer to rebuild the cards of a dropped image that says how
//! it was made. The engine builds, reads and checks recipes; this only asks and shows.
use super::NodeCraftApp;
use crate::controls::{self, Look, Size};
use crate::icons::Icon;
use crate::type_roles::Role;
use crate::{app::notices::NoticeKind, feedback, floating, ids, theme::Tokens};
use egui::{Pos2, Rect, Vec2};
use nodecraft_engine::comfy_workflow_cmds::NODES_UNREAD;
use nodecraft_engine::recipe::{Offer, Rebuildable, SIDECAR};
use nodecraft_format::export::{OldRecipe, RecipeOutcome};
use nodecraft_types::{CanvasId, NodeId};
use serde_json::{Value as Json, json};
use std::{collections::VecDeque, sync::Arc};

/// The switch's label wherever images are exported.
pub(crate) const INCLUDE: &str = "Include recipe";
pub(crate) const PREVIEW: &str = "Preview recipe…";
pub(crate) const INCLUDE_HINT: &str = "Store how each image was made with it: the model, its settings and the prompt, never account details. What looks like a key, web address or file path is taken out of the prompt; the preview shows what is left.";
/// The preview window.
pub(super) const QUESTION: &str = "nodecraft.recipe_preview";
/// What a ComfyUI offer needs before it can be taken.
const NODES_NEEDED: &str = "NodeCraft hasn’t read your ComfyUI server’s nodes yet. Read them, then choose Rebuild as cards again.";
/// The most images one preview steps through.
pub(in crate::app) const MAX_PREVIEWS: usize = 32;
/// The most offers kept, over all canvases: each can hold a whole workflow's text.
const MAX_OFFERS: usize = 32;
/// What `recipe.rebuild` leaves left of the first card for the cards it takes inputs from.
const SOURCE_COLUMN: f32 = 400.0;
/// How far `recipe.rebuild` puts each card below the last.
const CARD_ROW: f32 = 560.0;

#[derive(Default)]
pub(super) struct Recipes {
    /// The person's choice, kept in the app settings.
    pub(super) include: bool,
    preview: Option<Preview>,
    offers: VecDeque<Offered>,
}

/// The images whose recipes the open preview shows.
struct Preview {
    session: Arc<()>,
    /// Each image's file name, when it has one yet, and its `export.recipe_preview` params.
    images: Vec<(String, Json)>,
    at: usize,
    shown: Option<(usize, Result<Json, String>)>,
}

struct Offered {
    session: Arc<()>,
    canvas: CanvasId,
    /// Where the file was dropped, for one that became no card.
    at: Pos2,
    offer: Offer,
}

/// What a notice says about the recipes of one export.
#[derive(Default)]
pub(in crate::app) struct Tally {
    stored: usize,
    beside: Option<String>,
    missing: Option<String>,
    unsaved: Option<String>,
    /// How many recipe files of replaced images were removed, and how many couldn't be.
    removed: usize,
    kept: usize,
    /// How many recipe files were there already although no image was.
    left: usize,
}
impl Tally {
    pub(super) fn add_old(&mut self, old: OldRecipe) {
        let count = match old {
            OldRecipe::Removed => &mut self.removed,
            OldRecipe::Kept => &mut self.kept,
            OldRecipe::Left => &mut self.left,
        };
        *count = count.saturating_add(1);
    }
    pub(super) fn add(&mut self, outcome: &RecipeOutcome) {
        match outcome {
            RecipeOutcome::Embedded => self.stored = self.stored.saturating_add(1),
            RecipeOutcome::Sidecar { file } => {
                self.stored = self.stored.saturating_add(1);
                self.beside.get_or_insert_with(|| file.clone());
            }
            RecipeOutcome::NotRecorded { reason } => {
                self.missing.get_or_insert_with(|| reason.clone());
            }
            RecipeOutcome::NotSaved { reason } => {
                self.unsaved.get_or_insert_with(|| reason.clone());
            }
        }
    }
    /// The same from an export's result, where outcomes are JSON.
    pub(super) fn add_entry(&mut self, entry: &serde_json::Map<String, Json>) {
        match entry.get("old_recipe").and_then(Json::as_str) {
            Some("removed") => self.add_old(OldRecipe::Removed),
            Some("kept") => self.add_old(OldRecipe::Kept),
            Some("left") => self.add_old(OldRecipe::Left),
            _ => {}
        }
        let Some(recipe) = entry.get("recipe") else { return };
        let text = |key: &str| recipe[key].as_str().unwrap_or("unknown").chars().take(200).collect::<String>();
        match recipe["state"].as_str() {
            Some("embedded") => self.add(&RecipeOutcome::Embedded),
            Some("sidecar") => self.add(&RecipeOutcome::Sidecar { file: text("file") }),
            Some("not_recorded") => self.add(&RecipeOutcome::NotRecorded { reason: text("reason") }),
            Some("not_saved") => self.add(&RecipeOutcome::NotSaved { reason: text("reason") }),
            _ => {}
        }
    }
    /// [`Self::add_entry`] for every file of a batch export.
    pub(super) fn of_entries(entries: &Json) -> Self {
        let mut tally = Self::default();
        tally.add_entries(Some(entries));
        tally
    }
    pub(super) fn add_entries(&mut self, entries: Option<&Json>) {
        entries.and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_object).for_each(|entry| self.add_entry(entry));
    }
    /// Counts `more` recipe files left there, from an export that only counted them.
    pub(super) fn left(&mut self, more: usize) {
        self.left = self.left.saturating_add(more);
    }
    /// Whether a recipe the person asked for, and that exists, was lost, or one that is or may be
    /// wrong is still there.
    pub(super) fn failed(&self) -> bool {
        self.unsaved.is_some() || self.kept > 0 || self.left > 0
    }
    /// The sentences to add, empty when no recipe was asked for and none was replaced. `one` for a single file.
    pub(super) fn sentence(&self, one: bool) -> String {
        let mut text = match (&self.beside, self.stored, one) {
            (_, 0, _) => String::new(),
            (Some(file), _, true) => format!(" Its recipe is in {file}."),
            (None, _, true) => " Its recipe is inside.".into(),
            (_, 1, false) => " 1 image has its recipe.".into(),
            (_, n, false) => format!(" {n} images have their recipes."),
        };
        if let Some(reason) = &self.missing {
            text.push_str(&if one { format!(" No recipe: {reason}.") } else { format!(" Some have no recipe: {reason}.") });
        }
        if let Some(reason) = &self.unsaved {
            text.push_str(&if one { format!(" Its recipe wasn\u{2019}t saved: {reason}.") } else { format!(" Some recipes weren\u{2019}t saved: {reason}.") });
        }
        match (self.removed, one) {
            (0, _) => {}
            (_, true) => text.push_str(" The replaced image\u{2019}s recipe file was removed."),
            (1, false) => text.push_str(" 1 replaced image\u{2019}s recipe file was removed."),
            (n, false) => text.push_str(&format!(" {n} replaced images\u{2019} recipe files were removed.")),
        }
        match (self.kept, one) {
            (0, _) => {}
            (_, true) => text.push_str(" The replaced image\u{2019}s recipe file couldn\u{2019}t be removed and doesn\u{2019}t match this image."),
            (1, false) => text.push_str(" 1 replaced image\u{2019}s recipe file couldn\u{2019}t be removed and doesn\u{2019}t match the new image."),
            (n, false) => {
                text.push_str(&format!(" {n} replaced images\u{2019} recipe files couldn\u{2019}t be removed and don\u{2019}t match the new images."));
            }
        }
        match (self.left, one) {
            (0, _) => {}
            (_, true) => text.push_str(" A recipe file with this image\u{2019}s name was already there. It may describe another image."),
            (1, false) => text.push_str(" 1 recipe file with a new image\u{2019}s name was already there. It may describe another image."),
            (n, false) => text.push_str(&format!(" {n} recipe files with new images\u{2019} names were already there. They may describe other images.")),
        }
        text
    }
}

fn clip(text: &str, chars: usize) -> String {
    let mut short: String = text.chars().take(chars).collect();
    if text.chars().nth(chars).is_some() {
        short.push('…');
    }
    short
}

impl NodeCraftApp {
    pub(in crate::app) fn include_recipe(&self) -> bool {
        self.recipes.include
    }

    /// The person's choice, kept for every later export and the next start.
    pub(in crate::app) fn set_include_recipe(&mut self, include: bool) {
        self.recipes.include = include;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(store) = &mut self.store
            && store.get().export.include_recipe != include
        {
            store.update(|settings| settings.export.include_recipe = include);
        }
    }

    /// [`Self::set_include_recipe`] from a menu, which closes: says what it means.
    pub(in crate::app) fn include_recipe_chosen(&mut self, include: bool) {
        self.set_include_recipe(include);
        self.notice = self.notices.success(if include { "Exported images now include their recipe." } else { "Exported images no longer include a recipe." });
    }

    /// Opens the preview on `images`: a name to show, and the params that name the result.
    pub(in crate::app) fn preview_recipes(&mut self, mut images: Vec<(String, Json)>) {
        images.truncate(MAX_PREVIEWS);
        if images.is_empty() {
            self.notice = self.notices.warning("There is no image here to show a recipe for.");
            return;
        }
        self.recipes.preview = Some(Preview { session: self.session.view_identity(), images, at: 0, shown: None });
    }

    /// The preview window; `true` while it owns input.
    pub(in crate::app) fn recipe_overlay(&mut self, ctx: &egui::Context) -> bool {
        let Some(mut preview) = self.recipes.preview.take() else { return false };
        if !Arc::ptr_eq(&preview.session, &self.session.view_identity()) {
            return false;
        }
        let at = preview.at.min(preview.images.len().saturating_sub(1));
        let Some((name, params)) = preview.images.get(at) else { return false };
        if preview.shown.as_ref().is_none_or(|(shown, _)| *shown != at) {
            preview.shown = Some((at, self.session.dispatch("export.recipe_preview", params).map_err(|error| error.message)));
        }
        let t = *self.theme.tokens();
        let (mut close, mut step, mut again, mut include) = (false, None, false, self.recipes.include);
        let keys = floating::answer_keys(ctx, egui::Id::new(QUESTION), None, floating::Keys::EnterAndEscape);
        close |= keys.enter || keys.escape;
        // The heading, the steps and the two rows below stay on the screen while the recipe between them
        // scrolls. A window too small for that scrolls the whole question instead.
        let room = Some(floating::question_height(ctx, &t) - 5.0 * t.toolbar_height).filter(|room| *room >= 3.0 * t.toolbar_height);
        let modal = floating::ask(ctx, egui::Id::new(QUESTION), "Recipe", &t, |ui| {
            if preview.images.len() > 1 {
                ui.horizontal(|ui| {
                    let first = (at == 0).then_some("This is the first image");
                    if controls::button("Previous image").size(Size::Card).enabled(first).show(ui, &t).clicked() {
                        step = Some(at.saturating_sub(1));
                    }
                    ui.label(Role::Hint.text(format!("{} of {}", at.saturating_add(1), preview.images.len()), t.text_muted));
                    let last = (at.saturating_add(1) >= preview.images.len()).then_some("This is the last image");
                    if controls::button("Next image").size(Size::Card).enabled(last).show(ui, &t).clicked() {
                        step = Some(at.saturating_add(1));
                    }
                });
            }
            match preview.shown.as_ref().map(|(_, shown)| shown) {
                Some(Ok(shown)) => match room {
                    Some(room) => {
                        egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(room).show(ui, |ui| {
                            // The scroll bar floats over the content's edge.
                            ui.set_max_width((ui.available_width() - t.card_padding).max(0.0));
                            again = contents(ui, name, shown, &t);
                        });
                    }
                    None => again = contents(ui, name, shown, &t),
                },
                Some(Err(error)) => {
                    feedback::inline_error(ui, &t, error);
                }
                None => {}
            }
            controls::checkbox(ui, &t, INCLUDE, &mut include).on_hover_text(INCLUDE_HINT);
            floating::answers(ui, &t, |ui| close |= controls::button("Done").look(Look::Primary).show(ui, &t).clicked());
        });
        if include != self.recipes.include {
            self.set_include_recipe(include);
        }
        if close || modal.backdrop_response.clicked() {
            ctx.request_repaint();
            return true;
        }
        if let Some(step) = step {
            preview.at = step;
            ctx.request_repaint();
        }
        if again {
            preview.shown = None;
            ctx.request_repaint();
        }
        self.recipes.preview = Some(preview);
        true
    }

    /// Keeps what dropped or pasted files say about how they were made, to offer their cards.
    /// `more` pictures said so too, past the most one drop offers.
    pub(in crate::app) fn offer_rebuilds(&mut self, offers: Vec<Offer>, more: usize, at: nodecraft_graph::Position) {
        // A sheet's rows are its own; dropped images only feed them. A recipe file feeds nothing.
        if self.on_sheet() {
            let mut files = offers.iter().filter(|offer| offer.node.is_none());
            if let Some(first) = files.next() {
                let name = clip(&first.name, 60);
                let text = match files.count() {
                    0 => format!("{name} is a recipe, and a sheet can\u{2019}t hold its cards. Open a canvas and drop it there."),
                    rest => format!("{name} and {rest} more are recipes, and a sheet can\u{2019}t hold their cards. Open a canvas and drop them there."),
                };
                self.notice = self.notices.add(NoticeKind::Warning, self.notice.take(), text, false);
            }
            return;
        }
        let session = self.session.view_identity();
        for offer in offers {
            if let Err(reason) = &offer.what {
                let text = format!("{} says how it was made, but that can\u{2019}t be used: {}.", clip(&offer.name, 60), reason.trim_end_matches('.'));
                self.notice = self.notices.add(NoticeKind::Warning, self.notice.take(), text, false);
                continue;
            }
            if self.recipes.offers.len() >= MAX_OFFERS
                && let Some(old) = self.recipes.offers.pop_front()
            {
                let text = format!("Too many offers are waiting, so the one for {} is gone. Drop the file again to get it back.", clip(&old.offer.name, 60));
                self.notice = self.notices.add(NoticeKind::Info, self.notice.take(), text, false);
            }
            self.recipes.offers.push_back(Offered { session: session.clone(), canvas: self.canvas, at: Pos2::new(at.x, at.y), offer });
        }
        if more > 0 {
            let text = if more == 1 {
                "1 more picture says how it was made. Drop it on its own to rebuild its cards.".to_owned()
            } else {
                format!("{more} more pictures say how they were made. Drop them a few at a time to rebuild their cards.")
            };
            self.notice = self.notices.add(NoticeKind::Info, self.notice.take(), text, false);
        }
    }

    /// Forgets offers of another project and of images that are gone (an undone drop).
    pub(in crate::app) fn keep_current_offers(&mut self) {
        if self.recipes.offers.is_empty() {
            return;
        }
        let session = self.session.view_identity();
        let document = self.session.document();
        self.recipes.offers.retain(|offered| {
            Arc::ptr_eq(&offered.session, &session)
                && document.canvases().get(&offered.canvas).is_some_and(|canvas| offered.offer.node.is_none_or(|id| canvas.nodes().contains_key(&id)))
        });
    }

    /// The first offer of the open canvas. One waiting on another canvas is shown there.
    fn first_offer(&self) -> Option<usize> {
        self.recipes.offers.iter().position(|offered| offered.canvas == self.canvas)
    }

    pub(in crate::app) fn has_offer(&self) -> bool {
        self.first_offer().is_some()
    }

    /// The open canvas's first offer, in the notice corner. It waits for an answer; nothing else does.
    pub(in crate::app) fn show_offer(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let canvas = self.canvas;
        let Some(first) = self.first_offer() else { return };
        let more = self.recipes.offers.iter().filter(|offered| offered.canvas == canvas).count().saturating_sub(1);
        let Some(offered) = self.recipes.offers.get(first) else { return };
        let (title, detail) = words(&offered.offer);
        let (mut rebuild, mut dismiss, mut dismiss_all) = (false, false, false);
        let label = ui.add(egui::Label::new(Role::Name.text(title, t.text)).wrap());
        ui.ctx().accesskit_node_builder(label.id, |node| node.set_live(egui::accesskit::Live::Polite));
        ui.add(egui::Label::new(Role::Hint.text(detail, t.text_muted)).wrap());
        ui.horizontal_wrapped(|ui| {
            rebuild = controls::button("Rebuild as cards").size(Size::Card).show(ui, t).clicked();
            dismiss = controls::button("Not now").look(Look::Quiet).size(Size::Card).show(ui, t).clicked();
            if more > 0 {
                dismiss_all = controls::button(format!("Skip all {}", more.saturating_add(1))).look(Look::Quiet).size(Size::Card).show(ui, t).clicked();
            }
        });
        if dismiss_all {
            self.recipes.offers.retain(|offered| offered.canvas != canvas);
        } else if dismiss {
            self.recipes.offers.remove(first);
        } else if rebuild {
            self.rebuild_offered(first);
        }
        if dismiss || dismiss_all || rebuild {
            ui.ctx().request_repaint();
        }
    }

    /// Makes the cards of the offer at `index` beside its image. The offer stays when that fails, so it can
    /// be tried again (after reading a server's nodes, say).
    fn rebuild_offered(&mut self, index: usize) {
        let Some(offered) = self.recipes.offers.get(index) else { return };
        let Ok(what) = &offered.offer.what else { return };
        let t = self.theme.tokens();
        let canvas = offered.canvas;
        let document = self.session.document();
        let nodes = document.canvases().get(&canvas).map(|canvas| canvas.nodes());
        let beside = offered.offer.node.and_then(|id| nodes.and_then(|nodes| nodes.get(&id))).map(|node| super::payload_rect(&self.session, node, t));
        let start = beside.map_or(offered.at, |rect| rect.right_top() + Vec2::new(4.0 * t.card_padding, 0.0));
        let (left, rows) = match what {
            Rebuildable::Recipe { sources, calls, .. } => (if *sources { SOURCE_COLUMN } else { 0.0 }, *calls),
            Rebuildable::Workflow(_) => (0.0, 1),
        };
        let size = Vec2::new(left + t.card_width, CARD_ROW * rows.clamp(1, nodecraft_engine::recipe::MAX_JOBS) as f32);
        let taken: Vec<Rect> = nodes.into_iter().flat_map(|nodes| nodes.values()).map(|node| super::payload_rect(&self.session, node, t)).collect();
        let first = free(start, size, &taken, t.card_padding) + Vec2::new(left, 0.0);
        let Some(id) = ids::node_id(document, ("rebuild", self.session.revision(), first.x.to_bits(), first.y.to_bits())) else {
            self.notice = self.notices.error("Couldn't allocate a node id; try again.");
            return;
        };
        let at = json!({"x": first.x, "y": first.y});
        let title = clip(offered.offer.name.rsplit_once('.').map_or(offered.offer.name.as_str(), |(stem, _)| stem), 80);
        let (command, params) = match what {
            Rebuildable::Recipe { text, .. } => ("recipe.rebuild", json!({"canvas": canvas, "id": id, "at": at, "recipe": text})),
            Rebuildable::Workflow(text) => ("comfy.workflow.import", json!({"canvas": canvas, "id": id, "pos": at, "workflow": text, "title": title})),
        };
        match self.session.dispatch(command, &params) {
            Ok(result) => {
                self.recipes.offers.remove(index);
                let placed: Vec<NodeId> = result["placed"].as_array().into_iter().flatten().filter_map(|card| card["id"].as_str()?.parse().ok()).collect();
                let cards = if placed.is_empty() { vec![id] } else { placed.clone() };
                self.selection.replace(cards.iter().copied().collect());
                self.show_rebuilt(canvas, &cards);
                self.notices.retract(NODES_NEEDED, &mut self.notice);
                self.tell_rebuilt(&result, placed.len().max(1));
            }
            Err(error) if error.message == NODES_UNREAD => {
                self.notice = self.notices.with_action(NoticeKind::Warning, NODES_NEEDED, "Read nodes", "comfy.nodes.refresh");
            }
            Err(error) => self.notice = self.notices.error(error.message),
        }
    }

    /// Moves the view to `cards` when they aren't all on screen, zooming out if they need it.
    fn show_rebuilt(&mut self, canvas: CanvasId, cards: &[NodeId]) {
        let t = self.theme.tokens();
        let nodes = self.session.document().canvases().get(&canvas).map(|canvas| canvas.nodes());
        let rects = cards.iter().filter_map(|id| nodes?.get(id)).map(|node| super::payload_rect(&self.session, node, t));
        let Some(bounds) = rects.reduce(|a, b| a.union(b)) else { return };
        let viewport = self.usable_canvas(t);
        if viewport.contains_rect(self.view.rect_to_screen(self.viewport.min, bounds)) {
            return;
        }
        let zoom = self.view.zoom;
        let mut view = self.view;
        if view.fit(self.viewport.min, viewport, bounds, t.fit_padding + t.title_min_screen_px + t.handle_min_screen_radius).is_none() {
            return;
        }
        if view.zoom > zoom {
            view = self.view;
            if !view.center_on(viewport, f64::from(bounds.center().x), f64::from(bounds.center().y)) {
                return;
            }
            view.pan_by(viewport.min - self.viewport.min);
        }
        self.view = view;
    }

    fn tell_rebuilt(&mut self, result: &Json, cards: usize) {
        let added = if cards == 1 {
            "Added the card. Run it when you\u{2019}re ready.".to_owned()
        } else {
            format!("Added {cards} cards. Run them when you\u{2019}re ready.")
        };
        let notes: Vec<&str> = result["notes"].as_array().into_iter().flatten().filter_map(Json::as_str).collect();
        let kind = if notes.is_empty() { NoticeKind::Success } else { NoticeKind::Warning };
        let mut text = added;
        for note in notes.iter().take(4) {
            text.push_str(&format!("\n{}.", capital(&clip(note, 240))));
        }
        if notes.len() > 4 {
            text.push_str(&format!("\nAnd {} more.", notes.len().saturating_sub(4)));
        }
        self.notify(kind, text);
    }
}

/// An offer's two lines.
fn words(offer: &Offer) -> (String, String) {
    let name = clip(&offer.name, 60);
    match &offer.what {
        Ok(Rebuildable::Recipe { models, calls, .. }) => {
            let mut listed = models.iter().take(3).map(|model| clip(model, 60)).collect::<Vec<_>>().join(", ");
            if models.len() > 3 {
                listed.push_str(&format!(" and {} more", models.len().saturating_sub(3)));
            }
            let cards = if *calls == 1 { "1 card".to_owned() } else { format!("{calls} cards") };
            (format!("{name} has a NodeCraft recipe"), format!("{cards} using {listed}. Nothing runs until you run it."))
        }
        Ok(Rebuildable::Workflow(_)) => {
            (format!("{name} has a ComfyUI workflow"), "It becomes one card that runs the workflow on your server. Nothing runs until you run it.".into())
        }
        Err(reason) => (name, reason.clone()),
    }
}

/// The first place at or below `start` where `size` covers none of `taken`.
fn free(start: Pos2, size: Vec2, taken: &[Rect], gap: f32) -> Pos2 {
    let mut at = start;
    // Each step passes at least one card, so this many are enough.
    for _ in 0..=taken.len().min(4096) {
        let wanted = Rect::from_min_size(at, size).expand(gap);
        match taken.iter().filter(|rect| wanted.intersects(**rect)).map(|rect| rect.bottom()).reduce(f32::max) {
            Some(bottom) if bottom.is_finite() && bottom + 2.0 * gap > at.y => at.y = bottom + 2.0 * gap,
            _ => break,
        }
    }
    at
}

/// What a recipe holds, in words, then the stored text itself. Whether to look at the file again.
fn contents(ui: &mut egui::Ui, name: &str, shown: &Json, t: &Tokens) -> bool {
    let mut again = false;
    let quiet = |ui: &mut egui::Ui, words: String| ui.add(egui::Label::new(Role::Hint.text(words, t.text_muted)).wrap());
    let recipe = &shown["recipe"];
    // Turning recipes off doesn't take this out, so it is said even then.
    for already in shown["already"].as_array().into_iter().flatten() {
        let busy = already == "busy";
        let already = match already.as_str() {
            Some("comfyui_workflow") => "This file also holds the workflow ComfyUI saved in it. Every export keeps that, with or without a recipe.",
            Some("recipe") => "This file already holds a NodeCraft recipe. Every export keeps that, whatever you choose here.",
            Some("text") => {
                "This file also holds text another program saved in it, which can include a prompt. Every export keeps that, with or without a recipe."
            }
            Some("unchecked") => {
                "NodeCraft checks only PNG files for text another program saved in them, such as a prompt. This isn\u{2019}t a PNG. If it holds any, every export keeps it, with or without a recipe."
            }
            Some("busy") => {
                "The project\u{2019}s storage is busy, perhaps with a large import, so NodeCraft hasn\u{2019}t checked yet what else this file holds. Every export keeps it, with or without a recipe."
            }
            _ => "NodeCraft couldn\u{2019}t check what else this file holds. Every export keeps it, with or without a recipe.",
        };
        feedback::sign(ui, t, Icon::Info, t.text_muted, already);
        again |= busy && controls::button("Check again").size(Size::Card).show(ui, t).clicked();
        ui.add_space(t.control_gap);
    }
    if recipe.is_null() {
        ui.add(egui::Label::new(Role::Name.text("NodeCraft has no recipe for this image.", t.text)).wrap());
        let reason = shown["reason"].as_str().unwrap_or("it is unavailable");
        quiet(ui, format!("Why: {reason}. The image is still exported."));
        return again;
    }
    let size = shown["bytes"].as_u64().unwrap_or(0);
    let place =
        if shown["stored"] == "in_image" { "inside the PNG file".to_owned() } else { format!("in a small file beside the image, {}{SIDECAR}", clip(name, 80)) };
    quiet(ui, format!("Goes {place} ({size} bytes)."));
    for (index, job) in recipe["jobs"].as_array().into_iter().flatten().enumerate() {
        ui.add_space(t.control_gap);
        ui.push_id(index, |ui| {
            floating::facts(ui, t, |ui| {
                egui::Grid::new("recipe_job").num_columns(2).spacing([t.space_l, t.space_xs]).show(ui, |ui| {
                    let mut row = |label: &str, value: String| {
                        ui.label(Role::Hint.text(clip(label, 40), t.text_muted));
                        ui.add(egui::Label::new(Role::Body.text(clip(&value, 600), t.text)).wrap());
                        ui.end_row();
                    };
                    row("Model", plain(&job["model"]));
                    row("Provider", plain(&job["provider"]));
                    if let Some(version) = job["catalog_version"].as_str() {
                        row("Catalog version", clip(version, 12));
                    }
                    for input in job["inputs"].as_array().into_iter().flatten() {
                        let value = match input["text"].as_str() {
                            Some(text) => text.to_owned(),
                            None => format!("{}, content hash {}", plain(&input["type"]), clip(&plain(&input["blake3"]), 12)),
                        };
                        row(&heading(&plain(&input["role"])), value);
                    }
                    for (name, value) in job["params"].as_object().into_iter().flatten() {
                        row(&heading(name), plain(value));
                    }
                });
            })
        });
    }
    let left_out: Vec<&str> = shown["left_out"].as_array().into_iter().flatten().filter_map(Json::as_str).collect();
    if !left_out.is_empty() {
        ui.add_space(t.control_gap);
        quiet(ui, format!("Left out: {}.", left_out.join("; ")));
    }
    ui.add_space(t.control_gap);
    egui::CollapsingHeader::new(Role::Label.text("Everything in it", t.text)).id_salt("recipe_text").show(ui, |ui| {
        let text = serde_json::to_string_pretty(recipe).unwrap_or_default();
        ui.add(egui::Label::new(egui::RichText::new(text).monospace().size(t.label_size)).wrap().selectable(true));
    });
    again
}

/// A setting's or input's name as a label.
fn heading(name: &str) -> String {
    capital(&name.replace('_', " "))
}

/// `text` starting with a capital.
fn capital(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
}

/// A stored value as text.
fn plain(value: &Json) -> String {
    match value {
        Json::String(text) => text.clone(),
        Json::Bool(true) => "on".into(),
        Json::Bool(false) => "off".into(),
        other => other.to_string(),
    }
}

#[cfg(test)]
#[path = "recipe_tests.rs"]
pub(in crate::app) mod tests;

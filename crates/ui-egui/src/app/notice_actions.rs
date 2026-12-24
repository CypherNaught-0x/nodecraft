//! What the button on a notice does: run a command, as the palette would, or go where the notice
//! says the problem is (a card, API keys, the ComfyUI panel). Going somewhere changes only the
//! view, so it is no command.
use super::notices::{NoticeKind, Target};
use super::*;
use nodecraft_engine::provider_setup::{self, Readiness};

impl NodeCraftApp {
    pub(super) fn notice_action(&mut self, ctx: &egui::Context, target: Target) {
        match target {
            Target::Command(id) => {
                self.dispatch_live_palette_command(ctx, id);
            }
            Target::Card(canvas, node) => self.show_card(canvas, node),
            Target::Shader(canvas, node) => {
                self.show_card(canvas, node);
                // If the card went, that is what the notice says now, and its draft stays kept.
                let exists = self.session.document().canvases().get(&canvas).is_some_and(|canvas| canvas.nodes().contains_key(&node));
                if exists && self.canvas == canvas {
                    self.open_shader_editor(node);
                }
            }
            Target::Keys(account) => self.keys.open_for(&account),
            Target::Comfy => self.open_comfy_setup(),
            Target::Canvas(canvas) => self.show_canvas(canvas),
            Target::Publishing(canvas) => self.show_publishing(canvas),
            Target::DiscardPublishing(canvases) => self.discard_publishing(&canvases),
            Target::UndoCanvas(canvas) => self.undo_canvas(canvas),
            Target::AskAgain => self.show_and_ask_again(),
            Target::Stop(canvas, cards) => self.stop_started(canvas, cards),
            Target::HeldOpen => self.open_held(ctx),
            // "Review and run": the run is looked over first, so it always asks.
            Target::Run(canvas, mut cards) => {
                if self.canvas != canvas {
                    self.show_canvas(canvas);
                }
                let there = self.session.document().canvases().get(&self.canvas).filter(|open| open.id() == canvas);
                cards.retain(|card| there.is_some_and(|canvas| canvas.nodes().contains_key(card)));
                if cards.is_empty() {
                    self.notice = self.notices.warning("Those cards are no longer in the project.");
                } else if let Err(error) = self.request_runs(cards, super::generate::RunKind::Generate) {
                    self.notice = self.notices.error(error.message);
                }
            }
        }
    }

    /// Where ComfyUI servers are set up: the ComfyUI panel, or in the browser the providers panel.
    pub(super) fn open_comfy_setup(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.comfy_server.open = true;
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(providers) = &mut self.browser_providers {
            providers.open = true;
        }
    }

    /// Opens the canvas `node` is on, selects it and brings it to the middle, close enough to
    /// read and edit.
    pub(super) fn show_card(&mut self, canvas: CanvasId, node: NodeId) {
        let Some(card) = self.session.document().canvases().get(&canvas).and_then(|canvas| canvas.nodes().get(&node)) else {
            self.notice = self.notices.warning("That card is no longer in the project.");
            return;
        };
        let t = self.theme.tokens();
        let at = payload_rect(&self.session, canvas, card, t).center();
        self.open_canvas(canvas);
        self.selection.only(node);
        let mut view = self.view;
        if view.zoom < card::edit_min_zoom(t) {
            view.zoom = 1.0;
        }
        if view.center_on(self.viewport, f64::from(at.x), f64::from(at.y)) {
            self.view = view;
            // Placed by hand: the canvas mustn't centre itself on all its cards over it.
            self.centred = true;
        }
    }

    /// Says why a run's providers can't run, with the way to the first thing that is missing.
    pub(super) fn providers_not_ready(&mut self, unready: &[(String, Readiness)]) {
        // Every provider that can't run is named at once, not one per attempt; two adapters of one
        // service that lack the same key say so once.
        let mut told: Vec<String> = Vec::new();
        for text in unready.iter().filter_map(|(slot, ready)| ready.message(provider_setup::slot_adapter(slot))) {
            if !told.contains(&text) {
                told.push(text);
            }
        }
        let text = told.join(" ");
        let way = unready.iter().find_map(|(slot, ready)| match ready {
            Readiness::NeedsKey { account } => Some(("Open API keys", Target::Keys(account.clone()))),
            Readiness::NotSetUp(_) if provider_setup::slot_adapter(slot) == "comfyui" => Some(("Open ComfyUI", Target::Comfy)),
            _ => None,
        });
        self.notice = match way {
            Some((label, target)) => self.notices.with_target(NoticeKind::Error, text, label, target),
            None => self.notices.error(text),
        };
    }
}

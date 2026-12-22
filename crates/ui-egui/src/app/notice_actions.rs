//! What the button on a notice does: run a command, as the palette would, or go where the notice
//! says the problem is (API keys, the ComfyUI panel). Going somewhere changes only the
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
            Target::Keys(account) => self.keys.open_for(&account),
            Target::Comfy => self.open_comfy_setup(),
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

    /// Says why a run's providers can't run, with the way to the first thing that is missing.
    pub(super) fn providers_not_ready(&mut self, unready: &[(String, Readiness)]) {
        // Every provider that can't run is named at once, not one per attempt.
        let text = unready.iter().filter_map(|(slot, ready)| ready.message(provider_setup::slot_adapter(slot))).collect::<Vec<_>>().join(" ");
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

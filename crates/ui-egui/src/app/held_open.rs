//! Opening a project that was held back: something typed here and not in the project came first. Once that is
//! put right a notice offers to go on, so that a project just restored doesn't have to be found again.
use super::card_states::sentence;
use super::notices::Target;
use super::versions::Kept;
use super::*;
use nodecraft_engine::session::DocumentLineage;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;

/// What was asked for.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Wanted {
    #[cfg(not(target_arch = "wasm32"))]
    File(PathBuf),
    Copy(Kept),
}

pub(super) struct HeldOpen {
    wanted: Wanted,
    /// The project it would have replaced; it isn't offered over another one.
    lineage: DocumentLineage,
    offered: bool,
}

impl NodeCraftApp {
    /// Whether something is typed here that another project would take with it.
    fn holds_back(&self) -> bool {
        self.fields_uncommitted() || self.unapplied_shader().is_some() || self.unpublished()
    }

    /// `wanted` was refused, and why is said already.
    pub(super) fn hold_open(&mut self, wanted: Wanted) {
        self.notices.withdraw(&Target::HeldOpen, &mut self.notice);
        self.held_open = Some(HeldOpen { wanted, lineage: self.session.document_lineage(), offered: false });
    }

    /// Offers what was held back once nothing is in its way, and lets go of it once another project is open.
    pub(super) fn offer_held_open(&mut self) {
        let Some(held) = &self.held_open else { return };
        if !self.session.is_current_document(&held.lineage) {
            self.held_open = None;
            self.notices.withdraw(&Target::HeldOpen, &mut self.notice);
            return;
        }
        if held.offered || self.holds_back() {
            return;
        }
        let (name, label) = match &held.wanted {
            #[cfg(not(target_arch = "wasm32"))]
            Wanted::File(path) => (path.file_stem().map(|name| format!("“{}”", name.to_string_lossy())).unwrap_or_default(), "Open the project"),
            Wanted::Copy(kept) => (sentence(&kept.name), "Open the copy"),
        };
        self.notice = self.notices.offer(format!("{name} can be opened now."), label, Target::HeldOpen);
        if let Some(held) = &mut self.held_open {
            held.offered = true;
        }
    }

    pub(super) fn open_held(&mut self, ctx: &egui::Context) {
        match self.held_open.take().map(|held| held.wanted) {
            #[cfg(not(target_arch = "wasm32"))]
            Some(Wanted::File(path)) => self.open_another(path, ctx),
            Some(Wanted::Copy(kept)) => self.open_kept_here(ctx, kept),
            None => {}
        }
    }
}

//! Spending caps (#201): the Budgets panel's caps, kept in settings and handed to the run host.
use super::*;

const NOT_KEPT: &str = "Runs are checked against these caps until this window closes; there is no settings file to keep them in.";

impl NodeCraftApp {
    /// The caps runs are checked against now.
    pub fn budget_caps(&self) -> &nodecraft_engine::settings::BudgetSettings {
        &self.budget_caps
    }

    /// Checks later quotes and jobs against `caps`; saving them is the caller's.
    pub(super) fn set_budget_caps(&mut self, caps: nodecraft_engine::settings::BudgetSettings) {
        if let Some(runs) = &self.runs {
            runs.set_budgets(&mut self.session, caps.budgets());
        }
        self.budget_caps = caps;
    }

    /// Draws the Budgets panel and keeps what it saves; the browser keeps it for the page only.
    pub(super) fn budgets_panel(&mut self, ctx: &egui::Context, t: &Tokens) {
        let spent = self.runs.as_ref().map(|runs| runs.spent(&self.session));
        let elsewhere = self.runs.as_ref().map(|runs| runs.spent_elsewhere()).filter(|spent| !spent.is_nothing());
        if self.budgets.open && elsewhere.is_some() {
            // Those programs go on spending while nothing happens here.
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }
        let Some(caps) = self.budgets.show(ctx, &self.budget_caps, spent.as_ref(), elsewhere.as_ref().map(|spent| &spent.total), t) else { return };
        #[cfg(not(target_arch = "wasm32"))]
        let short = match &mut self.store {
            Some(store) => {
                store.update(|settings| settings.budgets = caps.clone());
                // At once: other windows and programs that spend are held to what is saved.
                match store.repair() {
                    Ok(()) => None,
                    Err(_) if store.is_read_only() => Some("Runs are checked against these caps until this window closes; the settings file can't be written."),
                    Err(error) => {
                        log::warn!("the spending caps couldn't be saved yet: {error}");
                        Some("Runs here are checked against these caps. They couldn't be saved yet, so other windows don't have them.")
                    }
                }
            }
            None => Some(NOT_KEPT),
        };
        #[cfg(target_arch = "wasm32")]
        let short = Some(NOT_KEPT);
        if let Some(short) = short {
            self.budgets.status = Some(short.into());
        }
        self.set_budget_caps(caps);
        #[cfg(not(target_arch = "wasm32"))]
        self.use_merged();
    }
}

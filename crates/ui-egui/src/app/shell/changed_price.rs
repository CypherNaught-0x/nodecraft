//! What **Run changed** says about a run of everything that changed. The price is one of those in
//! `app/price_cache.rs`, which decides when it is worked out; here is what is asked for and how it reads.
use super::super::generate::{NOTHING_TO_RUN, Quote};
use super::super::price_cache::on_card;
use super::super::*;
use nodecraft_engine::run_cmds::{CHANGED_MODE, quote_ahead};

/// What the button says about a run of what changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::app) enum Changed {
    /// Not worked out yet.
    #[default]
    Pending,
    /// Every result is up to date.
    Nothing,
    /// Something runs, and this is what it costs in a few words.
    Costs(String),
    /// It can't run now, and why.
    Refused(String),
}

impl NodeCraftApp {
    /// The confirmation's price for a run of everything that changed, in the words of a run button.
    pub(in crate::app) fn quote_changed(&self) -> Changed {
        if let Err(error) = self.session.enabled("run.changed", &json!({"canvas": self.canvas})) {
            return Changed::Refused(error.message);
        }
        // As if its providers were set up: that is only done when a run is asked for.
        let request = json!({"canvas": self.canvas, "mode": CHANGED_MODE});
        // What is wrong with a run that has no price is said by the question itself, with what to do about it.
        let quote = quote_ahead(&self.session, &request, &self.provider_settings()).ok();
        let quote = quote.as_ref().and_then(Quote::read);
        if quote.as_ref().is_some_and(Quote::nothing) {
            return Changed::Nothing;
        }
        let cost = quote.map_or(crate::card::states::Cost::Unknown, |quote| on_card(&quote.price()));
        Changed::Costs(cost.price().words().unwrap_or_default())
    }
}

impl Changed {
    /// The price, while there is one to say.
    pub fn price(&self) -> Option<&str> {
        match self {
            Self::Costs(price) => Some(price),
            _ => None,
        }
    }

    /// Why the button is off.
    pub fn why_not(&self) -> Option<&str> {
        match self {
            Self::Nothing => Some(NOTHING_TO_RUN),
            Self::Refused(why) => Some(why),
            Self::Pending | Self::Costs(_) => None,
        }
    }
}

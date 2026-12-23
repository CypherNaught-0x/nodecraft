//! What **Run changed** would cost, for its button in the bar at the right. The price comes from the
//! local, read-only quote behind `run.changed` ([`quote_ahead`]), never from `run.estimate`, which
//! sends inputs to providers. The confirmation quotes again and decides: nothing is spent on what is
//! shown here.
//!
//! A quote reads the whole canvas, so none is made until the document has been left alone for
//! [`QUIET`]. Once it is known nothing is asked and nothing repaints until something changes.
use super::super::generate::{NOTHING_TO_RUN, Quote};
use super::super::*;
use crate::controls::Price;
use nodecraft_engine::{generation_catalog::GenerationCatalogStamp, provider_routing::RoutingStamp, run_cmds::CHANGED_MODE, run_cmds::quote_ahead};
use std::time::Duration;

/// How long the document is left alone before anything is quoted, in seconds.
const QUIET: f64 = 0.25;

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

/// What a price was worked out for.
struct Key {
    session: Arc<()>,
    canvas: CanvasId,
    revision: u64,
    catalog: Option<GenerationCatalogStamp>,
    /// Changes when a key, a server or an address does.
    routing: RoutingStamp,
    /// Jobs that end change what is left to run without an edit of their own.
    jobs: usize,
}

#[derive(Default)]
pub(in crate::app) struct ChangedPrice {
    key: Option<Key>,
    /// When something last changed, in the frame clock's seconds.
    since: f64,
    due: bool,
    said: Changed,
    /// The confirmation was open last frame: while it is, providers may say their prices.
    asked: bool,
    #[cfg(test)]
    pub quotes: usize,
}

impl ChangedPrice {
    pub fn said(&self) -> &Changed {
        &self.said
    }

    /// Whether it is about what is on the canvas now. Until it is, the button keeps what it said, so
    /// that it doesn't jump with every edit, but faint.
    pub fn settled(&self) -> bool {
        !self.due
    }
}

/// The confirmation's words for a price as a button says them, before the run. An amount that is
/// neither the most it can be nor a part of the whole is an estimate, and says so.
fn on_button(price: &str) -> String {
    let said = match price {
        "No charge" => Price::Free.words(),
        "Unknown price" => Price::Unknown.words(),
        _ => None,
    };
    said.unwrap_or_else(|| match price.strip_prefix("Up to ") {
        Some(most) => format!("up to {most}"),
        None if price.ends_with(" so far") => price.to_owned(),
        None => format!("{price} est."),
    })
}

impl NodeCraftApp {
    /// Works out what a run of everything that changed costs, once the document has been left alone.
    /// It is the only place that does: `app/price_cache.rs` can take it over.
    pub(super) fn refresh_changed_price(&mut self, ctx: &egui::Context) {
        if self.on_sheet() {
            return;
        }
        let key = Key {
            session: self.session.view_identity(),
            canvas: self.canvas,
            revision: self.session.revision(),
            catalog: self.session.generation_catalog_stamp().ok(),
            routing: self.session.provider_routing_stamp(),
            jobs: self.runs.as_ref().map_or(0, |runs| runs.jobs().iter().filter(|job| !job.state.is_final()).count()),
        };
        let asking = self.run_confirm.is_some();
        let now = ctx.input(|i| i.time);
        let price = &mut self.shell.price;
        let place = price.key.as_ref().is_some_and(|old| Arc::ptr_eq(&old.session, &key.session) && old.canvas == key.canvas);
        let same = price
            .key
            .as_ref()
            .is_some_and(|old| old.revision == key.revision && old.catalog == key.catalog && old.routing == key.routing && old.jobs == key.jobs);
        let answered = std::mem::replace(&mut price.asked, asking) && !asking;
        if !place {
            price.said = Changed::Pending;
        }
        if !(place && same) {
            price.key = Some(key);
            price.since = now;
        }
        price.due |= !(place && same) || answered;
        if !price.due {
            return;
        }
        // The end of a gesture, and closing the question, bring a frame of their own.
        if asking || ctx.input(|i| i.pointer.any_down()) {
            return;
        }
        let wait = QUIET - (now - price.since);
        if wait > 0.0 {
            ctx.request_repaint_after(Duration::from_secs_f64(wait.min(QUIET)).max(Duration::from_millis(1)));
            return;
        }
        let said = self.quote_changed();
        let price = &mut self.shell.price;
        price.due = false;
        #[cfg(test)]
        {
            price.quotes += 1;
        }
        // Drawn in this very frame.
        price.said = said;
    }

    fn quote_changed(&self) -> Changed {
        if let Err(error) = self.session.enabled("run.changed", &json!({"canvas": self.canvas})) {
            return Changed::Refused(error.message);
        }
        // As if its providers were set up: that is only done when a run is asked for.
        let request = json!({"canvas": self.canvas, "mode": CHANGED_MODE});
        match quote_ahead(&self.session, &request, &self.provider_settings()) {
            Ok(value) => match Quote::read(&value) {
                Some(quote) if quote.nothing() => Changed::Nothing,
                Some(quote) => Changed::Costs(on_button(&quote.price())),
                None => Changed::Costs(on_button("Unknown price")),
            },
            // What is wrong is said by the question itself, with what to do about it.
            Err(_) => Changed::Costs(on_button("Unknown price")),
        }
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

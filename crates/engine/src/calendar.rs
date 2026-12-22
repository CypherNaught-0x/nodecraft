//! Today's date, for models whose provider switches them off on an announced day. The host or a
//! test installs another [`Calendar`] as a session resource; without one it is the system clock.
use crate::{Session, commands::Resources};
use nodecraft_catalog::{Catalog, Date, ModelDescriptor};
use std::sync::Arc;

/// Where a session reads today's date (UTC) from.
#[derive(Clone)]
pub struct Calendar(Arc<dyn Fn() -> Date + Send + Sync>);

impl Calendar {
    pub fn new(today: impl Fn() -> Date + Send + Sync + 'static) -> Self {
        Self(Arc::new(today))
    }
    /// A calendar that always shows `date`.
    pub fn fixed(date: Date) -> Self {
        Self::new(move || date)
    }
}

/// A clock set before 1970 reads as its first day, so nothing counts as retired.
fn system() -> Date {
    let since = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH).unwrap_or_default();
    Date::from_unix_ms(u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
}

pub fn today(resources: &Resources) -> Date {
    resources.get::<Calendar>().map_or_else(system, |calendar| (calendar.0)())
}

/// [`Catalog::retirement_notice`] today.
pub(crate) fn notice(resources: &Resources, catalog: &Catalog, model: &ModelDescriptor) -> Option<String> {
    catalog.retirement_notice(model, today(resources))
}

/// What a card says about a model its provider switches off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retiring {
    /// What happens when, and what to switch to.
    pub notice: String,
    /// Whether the day has come: the model no longer runs.
    pub over: bool,
    /// The catalog id of the model to use instead.
    pub replacement: Option<String>,
}

impl Session {
    /// Today's date (UTC), as the session's commands see it.
    pub fn today(&self) -> Date {
        today(&self.resources)
    }

    /// The announced end of model `id`, if it has one. The change itself is the ordinary model
    /// change (`node.model_preview`, then `node.set_model`), never made without the person.
    pub fn retiring(&self, id: &str) -> Option<Retiring> {
        let catalog = self.generation_catalog().ok()?.run_catalog();
        let model = catalog.catalog().get(id)?;
        let notice = notice(&self.resources, catalog.catalog(), model)?;
        let replacement = model.retires.as_ref().and_then(|retires| retires.replacement.clone());
        Some(Retiring { notice, over: model.retired(self.today()), replacement })
    }
}

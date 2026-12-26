//! Whose list price holds for a card (#1284). Two servers may list one model at different prices, so a
//! price is only ever given for the key it was read with: the one a card runs on, or the one it would get
//! with that model ([`super::keys`]).
use super::price::ListPrice;
use super::{ACCOUNT, Listed, MAX_LISTED};
use crate::commands::Resources;
use crate::generation_catalog::GenerationCatalog;
use crate::named_keys::asked_of;
use crate::session::Session;
use nodecraft_graph::Node;
use nodecraft_nodes::generation::MODEL;
use serde_json::{Value, json};
use std::collections::BTreeMap;

impl Listed {
    /// What the server of `key` lists the model it calls `name` at.
    fn price(&self, key: Option<&str>, name: &str) -> Option<&ListPrice> {
        self.source(key)?.models.as_ref()?.prices.get(name)
    }

    /// The key a card that asks for `asked` would run a model on that `offers` offer, as far as that is known.
    fn given<'a>(&'a self, asked: &'a Option<String>, offers: &'a [Option<String>]) -> Option<&'a Option<String>> {
        if offers.contains(asked) {
            return Some(asked);
        }
        // It keeps a named key whose server hasn't said what it offers.
        let unread = asked.is_some() && self.source(asked.as_deref()).is_some_and(|known| known.models.is_none());
        offers.first().filter(|_| !unread)
    }
}

/// What the server that `node` runs on lists its model at.
pub(crate) fn of_card<'a>(resources: &'a Resources, node: &Node) -> Option<&'a ListPrice> {
    let listed = resources.get::<Listed>()?;
    let Some(nodecraft_types::Value::Text(model)) = node.params.get(MODEL) else { return None };
    let asked = asked_of(ACCOUNT, node);
    listed.offers.get(model)?.contains(&asked).then_some(())?;
    let catalog = resources.get::<GenerationCatalog>()?.run_catalog();
    listed.price(asked.as_deref(), &catalog.catalog().get(model)?.provider_model)
}

/// [`of_card`], for what draws the card.
pub fn list_price<'a>(session: &'a Session, node: &Node) -> Option<&'a ListPrice> {
    of_card(&session.resources, node)
}

/// What each listed model would be listed at on `cards`, by its id. One that their keys' servers list at
/// different prices is left out.
pub fn for_cards(session: &Session, cards: &[&Node]) -> BTreeMap<String, ListPrice> {
    let Some(listed) = session.resource::<Listed>() else { return BTreeMap::new() };
    let mut keys: Vec<_> = cards.iter().map(|card| asked_of(ACCOUNT, card)).collect();
    keys.sort();
    keys.dedup();
    let priced = |model: &nodecraft_catalog::ModelDescriptor| {
        let offers = listed.offers.get(&model.id)?;
        let mut prices = keys.iter().map(|asked| listed.price(listed.given(asked, offers)?.as_deref(), &model.provider_model));
        let first = prices.next()??;
        prices.all(|price| price == Some(first)).then(|| (model.id.clone(), first.clone()))
    };
    listed.published.iter().filter_map(priced).collect()
}

/// Every list price there is, with the key whose server says it.
pub(super) fn json(resources: &Resources) -> Value {
    let Some(listed) = resources.get::<Listed>() else { return json!([]) };
    let of = |model: &nodecraft_catalog::ModelDescriptor| {
        let (id, name) = (model.id.clone(), model.provider_model.clone());
        let keys = listed.offers.get(&id).into_iter().flatten();
        keys.filter_map(move |key| {
            let mut price = listed.price(key.as_deref(), &name)?.json();
            let entry = price.as_object_mut()?;
            entry.insert("model".into(), json!(id));
            entry.insert("key".into(), json!(key));
            Some(price)
        })
        .collect::<Vec<_>>()
    };
    listed.published.iter().flat_map(of).take(MAX_LISTED).collect()
}

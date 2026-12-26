//! What a model costs, from its catalog rate: in full, and in the two short parts a row has room for.
//! These are rates, never a run's price: that is quoted when it is started.
use crate::controls;
use nodecraft_catalog::{ModelDescriptor, Pricing, pricing::Unit};
use nodecraft_engine::model_catalogs::ListPrice;
use nodecraft_exec::cost::format_money as amount;
use nodecraft_types::Money;

/// The whole rate, in one line.
pub(super) fn price_label(model: &ModelDescriptor) -> String {
    // The picker describes a catalog rate, without a workflow's runtime server evidence.
    // This model's Free rate covers local nodes only, never paid partner nodes (#872).
    if model.id == nodecraft_nodes::comfy_workflow::MODEL_ID {
        return "Workflow dependent; partner cost unknown".into();
    }
    if model.up_to { format!("Up to {}", rate(model)) } else { rate(model) }
}

fn rate(model: &ModelDescriptor) -> String {
    match &model.pricing {
        Pricing::Free => controls::FREE.into(),
        Pricing::ByUsage { currency } => format!("Usage based ({})", String::from(*currency)),
        Pricing::PerCall { price } => format!("{} / call", amount(price.0)),
        Pricing::PerUnit { unit, price, .. } => format!("{} / {}", amount(price.0), unit_label(*unit)),
        Pricing::PerUnitByChoice { unit, prices, input_fee, .. } => {
            let listed = prices.values().map(|price| price.0);
            // "Up to" names the dearest choice.
            let mut label = match if model.up_to { listed.max_by_key(|money| money.micros) } else { listed.min_by_key(|money| money.micros) } {
                Some(dearest) if model.up_to => format!("{} / {}", amount(dearest), unit_label(*unit)),
                Some(cheapest) if prices.len() > 1 => format!("From {} / {}", amount(cheapest), unit_label(*unit)),
                Some(price) => format!("{} / {}", amount(price), unit_label(*unit)),
                None => format!("Priced per {}", unit_label(*unit)),
            };
            if let Some(fee) = input_fee {
                label.push_str(&format!(" + {} / input image", amount(fee.price.0)));
            }
            label
        }
        Pricing::PerOutputMegapixel { first, additional, .. } => {
            if first == additional {
                format!("{} / megapixel", amount(first.0))
            } else {
                format!("{} first MP + {} / extra MP", amount(first.0), amount(additional.0))
            }
        }
        Pricing::ByTextLength { short, long, .. } => format!("{} for a short text, {} for a long one", amount(short.0), amount(long.0)),
        Pricing::PerSourceSecond { prices, .. } => match prices.values().map(|price| price.0).min_by_key(|money| money.micros) {
            Some(cheapest) if prices.len() > 1 => format!("From {} / second of source", amount(cheapest)),
            Some(price) => format!("{} / second of source", amount(price)),
            None => "Priced per second of source".into(),
        },
    }
}

fn unit_label(unit: Unit) -> &'static str {
    match unit {
        Unit::Call => "call",
        Unit::Image => "image",
        Unit::Second | Unit::SecondOf16Frames => "second",
        Unit::Megapixel => "megapixel",
        Unit::ThousandTokens => "1,000 tokens",
        Unit::ThousandCharacters => "1,000 characters",
        Unit::ThousandSteps => "1,000 training steps",
    }
}

/// The amount, and what it is for. An amount that depends on more than its unit says so ("From",
/// "Up to"), and one that isn't known is never given as free.
pub(super) fn price_parts(model: &ModelDescriptor) -> [String; 2] {
    if model.id == nodecraft_nodes::comfy_workflow::MODEL_ID {
        return ["Not known".into(), "partner nodes may cost".into()];
    }
    let bound = |price: Money, more: bool| match (model.up_to, more) {
        (true, _) => format!("Up to {}", amount(price)),
        (false, true) => format!("From {}", amount(price)),
        (false, false) => amount(price),
    };
    // Of several rates: the dearest where the price is a bound, or else the cheapest.
    let of = |listed: Vec<Money>| {
        let more = listed.len() > 1;
        let micros = |money: &Money| money.micros;
        let price = if model.up_to { listed.into_iter().max_by_key(micros) } else { listed.into_iter().min_by_key(micros) };
        price.map_or_else(|| "By setting".into(), |price| bound(price, more))
    };
    let per = |unit: Unit| format!("per {}", unit_label(unit));
    match &model.pricing {
        Pricing::Free => [controls::FREE.into(), String::new()],
        Pricing::ByUsage { .. } => ["Usage based".into(), String::new()],
        Pricing::PerCall { price } => [bound(price.0, false), "per call".into()],
        Pricing::PerUnit { unit, price, .. } => [bound(price.0, false), per(*unit)],
        Pricing::PerUnitByChoice { unit, prices, input_fee, .. } => {
            let mut what = per(*unit);
            if input_fee.is_some() {
                what.push_str(" + input images");
            }
            [of(prices.values().map(|price| price.0).collect()), what]
        }
        Pricing::PerOutputMegapixel { first, additional, .. } if first == additional => [bound(first.0, false), "per megapixel".into()],
        Pricing::PerOutputMegapixel { first, .. } => [bound(first.0, true), "for 1 megapixel".into()],
        Pricing::ByTextLength { short, long, .. } => [of(vec![short.0, long.0]), "by text length".into()],
        Pricing::PerSourceSecond { prices, .. } => [of(prices.values().map(|price| price.0).collect()), "per source second".into()],
    }
}

/// How long a run usually takes, from the catalog's hint.
pub(super) fn usual_time(seconds: u32) -> String {
    if seconds < 100 { format!("about {seconds} s") } else { format!("about {} min", seconds.div_ceil(60)) }
}

/// [`price_parts`] with what the model's own server lists it at, which is said to be that.
pub(super) fn listed_parts(listed: &ListPrice) -> Option<[String; 2]> {
    listed.headline().map(|[amount, per]| [amount, format!("listed {per}")])
}

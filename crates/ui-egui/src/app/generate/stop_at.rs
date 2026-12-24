//! "Stop at" (#1239): the most a run may cost altogether, asked for when part of its price isn't
//! known beforehand. It starts at what such jobs usually cost here, when that is known; left empty,
//! only the number of jobs without a price is limited, as before. It never raises a budget: the
//! engine checks those on their own.
use super::line;
use crate::controls;
use crate::theme::Tokens;
use nodecraft_exec::cost::format_money;
use nodecraft_types::{Currency, Money};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// Longest amount read from a field.
const MAX_CHARS: usize = 16;
/// The most that can be typed, in whole units of the currency.
const MAX_WHOLE_DIGITS: usize = 9;
/// How many models a hint names.
const NAMED: usize = 3;
/// What every hint ends with: a job at its provider can't be taken back.
const SENT_FINISH: &str = "Jobs already sent still finish and are charged.";

/// One currency's amount.
struct Amount {
    currency: Currency,
    label: String,
    text: String,
    /// What the known part of the price comes to: less than that would stop the run too early.
    least: u64,
}

impl Amount {
    fn micros(&self) -> Result<Option<u64>, String> {
        let Some(micros) = micros_of(&self.text)? else { return Ok(None) };
        if micros == 0 {
            return Err("Nothing would run: type an amount above 0, or leave it empty.".into());
        }
        if micros < self.least {
            return Err(format!("The part of the price that is known is {}: type that or more.", format_money(Money::new(self.currency, self.least))));
        }
        Ok(Some(micros))
    }
}

/// The amounts a run stops at, one for each currency it is billed in. None for a run whose whole
/// price is known.
#[derive(Default)]
pub(super) struct StopAt {
    amounts: Vec<Amount>,
    hint: String,
}

impl StopAt {
    /// What to ask for the `run.quote` result `quote`, with its models called by `name`.
    pub(super) fn read(quote: &Json, name: &dyn Fn(&str) -> String) -> Self {
        if quote.get("complete").and_then(Json::as_bool) != Some(false) {
            return Self::default();
        }
        let currency_of = |value: Option<&Json>| value.and_then(|code| serde_json::from_value::<Currency>(code.clone()).ok());
        let mut least: BTreeMap<Currency, u64> = BTreeMap::new();
        for (code, total) in quote.get("totals").and_then(Json::as_object).into_iter().flatten() {
            if let (Ok(currency), Some(micros)) = (Currency::try_from(code.clone()), total.get("micros").and_then(Json::as_u64)) {
                least.insert(currency, micros);
            }
        }
        // What to expect: the known part, and what each job without a price usually costs. One that
        // never ran here leaves that open, and then no amount is made up.
        let mut expected = least.clone();
        let mut known = true;
        let mut said = Vec::new();
        let mut named = |text: String| {
            if !said.contains(&text) && said.len() < NAMED {
                said.push(text);
            }
        };
        for step in quote.get("usual").and_then(Json::as_array).into_iter().flatten() {
            let model = step.get("model").and_then(Json::as_str).map_or_else(|| "this model".to_owned(), |id| line(&name(id)));
            let each = step.get("each").and_then(|each| Some((currency_of(each.get("currency"))?, each.get("micros")?.as_u64()?)));
            let Some((currency, each)) = each else {
                known = false;
                least.entry(currency_of(step.get("currency")).unwrap_or(Currency::USD)).or_insert(0);
                named(format!("No job of {model} was charged here before: one goes first, and the others wait to see what it costs."));
                continue;
            };
            least.entry(currency).or_insert(0);
            named(format!("The latest jobs of {model} cost up to {} each.", format_money(Money::new(currency, each))));
            let jobs = step.get("jobs").and_then(Json::as_u64).unwrap_or(1);
            let sum = expected.entry(currency).or_insert(0);
            match each.checked_mul(jobs).and_then(|more| sum.checked_add(more)) {
                Some(more) => *sum = more,
                None => known = false,
            }
        }
        // A list whose length an earlier result decides is priced for one item.
        let estimated: Vec<&Json> = quote.get("estimated").and_then(Json::as_array).into_iter().flatten().collect();
        for step in quote.get("steps").and_then(Json::as_array).into_iter().flatten() {
            let counted_as_one = step.get("node").is_some_and(|node| estimated.contains(&node));
            if let Some(price) = step.get("price").filter(|_| counted_as_one)
                && let (Some(currency), Some(micros)) = (currency_of(price.get("currency")), price.get("micros").and_then(Json::as_u64))
            {
                named(format!("Each item costs {}; how many there are isn't known yet.", format_money(Money::new(currency, micros))));
            }
        }
        if least.is_empty() {
            least.insert(Currency::USD, 0);
        }
        let one = least.len() == 1;
        let amounts = least
            .into_iter()
            .map(|(currency, least)| Amount {
                currency,
                label: if one { "Stop at".into() } else { format!("Stop at ({})", String::from(currency)) },
                text: expected.get(&currency).filter(|micros| known && **micros > 0).map(|micros| amount(*micros)).unwrap_or_default(),
                least,
            })
            .collect();
        said.push(SENT_FINISH.to_owned());
        Self { amounts, hint: said.join(" ") }
    }

    /// The fields. Editing one takes back nothing else: consent to the unknown part stays its own.
    pub(super) fn show(&mut self, ui: &mut egui::Ui, t: &Tokens) {
        let last = self.amounts.len().saturating_sub(1);
        for (at, amount) in self.amounts.iter_mut().enumerate() {
            let error = amount.micros().err();
            controls::Field {
                label: &amount.label,
                hint: (at == last).then_some(self.hint.as_str()),
                error: error.as_deref(),
                unit: Some(&String::from(amount.currency)),
                empty: Some("No amount"),
                limit: Some(MAX_CHARS),
                ..Default::default()
            }
            .text(ui, t, &mut amount.text);
        }
    }

    /// Why the run can't start with what is typed.
    pub(super) fn problem(&self) -> Option<&'static str> {
        match self.accept() {
            Ok(_) => None,
            Err(()) => Some("Correct the amount to stop at first"),
        }
    }

    /// `run.start`'s `stop_at`: none when nothing was typed. With several currencies either each
    /// has an amount or none does, since a missing one would stop the run at its first job there.
    pub(super) fn accept(&self) -> Result<Option<Json>, ()> {
        let mut amounts = serde_json::Map::new();
        for amount in &self.amounts {
            if let Some(micros) = amount.micros().map_err(|_| ())? {
                amounts.insert(String::from(amount.currency), json!(micros));
            }
        }
        match amounts.len() {
            0 => Ok(None),
            given if given == self.amounts.len() => Ok(Some(Json::Object(amounts))),
            _ => Err(()),
        }
    }

    /// Whether an amount was given in every currency.
    pub(super) fn is_given(&self) -> bool {
        matches!(self.accept(), Ok(Some(_)))
    }
}

/// An amount for a field: `5`, `0.25`, `0.0125`; never less than what it stands for.
fn amount(micros: u64) -> String {
    let (whole, fraction) = (micros / 1_000_000, micros % 1_000_000);
    if fraction == 0 { whole.to_string() } else { format!("{whole}.{}", format!("{fraction:06}").trim_end_matches('0')) }
}

/// A typed amount in millionths; `None` for an empty field. Anything that could be read in more
/// than one way is refused rather than guessed.
fn micros_of(text: &str) -> Result<Option<u64>, String> {
    let bad = || "Type an amount such as 5 or 0.25, or leave it empty.".to_owned();
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if (whole.is_empty() && fraction.is_empty()) || whole.len() > MAX_WHOLE_DIGITS || fraction.len() > 6 || !digits(whole) || !digits(fraction) {
        return Err(bad());
    }
    let whole: u64 = if whole.is_empty() { 0 } else { whole.parse().map_err(|_| bad())? };
    let fraction: u64 = if fraction.is_empty() { 0 } else { format!("{fraction:0<6}").parse().map_err(|_| bad())? };
    whole.checked_mul(1_000_000).and_then(|whole| whole.checked_add(fraction)).map(Some).ok_or_else(bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quote(totals: Json, usual: Json) -> Json {
        json!({"complete": false, "totals": totals, "usual": usual, "steps": []})
    }
    fn texts(stop: &StopAt) -> Vec<(&str, &str)> {
        stop.amounts.iter().map(|amount| (amount.label.as_str(), amount.text.as_str())).collect()
    }

    #[test]
    fn it_starts_at_the_known_part_and_what_the_rest_usually_costs() {
        let usual = json!([{"node": "a", "model": "writer", "jobs": 3, "currency": "USD", "each": {"currency": "USD", "micros": 12_500}}]);
        let stop = StopAt::read(&quote(json!({"USD": {"micros": 40_000}}), usual), &str::to_owned);
        assert_eq!(texts(&stop), [("Stop at", "0.0775")]);
        assert!(stop.hint.contains("writer cost up to 0.0125 USD each"), "{}", stop.hint);
        assert_eq!(stop.accept(), Ok(Some(json!({"USD": 77_500}))));
    }

    #[test]
    fn it_makes_no_amount_up_for_a_model_that_never_ran() {
        let usual = json!([{"node": "a", "model": "new", "jobs": 3, "currency": "EUR", "each": null}]);
        let mut stop = StopAt::read(&quote(json!({}), usual), &str::to_owned);
        assert_eq!(texts(&stop), [("Stop at", "")]);
        assert_eq!((stop.accept(), stop.problem()), (Ok(None), None), "the count of jobs still limits it");
        stop.amounts[0].text = "0.5".into();
        assert_eq!(stop.accept(), Ok(Some(json!({"EUR": 500_000}))));
        assert!(StopAt::read(&json!({"complete": true, "totals": {}}), &str::to_owned).amounts.is_empty());
        assert_eq!(texts(&StopAt::read(&json!({"complete": false, "totals": 4, "usual": [7, {}], "steps": "x"}), &str::to_owned)), [("Stop at", "")]);
    }

    #[test]
    fn each_currency_has_its_own_amount_and_all_are_needed() {
        let usual = json!([{"model": "w", "jobs": 1, "each": {"currency": "EUR", "micros": 10}}, {"model": "v", "jobs": u64::MAX, "each": {"currency": "USD", "micros": 10}}]);
        let mut stop = StopAt::read(&quote(json!({}), usual), &str::to_owned);
        assert_eq!(texts(&stop), [("Stop at (EUR)", ""), ("Stop at (USD)", "")], "one of them can't be counted");
        stop.amounts[0].text = "1".into();
        assert!(stop.problem().is_some() && !stop.is_given());
        stop.amounts[1].text = "2".into();
        assert_eq!(stop.accept(), Ok(Some(json!({"EUR": 1_000_000, "USD": 2_000_000}))));
    }

    #[test]
    fn whatever_is_typed_is_an_amount_or_refused() {
        for text in ["-1", "1e9", "NaN", "inf", "1,50", "0x10", "٣", "1.2.3", ".", "+5", "1 000", "9999999999", "0.0000001", "$5", "\u{0}"] {
            assert!(micros_of(text).is_err(), "{text:?}");
        }
        assert_eq!(micros_of("  "), Ok(None));
        assert_eq!((micros_of(".5"), micros_of("5."), micros_of(" 0.000001 ")), (Ok(Some(500_000)), Ok(Some(5_000_000)), Ok(Some(1))));
        assert_eq!(micros_of("999999999.999999"), Ok(Some(999_999_999_999_999)));
        let mut stop = StopAt::read(&quote(json!({"USD": {"micros": 40_000}}), json!([])), &str::to_owned);
        for low in ["0", "0.039999"] {
            stop.amounts[0].text = low.into();
            assert!(stop.problem().is_some(), "{low}");
        }
        stop.amounts[0].text = "0.04".into();
        assert!(stop.problem().is_none());
        assert_eq!((amount(1), amount(40_000), amount(3_000_000)), ("0.000001".into(), "0.04".into(), "3".into()));
    }
}

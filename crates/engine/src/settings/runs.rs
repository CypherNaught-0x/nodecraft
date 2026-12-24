//! When a run may start without a question (#1261): off, and then for free runs only, until a person
//! changes it. No command an agent can reach sets it.
//!
//! What can't be read counts as off and as nothing: a typo asks once too often rather than spends.
use nodecraft_types::{Currency, Money};
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunSettings {
    /// A person's own press starts a run at once when its price is known and at most
    /// [`Self::at_most`]. Every other run asks.
    #[serde(deserialize_with = "on")]
    pub start_without_asking: bool,
    /// Read through [`Self::at_most`].
    #[serde(deserialize_with = "cents")]
    pub at_most_usd_cents: u64,
}

impl RunSettings {
    /// The most one run may cost to start without a question.
    pub const MAX_USD_CENTS: u64 = 200;

    /// The amount one run may cost; 0 for free runs only. `None` while every run asks.
    pub fn at_most(&self) -> Option<Money> {
        let cents = self.at_most_usd_cents.min(Self::MAX_USD_CENTS);
        self.start_without_asking.then(|| Money::new(Currency::USD, cents.saturating_mul(10_000)))
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Raw<T> {
    Read(T),
    Unreadable(serde::de::IgnoredAny),
}

fn on<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(matches!(Raw::deserialize(deserializer)?, Raw::Read(true)))
}

fn cents<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    Ok(match Raw::deserialize(deserializer)? {
        Raw::Read(cents) => cents,
        Raw::Unreadable(_) => 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(value: serde_json::Value) -> RunSettings {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn every_run_asks_until_a_person_says_otherwise() {
        assert_eq!(RunSettings::default().at_most(), None);
        assert_eq!(read(json!({"at_most_usd_cents": 10})).at_most(), None, "an amount alone turns nothing on");
        assert_eq!(read(json!({"start_without_asking": true})).at_most(), Some(Money::new(Currency::USD, 0)), "free runs only");
        assert_eq!(read(json!({"start_without_asking": true, "at_most_usd_cents": 10})).at_most(), Some(Money::new(Currency::USD, 100_000)));
    }

    #[test]
    fn what_cant_be_read_asks_and_a_large_amount_is_cut() {
        for bad in [json!("yes"), json!(1), json!(null), json!([true])] {
            assert_eq!(read(json!({"start_without_asking": bad, "at_most_usd_cents": 10})).at_most(), None, "{bad}");
        }
        for bad in [json!("10"), json!(-1), json!(0.5), json!({"USD": 1})] {
            let settings = read(json!({"start_without_asking": true, "at_most_usd_cents": bad}));
            assert_eq!(settings.at_most(), Some(Money::new(Currency::USD, 0)), "{bad}");
        }
        let settings = read(json!({"start_without_asking": true, "at_most_usd_cents": u64::MAX}));
        assert_eq!(settings.at_most(), Some(Money::new(Currency::USD, 2_000_000)));
    }
}

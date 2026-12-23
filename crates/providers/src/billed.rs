//! What a provider's reply says it billed, read exactly.
//!
//! An adapter reads money only from a field the provider's public documentation describes, at a
//! price per credit it publishes; everything else is a count of the provider's own units
//! ([`crate::Usage::billable_units`]), which is evidence and never money. A count that is missing,
//! zero, negative, not a plain decimal or too large to be true reads as nothing said, so the job
//! keeps its estimate: a reply can't make a paid job free.
use nodecraft_types::{BillableUnits, Currency, Money};
use serde_json::Value;

/// Most a reply may say one job cost: a million dollars, the most the usage log takes.
const MOST_MICROS: u64 = 1_000_000 * 1_000_000;

/// A count of the provider's own units, a JSON number or the text of one.
pub(crate) fn units(value: Option<&Value>) -> Option<BillableUnits> {
    let count = match value? {
        // A number's own text: never a sum of floating-point values.
        Value::Number(number) => BillableUnits::parse(&number.to_string()),
        Value::String(text) => BillableUnits::parse(text),
        _ => return None,
    };
    count.ok().filter(|count| count.millionths() > 0)
}

/// Credits the provider sells at one US cent each, as money, rounded up to a micro-dollar.
pub(crate) fn cents(credits: Option<&Value>) -> Option<Money> {
    // A credit is 10,000 micro-dollars, so a millionth of one is a hundredth of a micro-dollar.
    money(units(credits)?.millionths().div_ceil(100))
}

/// An amount in ticks of a ten-billionth of a US dollar, as money, rounded up to a micro-dollar.
pub(crate) fn ticks(value: Option<&Value>) -> Option<Money> {
    money(value?.as_u64()?.div_ceil(10_000))
}

/// Micro-dollars an adapter noted earlier, in a saved handle.
pub(crate) fn dollars(micros: &Value) -> Option<Money> {
    money(micros.as_u64()?)
}

fn money(micros: u64) -> Option<Money> {
    (1..=MOST_MICROS).contains(&micros).then(|| Money::new(Currency::USD, micros))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn credits_become_money_exactly_and_never_less() {
        let micros = |value: Value| cents(Some(&value)).map(|money| money.micros);
        for (credits, expected) in [
            (json!(1), 10_000),
            (json!(1.4), 14_000),
            (json!("20.25"), 202_500),
            // Sums that floating point gets wrong.
            (json!(0.07), 700),
            (json!(4.35), 43_500),
            // Less than a micro-dollar is never free.
            (json!("0.000001"), 1),
            (json!("0.000101"), 2),
        ] {
            assert_eq!(micros(credits.clone()), Some(expected), "{credits}");
        }
        assert_eq!(cents(Some(&json!(3))).unwrap().currency, Currency::USD);
    }

    #[test]
    fn a_reply_that_says_nothing_usable_leaves_the_estimate() {
        for bad in [
            json!(null),
            json!(0),
            json!(0.0),
            json!(-3),
            json!("-3"),
            json!(""),
            json!("free"),
            json!("1e3"),
            json!(1e300),
            json!(u64::MAX),
            json!("99999999999999999999"),
            json!([5]),
            json!({"credits": 5}),
            json!(true),
        ] {
            assert_eq!(units(Some(&bad)), None, "{bad}");
            assert_eq!(cents(Some(&bad)), None, "{bad}");
        }
        assert_eq!((units(None), cents(None), ticks(None)), (None, None, None));
        // More than the usage log takes for one job.
        assert_eq!(cents(Some(&json!(100_000_000))).map(|m| m.micros), Some(MOST_MICROS));
        assert_eq!(cents(Some(&json!(100_000_001))), None);
    }

    #[test]
    fn ticks_are_ten_billionths_of_a_dollar() {
        let micros = |value: Value| ticks(Some(&value)).map(|money| money.micros);
        assert_eq!(micros(json!(10_000_000_000u64)), Some(1_000_000));
        assert_eq!(micros(json!(158_500)), Some(16), "rounded up");
        assert_eq!(micros(json!(1)), Some(1));
        for bad in [json!(0), json!(-5), json!(1.5), json!("158500"), json!(u64::MAX), json!(null)] {
            assert_eq!(micros(bad.clone()), None, "{bad}");
        }
    }
}

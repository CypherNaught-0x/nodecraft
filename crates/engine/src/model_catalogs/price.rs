//! What a LiteLLM server lists its models at, read from its price entries (USD per token or per image)
//! into amounts to the nearest micro-dollar, without floating point. It is the server's own bookkeeping: it is shown, and
//! never makes a quote (docs/decisions/2026-12-26-litellm-list-prices.md).
use nodecraft_exec::cost::format_money;
use nodecraft_types::{Currency, Money};
use serde_json::{Value, json};

/// The highest price believed, in micro-dollars: 1,000 USD for an image, 10,000 USD for a million tokens.
/// Above it is a slip, such as a price for a thousand tokens entered as that of one.
const MOST_PER_IMAGE: u128 = 1_000_000_000;
const MOST_PER_MILLION: u128 = 10_000_000_000;
/// The image sizes with a price of their own, as LiteLLM ends their fields.
const SIZES: [&str; 7] = ["512", "0.5K", "1024", "1K", "1536", "2K", "4K"];

/// What a rate is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Of {
    Image,
    /// An image of this size.
    Sized(&'static str),
    ImageTokens,
    TextInput,
    TextOutput,
    ImageInput,
    /// Each image sent along.
    InputImage,
}

impl Of {
    fn words(self) -> String {
        match self {
            Self::Image => "image".into(),
            Self::Sized(size) => format!("{size} image"),
            Self::ImageTokens => "1M image output tokens".into(),
            Self::TextInput => "1M text input tokens".into(),
            Self::TextOutput => "1M text output tokens".into(),
            Self::ImageInput => "1M image input tokens".into(),
            Self::InputImage => "input image".into(),
        }
    }
}

/// The rates one server lists a model at, at least one. A price nobody set isn't among them, and
/// neither is a zero: LiteLLM lists 0 for models whose price nobody entered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListPrice(Vec<(Of, Money)>);

impl ListPrice {
    /// The rate to go by, and what it is for: that of an image, or else of the tokens a reply takes.
    /// `None` where only what is sent has a price, which says little about a run.
    pub fn headline(&self) -> Option<[String; 2]> {
        let rate = |of: Of| self.0.iter().find(|(known, _)| *known == of).map(|(_, price)| *price);
        let images = || self.0.iter().filter(|(of, _)| matches!(of, Of::Image | Of::Sized(_))).map(|(_, price)| *price);
        if let Some(least) = images().min_by_key(|price| price.micros) {
            let from = if images().any(|price| price != least) { "From " } else { "" };
            return Some([format!("{from}{}", format_money(least)), "per image".into()]);
        }
        if let Some(price) = rate(Of::ImageTokens) {
            return Some([format_money(price), "per 1M image tokens".into()]);
        }
        let output = format_money(rate(Of::TextOutput)?);
        Some(match rate(Of::TextInput).map(format_money) {
            Some(input) => [format!("{} / {output}", input.trim_end_matches(" USD")), "per 1M tokens in / out".into()],
            None => [output, "per 1M output tokens".into()],
        })
    }

    /// [`Self::headline`] in words, or else every rate: a price is never without words.
    fn short(&self) -> String {
        self.headline().map_or_else(|| self.lines().collect::<Vec<_>>().join(", "), |parts| parts.join(" "))
    }

    /// Every rate, a line each.
    pub fn lines(&self) -> impl Iterator<Item = String> + '_ {
        self.0.iter().map(|(of, price)| format!("{} per {}", format_money(*price), of.words()))
    }

    pub(crate) fn json(&self) -> Value {
        let rates: Vec<Value> = self.0.iter().map(|(of, price)| json!({"per": of.words(), "price": crate::run_cmds::money(*price)})).collect();
        json!({"text": self.short(), "rates": rates})
    }
}

/// The prices of one entry, before it is known what its model makes.
#[derive(Clone, Debug, Default)]
pub(super) struct Rates {
    rates: Vec<(Of, Money)>,
    /// It has a price per pixel, which isn't shown: it says nothing without a size.
    by_pixel: bool,
    /// That is one of the image made.
    made_by_pixel: bool,
}

impl Rates {
    pub(super) fn read(info: &Value) -> Self {
        let rate = |field: &str, scale: i32, most: u128| amount(info.get(field)?, scale, most);
        let image = |field: &str| rate(field, 0, MOST_PER_IMAGE);
        let tokens = |field: &str| rate(field, 6, MOST_PER_MILLION);
        let sized = SIZES.iter().map(|size| (Of::Sized(size), image(&format!("output_cost_per_image_{size}"))));
        let rates = [(Of::Image, image("output_cost_per_image"))]
            .into_iter()
            .chain(sized)
            .chain([
                (Of::ImageTokens, tokens("output_cost_per_image_token")),
                (Of::TextInput, tokens("input_cost_per_token")),
                (Of::TextOutput, tokens("output_cost_per_token")),
                (Of::ImageInput, tokens("input_cost_per_image_token")),
                (Of::InputImage, image("input_cost_per_image")),
            ])
            .filter_map(|(of, price)| Some((of, price?)))
            .collect();
        let pixel = |field: &str| info.get(field).and_then(Value::as_f64).is_some_and(|n| n > 0.0);
        let made_by_pixel = pixel("output_cost_per_pixel");
        Self { rates, by_pixel: made_by_pixel || pixel("input_cost_per_pixel"), made_by_pixel }
    }

    pub(super) fn is_empty(&self) -> bool {
        self.rates.is_empty() && !self.by_pixel
    }

    /// What of it is about a chat model that writes text, and `vision` whether it takes images.
    pub(super) fn of_text(&self, vision: bool) -> Option<ListPrice> {
        let about = |of: &Of| matches!(of, Of::TextInput | Of::TextOutput) || (vision && matches!(of, Of::ImageInput | Of::InputImage));
        Self::some(self.rates.iter().copied().filter(|(of, _)| about(of)).collect())
    }

    /// What of it is about a model that makes images.
    pub(super) fn of_images(&self) -> Option<ListPrice> {
        let mut rates = self.rates.clone();
        let output = |of: &Of| matches!(of, Of::Image | Of::Sized(_) | Of::ImageTokens);
        // LiteLLM's older entries have the price of an image made in `input_cost_per_image`, some with the same
        // by pixel in `input_cost_per_pixel`, and then none for what comes out.
        if !self.made_by_pixel && !rates.iter().any(|(of, _)| output(of)) {
            for (of, _) in rates.iter_mut().filter(|(of, _)| *of == Of::InputImage) {
                *of = Of::Image;
            }
        }
        Self::some(rates)
    }

    fn some(rates: Vec<(Of, Money)>) -> Option<ListPrice> {
        (!rates.is_empty()).then_some(ListPrice(rates))
    }
}

/// A number as `(mantissa, power of ten)`; `None` for anything but a plain non-negative decimal,
/// optionally with an exponent.
fn decimal(text: &str) -> Option<(u128, i32)> {
    if text.len() > 40 {
        return None;
    }
    let (number, exponent) = match text.find(['e', 'E']) {
        Some(at) => (text.get(..at)?, text.get(at + 1..)?.parse::<i32>().ok()?),
        None => (text, 0),
    };
    let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
    if !whole.bytes().chain(fraction.bytes()).all(|b| b.is_ascii_digit()) || whole.len() + fraction.len() > 30 {
        return None;
    }
    let mantissa: u128 = format!("{whole}{fraction}").parse().ok()?;
    let power = exponent.checked_sub(i32::try_from(fraction.len()).ok()?)?;
    (-60..=30).contains(&power).then_some((mantissa, power))
}

/// The price of 10^`scale` units that cost `value` USD each, to the nearest micro-dollar and at least one:
/// it is only shown, and what is left of a division in floating point (1.6000000000000001e-06) is no part
/// of it. `None` for
/// what is no price: anything but a JSON number, nothing, less than nothing, and more than `most`.
fn amount(value: &Value, scale: i32, most: u128) -> Option<Money> {
    let Value::Number(number) = value else { return None };
    // Re-read from its shortest text form, never through arithmetic.
    let (mantissa, power) = decimal(&number.to_string())?;
    let shift = power.checked_add(scale)?.checked_add(6)?;
    let ten = |power: i32| 10u128.checked_pow(u32::try_from(power).ok()?);
    let micros = if shift >= 0 {
        mantissa.checked_mul(ten(shift)?)?
    } else {
        let nearest = |divisor: u128| {
            let (whole, rest) = (mantissa.checked_div(divisor)?, mantissa.checked_rem(divisor)?);
            whole.checked_add(u128::from(rest >= divisor.saturating_sub(rest)))
        };
        // Past what divides it is next to nothing.
        ten(shift.checked_neg()?).and_then(nearest).unwrap_or_default().max(u128::from(mantissa > 0))
    };
    if micros == 0 || micros > most {
        return None;
    }
    Some(Money::new(Currency::USD, u64::try_from(micros).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn says(price: Option<ListPrice>) -> (Option<String>, Vec<String>) {
        price.map_or_else(Default::default, |price| (price.headline().map(|parts| parts.join(" ")), price.lines().collect()))
    }
    fn image(info: Value) -> (Option<String>, Vec<String>) {
        says(Rates::read(&info).of_images())
    }
    fn text(info: Value) -> Option<String> {
        says(Rates::read(&info).of_text(false)).0
    }

    #[test]
    fn an_image_model_is_listed_by_token_by_image_or_by_size() {
        let flare = json!({"input_cost_per_token": 5e-06, "input_cost_per_image_token": 8e-06, "output_cost_per_image_token": 3e-05,
            "output_cost_per_image_token_batches": 1.5e-05, "cache_read_input_token_cost": 1.25e-06});
        let (headline, lines) = image(flare);
        assert_eq!(headline.as_deref(), Some("30.00 USD per 1M image tokens"));
        assert_eq!(lines, ["30.00 USD per 1M image output tokens", "5.00 USD per 1M text input tokens", "8.00 USD per 1M image input tokens"]);

        assert_eq!(image(json!({"output_cost_per_image": 0.04, "output_cost_per_pixel": 3.8e-08})).0.as_deref(), Some("0.04 USD per image"));
        let sized = json!({"output_cost_per_image": 0.08, "output_cost_per_image_0.5K": 0.06, "output_cost_per_image_1K": 0.08, "output_cost_per_image_4K": 0.16, "input_cost_per_image": 0.0011});
        let (headline, lines) = image(sized);
        assert_eq!(headline.as_deref(), Some("From 0.06 USD per image"));
        assert_eq!(lines, ["0.08 USD per image", "0.06 USD per 0.5K image", "0.08 USD per 1K image", "0.16 USD per 4K image", "0.0011 USD per input image"]);
        assert_eq!(image(json!({"output_cost_per_image_1K": 0.04, "output_cost_per_image_2K": 0.04})).0.as_deref(), Some("0.04 USD per image"));
    }

    #[test]
    fn an_older_entry_has_the_price_of_an_image_made_as_its_input() {
        assert_eq!(image(json!({"input_cost_per_image": 0.02})).1, ["0.02 USD per image"]);
        let both = image(json!({"input_cost_per_image": 0.02, "output_cost_per_image_token": 3e-05}));
        assert_eq!(both.0.as_deref(), Some("30.00 USD per 1M image tokens"));
        assert!(both.1.contains(&"0.02 USD per input image".to_owned()));
        assert_eq!(image(json!({"input_cost_per_image": 0.02, "output_cost_per_pixel": 1e-08})), (None, vec!["0.02 USD per input image".to_owned()]));
        assert_eq!(image(json!({"input_cost_per_pixel": 1e-08})), (None, vec![]), "a price per pixel says nothing without a size");
        // As LiteLLM's own list has `medium/1024-x-1024/gpt-image-1`: both are of the image made.
        let sized = json!({"input_cost_per_image": 0.042, "input_cost_per_pixel": 4.005_432_1e-08, "output_cost_per_pixel": 0.0, "mode": "image_generation"});
        assert_eq!(image(sized), (Some("0.042 USD per image".into()), vec!["0.042 USD per image".to_owned()]));
    }

    #[test]
    fn a_text_model_is_listed_by_what_it_reads_and_writes() {
        assert_eq!(text(json!({"input_cost_per_token": 2.5e-6, "output_cost_per_token": 1e-5})).as_deref(), Some("2.50 / 10.00 USD per 1M tokens in / out"));
        assert_eq!(text(json!({"input_cost_per_token": 7.5e-8, "output_cost_per_token": 3e-7})).as_deref(), Some("0.075 / 0.30 USD per 1M tokens in / out"));
        assert_eq!(
            text(json!({"input_cost_per_token": 0, "output_cost_per_token": 1e-5})).as_deref(),
            Some("10.00 USD per 1M output tokens"),
            "not free to read"
        );
        assert_eq!(text(json!({"input_cost_per_token": 1e-5})), None);
        let read_only = Rates::read(&json!({"input_cost_per_token": 1e-5})).of_text(false).unwrap();
        assert_eq!(read_only.json()["text"], "10.00 USD per 1M text input tokens", "programs always get words");
        let sees = json!({"input_cost_per_token": 1e-6, "output_cost_per_token": 1e-5, "input_cost_per_image": 0.002, "output_cost_per_image": 0.04});
        assert_eq!(says(Rates::read(&sees).of_text(true)).1.len(), 3, "what an image it doesn't make costs is left out");
        assert_eq!(says(Rates::read(&sees).of_text(false)).1.len(), 2);
    }

    #[test]
    fn what_is_no_price_is_left_out() {
        let not = [
            json!(null),
            json!(0),
            json!(0.0),
            json!(-0.0),
            json!(-1),
            json!(-0.04),
            json!("0.04"),
            json!("NaN"),
            json!("Infinity"),
            json!(""),
            json!(true),
            json!([0.04]),
            json!({"usd": 0.04}),
            json!(1000.01),
            json!(1e300),
            json!(u64::MAX),
            json!(i64::MIN),
            json!(f64::MAX),
            json!(f64::NAN),
        ];
        for value in not {
            assert_eq!(image(json!({"output_cost_per_image": value})), (None, vec![]), "{value}");
            assert_eq!(text(json!({"input_cost_per_token": value, "output_cost_per_token": value})), None, "{value}");
        }
        assert_eq!(text(json!({"output_cost_per_token": 0.02})), None, "20,000 USD for a million tokens is a slip");
        assert_eq!(image(json!({"output_cost_per_image": 1000})).0.as_deref(), Some("1000.00 USD per image"));
        for info in [json!(null), json!([]), json!("x"), json!({})] {
            assert!(Rates::read(&info).is_empty());
        }
    }

    #[test]
    fn amounts_are_to_the_nearest_micro_dollar_and_never_nothing() {
        let cents = |value: Value| amount(&value, 0, MOST_PER_IMAGE).map(|money| money.micros);
        assert_eq!(cents(json!(0.0349)), Some(34_900));
        assert_eq!(cents(json!(0.002_857_143)), Some(2_857));
        assert_eq!(cents(json!(0.000_002_5)), Some(3));
        assert_eq!(cents(json!(1e-12)), Some(1));
        assert_eq!(cents(json!(5e-324)), None, "further down than any price goes");
        assert_eq!(cents(json!(2)), Some(2_000_000));
        let million = |value: Value| amount(&value, 6, MOST_PER_MILLION).map(|money| money.micros);
        // What dividing by a million leaves behind.
        assert_eq!(
            [1.6000000000000001e-6, 3.2000000000000003e-6, 3.0000000000000004e-5].map(|rate| million(json!(rate))),
            [Some(1_600_000), Some(3_200_000), Some(30_000_000)]
        );
        assert_eq!(amount(&json!(1e-50), 6, MOST_PER_MILLION).map(|money| money.micros), Some(1));
    }
}
